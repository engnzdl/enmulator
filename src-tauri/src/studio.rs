use crate::{
    api_server::{self, AppState},
    config,
    device::{error, Res},
    emulator::{adb, command},
    library as lib, sdk, State,
};
use base64::Engine;
use serde_json::{json, Value as V};
use std::{fs, sync::atomic::Ordering};
use tauri::{menu::MenuBuilder, tray::TrayIconBuilder, Manager};
use tauri_plugin_updater::UpdaterExt;
pub fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let menu = MenuBuilder::new(app)
        .text("open", "Open Enmulator")
        .text("quit", "Quit")
        .build()?;
    let mut builder = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("Enmulator")
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone())
    }
    match builder.build(app) {
        Ok(_) => {
            if let Some(w) = app.get_webview_window("main") {
                let window = w.clone();
                w.on_window_event(move |e| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                        if window.hide().is_ok() {
                            api.prevent_close()
                        }
                    }
                })
            }
        }
        Err(e) => eprintln!("Tray unavailable: {e}"),
    }
    Ok(())
}
#[tauri::command]
pub async fn upgrade(app: tauri::AppHandle, install: bool) -> Res<String> {
    let key = option_env!("ENMULATOR_UPDATE_KEY").ok_or("Update signing key missing from build")?;
    let updater = app
        .updater_builder()
        .pubkey(key)
        .endpoints(vec![
            "https://github.com/engnzdl/enmulator/releases/latest/download/latest.json"
                .parse()
                .map_err(error)?,
        ])
        .map_err(error)?
        .build()
        .map_err(error)?;
    if let Some(update) = updater.check().await.map_err(error)? {
        if install {
            update
                .download_and_install(|_, _| {}, || {})
                .await
                .map_err(error)?;
            app.restart()
        }
        Ok(update.version)
    } else {
        Ok(String::new())
    }
}
#[tauri::command]
pub async fn studio(state: State<'_>, op: String, id: String, v: V) -> Res<V> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || run(&state, &op, &id, v))
        .await
        .map_err(error)?
}
fn run(s: &AppState, op: &str, id: &str, v: V) -> Res<V> {
    let store = &s.device_store;
    match op {
        "repair_tools" => {
            let root = s.sdk()?;
            if !sdk::can_repair_tools(&root) {
                return Err("SDK layout changed or cannot be repaired".into());
            }
            install_tools(&root.join("cmdline-tools"), &root)?;
            sdk::check_sdk_tools(&root)?;
            return Ok(json!("SDK tools ready"));
        }
        "bootstrap" => {
            let source =
                fs::canonicalize(v["source"].as_str().ok_or("Source required")?).map_err(error)?;
            let dest =
                fs::canonicalize(v["dest"].as_str().ok_or("SDK root required")?).map_err(error)?;
            install_tools(&source, &dest)?;
            return Ok(json!("SDK ready"));
        }
        "cancel" => {
            lib::CANCEL.fetch_add(1, Ordering::Relaxed);
            return Ok(json!("Cancelled"));
        }
        "progress" => return Ok(json!(lib::PROGRESS.load(Ordering::Relaxed))),
        "history" => return Ok(json!(store.history()?)),
        "preferences" => {
            let mut all = json!({});
            for d in store.list()? {
                all[&d.id] = store.preferences(&d.id, None)?
            }
            return Ok(all);
        }
        "info" => {
            let sdk = s.sdk().unwrap_or_default();
            return Ok(
                json!({"abi":config::native_abi(),"api":api_server::running(),"adb":sdk::get_adb_path(&sdk).is_file(),"repairTools":sdk::can_repair_tools(&sdk),"sdk":sdk::check_sdk_tools(&sdk).is_ok(),"emulator":sdk::get_emulator_path(&sdk).is_file(),"free":fs2::available_space(&store.devices_dir).map_err(error)?,"library":store.devices_dir,"signed":option_env!("ENMULATOR_UPDATE_KEY").is_some_and(|k|!k.trim().is_empty())}),
            );
        }
        "gallery" => {
            let mut data = vec![];
            for f in lib::files(&crate::paths::media()?, true)? {
                if let Some(name) = f.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with(&format!("{id}_"))
                        || name.starts_with(&format!("enm_recording_{id}_"))
                    {
                        data.push(
                            json!({"path":f,"file":name,"size":f.metadata().map_err(error)?.len()}),
                        )
                    }
                }
            }
            return Ok(json!(data));
        }
        "preview" => {
            let name = v.as_str().ok_or("Missing capture")?;
            if !name.ends_with(".png")
                || std::path::Path::new(name)
                    .file_name()
                    .and_then(|n| n.to_str())
                    != Some(name)
            {
                return Err("Invalid capture".into());
            }
            return Ok(json!(base64::engine::general_purpose::STANDARD.encode(
                fs::read(crate::paths::media()?.join(name)).map_err(error)?
            )));
        }
        "backups" => {
            let dir = store.devices_dir.join(".backups");
            if !dir.is_dir() {
                return Ok(json!([]));
            }
            return Ok(json!(lib::files(&dir, true)?
                .into_iter()
                .filter(|p| p.to_string_lossy().ends_with(".tar.gz"))
                .collect::<Vec<_>>()));
        }
        "storage" => {
            let mut items = vec![];
            for dir in [
                store.devices_dir.clone(),
                store.devices_dir.join(".trash"),
                lib::root()?,
            ] {
                if !dir.is_dir() {
                    continue;
                }
                for item in fs::read_dir(&dir).map_err(error)? {
                    let p = item.map_err(error)?.path();
                    if p.is_symlink() || !p.join("config.ini").is_file() {
                        continue;
                    }
                    let name = p.file_name().unwrap().to_string_lossy();
                    items.push(json!({"name":name,"path":p,"size":lib::size(&p)?,"trash":dir.ends_with(".trash"),"local":dir==store.devices_dir,"managed":dir==store.devices_dir&&store.get(&name).is_some()}));
                }
            }
            return Ok(json!(items));
        }
        "purge" => {
            let _guard = s.emulator_store.operations.lock().map_err(error)?;
            let root = store.devices_dir.join(".trash");
            if root.is_symlink() {
                return Err("Invalid trash".into());
            }
            for item in fs::read_dir(root).map_err(error)? {
                let path = item.map_err(error)?.path();
                if !path.is_symlink() && path.join("config.ini").is_file() {
                    lib::idle(&path)?;
                    fs::remove_dir_all(path).map_err(error)?
                }
            }
            return Ok(json!("Trash emptied"));
        }
        "images" => {
            let mut data = vec![];
            let root = s.sdk()?.join("system-images");
            if root.exists() {
                for file in lib::files(&root, true)? {
                    if file.ends_with("source.properties") {
                        let path = file.parent().unwrap();
                        let pkg = format!(
                            "system-images;{}",
                            path.strip_prefix(&root)
                                .map_err(error)?
                                .to_string_lossy()
                                .replace(['/', '\\'], ";")
                        );
                        if crate::service::package(&pkg) {
                            data.push(json!({"package":pkg,"size":lib::size(path)?}))
                        }
                    }
                }
            }
            return Ok(json!(data));
        }
        "uninstall" => {
            let _guard = s.emulator_store.operations.lock().map_err(error)?;
            let pkg = v.as_str().ok_or("Missing package")?;
            if !pkg.starts_with("system-images;") || !crate::service::package(pkg) {
                return Err("Invalid package".into());
            }
            let fragment = pkg.replace(';', "/");
            for dir in [
                store.devices_dir.clone(),
                store.devices_dir.join(".trash"),
                lib::root()?,
            ] {
                if !dir.is_dir() {
                    continue;
                }
                for entry in fs::read_dir(dir).map_err(error)? {
                    let ini = entry.map_err(error)?.path().join("config.ini");
                    if ini.is_file()
                        && fs::read_to_string(ini)
                            .map_err(error)?
                            .replace('\\', "/")
                            .contains(&fragment)
                    {
                        return Err("Image in use".into());
                    }
                }
            }
            let out = sdk::sdk_command(&sdk::get_sdkmanager_path(&s.sdk()?))
                .args(["--uninstall", pkg])
                .output()
                .map_err(error)?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).into());
            }
            return Ok(json!("Uninstalled"));
        }
        _ => {}
    }
    let d = s.device(id)?;
    if op == "resources" {
        let mut data = json!({});
        for line in fs::read_to_string(store.devices_dir.join(id).join("config.ini"))
            .map_err(error)?
            .lines()
        {
            if let Some((k, val)) = line.split_once('=') {
                data[k.trim()] = json!(val.trim())
            }
        }
        return Ok(data);
    }
    if d.status != "running" {
        return Err("Device must be running".into());
    }
    let sdk = s.sdk()?;
    let serial = format!("emulator-{}", d.port);
    match op {
        "frame" => {
            let png = adb(&sdk, &["-s", &serial, "exec-out", "screencap", "-p"], 8)?;
            if !png.starts_with(b"\x89PNG") {
                return Err("Frame unavailable".into());
            }
            Ok(json!(base64::engine::general_purpose::STANDARD.encode(png)))
        }
        "stats" => {
            let cpu = command(
                &sdk,
                d.port,
                &["shell", "dumpsys cpuinfo | grep TOTAL | tail -1"],
            )?;
            let mem = command(&sdk, d.port, &["shell", "cat /proc/meminfo"])?;
            let kb = |key: &str| {
                mem.lines()
                    .find(|l| l.starts_with(key))
                    .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            let total = kb("MemTotal:");
            Ok(
                json!({"cpu":cpu.split('%').next().unwrap_or("").trim().parse::<f64>().ok(),"ram":total.saturating_sub(kb("MemAvailable:"))/1024,"total":total/1024}),
            )
        }
        "log" => Ok(json!(command(
            &sdk,
            d.port,
            &["logcat", "-d", "-t", "200"]
        )?)),
        "apps" => Ok(json!(command(
            &sdk,
            d.port,
            &["shell", "pm list packages -3"]
        )?)),
        "input" => {
            let cmd = v.as_str().ok_or("Invalid input")?;
            if !matches!(
                cmd.split_whitespace().next(),
                Some("tap" | "swipe" | "keyevent")
            ) || !cmd
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b' ' || b == b'_')
            {
                return Err("Invalid input".into());
            }
            Ok(json!(command(
                &sdk,
                d.port,
                &["shell", &format!("input {cmd}")]
            )?))
        }
        _ => Err("Unknown tool".into()),
    }
}

