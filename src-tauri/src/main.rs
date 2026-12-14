#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adb_bridge;
mod api_server;
mod avd_manager;
mod bypass;
mod config;
mod device;
mod emulator;
mod extras;
mod fingerprint;
mod paths;
mod sdk;
mod set_proxy;

use config::Config;
use device::{Device, DeviceStore};
use emulator::EmulatorStore;
use extras::{LogcatStore, RecordingStore};
use fingerprint::FingerprintProfile;
use sdk::SystemImage;
use serde::Serialize;
use set_proxy::{ProxyConfig, ProxyStore};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

// ── File Explorer ──

#[derive(Debug, Clone, Serialize)]
struct FileEntry {
    name: String,
    is_dir: bool,
    size: u64,
    permissions: String,
}

mod library;
mod service;
mod studio;
use device::{error, Res};
use serde_json::{json, Value};
type State<'a> = tauri::State<'a, Arc<api_server::AppState>>;
async fn perform(state: State<'_>, op: String, id: String, v: Value) -> Res<Value> {
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || s.execute(&op, &id, v))
        .await
        .map_err(error)?
}
#[tauri::command]
async fn operation(state: State<'_>, op: String, id: String, v: Value) -> Res<Value> {
    perform(state, op, id, v).await
}

// ── SDK ──
#[tauri::command]
fn detect_sdk_cmd(config: tauri::State<Arc<Mutex<Config>>>) -> Result<String, String> {
    if let Some(ref path) = config.lock().unwrap().sdk_path {
        return Ok(path.clone());
    }
    sdk::detect_sdk()
        .map(|p| p.to_string_lossy().to_string())
        .ok_or("SDK not found".into())
}

#[tauri::command]
async fn list_available_images_cmd(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
) -> Result<Vec<SystemImage>, String> {
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    sdk::check_sdk_tools(&sdk_path)?;
    tauri::async_runtime::spawn_blocking(move || sdk::list_available_images(&sdk_path))
        .await
        .map_err(error)?
}

#[tauri::command]
async fn install_system_image_cmd(
    app: tauri::AppHandle,
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    package: String,
) -> Result<(), String> {
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    sdk::check_sdk_tools(&sdk_path)?;
    if !service::package(&package) {
        return Err("Invalid package".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        sdk::install_system_image(&app, &sdk_path, &package)
    })
    .await
    .map_err(error)?
}

