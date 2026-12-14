use crate::{
    avd_manager,
    device::{atomic, error, valid, Device, DeviceStore, Res},
};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
pub static CANCEL: AtomicU64 = AtomicU64::new(0);
pub static PROGRESS: AtomicU64 = AtomicU64::new(0);
pub fn check(ticket: u64) -> Res<()> {
    if ticket != CANCEL.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    Ok(())
}
pub fn root() -> Res<PathBuf> {
    Ok(if let Some(p) = std::env::var_os("ANDROID_AVD_HOME") {
        PathBuf::from(p)
    } else if let Some(p) = std::env::var_os("ANDROID_USER_HOME") {
        PathBuf::from(p).join("avd")
    } else {
        dirs::home_dir().ok_or("Missing home")?.join(".android/avd")
    })
}
pub fn pointer(name: &str) -> Res<PathBuf> {
    Ok(root()?.join(format!("{name}.ini")))
}
pub fn available(s: &DeviceStore, name: &str) -> Res<String> {
    let id = avd_manager::sanitize_id(name.trim());
    if !valid(&id) {
        return Err("Invalid name".into());
    }
    if s.list()?.iter().any(|d| d.id == id)
        || s.devices_dir.join(&id).try_exists().map_err(error)?
        || pointer(&format!("enmulator_{id}"))?
            .try_exists()
            .map_err(error)?
    {
        return Err(format!("Already exists: {id}"));
    }
    Ok(id)
}
pub fn idle(dir: &Path) -> Res<()> {
    if dir.is_symlink() || !dir.join("config.ini").is_file() {
        return Err("Missing or unsafe device folder".into());
    }
    for e in fs::read_dir(dir).map_err(error)? {
        if e.map_err(error)?
            .file_name()
            .to_string_lossy()
            .ends_with(".lock")
        {
            return Err("AVD locked. Stop it before continuing.".into());
        }
    }
    Ok(())
}
pub fn files(dir: &Path, include_snapshots: bool) -> Res<Vec<PathBuf>> {
    let mut paths = vec![];
    for e in fs::read_dir(dir).map_err(error)? {
        let e = e.map_err(error)?;
        let t = e.file_type().map_err(error)?;
        if !include_snapshots && e.file_name() == "snapshots" {
            continue;
        }
        if t.is_dir() {
            paths.extend(files(&e.path(), include_snapshots)?)
        } else if t.is_file() {
            paths.push(e.path())
        }
    }
    Ok(paths)
}
pub fn size(dir: &Path) -> Res<u64> {
    files(dir, true)?
        .iter()
        .try_fold(0u64, |n, p| Ok(n + fs::metadata(p).map_err(error)?.len()))
}
pub fn copy(dir: &Path, dst: &Path, ticket: u64) -> Res<()> {
    idle(dir)?;
    if dst
        .canonicalize()
        .map_err(error)?
        .starts_with(dir.canonicalize().map_err(error)?)
    {
        return Err("Nested directory".into());
    }
    if fs2::available_space(dst).map_err(error)? < size(dir)? {
        return Err("Insufficient disk space".into());
    }
    for path in files(dir, false)? {
        check(ticket)?;
        let to = dst.join(path.strip_prefix(dir).map_err(error)?);
        fs::create_dir_all(to.parent().unwrap()).map_err(error)?;
        PROGRESS.fetch_add(fs::copy(path, to).map_err(error)?, Ordering::Relaxed);
    }
    check(ticket)?;
    idle(dir)
}
pub fn export(s: &DeviceStore, d: &Device, dest: &Path, ticket: u64) -> Res<PathBuf> {
    let dir = s.devices_dir.join(&d.id);
    idle(&dir)?;
    fs::create_dir_all(dest).map_err(error)?;
    if dest
        .canonicalize()
        .map_err(error)?
        .starts_with(dir.canonicalize().map_err(error)?)
    {
        return Err("Choose another destination".into());
    }
    let output = dest.join(format!(
        "{}-{}.tar.gz",
        d.id,
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    ));
    let mut temp = tempfile::NamedTempFile::new_in(dest).map_err(error)?;
    let mut archive = tar::Builder::new(GzEncoder::new(temp.as_file_mut(), Compression::fast()));
    let manifest = serde_json::to_vec(&(d, s.preferences(&d.id, None)?)).map_err(error)?;
    let mut h = tar::Header::new_gnu();
    h.set_mode(0o600);
    h.set_size(manifest.len() as u64);
    h.set_cksum();
    archive
        .append_data(&mut h, "manifest.json", &manifest[..])
        .map_err(error)?;
    for file in files(&dir, true)? {
        check(ticket)?;
        archive
            .append_path_with_name(
                &file,
                Path::new("avd").join(file.strip_prefix(&dir).map_err(error)?),
            )
            .map_err(error)?;
        PROGRESS.fetch_add(file.metadata().map_err(error)?.len(), Ordering::Relaxed);
    }
    archive
        .into_inner()
        .map_err(error)?
        .finish()
        .map_err(error)?;
    idle(&dir)?;
    check(ticket)?;
    temp.as_file().sync_all().map_err(error)?;
    temp.persist_noclobber(&output).map_err(error)?;
    Ok(output)
}
fn unpack(source: &Path, dst: &Path, ticket: u64) -> Res<(Device, serde_json::Value)> {
    let mut tar = tar::Archive::new(GzDecoder::new(fs::File::open(source).map_err(error)?));
    let mut manifest = None;
    let mut free = fs2::available_space(dst)
        .map_err(error)?
        .saturating_sub(64 << 20);
    for entry in tar.entries().map_err(error)? {
        check(ticket)?;
        let mut e = entry.map_err(error)?;
        if !e.header().entry_type().is_file() {
            return Err("Invalid archive entry".into());
        }
        if e.path().map_err(error)?.as_ref() == Path::new("manifest.json") && e.size() < 65536 {
            manifest = Some(serde_json::from_reader(e).map_err(error)?);
            continue;
        }
        let path = e.path().map_err(error)?;
        let rel = path.strip_prefix("avd").map_err(error)?;
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            || rel.to_string_lossy().contains([':', '\\'])
        {
            return Err("Unsafe filename".into());
        }
        let path = dst.join(rel);
        free = free.checked_sub(e.size()).ok_or("Insufficient space")?;
        fs::create_dir_all(path.parent().unwrap()).map_err(error)?;
        let mut file = fs::File::create_new(path).map_err(error)?;
        let n = std::io::copy(&mut e, &mut file).map_err(error)?;
        if n != e.size() {
            return Err("Incomplete file".into());
        }
        PROGRESS.fetch_add(n, Ordering::Relaxed);
    }
    std::io::copy(&mut tar.into_inner(), &mut std::io::sink()).map_err(error)?;
    manifest.ok_or("Missing backup manifest".into())
}
pub fn import(
    s: &DeviceStore,
    name: &str,
    source: &Path,
    original: Option<Device>,
    ticket: u64,
) -> Res<Device> {
    let id = available(s, name)?;
    let stage = tempfile::tempdir_in(&s.devices_dir).map_err(error)?;
    let (mut d, prefs) = if source.is_file() {
        unpack(source, stage.path(), ticket)?
    } else {
        copy(source, stage.path(), ticket)?;
        if let Some(d) = original {
            let p = s.preferences(&d.id, None)?;
            (d, p)
        } else {
            let content = fs::read_to_string(stage.path().join("config.ini")).map_err(error)?;
            let level = api_from_ini(&content)?;
            (
                Device {
                    id: String::new(),
                    display_name: String::new(),
                    avd_name: String::new(),
                    profile: None,
                    fingerprint_profile: None,
                    api_level: level,
                    status: String::new(),
                    port: 0,
                    root_enabled: false,
                    adb_enabled: true,
                    writable_system: false,
                    created_at: String::new(),
                },
                serde_json::json!({}),
            )
        }
    };
    idle(stage.path())?;
    check(ticket)?;
    d.id = id.clone();
    d.avd_name = format!("enmulator_{id}");
    d.display_name = name.trim().into();
    d.created_at = chrono::Utc::now().to_rfc3339();
    d.reset();
    let dest = s.devices_dir.join(&id);
    let ini = stage.path().join("config.ini");
    let mut text = String::new();
    for line in fs::read_to_string(&ini).map_err(error)?.lines() {
        let key = line.split('=').next().unwrap_or("").trim();
        if matches!(
            key,
            "AvdId"
                | "avd.ini.displayname"
                | "sdcard.path"
                | "disk.dataPartition.path"
                | "disk.cachePartition.path"
        ) {
            continue;
        }
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&format!(
        "AvdId={}\navd.ini.displayname={}\n",
        d.avd_name, id
    ));
    atomic(&ini, text.as_bytes())?;
    fs::rename(stage.path(), &dest).map_err(error)?;
    if let Err(e) = avd_manager::register_avd_at_path(&d.avd_name, &dest) {
        fs::rename(&dest, stage.path()).map_err(error)?;
        return Err(e);
    }
    if let Err(e) = s.insert_with_settings(&d, &prefs) {
        fs::remove_file(pointer(&d.avd_name)?).map_err(error)?;
        fs::rename(&dest, stage.path()).map_err(error)?;
        return Err(e);
    }
    Ok(d)
}
impl Device {
    pub fn reset(&mut self) {
        self.status = "stopped".into();
        self.port = 0;
        self.root_enabled = false;
        self.writable_system = false
    }
}