fn install_tools(source: &std::path::Path, dest: &std::path::Path) -> Res<()> {
    let tools = dest.join("cmdline-tools");
    let suffix = if cfg!(windows) { ".bat" } else { "" };
    for name in ["sdkmanager", "avdmanager"] {
        if !source.join("bin").join(format!("{name}{suffix}")).is_file() {
            return Err(
                "Choose the extracted command-line tools folder containing bin and lib".into(),
            );
        }
    }
    if !source.join("lib").is_dir()
        || (tools != source && tools.starts_with(source))
        || tools.join("latest").exists()
    {
        return Err("Invalid or existing SDK destination".into());
    }
    // Enumerate the archive before staging inside it when source == tools.
    let mut files = Vec::new();
    for folder in ["bin", "lib"] {
        let path = source.join(folder);
        if path.is_symlink() {
            return Err("Expected a regular tools folder".into());
        }
        files.extend(lib::files(&path, true)?);
    }
    for name in ["NOTICE.txt", "source.properties"] {
        let path = source.join(name);
        if path.is_file() && !path.is_symlink() {
            files.push(path);
        }
    }
    fs::create_dir_all(&tools).map_err(error)?;
    let temp = tempfile::tempdir_in(&tools).map_err(error)?;
    for file in files {
        let target = temp.path().join(file.strip_prefix(source).map_err(error)?);
        fs::create_dir_all(target.parent().unwrap()).map_err(error)?;
        fs::copy(&file, target).map_err(error)?;
    }
    for name in ["sdkmanager", "avdmanager"] {
        if !temp
            .path()
            .join("bin")
            .join(format!("{name}{suffix}"))
            .is_file()
        {
            return Err("Incomplete command-line tools archive".into());
        }
    }
    fs::rename(temp.path(), tools.join("latest")).map_err(error)?;

    Ok(())
}