// ── Device CRUD ──
#[tauri::command]
fn list_devices(store: tauri::State<Arc<DeviceStore>>) -> Res<Vec<Device>> {
    store.list()
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn create_device(
    state: State<'_>,
    name: String,
    api_level: u8,
    abi: String,
    tag: String,
    fingerprint_profile: Option<String>,
    hardware_keyboard: Option<bool>,
) -> Res<Value> {
    perform(state,"create".into(),String::new(),json!({"name":name,"api_level":api_level,"abi":abi,"tag":tag,"fingerprint_profile":fingerprint_profile,"hardware_keyboard":hardware_keyboard})).await
}
#[tauri::command]
async fn start_device(state: State<'_>, id: String, headless: Option<bool>) -> Res<Value> {
    Ok(perform(state, "start".into(), id, json!({"headless":headless})).await?["port"].clone())
}
#[tauri::command]
async fn stop_device(state: State<'_>, id: String) -> Res<Value> {
    perform(state, "stop".into(), id, Value::Null).await
}
#[tauri::command]
async fn delete_device(state: State<'_>, id: String) -> Res<Value> {
    perform(state, "delete".into(), id, Value::Null).await
}
#[tauri::command]
async fn clone_device(state: State<'_>, source_id: String, target_name: String) -> Res<Value> {
    perform(
        state,
        "clone".into(),
        source_id,
        json!({"name":target_name}),
    )
    .await
}
#[tauri::command]
async fn check_device_alive(state: State<'_>, id: String) -> Res<bool> {
    let d = state.device(&id)?;
    Ok(d.port != 0)
}
async fn batch(state: State<'_>, op: &str, ids: Vec<String>) -> Res<Value> {
    let mut success = vec![];
    let mut failed = vec![];
    for id in ids {
        match perform(state.clone(), op.into(), id.clone(), Value::Null).await {
            Ok(_) => success.push(id),
            Err(e) => failed.push(json!({"id":id,"error":e})),
        }
    }
    Ok(json!({"success":success,"failed":failed}))
}
#[tauri::command]
async fn batch_start(state: State<'_>, ids: Vec<String>) -> Res<Value> {
    batch(state, "start", ids).await
}
#[tauri::command]
async fn batch_stop(state: State<'_>, ids: Vec<String>) -> Res<Value> {
    batch(state, "stop", ids).await
}
#[tauri::command]
async fn batch_delete(state: State<'_>, ids: Vec<String>) -> Res<Value> {
    batch(state, "delete", ids).await
}

// ── ADB ──
#[tauri::command]
async fn adb_shell(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    id: String,
    cmd: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    tauri::async_runtime::spawn_blocking(move || adb_bridge::shell(&sdk_path, &serial, &cmd))
        .await
        .map_err(error)?
}

#[tauri::command]
async fn install_apk(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    id: String,
    apk_path: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    tauri::async_runtime::spawn_blocking(move || {
        adb_bridge::install_apk(&sdk_path, &serial, &apk_path)
    })
    .await
    .map_err(error)?
}

// ── Proxy ──
#[tauri::command]
async fn set_device_proxy(
    state: State<'_>,
    id: String,
    host: String,
    port: u16,
    enabled: bool,
) -> Res<Value> {
    perform(
        state,
        "proxy".into(),
        id,
        json!({"host":host,"port":port,"enabled":enabled}),
    )
    .await
}
#[tauri::command]
fn enable_proxy(
    proxy_store: tauri::State<Arc<ProxyStore>>,
    id: String,
) -> Result<Option<ProxyConfig>, String> {
    Ok(proxy_store.get(&id))
}

// ── Profiles ──
#[tauri::command]
fn list_profiles() -> Vec<FingerprintProfile> {
    fingerprint::list_profiles(&paths::profiles_dir())
}

#[tauri::command]
fn create_profile(profile: FingerprintProfile) -> Result<FingerprintProfile, String> {
    fingerprint::save_profile(&paths::profiles_dir(), &profile)?;
    Ok(profile)
}

#[tauri::command]
fn delete_profile(name: String) -> Result<(), String> {
    fingerprint::delete_profile(&paths::profiles_dir(), &name)
}

#[tauri::command]
fn apply_profile(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    device_id: String,
    profile_name: String,
) -> Result<String, String> {
    let dev = store.get(&device_id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running to apply profile".into());
    }
    let profiles = fingerprint::list_profiles(&paths::profiles_dir());
    let profile = profiles
        .into_iter()
        .find(|p| p.name == profile_name)
        .ok_or("Profile not found")?;
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);
    fingerprint::apply_to_device(&sdk_path, &serial, &profile)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn set_device_identity(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    device_id: String,
    imei: Option<String>,
    imei2: Option<String>,
    meid: Option<String>,
    phone_number: Option<String>,
    sim_operator: Option<String>,
    sim_operator_name: Option<String>,
    sim_country: Option<String>,
    sim_serial: Option<String>,
) -> Result<(), String> {
    let dev = store.get(&device_id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);

    // Restart adbd as root (google_apis only); Magisk `su` is the fallback for
    // Play Store images where `adb root` is refused.
    let _ = adb_bridge::shell(&sdk_path, &serial, "root");
    let use_magisk = adb_bridge::has_magisk(&sdk_path, &serial);
    let set_prop = |key: &str, value: &str| -> Result<(), String> {
        if use_magisk {
            adb_bridge::magisk_resetprop(&sdk_path, &serial, key, value)
        } else {
            adb_bridge::setprop(&sdk_path, &serial, key, value)
        }
    };

    if let Some(v) = &imei {
        set_prop("persist.radio.imei", v)?;
    }
    if let Some(v) = &imei2 {
        set_prop("persist.radio.imei2", v)?;
    }
    if let Some(v) = &meid {
        set_prop("persist.radio.meid", v)?;
    }
    if let Some(v) = &phone_number {
        set_prop("gsm.sim.phone_number", v)?;
    }
    if let Some(v) = &sim_operator {
        set_prop("gsm.sim.operator.numeric", v)?;
        set_prop("gsm.operator.numeric", v)?;
    }
    if let Some(v) = &sim_operator_name {
        set_prop("gsm.sim.operator.alpha", v)?;
        set_prop("gsm.operator.alpha", v)?;
    }
    if let Some(v) = &sim_country {
        set_prop("gsm.sim.operator.iso-country", v)?;
        set_prop("gsm.operator.iso-country", v)?;
    }
    if let Some(v) = &sim_serial {
        set_prop("gsm.sim.serial", v)?;
    }

    Ok(())
}

// ── Extras: Recording, Clipboard, GPS, Logcat ──
#[tauri::command]
async fn start_screen_record(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    rec_store: tauri::State<'_, Arc<RecordingStore>>,
    id: String,
) -> Result<(), String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    extras::start_recording(&sdk_path, &serial, &id, &rec_store)
}

#[tauri::command]
async fn stop_screen_record(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    rec_store: tauri::State<'_, Arc<RecordingStore>>,
    id: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let local_dir = paths::media()?;
    extras::stop_recording(&sdk_path, &serial, &id, &rec_store, &local_dir)
        .map(|p| p.to_string_lossy().to_string())
}

#[tauri::command]
async fn clipboard_sync(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    id: String,
    direction: String,
    text: Option<String>,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    extras::sync_clipboard(&sdk_path, &serial, &direction, text.as_deref())
}

