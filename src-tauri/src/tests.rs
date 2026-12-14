use super::*;
use crate::api_server::AppState;
use std::fs;
fn fixture() -> (tempfile::TempDir, Device) {
    let tmp = tempfile::tempdir().unwrap();
    let d = Device {
        id: "alpha".into(),
        display_name: "Alpha".into(),
        avd_name: "enmulator_alpha".into(),
        profile: None,
        fingerprint_profile: None,
        api_level: 31,
        status: "stopped".into(),
        port: 0,
        root_enabled: false,
        adb_enabled: true,
        writable_system: false,
        created_at: "2026-12-14".into(),
    };
    let dir = tmp.path().join("alpha");
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("config.ini"),
        "image.sysdir.1=system-images/android-31/google_apis/arm64-v8a\nhw.ramSize=2048\n",
    )
    .unwrap();
    (tmp, d)
}
fn state(dir: &std::path::Path) -> AppState {
    AppState {
        device_store: Arc::new(DeviceStore::new(dir.into()).unwrap()),
        emulator_store: Default::default(),
        config: Default::default(),
        proxy_store: Arc::new(ProxyStore::new(dir.join("proxy.json")).unwrap()),
        rec_store: Arc::new(RecordingStore::new()),
    }
}
#[test]
fn corrupted_library_preserved() {
    let (tmp, _) = fixture();
    let f = tmp.path().join("devices.json");
    fs::write(&f, "{").unwrap();
    assert!(DeviceStore::new(tmp.path().into()).is_err());
    assert_eq!(fs::read_to_string(&f).unwrap(), "{");
    fs::write(&f, "{}").unwrap();
    assert!(DeviceStore::new(tmp.path().into()).is_ok());
}
#[test]
fn migration_once() {
    let (tmp, d) = fixture();
    let f = tmp.path().join("devices.json");
    let raw = json!({"alpha":d}).to_string();
    fs::write(&f, &raw).unwrap();
    {
        let s = state(tmp.path());
        assert_eq!(s.device("alpha").unwrap().api_level, 31);
        s.device_store.remove("alpha").unwrap();
    }
    assert!(state(tmp.path()).device_store.list().unwrap().is_empty());
    assert_eq!(fs::read_to_string(f).unwrap(), raw)
}
#[test]
fn library_lock() {
    let (tmp, _) = fixture();
    let _s = state(tmp.path());
    assert!(DeviceStore::new(tmp.path().into()).is_err())
}
#[test]
fn collisions() {
    let (tmp, d) = fixture();
    let s = state(tmp.path());
    s.device_store.insert(&d).unwrap();
    assert!(s.device_store.insert(&d).is_err());
    for name in ["Alpha", "---", "???", ""] {
        assert!(library::available(&s.device_store, name).is_err())
    }
}
#[test]
fn locked_device() {
    let (tmp, d) = fixture();
    let s = state(tmp.path());
    s.device_store.insert(&d).unwrap();
    fs::write(tmp.path().join("alpha/hardware-qemu.ini.lock"), "").unwrap();
    assert!(s.execute("delete", "alpha", Value::Null).is_err());
    assert!(s.device("alpha").is_ok())
}
#[test]
fn running_guard() {
    let (tmp, mut d) = fixture();
    d.port = 5554;
    let s = state(tmp.path());
    s.device_store.insert(&d).unwrap();
    for op in ["clone", "delete", "start", "resources", "export"] {
        assert!(s.execute(op, "alpha", json!({"name":"other"})).is_err())
    }
}
#[test]
fn ports_reused() {
    let (_tmp, mut d) = fixture();
    let a = emulator::choose_with(&[], |p| p > 5554).unwrap();
    d.port = a;
    assert_ne!(a, emulator::choose_with(&[d], |p| p > 5554).unwrap());
    assert_eq!(a, emulator::choose_with(&[], |p| p > 5554).unwrap())
}
#[test]
fn settings_atomic() {
    let (tmp, _) = fixture();
    let path = tmp.path().join("cfg");
    let a = config::load(&path).unwrap();
    assert_eq!(a.api_token.len(), 64);
    assert_eq!(a.api_token, config::load(&path).unwrap().api_token);
    fs::write(&path, "bad").unwrap();
    assert!(config::load(&path).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "bad")
}
#[test]
fn hardware_validation() {
    let (tmp, d) = fixture();
    let s = state(tmp.path());
    s.device_store.insert(&d).unwrap();
    assert!(s
        .execute("resources", "alpha", json!({"hw.cpu.ncore":0}))
        .is_err());
    s.execute("resources", "alpha", json!({"hw.ramSize":4096}))
        .unwrap();
    assert!(fs::read_to_string(tmp.path().join("alpha/config.ini"))
        .unwrap()
        .contains("hw.ramSize=4096"))
}
#[test]
fn cancel_copy() {
    assert!(library::check(u64::MAX).is_err())
}
#[test]
fn profiles() {
    let profiles = fingerprint::list_profiles(&PathBuf::from("../profiles"));
    assert_eq!(profiles.len(), 66);
    assert!(profiles.iter().all(|p| fingerprint::api_level(p).is_some()))
}
#[test]
fn package_selection() {
    assert!(service::package(
        "system-images;android-31;google_apis;arm64-v8a"
    ));
    assert!(!service::package("invalid"))
}
#[test]
fn preferences_saved() {
    let (tmp, d) = fixture();
    let s = state(tmp.path());
    s.device_store.insert(&d).unwrap();
    s.execute("edit", "alpha", json!({"name":"Test","favorite":true}))
        .unwrap();
    drop(s);
    let s = state(tmp.path());
    assert_eq!(s.device("alpha").unwrap().display_name, "Test");
    assert_eq!(
        s.device_store.preferences("alpha", None).unwrap()["favorite"],
        true
    )
}
#[test]
#[ignore = "Requires local ARM64 API 31 image, isolated AVD directory, and virtualization"]
fn real_boot() -> Res<()> {
    let temp = tempfile::tempdir().map_err(error)?;
    std::env::set_var("ANDROID_AVD_HOME", temp.path().join("registrations"));
    fs::create_dir_all(library::root()?).map_err(error)?;
    let s = state(temp.path());
    s.config.lock().unwrap().sdk_path = Some(
        sdk::detect_sdk()
            .ok_or("SDK missing")?
            .to_string_lossy()
            .into(),
    );
    s.execute(
        "create",
        "",
        json!({"name":"Smoke","api_level":31,"abi":"arm64-v8a","tag":"google_apis"}),
    )?;
    s.execute("clone", "smoke", json!({"name":"Copy"}))?;
    let archive = s.execute("export", "copy", json!({"path":temp.path()}))?;
    s.execute("import", "", json!({"path":archive,"name":"Restore"}))?;
    s.execute("delete", "copy", Value::Null)?;
    s.execute("start", "restore", json!({"headless":true}))?;
    let result = (|| -> Res<()> {
        let mut misses = Default::default();
        for _ in 0..80 {
            std::thread::sleep(std::time::Duration::from_secs(2));
            s.refresh(&mut misses)?;
            let d = s.device("restore")?;
            println!("{}", d.status);
            if d.status == "failed" {
                return Err("Spawn failed".into());
            }
            if d.status == "running" {
                let bytes = emulator::adb(
                    &s.sdk()?,
                    &[
                        "-s",
                        &format!("emulator-{}", d.port),
                        "exec-out",
                        "screencap",
                        "-p",
                    ],
                    10,
                )?;
                if !bytes.starts_with(b"\x89PNG") {
                    return Err("No frame".into());
                }
                let serial = format!("emulator-{}", d.port);
                extras::start_recording(&s.sdk()?, &serial, "restore", &s.rec_store)?;
                std::thread::sleep(std::time::Duration::from_secs(3));
                println!("Stopping recording");
                let mp4 = extras::stop_recording(
                    &s.sdk()?,
                    &serial,
                    "restore",
                    &s.rec_store,
                    temp.path(),
                )?;
                assert!(mp4.metadata().map_err(error)?.len() > 100);
                for action in ["save", "list", "load", "delete"] {
                    println!("Snapshot {action}");
                    let data = s.execute(
                        "snapshot",
                        "restore",
                        json!({"action":action,"name":"baseline"}),
                    )?;
                    println!("{action}: {data}");
                    if action == "list" && !data.to_string().contains("baseline") {
                        return Err("Snapshot missing".into());
                    }
                }
                return Ok(());
            }
        }
        Err("Boot timeout".into())
    })();
    if result.is_err() {
        s.rec_store.children.lock().unwrap().clear();
    }
    let stop = s.execute("stop", "restore", Value::Null);
    result?;
    stop?;
    Ok(())
}
#[test]
fn backup_contents_and_recovery() {
    let (tmp, d) = fixture();
    let s = state(tmp.path());
    s.device_store.insert(&d).unwrap();
    library::auto_backup(&s.device_store, &d, 0).unwrap();
    let files = library::files(&tmp.path().join(".backups"), true).unwrap();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(
        fs::File::open(&files[0]).unwrap(),
    ));
    let targets: Vec<_> = archive
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().into_owned())
        .collect();
    assert!(targets.contains(&PathBuf::from("manifest.json")));
    assert!(targets.contains(&PathBuf::from("avd/config.ini")));
}
#[test]
fn no_ports_left() {
    assert!(emulator::choose_with(&[], |_| false).is_err())
}
#[test]
fn invalid_archive_rollback() {
    let (tmp, _) = fixture();
    let s = state(tmp.path());
    let path = tmp.path().join("invalid.tar.gz");
    fs::write(&path, "broken").unwrap();
    assert!(s
        .execute("import", "", json!({"path":path,"name":"invalid"}))
        .is_err());
    assert!(!tmp.path().join("invalid").exists());
    assert!(s.device_store.list().unwrap().is_empty())
}
#[test]
fn proxy_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("proxy.json");
    ProxyStore::new(f.clone())
        .unwrap()
        .save(
            "a",
            Some(ProxyConfig {
                host: "localhost".into(),
                port: 8000,
                enabled: true,
            }),
        )
        .unwrap();
    let store = ProxyStore::new(f.clone()).unwrap();
    assert_eq!(store.get("a").unwrap().port, 8000);
    store.save("a", None).unwrap();
    assert!(ProxyStore::new(f).unwrap().get("a").is_none())
}
#[actix_web::test]
async fn rest_contract() {
    use actix_web::{test, web, App};
    let (tmp, d) = fixture();
    let s = state(tmp.path());
    s.device_store.insert(&d).unwrap();
    *api_server::API_TOKEN.lock().unwrap() = Some("test-only".into());
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(s))
            .configure(api_server::configure_routes),
    )
    .await;
    let get = || test::TestRequest::get().uri("/api/devices");
    assert!(!test::call_service(&app, get().to_request())
        .await
        .status()
        .is_success());
    let auth = |r: test::TestRequest| r.insert_header(("x-api-token", "test-only")).to_request();
    let data: Value = test::call_and_read_body_json(&app, auth(get())).await;
    assert_eq!(data[0]["id"], "alpha");
    let create = test::TestRequest::post()
        .uri("/api/devices")
        .set_json(json!({"name":"Alpha"}));
    assert_eq!(test::call_service(&app, auth(create)).await.status(), 400);
    let missing = test::TestRequest::delete().uri("/api/devices/missing");
    assert_eq!(test::call_service(&app, auth(missing)).await.status(), 404);
    let spec: Value = test::call_and_read_body_json(
        &app,
        auth(test::TestRequest::get().uri("/api/openapi.json")),
    )
    .await;
    assert_eq!(spec["info"]["version"], env!("CARGO_PKG_VERSION"));
    *api_server::API_TOKEN.lock().unwrap() = None;
}