#[test]
fn install_flat_tools_inside_sdk_without_overwriting_originals() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("cmdline-tools");
    for folder in ["bin", "lib"] {
        fs::create_dir_all(source.join(folder)).unwrap();
    }
    let suffix = if cfg!(windows) { ".bat" } else { "" };
    for name in ["sdkmanager", "avdmanager"] {
        fs::write(source.join(format!("bin/{name}{suffix}")), "fixture").unwrap();
    }
    fs::write(source.join("lib/test.jar"), "original").unwrap();
    fs::write(source.join("source.properties"), "metadata").unwrap();
    fs::write(source.join("unrelated"), "skip").unwrap();
    assert!(sdk::can_repair_tools(root.path()));
    assert!(sdk::check_sdk_tools(root.path())
        .unwrap_err()
        .contains("Workspace"));
    install_tools(&source, root.path()).unwrap();
    sdk::check_sdk_tools(root.path()).unwrap();
    assert!(!sdk::can_repair_tools(root.path()));
    assert!(source.join("latest/source.properties").is_file());
    assert!(!source.join("latest/unrelated").exists());
    fs::write(source.join("lib/test.jar"), "changed").unwrap();
    assert!(install_tools(&source, root.path()).is_err());
    assert_eq!(
        fs::read_to_string(source.join("latest/lib/test.jar")).unwrap(),
        "original"
    );
}