#[tauri::command]
async fn gps_set(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    id: String,
    lat: f64,
    lon: f64,
) -> Result<(), String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    extras::set_gps(&sdk_path, &serial, lat, lon)
}

#[tauri::command]
async fn logcat_start(
    app: tauri::AppHandle,
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    logcat_store: tauri::State<'_, Arc<LogcatStore>>,
    id: String,
) -> Result<(), String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    extras::stream_logcat(&sdk_path, &serial, &id, &logcat_store, app)
}

#[tauri::command]
fn logcat_stop(logcat_store: tauri::State<Arc<LogcatStore>>, id: String) -> Result<(), String> {
    extras::stop_logcat(&id, &logcat_store)
}

// ── API Server ──
#[tauri::command]
fn start_api_server(
    api_state: tauri::State<Arc<api_server::AppState>>,
    config: tauri::State<Arc<Mutex<Config>>>,
    port: u16,
) -> Result<String, String> {
    api_server::start_api_server(api_state.inner().clone(), port)?;
    let token = config.lock().unwrap().api_token.clone();
    Ok(format!(
        "API server started on port {port}.\nAuth header required: x-api-token: {token}"
    ))
}

#[tauri::command]
async fn stop_api_server() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(api_server::stop_api_server)
        .await
        .map_err(error)??;
    Ok("API server stopped".to_string())
}

// ── File Explorer ──

#[tauri::command]
async fn list_files(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    id: String,
    path: String,
) -> Result<Vec<FileEntry>, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let quoted_path = path.replace('\'', "'\\''");
    let output = adb_bridge::shell(&sdk_path, &serial, &format!("ls -la '{}'", quoted_path))?;
    let mut entries = Vec::new();
    for line in output.lines() {
        // Skip "total" line
        if line.starts_with("total ") {
            continue;
        }
        // Skip empty lines
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // Parse: drwxr-xr-x  2 root root 4096 2024-01-01 12:00 name   (toybox ISO date)
        // or:     -rw-r--r--  1 root root  123 Jan  1 12:00 name      (GNU-style date)
        // Columns 0-4 are fixed (perms, nlink, owner, group, size); the date is
        // either 2 fields (ISO) or 3 fields (GNU), so the name column shifts.
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 7 {
            continue;
        }
        let perms = parts[0].to_string();
        let is_dir = perms.starts_with('d');
        // Size is the 5th column (0-indexed: 4)
        let size: u64 = parts[4].parse().unwrap_or(0);
        // ISO date ("2024-01-01") → name starts at column 7; GNU ("Jan") → column 8.
        let name_start = if parts[5].contains('-') { 7 } else { 8 };
        if parts.len() <= name_start {
            continue;
        }
        // Name may contain spaces — reconstruct from the remaining columns.
        let name_raw = parts[name_start..].join(" ");
        // Strip symlink target: "name -> /path/to/target" → "name"
        let name = match name_raw.find(" -> ") {
            Some(idx) => name_raw[..idx].to_string(),
            None => name_raw,
        };
        entries.push(FileEntry {
            name,
            is_dir,
            size,
            permissions: perms,
        });
    }
    Ok(entries)
}

#[tauri::command]
async fn pull_file(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    id: String,
    remote_path: String,
    local_path: String,
) -> Result<(), String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    adb_bridge::pull(&sdk_path, &serial, &remote_path, &local_path)
}

#[tauri::command]
async fn push_file(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    id: String,
    local_path: String,
    remote_path: String,
) -> Result<(), String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let serial = format!("emulator-{}", dev.port);
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    adb_bridge::push(&sdk_path, &serial, &local_path, &remote_path)
}

// ── Host File Explorer ──

#[tauri::command]
async fn list_host_files(path: String) -> Result<Vec<FileEntry>, String> {
    let dir_path = std::path::Path::new(&path);
    if !dir_path.exists() {
        return Err(format!("Path does not exist: {}", path));
    }
    if !dir_path.is_dir() {
        return Err(format!("Not a directory: {}", path));
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir_path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let permissions = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = meta.permissions().mode() & 0o777;
                format!(
                    "{}{}{}{}{}{}{}{}{}{}",
                    if meta.is_dir() { 'd' } else { '-' },
                    if mode & 0o400 != 0 { 'r' } else { '-' },
                    if mode & 0o200 != 0 { 'w' } else { '-' },
                    if mode & 0o100 != 0 { 'x' } else { '-' },
                    if mode & 0o040 != 0 { 'r' } else { '-' },
                    if mode & 0o020 != 0 { 'w' } else { '-' },
                    if mode & 0o010 != 0 { 'x' } else { '-' },
                    if mode & 0o004 != 0 { 'r' } else { '-' },
                    if mode & 0o002 != 0 { 'w' } else { '-' },
                    if mode & 0o001 != 0 { 'x' } else { '-' },
                )
            }
            #[cfg(not(unix))]
            {
                if meta.is_dir() {
                    "drwxr-xr-x".to_string()
                } else {
                    "-rw-r--r--".to_string()
                }
            }
        };
        entries.push(FileEntry {
            name: entry.file_name().to_string_lossy().to_string(),
            is_dir: meta.is_dir(),
            size: meta.len(),
            permissions,
        });
    }
    // Directories first, then alphabetical
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(entries)
}

