use crate::{
    device::{error, Device, Res},
    sdk,
};
use std::{
    collections::HashMap,
    net::TcpListener,
    process::{Child, Stdio},
    sync::Mutex,
    time::Duration,
};
use wait_timeout::ChildExt;

#[derive(Default)]
pub struct EmulatorStore {
    pub processes: Mutex<HashMap<String, Child>>,
    pub operations: Mutex<()>,
}
pub fn adb(sdk: &std::path::Path, args: &[&str], secs: u64) -> Res<Vec<u8>> {
    use std::io::Read;
    let mut child = sdk::new_command(sdk::get_adb_path(sdk))
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(error)?;
    fn drain(mut stream: impl Read + Send + 'static) -> std::thread::JoinHandle<Res<Vec<u8>>> {
        std::thread::spawn(move || {
            let mut data = vec![];
            stream.read_to_end(&mut data).map_err(error)?;
            Ok(data)
        })
    }
    let out = drain(child.stdout.take().unwrap());
    let stderr = drain(child.stderr.take().unwrap());
    let Some(status) = child
        .wait_timeout(Duration::from_secs(secs))
        .map_err(error)?
    else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("ADB timeout".into());
    };
    let bytes = out.join().map_err(|_| "ADB output")??;
    let err = stderr.join().map_err(|_| "ADB error")??;
    if !status.success() || bytes.starts_with(b"KO:") {
        return Err(format!(
            "ADB {status} {} {}",
            String::from_utf8_lossy(&err),
            String::from_utf8_lossy(&bytes)
        ));
    }
    Ok(bytes)
}
pub fn command(sdk: &std::path::Path, port: u16, args: &[&str]) -> Res<String> {
    if port == 0 {
        return Err("Device stopped".into());
    }
    let serial = format!("emulator-{port}");
    let mut all = vec!["-s", &serial];
    all.extend_from_slice(args);
    Ok(String::from_utf8_lossy(&adb(
        sdk,
        &all,
        if args.contains(&"snapshot") { 120 } else { 8 },
    )?)
    .trim()
    .into())
}
pub fn owned(sdk: &std::path::Path, d: &Device) -> bool {
    command(sdk, d.port, &["emu", "avd", "name"])
        .is_ok_and(|v| v.lines().next() == Some(d.avd_name.as_str()))
}
pub fn free(p: u16) -> bool {
    p > 0
        && p < 65535
        && [p, p + 1]
            .iter()
            .all(|&port| TcpListener::bind(("127.0.0.1", port)).is_ok())
}
pub fn choose(devices: &[Device]) -> Res<u16> {
    choose_with(devices, free)
}
pub fn choose_with(devices: &[Device], available: impl Fn(u16) -> bool) -> Res<u16> {
    (5554..=5682)
        .step_by(2)
        .find(|p| !devices.iter().any(|d| d.port == *p) && available(*p))
        .ok_or("No free emulator ports".into())
}
impl EmulatorStore {
    pub fn spawn(&self, sdk: &std::path::Path, d: &Device, headless: bool) -> Res<()> {
        let mut children = self.processes.lock().map_err(error)?;
        if children.contains_key(&d.id) {
            return Err("Already started".into());
        }
        let mut cmd = sdk::new_command(sdk::get_emulator_path(sdk));
        cmd.args([
            "-avd",
            &d.avd_name,
            "-port",
            &d.port.to_string(),
            "-no-boot-anim",
            "-no-snapshot-load",
            "-writable-system",
        ]);
        if headless {
            cmd.arg("-no-window");
        }
        children.insert(d.id.clone(), cmd.spawn().map_err(error)?);
        Ok(())
    }
    pub fn stop(&self, sdk: &std::path::Path, d: &Device) -> Res<()> {
        let mut children = self.processes.lock().map_err(error)?;
        if owned(sdk, d) {
            command(sdk, d.port, &["emu", "kill"])?;
        } else if let Some(child) = children.get_mut(&d.id) {
            child.kill().map_err(error)?;
        } else {
            return Err("Cannot verify device ownership".into());
        }
        if let Some(child) = children.get_mut(&d.id) {
            child
                .wait_timeout(Duration::from_secs(20))
                .map_err(error)?
                .ok_or("Still stopping")?;
            children.remove(&d.id);
        }
        for _ in 0..50 {
            if free(d.port) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200))
        }
        Err("Emulator port still active".into())
    }
}