#[cfg(test)]
fn unpack_test_tools(sdk_dir: &std::path::Path, source: &std::path::Path) {
    let archive = sdk_dir.join("cmdline-tools/latest");
    for file in lib::files(&archive, true).unwrap() {
        let dest = source.join(file.strip_prefix(&archive).unwrap());
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(file, dest).unwrap();
    }
}

#[cfg(test)]
#[test]
#[ignore = "Requires Android SDK command-line tools and Java"]
fn check_real_unpacked_sdk() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("cmdline-tools");
    let sdk_dir = sdk::detect_sdk().unwrap();
    unpack_test_tools(&sdk_dir, &source);
    install_tools(&source, root.path()).unwrap();
    for (tool, args) in [
        (sdk::get_sdkmanager_path(root.path()), vec!["--version"]),
        (
            sdk::get_avdmanager_path(root.path()),
            vec!["list", "device"],
        ),
    ] {
        let output = sdk::sdk_command(&tool)
            .env("ANDROID_HOME", root.path())
            .env("ANDROID_SDK_ROOT", root.path())
            .env("ANDROID_USER_HOME", root.path().join(".android"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!output.stdout.is_empty());
    }
}

#[cfg(all(test, unix))]
#[test]
#[ignore = "Requires local API 31 ARM64 image, emulator, SDK tools and Java"]
fn create_avd_after_sdk_layout_repair() {
    let sdk_dir = sdk::detect_sdk().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = root.join("cmdline-tools");
    unpack_test_tools(&sdk_dir, &source);
    let image = "system-images/android-31/google_apis/arm64-v8a";
    for folder in [image, "emulator"] {
        fs::create_dir_all(root.join(folder)).unwrap();
        for file in ["package.xml", "source.properties"] {
            fs::copy(
                sdk_dir.join(folder).join(file),
                root.join(folder).join(file),
            )
            .unwrap();
        }
    }
    for file in ["userdata.img", "build.prop"] {
        fs::copy(sdk_dir.join(image).join(file), root.join(image).join(file)).unwrap();
    }
    std::os::unix::fs::symlink(
        sdk_dir.join(image).join("system.img"),
        root.join(image).join("system.img"),
    )
    .unwrap();
    fs::create_dir_all(root.join("emulator/lib")).unwrap();
    let props = "emulator/lib/hardware-properties.ini";
    fs::copy(sdk_dir.join(props), root.join(props)).unwrap();
    fs::create_dir_all(root.join(".android/avd")).unwrap();
    assert!(sdk::can_repair_tools(&root));
    install_tools(&source, &root).unwrap();
    let target = root.join("temporary.avd");
    let output = sdk::sdk_command(&sdk::get_avdmanager_path(&root))
        .env("ANDROID_HOME", &root)
        .env("ANDROID_SDK_ROOT", &root)
        .env("ANDROID_USER_HOME", root.join(".android"))
        .env("ANDROID_AVD_HOME", root.join(".android/avd"))
        .args([
            "create",
            "avd",
            "-n",
            "Ultra_Lab",
            "-k",
            "system-images;android-31;google_apis;arm64-v8a",
            "-d",
            "pixel",
            "--path",
        ])
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fs::read_to_string(target.join("config.ini"))
        .unwrap()
        .contains(&format!("image.sysdir.1={image}/")));
}