// ── Device Extras: Android ID, WiFi MAC, Timezone, Locale ──

#[tauri::command]
fn set_device_extras(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    id: String,
    android_id: Option<String>,
    wifi_mac: Option<String>,
    timezone: Option<String>,
    locale: Option<String>,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);
    let mut applied = vec![];

    let use_magisk = adb_bridge::has_magisk(&sdk_path, &serial);
    let run = |cmd: &str| -> Result<String, String> {
        if use_magisk {
            adb_bridge::su_shell(&sdk_path, &serial, cmd)
        } else {
            adb_bridge::shell(&sdk_path, &serial, cmd)
        }
    };

    if let Some(ref aid) = android_id {
        run(&format!("settings put secure android_id {}", aid))?;
        applied.push(format!("Android ID → {}", aid));
    }

    if let Some(ref mac) = wifi_mac {
        // Try wlan0 first, fall back to eth0 (emulator uses eth0 for WiFi simulation)
        let mac_cmd = format!(
            "ip link set wlan0 address {mac} 2>/dev/null || ip link set eth0 address {mac}",
            mac = mac
        );
        run(&mac_cmd)?;
        applied.push(format!("WiFi MAC → {}", mac));
    }

    if let Some(ref tz) = timezone {
        run(&format!("settings put global time_zone '{}'", tz))?;
        if use_magisk {
            let _ = adb_bridge::magisk_resetprop(&sdk_path, &serial, "persist.sys.timezone", tz);
        } else {
            let _ = adb_bridge::setprop(&sdk_path, &serial, "persist.sys.timezone", tz);
        }
        applied.push(format!("Timezone → {}", tz));
    }

    if let Some(ref loc) = locale {
        // system_locales for API 24+; system locale for older
        let _ = run(&format!("settings put system system_locales '{}'", loc));
        let _ = run(&format!("settings put system locale '{}'", loc));
        // Broadcast locale change so running apps pick it up
        let _ = run("am broadcast -a android.intent.action.LOCALE_CHANGED");
        applied.push(format!("Locale → {}", loc));
    }

    if applied.is_empty() {
        return Err("No values provided".into());
    }
    Ok(applied.join("\n"))
}

// ── Root ──

#[tauri::command]
fn toggle_root(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    id: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running to toggle root".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);

    if dev.root_enabled {
        let adb = sdk::get_adb_path(&sdk_path);
        let out = sdk::new_command(&adb)
            .args(["-s", &serial, "unroot"])
            .output()
            .map_err(|e| format!("ADB error: {}", e))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if out.status.success()
            || stdout.contains("not running as root")
            || stdout.contains("restarting")
        {
            store.flag(&id, "root", false)?;
            Ok("Root disabled".to_string())
        } else {
            Err(format!("adb unroot failed: {}", stdout.trim()))
        }
    } else {
        let adb = sdk::get_adb_path(&sdk_path);
        let output = sdk::new_command(&adb)
            .args(["-s", &serial, "root"])
            .output()
            .map_err(|e| format!("ADB error: {}", e))?;

        let out = String::from_utf8_lossy(&output.stdout);
        let err = String::from_utf8_lossy(&output.stderr);
        let combined = format!("{}{}", out, err).to_lowercase();

        if combined.contains("already running as root") || output.status.success() {
            store.flag(&id, "root", true)?;
            Ok("Root enabled (adb root — ADB daemon runs as root)".to_string())
        } else if combined.contains("cannot run as root")
            || combined.contains("production build")
            || combined.contains("not allowed")
        {
            Err("adb root is not supported on this system image.\n\n\
                ✓ Use a 'google_apis' (non-Play Store) system image for adb root.\n\
                ✓ For Play Store images, use 'Magisk Root' instead (device must be stopped first)."
                .to_string())
        } else {
            Err(format!(
                "adb root failed.\n\nOutput: {}\n\nTip: Use a 'google_apis' (non-Play Store) system image.",
                combined.trim()
            ))
        }
    }
}

// ── System Disk Mode ──

