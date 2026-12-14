use crate::{
    adb_bridge,
    api_server::AppState,
    avd_manager,
    device::{error, Device, Res},
    emulator::{self, command},
    fingerprint, library as lib, paths, sdk,
    set_proxy::ProxyConfig,
};
use serde_json::{json, Value as V};
use std::{
    fs,
    path::PathBuf,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
fn text<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn part(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}
pub fn package(s: &str) -> bool {
    let parts: Vec<_> = s.split(';').collect();
    matches!(parts.as_slice(), ["platform-tools"] | ["emulator"])
        || matches!(parts.as_slice(),["system-images",api,tag,abi] if api.strip_prefix("android-").is_some_and(|n|n.parse::<u8>().is_ok())&&part(tag)&&part(abi))
}
impl AppState {
    pub fn sdk(&self) -> Res<PathBuf> {
        self.config
            .lock()
            .map_err(error)?
            .sdk_path
            .as_ref()
            .map(PathBuf::from)
            .ok_or("Configure Android SDK first".into())
    }
    pub fn device(&self, id: &str) -> Res<Device> {
        self.device_store.get(id).ok_or("Device not found".into())
    }
    pub fn execute(&self, op: &str, id: &str, v: V) -> Res<V> {
        let ticket = lib::CANCEL.load(Ordering::Relaxed);
        let _guard = self.emulator_store.operations.lock().map_err(error)?;
        lib::check(ticket)?;
        lib::PROGRESS.store(0, Ordering::Relaxed);
        let result = self.perform(op, id, v, ticket);
        if result.is_ok() && op == "stop" {
            if let Ok(d) = self.device(id) {
                if self
                    .device_store
                    .preferences(id, None)
                    .is_ok_and(|p| p["automatic"].as_bool() == Some(true))
                {
                    if let Err(e) = lib::auto_backup(&self.device_store, &d, ticket) {
                        self.device_store.event(&format!("Backup {id}: {e}"));
                        return Err(format!("Stopped. Automatic backup failed: {e}"));
                    }
                }
            }
        }
        self.device_store.event(&format!(
            "{op} {id} • {}",
            result.as_ref().err().map(String::as_str).unwrap_or("OK")
        ));
        result
    }
    fn perform(&self, op: &str, id: &str, v: V, ticket: u64) -> Res<V> {
        let s = &self.device_store;
        let name = text(&v, "name");
        let path = PathBuf::from(text(&v, "path"));
        let cfg = self.config.lock().map_err(error)?.clone();
        if op == "import" {
            if !path.is_absolute() {
                return Err("Choose an absolute path".into());
            }
            return Ok(json!(lib::import(s, name, &path, None, ticket)?));
        }
        if op == "recover" {
            if !crate::device::valid(id) || s.list()?.iter().any(|d| d.id == id) {
                return Err("Invalid recovery target".into());
            }
            let dir = s.devices_dir.join(id);
            lib::idle(&dir)?;
            let avd_name = format!("enmulator_{id}");
            let pointer = lib::pointer(&avd_name)?;
            let content = fs::read_to_string(dir.join("config.ini")).map_err(error)?;
            let api_level = lib::api_from_ini(&content)?;
            if pointer.exists() {
                lib::verify(&pointer, &dir)?
            } else {
                avd_manager::register_avd_at_path(&avd_name, &dir)?
            }
            let d = Device {
                id: id.into(),
                display_name: id.into(),
                avd_name,
                profile: None,
                fingerprint_profile: None,
                api_level,
                status: "stopped".into(),
                port: 0,
                root_enabled: false,
                adb_enabled: true,
                writable_system: false,
                created_at: chrono::Utc::now().to_rfc3339(),
            };
            s.insert(&d)?;
            return Ok(json!(d));
        }
        if op == "create" {
            let id = lib::available(s, name)?;
            let sdk = self.sdk()?;
            sdk::check_sdk_tools(&sdk)?;
            let abi = v["abi"].as_str().unwrap_or(&cfg.default_abi);
            let tag = v["tag"].as_str().unwrap_or(&cfg.default_tag);
            if !part(abi) || !part(tag) {
                return Err("Invalid ABI or tag".into());
            }
            let fp = if let Some(n) = v["fingerprint_profile"].as_str() {
                Some(
                    fingerprint::list_profiles(&paths::profiles_dir())
                        .into_iter()
                        .find(|p| p.name == n)
                        .ok_or("Unknown profile")?,
                )
            } else {
                None
            };
            if !v["api_level"].is_null()
                && !v["api_level"]
                    .as_u64()
                    .is_some_and(|n| (1..=255).contains(&n))
            {
                return Err("Invalid API level".into());
            }
            let level = fp
                .as_ref()
                .and_then(fingerprint::api_level)
                .or_else(|| v["api_level"].as_u64()?.try_into().ok())
                .unwrap_or(cfg.default_api_level);
            let d = avd_manager::create_avd(
                &sdk,
                &id,
                name,
                level,
                abi,
                tag,
                fp.as_ref().map(|p| p.name.clone()),
                fp.as_ref().map(|p| p.resolution_w),
                fp.as_ref().map(|p| p.resolution_h),
                fp.as_ref().map(|p| p.dpi),
                v["hardware_keyboard"].as_bool().unwrap_or(true),
                &s.devices_dir,
            )?;
            s.insert(&d)?;
            return Ok(json!(d));
        }
        let mut d = self.device(id)?;
        let dir = s.devices_dir.join(id);
        if matches!(op, "clone" | "delete" | "export" | "resources") && d.port != 0 {
            return Err("Stop device first".into());
        }
        match op {
            "clone" => return Ok(json!(lib::import(s, name, &dir, Some(d), ticket)?)),
            "export" => {
                if !path.is_absolute() {
                    return Err("Choose a backup directory".into());
                }
                return Ok(json!(lib::export(s, &d, &path, ticket)?));
            }
            "edit" => {
                if !name.trim().is_empty() {
                    d.display_name = name.trim().into();
                    s.update(&d)?
                }
                return s.preferences(id, Some(v));
            }
            "resources" => {
                lib::idle(&dir)?;
                resources(&dir, v)?;
                return Ok(json!("Saved"));
            }
            "delete" => {
                lib::idle(&dir)?;
                let pointer = lib::pointer(&d.avd_name)?;
                if pointer.try_exists().map_err(error)? {
                    lib::verify(&pointer, &dir)?;
                }
                let trash = s.devices_dir.join(".trash");
                fs::create_dir_all(&trash).map_err(error)?;
                if trash.is_symlink() {
                    return Err("Invalid trash folder".into());
                }
                let dst = trash.join(format!("{id}-{}", chrono::Utc::now().timestamp_millis()));
                fs::rename(&dir, &dst).map_err(error)?;
                let cleanup = (|| -> Res<()> {
                    self.proxy_store.save(id, None)?;
                    if pointer.exists() {
                        fs::remove_file(pointer).map_err(error)?
                    }
                    s.remove(id)
                })();
                if let Err(e) = cleanup {
                    fs::rename(&dst, &dir).map_err(error)?;
                    if !lib::pointer(&d.avd_name)?.exists() {
                        avd_manager::register_avd_at_path(&d.avd_name, &dir)?
                    }
                    return Err(e);
                }
                return Ok(json!({"deleted":id,"path":dst}));
            }
            _ => {}
        }
        let sdk = self.sdk()?;
        match op {
            "start" => {
                if d.port != 0 {
                    return Err("Already active".into());
                }
                lib::idle(&dir)?;
                lib::verify(&lib::pointer(&d.avd_name)?, &dir)?;
                d.port = emulator::choose(&s.list()?)?;
                d.status = "starting".into();
                s.update(&d)?;
                if let Err(e) = self.emulator_store.spawn(
                    &sdk,
                    &d,
                    v["headless"].as_bool().unwrap_or(cfg.default_headless),
                ) {
                    d.reset();
                    d.status = "failed".into();
                    s.update(&d)?;
                    return Err(e);
                }
                Ok(json!({"port":d.port,"status":d.status}))
            }
            "stop" => {
                if d.port > 0 {
                    if self
                        .rec_store
                        .children
                        .lock()
                        .map_err(error)?
                        .contains_key(id)
                    {
                        return Err("Finish recording first".into());
                    }
                    d.status = "stopping".into();
                    s.update(&d)?;
                    if let Err(e) = self.emulator_store.stop(&sdk, &d) {
                        d.status = "offline".into();
                        s.update(&d)?;
                        return Err(e);
                    }
                }
                d.reset();
                s.update(&d)?;
                Ok(json!({"status":"stopped"}))
            }
            "proxy" => {
                if d.status != "running" {
                    return Err("Device must be running".into());
                }
                let pc: ProxyConfig = serde_json::from_value(v).map_err(error)?;
                apply_proxy(&sdk, &d, &pc)?;
                self.proxy_store.save(id, pc.enabled.then_some(pc))?;
                Ok(json!({"status":"ok"}))
            }
            "snapshot" => {
                if d.status != "running" {
                    return Err("Device must be running".into());
                }
                let action = text(&v, "action");
                let mut args = vec!["emu", "avd", "snapshot", action];
                if action != "list" {
                    if !matches!(action, "load" | "save" | "delete") || !part(name) {
                        return Err("Invalid snapshot".into());
                    }
                    args.push(name)
                }
                Ok(json!(command(&sdk, d.port, &args)?))
            }
            _ => Err("Unknown operation".into()),
        }
    }
    pub fn monitor(self: Arc<Self>) {
        std::thread::spawn(move || {
            let mut misses = std::collections::HashMap::<String, u32>::new();
            loop {
                if let Err(e) = self.refresh(&mut misses) {
                    eprintln!("{e}")
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    }
    pub(crate) fn refresh(&self, misses: &mut std::collections::HashMap<String, u32>) -> Res<()> {
        let Ok(sdk) = self.sdk() else { return Ok(()) };
        let s = &self.device_store;
        if s.list()?.is_empty() {
            return Ok(());
        }
        let bytes = emulator::adb(&sdk, &["devices"], 6)?;
        let mut names = std::collections::HashMap::new();
        for line in String::from_utf8_lossy(&bytes).lines() {
            let Some(p) = line
                .split_whitespace()
                .next()
                .and_then(|serial| serial.strip_prefix("emulator-"))
                .and_then(|n| n.parse::<u16>().ok())
            else {
                continue;
            };
            if let Ok(n) = command(&sdk, p, &["emu", "avd", "name"]) {
                names.insert(n.lines().next().unwrap_or("").to_string(), p);
            }
        }
        for dev in s.list()? {
            let Ok(_guard) = self.emulator_store.operations.try_lock() else {
                break;
            };
            let mut d = self.device(&dev.id)?;
            let old = d.status.clone();
            let port = d.port;
            let mut children = self.emulator_store.processes.lock().map_err(error)?;
            let mut failed = false;
            if let Some(child) = children.get_mut(&d.id) {
                if let Some(status) = child.try_wait().map_err(error)? {
                    children.remove(&d.id);
                    failed = !status.success();
                }
            }
            let active = children.contains_key(&d.id);
            drop(children);
            let missed = misses.entry(d.id.clone()).or_default();
            if let Some(&p) = names.get(&d.avd_name) {
                d.port = p;
                if command(&sdk, p, &["shell", "getprop", "sys.boot_completed"])
                    .is_ok_and(|x| x == "1")
                {
                    *missed = 0;
                    d.status = "running".into();
                } else {
                    *missed += 1;
                    d.status = if *missed > 60 {
                        "unresponsive"
                    } else {
                        "booting"
                    }
                    .into()
                }
            } else if port != 0 {
                *missed += 1;
                if !active && emulator::free(port) && (failed || *missed >= 3) {
                    d.reset();
                    if failed {
                        d.status = "failed".into()
                    }
                    *missed = 0
                } else if *missed > 60 {
                    d.status = "unresponsive".into()
                } else if old != "starting" {
                    d.status = "offline".into()
                }
            }
            if d.status != old || port != d.port {
                s.update(&d)?;
                s.event(&format!("{} • {}", d.id, d.status));
                if d.status == "running" {
                    if let Some(pc) = self.proxy_store.get(&d.id) {
                        if let Err(e) = apply_proxy(&sdk, &d, &pc) {
                            s.event(&e)
                        }
                    }
                    if let Some(n) = &d.fingerprint_profile {
                        if let Some(fp) = fingerprint::list_profiles(&paths::profiles_dir())
                            .iter()
                            .find(|p| &p.name == n)
                        {
                            if let Err(e) = fingerprint::apply_to_device(
                                &sdk,
                                &format!("emulator-{}", d.port),
                                fp,
                            ) {
                                s.event(&e)
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
fn apply_proxy(sdk: &std::path::Path, d: &Device, p: &ProxyConfig) -> Res<()> {
    if p.enabled && (!part(&p.host) || p.port == 0) {
        return Err("Invalid proxy".into());
    }
    let value = if p.enabled {
        format!("{}:{}", p.host, p.port)
    } else {
        ":0".into()
    };
    adb_bridge::shell(
        sdk,
        &format!("emulator-{}", d.port),
        &format!("settings put global http_proxy {value}"),
    )?;
    Ok(())
}
fn resources(dir: &std::path::Path, v: V) -> Res<()> {
    let path = dir.join("config.ini");
    let mut lines: Vec<String> = fs::read_to_string(&path)
        .map_err(error)?
        .lines()
        .map(String::from)
        .collect();
    for (key, min, max) in [
        ("hw.cpu.ncore", 1, 32),
        ("hw.ramSize", 512, 65536),
        ("hw.lcd.width", 240, 7680),
        ("hw.lcd.height", 240, 7680),
        ("hw.lcd.density", 72, 1000),
        ("hw.lcd.vsync", 15, 240),
        ("disk.dataPartition.size", 1, 512),
        ("hw.gpu.mode", 0, 0),
    ] {
        if v[key].is_null() {
            continue;
        }
        let val = if max == 0 {
            let mode = text(&v, key);
            if !matches!(mode, "auto" | "host" | "software" | "swiftshader") {
                return Err("Invalid GPU".into());
            }
            mode.into()
        } else {
            let n = v[key]
                .as_u64()
                .filter(|n| (min..=max).contains(n))
                .ok_or(format!("Invalid {key}"))?;
            if key == "disk.dataPartition.size" {
                format!("{n}G")
            } else {
                n.to_string()
            }
        };
        lines.retain(|l| l.split('=').next().unwrap().trim() != key);
        lines.push(format!("{key}={val}"));
    }
    crate::device::atomic(&path, lines.join("\n").as_bytes())
}
