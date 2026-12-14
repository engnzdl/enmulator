use crate::sdk;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::Mutex;
use std::thread;
use tauri::Emitter;

/// Tracks in-flight screen recordings keyed by device ID.
pub struct RecordingStore {
    pub children: Mutex<HashMap<String, Child>>,
}

impl RecordingStore {
    pub fn new() -> Self {
        Self {
            children: Mutex::new(HashMap::new()),
        }
    }
}

/// Tracks in-flight logcat streams keyed by device ID, so they can be killed.
pub struct LogcatStore {
    pub children: Mutex<HashMap<String, Child>>,
}

impl LogcatStore {
    pub fn new() -> Self {
        Self {
            children: Mutex::new(HashMap::new()),
        }
    }
}

/// Spawn `adb shell screenrecord /sdcard/recording.mp4` and save the child
/// handle so it can be killed later. Returns Ok(()) when the process starts.
pub fn start_recording(
    sdk_path: &std::path::Path,
    serial: &str,
    device_id: &str,
    store: &RecordingStore,
) -> Result<(), String> {
    let adb = sdk::get_adb_path(sdk_path);
    let remote_path = format!("/data/local/tmp/enm_recording_{}.mp4", device_id);

    let mut handles = store.children.lock().map_err(crate::device::error)?;
    if handles.contains_key(device_id) {
        return Err("Recording already active".into());
    }
    let mut child = sdk::new_command(&adb)
        .args([
            "-s",
            serial,
            "shell",
            &format!(
                "rm -f {remote_path} && echo $$ > {remote_path}.pid && exec screenrecord --bit-rate 4000000 --size 720x1280 {remote_path}"
            ),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start screenrecord: {}", e))?;

    // ADB may connect well before the guest encoder is ready for SIGINT.
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 30 {
        if let Some(status) = child.try_wait().map_err(crate::device::error)? {
            return Err(format!("Android encoder exited before recording: {status}"));
        }
        if crate::emulator::adb(
            sdk_path,
            &["-s", serial, "shell", &format!("test -s {remote_path}")],
            4,
        )
        .is_ok()
        {
            handles.insert(device_id.to_string(), child);
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("Android encoder failed to produce video within 30 seconds".into())
}

/// Stop an in-progress recording: send SIGINT to the screenrecord child, wait
/// for it to finish, then pull the mp4 file to a local destination.  Returns
/// the local path the file was pulled to.
pub fn stop_recording(
    sdk_path: &std::path::Path,
    serial: &str,
    device_id: &str,
    store: &RecordingStore,
    local_dir: &std::path::Path,
) -> Result<PathBuf, String> {
    let remote_path = format!("/data/local/tmp/enm_recording_{}.mp4", device_id);

    use crate::device::error;
    use wait_timeout::ChildExt;
    let adb = sdk::get_adb_path(sdk_path);
    let mut handles = store.children.lock().map_err(error)?;
    let child = handles.get_mut(device_id).ok_or("No recording")?;
    if child.try_wait().map_err(error)?.is_none() {
        let pid = String::from_utf8_lossy(&crate::emulator::adb(
            sdk_path,
            &["-s", serial, "shell", &format!("cat {remote_path}.pid")],
            5,
        )?)
        .trim()
        .parse::<u32>()
        .map_err(error)?;
        if pid <= 1 {
            return Err("Invalid recorder PID".into());
        }
        let cmd = crate::emulator::adb(
            sdk_path,
            &["-s", serial, "shell", &format!("cat /proc/{pid}/cmdline")],
            5,
        )?;
        if !cmd
            .split(|b| *b == 0)
            .any(|part| part == remote_path.as_bytes())
        {
            return Err(format!(
                "Recording stopped unexpectedly: {}",
                String::from_utf8_lossy(&cmd)
            ));
        }
        let signal = sdk::new_command(&adb)
            .args(["-s", serial, "shell", &format!("kill -2 {pid}")])
            .output()
            .map_err(error)?;
        if !signal.status.success() && signal.status.code() != Some(130) {
            return Err(format!(
                "Stop failed: {}",
                String::from_utf8_lossy(&signal.stderr)
            ));
        }
        child
            .wait_timeout(std::time::Duration::from_secs(45))
            .map_err(error)?
            .ok_or("Recorder is still saving. Retry Stop to collect the video.")?;
    }
    // Give the device a moment to flush the mp4 file.
    std::thread::sleep(std::time::Duration::from_millis(500));

    // Pull the recording to the local directory.
    std::fs::create_dir_all(local_dir).map_err(|e| e.to_string())?;
    let local_path = local_dir.join(format!(
        "enm_recording_{}_{}.mp4",
        device_id,
        chrono::Utc::now().timestamp_millis()
    ));

    let output = sdk::new_command(&adb)
        .args([
            "-s",
            serial,
            "pull",
            &remote_path,
            &local_path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| format!("ADB pull error: {}", e))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).to_string());
    }

    if !complete_mp4(&local_path)? {
        handles.remove(device_id);
        return Err(format!(
            "Android returned an incomplete recording. Retained at {}",
            local_path.display()
        ));
    }
    // Clean up the remote file.
    let _ = sdk::new_command(&adb)
        .args([
            "-s",
            serial,
            "shell",
            "rm",
            "-f",
            &remote_path,
            &format!("{remote_path}.pid"),
        ])
        .output();

    handles.remove(device_id);
    Ok(local_path)
}

/// Read or write the device clipboard.
///
/// `direction` must be `"get"` or `"set"`.  When setting, `text` is the
/// content to push to the device clipboard.
pub fn sync_clipboard(
    sdk_path: &std::path::Path,
    serial: &str,
    direction: &str,
    text: Option<&str>,
) -> Result<String, String> {
    let adb = sdk::get_adb_path(sdk_path);

    match direction {
        "get" => {
            let output = sdk::new_command(&adb)
                .args(["-s", serial, "shell", "cmd", "clipboard", "get"])
                .output()
                .map_err(|e| format!("ADB error: {}", e))?;
            if output.status.success() {
                Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
            }
        }
        "set" => {
            let content = text.unwrap_or("");
            // Push clipboard text via a temp file to avoid shell escaping issues.
            // Unique per-device so concurrent syncs don't collide.
            let tmp_local = std::env::temp_dir().join(format!(
                "enm_clipboard_{}.txt",
                serial.replace([':', '/', '\\'], "_")
            ));
            std::fs::write(&tmp_local, content).map_err(|e| format!("Cannot write temp: {}", e))?;

            // Push to device, feed into clipboard, then clean up.
            let _ = sdk::new_command(&adb)
                .args([
                    "-s",
                    serial,
                    "push",
                    &tmp_local.to_string_lossy(),
                    "/data/local/tmp/enm_clipboard.txt",
                ])
                .output();

            let output = sdk::new_command(&adb)
                .args([
                    "-s",
                    serial,
                    "shell",
                    "cat /data/local/tmp/enm_clipboard.txt | cmd clipboard set",
                ])
                .output()
                .map_err(|e| format!("ADB error: {}", e))?;

            let _ = sdk::new_command(&adb)
                .args([
                    "-s",
                    serial,
                    "shell",
                    "rm",
                    "-f",
                    "/data/local/tmp/enm_clipboard.txt",
                ])
                .output();

            let _ = std::fs::remove_file(&tmp_local);

            if output.status.success() {
                Ok(String::new())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
            }
        }
        _ => Err(format!("Unknown clipboard direction: {}", direction)),
    }
}

/// Send a mock GPS location to the emulator via the console.
///
/// This uses `adb emu geo fix <longitude> <latitude>` (note the lon/lat order
/// expected by the emulator console command).
pub fn set_gps(sdk_path: &std::path::Path, serial: &str, lat: f64, lon: f64) -> Result<(), String> {
    let adb = sdk::get_adb_path(sdk_path);
    let output = sdk::new_command(&adb)
        .args([
            "-s",
            serial,
            "emu",
            "geo",
            "fix",
            &lon.to_string(),
            &lat.to_string(),
        ])
        .output()
        .map_err(|e| format!("ADB error: {}", e))?;

    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Spawn `adb logcat` in a background thread and emit each line as a Tauri
/// event named `"logcat-line"`.  The payload is `{ serial, line }`.
///
/// The child handle is kept in `store` so `stop_logcat` can kill it.
pub fn stream_logcat(
    sdk_path: &std::path::Path,
    serial: &str,
    device_id: &str,
    store: &LogcatStore,
    app_handle: tauri::AppHandle,
) -> Result<(), String> {
    let adb = sdk::get_adb_path(sdk_path);
    let serial_owned = serial.to_string();

    let mut child = sdk::new_command(&adb)
        .args(["-s", &serial_owned, "logcat"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to start logcat: {}", e))?;

    let stdout = child
        .stdout
        .take()
        .ok_or("Failed to capture logcat stdout")?;

    let serial_for_thread = serial_owned.clone();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(text) => {
                    let payload = serde_json::json!({
                        "serial": serial_for_thread,
                        "line": text,
                    });
                    // Ignore errors — app may have closed the window.
                    let _ = app_handle.emit("logcat-line", payload);
                }
                Err(_) => break,
            }
        }
    });

    store
        .children
        .lock()
        .unwrap()
        .insert(device_id.to_string(), child);
    Ok(())
}

/// Stop and reap an in-flight logcat stream for a device.
pub fn stop_logcat(device_id: &str, store: &LogcatStore) -> Result<(), String> {
    if let Some(mut child) = store.children.lock().unwrap().remove(device_id) {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}

pub fn complete_mp4(path: &std::path::Path) -> Result<bool, String> {
    use crate::device::error;
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(error)?;
    let len = file.metadata().map_err(error)?.len();
    let (mut pos, mut moov, mut mdat) = (0u64, false, false);
    while len.saturating_sub(pos) >= 8 {
        file.seek(SeekFrom::Start(pos)).map_err(error)?;
        let mut header = [0; 8];
        file.read_exact(&mut header).map_err(error)?;
        let mut size = u32::from_be_bytes(header[..4].try_into().unwrap()) as u64;
        if size == 1 {
            let mut ext = [0; 8];
            file.read_exact(&mut ext).map_err(error)?;
            size = u64::from_be_bytes(ext)
        }
        if size == 0 {
            size = len - pos
        }
        if size < 8 || size > len - pos {
            return Ok(false);
        }
        if &header[4..] == b"moov" && size > 8 {
            moov = true
        }
        if &header[4..] == b"mdat" && size > 8 {
            mdat = true
        }
        pos += size;
    }
    Ok(moov && mdat && pos == len)
}