#[tauri::command]
fn toggle_writable_system(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    id: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running to change system disk mode".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);
    let adb = sdk::get_adb_path(&sdk_path);

    if dev.writable_system {
        // Switch back to read-only
        emulator::command(
            &sdk_path,
            dev.port,
            &["shell", "mount", "-o", "remount,ro", "/system"],
        )?;
        store.flag(&id, "writable_system", false)?;
        Ok("System disk set to read-only".to_string())
    } else {
        // Ensure adb is running as root first
        let root_out = sdk::new_command(&adb)
            .args(["-s", &serial, "root"])
            .output()
            .map_err(|e| format!("adb root error: {}", e))?;

        let root_stdout = String::from_utf8_lossy(&root_out.stdout);
        if !root_out.status.success()
            && !root_stdout.contains("already running as root")
            && !root_stdout.contains("restarting adbd as root")
        {
            return Err(
                "Root required for writable system. Use a google_apis (non-Play Store) system image and enable root first.".to_string()
            );
        }

        // Wait briefly for adbd to restart as root
        std::thread::sleep(std::time::Duration::from_millis(800));

        let remount_out = sdk::new_command(&adb)
            .args(["-s", &serial, "remount"])
            .output()
            .map_err(|e| format!("adb remount error: {}", e))?;

        if !remount_out.status.success() {
            let stderr = String::from_utf8_lossy(&remount_out.stderr);
            return Err(format!("adb remount failed: {}", stderr));
        }
        store.flag(&id, "writable_system", true)?;
        store.flag(&id, "root", true)?;
        Ok("System disk set to writable (changes are runtime only — reboot resets)".to_string())
    }
}

// ── rootAVD (Magisk) integration ──

#[tauri::command]
fn root_with_magisk(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    id: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running to root with Magisk (rootAVD needs adb to install Magisk and reboot)".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );

    // Locate the ramdisk for this device's system image
    // avd_name format: enmulator_{id}
    let avd_dir = store.devices_dir.join(&dev.id);
    let config_ini = avd_dir.join("config.ini");

    // Read the system image path from config.ini
    let ini_content = std::fs::read_to_string(&config_ini)
        .map_err(|e| format!("Cannot read config.ini: {}", e))?;

    // config.ini uses either "key=value" or "key = value" format
    let image_sysdir = ini_content
        .lines()
        .find(|l| {
            let t = l.trim();
            t.starts_with("image.sysdir.1") && t[14..].trim_start().starts_with('=')
        })
        .and_then(|l| l.split_once('=').map(|x| x.1))
        .map(|v| v.trim().to_string())
        .ok_or_else(|| {
            format!(
                "Cannot find image.sysdir.1 in config.ini.\nPath: {}\nContent preview: {}",
                config_ini.display(),
                ini_content.lines().take(10).collect::<Vec<_>>().join(" | ")
            )
        })?;

    let ramdisk = sdk_path.join(&image_sysdir).join("ramdisk.img");
    if !ramdisk.exists() {
        return Err(format!("ramdisk.img not found at: {}", ramdisk.display()));
    }

    // rootAVD expects the path RELATIVE to $ANDROID_HOME (it prepends $ANDROID_HOME
    // internally). image_sysdir from config.ini is already relative — pass it as-is.
    let ramdisk_rel = format!("{}ramdisk.img", image_sysdir);

    // Locate rootAVD script — platform-specific file
    #[cfg(target_os = "windows")]
    let script_name = "rootAVD.bat";
    #[cfg(not(target_os = "windows"))]
    let script_name = "rootAVD.sh";

    let res_dir = paths::resource_dir();
    let exe_dir = std::env::current_exe()
        .unwrap_or_default()
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf();

    let mut candidates: Vec<PathBuf> = vec![
        PathBuf::from("../src-tauri/rootAVD").join(script_name), // dev (project root)
        PathBuf::from("src-tauri/rootAVD").join(script_name),    // dev alt
        exe_dir.join("rootAVD").join(script_name),
    ];
    if let Some(ref rd) = res_dir {
        candidates.push(rd.join("rootAVD").join(script_name));
    }

    let rootavd = candidates.iter().find(|p| p.exists()).ok_or_else(|| {
        format!(
            "{} not found. Candidates checked:\n{}",
            script_name,
            candidates
                .iter()
                .map(|p| format!("  {}", p.display()))
                .collect::<Vec<_>>()
                .join("\n")
        )
    })?;

    // Canonicalize to absolute path — relative paths break when current_dir is set.
    // dunce::canonicalize strips the Windows `\\?\` extended-length prefix that
    // std::fs::canonicalize adds, which cmd.exe does not understand.
    let rootavd_abs = dunce::canonicalize(rootavd).unwrap_or_else(|_| rootavd.clone());
    let rootavd_dir = rootavd_abs.parent().unwrap_or(std::path::Path::new("."));

    // rootAVD directly patches ramdisk.img in place with Magisk.
    // The system image is shared — rooting once affects all AVDs using the same image.
    #[cfg(target_os = "windows")]
    let output = sdk::new_command("cmd")
        .args(["/c", rootavd_abs.to_str().unwrap_or_default()])
        .arg(&ramdisk_rel)
        .current_dir(rootavd_dir)
        .output()
        .map_err(|e| format!("rootAVD execution error: {}", e))?;

    #[cfg(not(target_os = "windows"))]
    let output = sdk::new_command("bash")
        .arg(&rootavd_abs)
        .arg(&ramdisk_rel)
        .current_dir(rootavd_dir)
        .output()
        .map_err(|e| format!("rootAVD execution error: {}", e))?;

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();

    if output.status.success() || stdout.contains("Magisk") || stdout.contains("patched") {
        // rootAVD shuts the AVD down itself after patching — mark it stopped.
        store.event("Waiting for emulator shutdown");
        Ok(format!(
            "Magisk patched into ramdisk.img ✓\n\n\
            Next steps:\n\
            1. Start this device (cold boot)\n\
            2. Open the Magisk app once — it may ask 'Requires Additional Setup' (reboot if so)\n\
            3. Root is active — apps can request su\n\n\
            ⚠️  This system image is shared. All devices using the same image are affected.\n\n\
            Image: {}",
            ramdisk.display()
        ))
    } else {
        Err(format!(
            "rootAVD failed (exit: {:?})\n\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            stdout,
            stderr
        ))
    }
}