pub fn api_from_ini(content: &str) -> Res<u8> {
    content
        .split("android-")
        .nth(1)
        .and_then(|x| x.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
        .ok_or("Unknown API".into())
}
pub fn verify(pointer: &Path, dir: &Path) -> Res<()> {
    let data = fs::read_to_string(pointer).map_err(error)?;
    let path = data
        .lines()
        .find_map(|s| s.strip_prefix("path="))
        .ok_or("Invalid AVD registration")?;
    if fs::canonicalize(path).map_err(error)? != dir.canonicalize().map_err(error)? {
        return Err("Registration belongs to another library".into());
    }
    Ok(())
}
pub fn auto_backup(s: &DeviceStore, d: &Device, ticket: u64) -> Res<()> {
    let dir = s.devices_dir.join(".backups").join(&d.id);
    let path = export(s, d, &dir, ticket)?;
    s.event(&format!("Backup {}", path.display()));
    let mut archives: Vec<_> = fs::read_dir(dir)
        .map_err(error)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().is_some_and(|f| {
                f.to_string_lossy().starts_with(&format!("{}-", d.id))
                    && f.to_string_lossy().ends_with(".tar.gz")
            })
        })
        .collect();
    archives.sort();
    for old in archives.into_iter().rev().skip(3) {
        fs::remove_file(old).map_err(error)?
    }
    Ok(())
}