#[cfg(unix)]
#[test]
fn mock_adb_reconnect_and_boot() {
    use std::os::unix::fs::PermissionsExt;
    let (tmp, device) = fixture();
    let s = state(tmp.path());
    s.device_store.insert(&device).unwrap();
    let tools = tmp.path().join("platform-tools");
    fs::create_dir(&tools).unwrap();
    let adb = tools.join("adb");
    fs::write(
        &adb,
        r#"#!/bin/sh
case "$*" in
 devices) echo 'emulator-5578 device';;
 *"emu avd name") echo enmulator_alpha;;
 *"getprop sys.boot_completed") if test -f "$0.ready"; then echo 1; else echo 0; fi;;
 *) exit 2;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&adb, fs::Permissions::from_mode(0o700)).unwrap();
    s.config.lock().unwrap().sdk_path = Some(tmp.path().to_string_lossy().into());
    let mut misses = Default::default();
    s.refresh(&mut misses).unwrap();
    assert_eq!(s.device("alpha").unwrap().status, "booting");
    assert_eq!(s.device("alpha").unwrap().port, 5578);
    fs::write(adb.with_extension("ready"), "").unwrap();
    s.refresh(&mut misses).unwrap();
    assert_eq!(s.device("alpha").unwrap().status, "running");
    fs::write(&adb, "#!/bin/sh\nexit 1\n").unwrap();
    assert!(s.refresh(&mut misses).is_err());
    assert_eq!(s.device("alpha").unwrap().port, 5578);
}

#[test]
fn incomplete_mp4_is_never_reported_as_saved() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("partial.mp4");
    fs::write(&file, b"\0\0\0\x0cmdatDATA").unwrap();
    assert!(!extras::complete_mp4(&file).unwrap());
    fs::write(&file, b"\0\0\0\x0cmdatDATA\0\0\0\x0cmoovMETA").unwrap();
    assert!(extras::complete_mp4(&file).unwrap());
    fs::write(&file, b"\0\0\0\x0cmdatDATA\0\0\0\x0cmoovME").unwrap();
    assert!(!extras::complete_mp4(&file).unwrap())
}