// ── Root hiding (Magisk denylist) ──

/// Hide Magisk root from the Google detection surface + target apps via the
/// Magisk denylist. Requires a running, Magisk-rooted device.
#[tauri::command]
fn hide_root(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    id: String,
    packages: Vec<String>,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running to configure root hiding".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);
    adb_bridge::hide_root_core(&sdk_path, &serial, &packages)
}

// ── Screenshot ──

#[tauri::command]
async fn take_screenshot(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
    store: tauri::State<'_, Arc<DeviceStore>>,
    id: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running to take a screenshot".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let out = paths::media()?.join(format!("{}_{}.png", id, stamp));
    adb_bridge::screenshot(&sdk_path, &serial, &out.to_string_lossy())?;
    Ok(out.to_string_lossy().to_string())
}

// ── Install Magisk Manager APK ──

#[tauri::command]
fn install_magisk_apk(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    id: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running to install Magisk app".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );

    // Find bundled Magisk.zip
    let res_dir = paths::resource_dir();
    let exe_dir = std::env::current_exe()
        .unwrap_or_default()
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .to_path_buf();

    let zip_candidates = [
        PathBuf::from("../src-tauri/rootAVD/Magisk.zip"),
        PathBuf::from("src-tauri/rootAVD/Magisk.zip"),
        exe_dir.join("rootAVD/Magisk.zip"),
    ];
    let mut zip_candidates = zip_candidates.to_vec();
    if let Some(ref rd) = res_dir {
        zip_candidates.push(rd.join("rootAVD/Magisk.zip"));
    }
    let magisk_zip = zip_candidates
        .iter()
        .find(|p| p.exists())
        .ok_or("Magisk.zip not found")?;

    // Magisk.zip is itself an APK (APKs are ZIP files) — install it directly
    let tmp_apk = std::env::temp_dir().join("Magisk.apk");
    std::fs::copy(magisk_zip, &tmp_apk).map_err(|e| format!("Failed to copy Magisk: {}", e))?;

    let serial = format!("emulator-{}", dev.port);
    let result = adb_bridge::install_apk(&sdk_path, &serial, &tmp_apk.to_string_lossy())?;
    let _ = std::fs::remove_file(&tmp_apk);

    Ok(format!("Magisk Manager installed ✓\n{}", result.trim()))
}

// ── Device Templates ──
#[tauri::command]
async fn list_device_templates(
    config: tauri::State<'_, Arc<Mutex<Config>>>,
) -> Result<Vec<String>, String> {
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    sdk::check_sdk_tools(&sdk_path)?;
    avd_manager::list_device_definitions(&sdk_path)
}

// ── Config ──
#[tauri::command]
fn get_config(config: tauri::State<Arc<Mutex<Config>>>) -> Config {
    config.lock().unwrap().clone()
}

#[tauri::command]
fn set_sdk_path(
    config: tauri::State<Arc<Mutex<Config>>>,
    config_path_state: tauri::State<PathBuf>,
    path: String,
) -> Result<(), String> {
    let mut guard = config.lock().map_err(error)?;
    let mut cfg = guard.clone();
    cfg.sdk_path = Some(path);
    config::save(&config_path_state, &cfg)?;
    *guard = cfg;
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn update_config(
    config: tauri::State<Arc<Mutex<Config>>>,
    config_path: tauri::State<PathBuf>,
    sdk_path: Option<String>,
    devices_dir: Option<String>,
    api_server_port: Option<u16>,
    default_headless: Option<bool>,
    auto_start_api: Option<bool>,
    default_api_level: Option<u8>,
    default_abi: Option<String>,
    default_tag: Option<String>,
) -> Result<(), String> {
    let mut guard = config.lock().map_err(error)?;
    let mut cfg = guard.clone();
    if let Some(v) = sdk_path {
        cfg.sdk_path = if v.trim().is_empty() {
            sdk::detect_sdk().map(|p| p.to_string_lossy().into())
        } else {
            Some(v)
        };
    }
    if let Some(v) = devices_dir {
        if v != "devices" && !PathBuf::from(&v).is_absolute() {
            return Err("Enter an absolute directory".into());
        }
        cfg.devices_dir = v;
    }
    if let Some(v) = api_server_port {
        if v == 0 {
            return Err("Choose a nonzero port".into());
        }
        cfg.api_server_port = v;
    }
    if let Some(v) = default_headless {
        cfg.default_headless = v;
    }
    if let Some(v) = auto_start_api {
        cfg.auto_start_api = v;
    }
    if let Some(v) = default_api_level {
        cfg.default_api_level = v;
    }
    if let Some(v) = default_abi {
        cfg.default_abi = v;
    }
    if let Some(v) = default_tag {
        cfg.default_tag = v;
    }
    config::save(&config_path, &cfg)?;
    *guard = cfg;
    Ok(())
}

#[tauri::command]
fn bypass_detection(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    id: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);
    bypass::bypass_detection(&sdk_path, &serial)
}

// ── Cert Installer ──

#[tauri::command]
fn install_cert(
    config: tauri::State<Arc<Mutex<Config>>>,
    store: tauri::State<Arc<DeviceStore>>,
    id: String,
    cert_path: String,
) -> Result<String, String> {
    let dev = store.get(&id).ok_or("Device not found")?;
    if dev.status != "running" {
        return Err("Device must be running".into());
    }
    let sdk_path = PathBuf::from(
        config
            .lock()
            .unwrap()
            .sdk_path
            .as_ref()
            .ok_or("SDK not configured")?,
    );
    let serial = format!("emulator-{}", dev.port);
    let adb = sdk::get_adb_path(&sdk_path);

    // Get the cert filename from the path
    let cert_file = std::path::Path::new(&cert_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or("Invalid cert path")?;

    // 1. adb root
    let root_out = sdk::new_command(&adb)
        .args(["-s", &serial, "root"])
        .output()
        .map_err(|e| format!("adb root error: {}", e))?;
    if !root_out.status.success() {
        return Err(format!(
            "adb root failed: {}",
            String::from_utf8_lossy(&root_out.stderr)
        ));
    }

    // 2. adb remount (makes /system rw)
    let remount_out = sdk::new_command(&adb)
        .args(["-s", &serial, "remount"])
        .output()
        .map_err(|e| format!("adb remount error: {}", e))?;
    if !remount_out.status.success() {
        return Err(format!(
            "adb remount failed: {}. Device must be rooted.",
            String::from_utf8_lossy(&remount_out.stderr)
        ));
    }

    // 3. Push cert to /sdcard/
    let push_out = sdk::new_command(&adb)
        .args([
            "-s",
            &serial,
            "push",
            &cert_path,
            &format!("/sdcard/{}", cert_file),
        ])
        .output()
        .map_err(|e| format!("adb push error: {}", e))?;
    if !push_out.status.success() {
        return Err(format!(
            "adb push failed: {}",
            String::from_utf8_lossy(&push_out.stderr)
        ));
    }

    // 4. Compute the subject hash using the device's openssl binary.
    // Android requires system CA certs to be named <subject_hash_old>.0
    let hash_cmd = format!(
        "openssl x509 -subject_hash_old -noout -in /sdcard/{} 2>/dev/null",
        cert_file
    );
    let hash_out = sdk::new_command(&adb)
        .args(["-s", &serial, "shell", &hash_cmd])
        .output()
        .map_err(|e| format!("hash compute error: {}", e))?;
    let hash = String::from_utf8_lossy(&hash_out.stdout).trim().to_string();

    // Validate: openssl subject_hash_old produces an 8-char hex string
    let dest_name = if hash.len() == 8 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("{}.0", hash)
    } else {
        // openssl not available on device — fall back to original name with a warning
        eprintln!("Warning: could not compute cert hash (openssl unavailable?). Using original filename — Android may not trust the cert.");
        cert_file.clone()
    };

    // 5. Copy to /system/etc/security/cacerts/<hash>.0
    let cp_out = sdk::new_command(&adb)
        .args([
            "-s",
            &serial,
            "shell",
            "cp",
            &format!("/sdcard/{}", cert_file),
            &format!("/system/etc/security/cacerts/{}", dest_name),
        ])
        .output()
        .map_err(|e| format!("adb shell cp error: {}", e))?;
    if !cp_out.status.success() {
        return Err(format!(
            "copy cert failed: {}",
            String::from_utf8_lossy(&cp_out.stderr)
        ));
    }

    // 6. Set permissions 644
    let chmod_out = sdk::new_command(&adb)
        .args([
            "-s",
            &serial,
            "shell",
            "chmod",
            "644",
            &format!("/system/etc/security/cacerts/{}", dest_name),
        ])
        .output()
        .map_err(|e| format!("adb shell chmod error: {}", e))?;
    if !chmod_out.status.success() {
        return Err(format!(
            "chmod failed: {}",
            String::from_utf8_lossy(&chmod_out.stderr)
        ));
    }

    // 7. Remount /system ro
    let ro_out = sdk::new_command(&adb)
        .args([
            "-s",
            &serial,
            "shell",
            "mount",
            "-o",
            "remount,ro",
            "/system",
        ])
        .output()
        .map_err(|e| format!("adb shell mount ro error: {}", e))?;
    if !ro_out.status.success() {
        return Err(format!(
            "remount ro failed: {}",
            String::from_utf8_lossy(&ro_out.stderr)
        ));
    }

    // 8. Clean up /sdcard/ copy
    let _ = sdk::new_command(&adb)
        .args([
            "-s",
            &serial,
            "shell",
            "rm",
            &format!("/sdcard/{}", cert_file),
        ])
        .output();

    Ok(format!(
        "Certificate installed as {} in /system/etc/security/cacerts/",
        dest_name
    ))
}

fn main() {
    if let Err(msg) = run() {
        eprintln!("{msg}");
        tauri::Builder::default()
            .plugin(tauri_plugin_dialog::init())
            .setup(move |app| {
                use tauri_plugin_dialog::DialogExt;
                app.dialog()
                    .message(msg)
                    .title("Enmulator library error")
                    .blocking_show();
                app.handle().exit(1);
                Ok(())
            })
            .run(tauri::generate_context!())
            .expect("Error dialog");
    }
}
fn run() -> Res<()> {
    // Copy default profiles on first run
    paths::ensure_default_profiles();

    let config_path = paths::config_file();
    let mut cfg = config::load(&config_path)?;

    // Auto-detect SDK on first run if not already configured
    if cfg.sdk_path.is_none() {
        if let Some(detected) = sdk::detect_sdk() {
            cfg.sdk_path = Some(detected.to_string_lossy().to_string());
            config::save(&config_path, &cfg)?;
        }
    }

    // Use the configured devices_dir, or fall back to platform data dir
    let devices_dir = if cfg.devices_dir != Config::default().devices_dir {
        PathBuf::from(&cfg.devices_dir)
    } else {
        paths::devices_dir()
    };

    let store = Arc::new(DeviceStore::new(devices_dir)?);

    let emu_store = Arc::new(EmulatorStore::default());
    let rec_store = Arc::new(RecordingStore::new());
    let logcat_store = Arc::new(LogcatStore::new());
    let proxy_store = Arc::new(ProxyStore::new(paths::proxies_file())?);

    // Shared mutable config — same Arc used by both the Tauri commands and the REST API
    let shared_config: Arc<Mutex<Config>> = Arc::new(Mutex::new(cfg));

    let api_state = Arc::new(api_server::AppState {
        device_store: store.clone(),
        emulator_store: emu_store.clone(),
        config: shared_config.clone(),
        proxy_store: proxy_store.clone(),
        rec_store: rec_store.clone(),
    });

    // Auto-start REST API server if configured
    {
        let c = shared_config.lock().unwrap();
        if c.auto_start_api {
            let port = c.api_server_port;
            drop(c);
            if let Err(e) = api_server::start_api_server(api_state.clone(), port) {
                store.event(&e)
            }
        }
    }

    api_state.clone().monitor();
    tauri::Builder::default()
        .setup(studio::setup)
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .manage(shared_config)
        .manage(config_path)
        .manage(store)
        .manage(emu_store)
        .manage(rec_store)
        .manage(logcat_store)
        .manage(api_state)
        .manage(proxy_store)
        .invoke_handler(tauri::generate_handler![
            batch_start,
            batch_stop,
            batch_delete,
            check_device_alive,
            operation,
            studio::studio,
            studio::upgrade,
            detect_sdk_cmd,
            list_available_images_cmd,
            install_system_image_cmd,
            list_devices,
            create_device,
            delete_device,
            clone_device,
            start_device,
            stop_device,
            adb_shell,
            install_apk,
            set_device_proxy,
            enable_proxy,
            list_profiles,
            create_profile,
            delete_profile,
            apply_profile,
            set_device_identity,
            start_screen_record,
            stop_screen_record,
            clipboard_sync,
            gps_set,
            logcat_start,
            logcat_stop,
            start_api_server,
            stop_api_server,
            get_config,
            set_sdk_path,
            update_config,
            list_device_templates,
            list_files,
            pull_file,
            push_file,
            set_device_extras,
            toggle_root,
            toggle_writable_system,
            root_with_magisk,
            install_magisk_apk,
            hide_root,
            take_screenshot,
            bypass_detection,
            install_cert,
            list_host_files,
        ])
        .run(tauri::generate_context!())
        .map_err(error)
}

#[cfg(test)]
mod tests;
