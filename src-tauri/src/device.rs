use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Device {
    pub id: String,
    pub display_name: String,
    pub avd_name: String,
    pub profile: Option<String>,
    pub fingerprint_profile: Option<String>,
    pub api_level: u8,
    pub status: String,
    pub port: u16,
    pub root_enabled: bool,
    pub adb_enabled: bool,
    #[serde(default)]
    pub writable_system: bool,
    pub created_at: String,
}

use rusqlite::{params, Connection};
use std::path::Path;
pub type Res<T> = Result<T, String>;
pub fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn atomic(path: &Path, data: &[u8]) -> Res<()> {
    use std::io::Write;
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().ok_or("Invalid path")?).map_err(error)?;
    file.write_all(data).map_err(error)?;
    file.as_file().sync_all().map_err(error)?;
    file.persist(path).map_err(error)?;
    Ok(())
}

pub struct DeviceStore {
    db: Mutex<Connection>,
    pub devices_dir: PathBuf,
    _lock: fs::File,
}
pub fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 120
        && id.chars().any(|c| c.is_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        && crate::avd_manager::sanitize_id(id) == id
}
impl DeviceStore {
    pub fn new(dir: PathBuf) -> Res<Self> {
        fs::create_dir_all(&dir).map_err(error)?;
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".manager.lock"))
            .map_err(error)?;
        lock.try_lock().map_err(|_| "Device library already open")?;
        let mut db = Connection::open(dir.join("library.sqlite")).map_err(error)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS devices(id TEXT PRIMARY KEY, data TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS events(time TEXT, message TEXT);
 CREATE TABLE IF NOT EXISTS settings(id TEXT PRIMARY KEY, data TEXT NOT NULL);",
        )
        .map_err(error)?;
        let version: i32 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(error)?;
        if version > 1 {
            return Err("Library requires newer Enmulator".into());
        }
        if version == 0 {
            let tx = db.transaction().map_err(error)?;
            let legacy = dir.join("devices.json");
            if legacy.try_exists().map_err(error)? {
                let entries: HashMap<String, Device> =
                    serde_json::from_slice(&fs::read(&legacy).map_err(error)?).map_err(|e| {
                        format!(
                            "Cannot migrate {}: {e}. Original preserved.",
                            legacy.display()
                        )
                    })?;
                for (id, d) in entries {
                    if !valid(&id) || id != d.id || d.avd_name != format!("enmulator_{id}") {
                        return Err(format!("Invalid legacy device {id}"));
                    }
                    tx.execute(
                        "INSERT INTO devices VALUES(?,?)",
                        params![id, serde_json::to_string(&d).map_err(error)?],
                    )
                    .map_err(error)?;
                }
            }
            tx.execute_batch("PRAGMA user_version=1").map_err(error)?;
            tx.commit().map_err(error)?;
        }
        let store = Self {
            db: Mutex::new(db),
            devices_dir: dir,
            _lock: lock,
        };
        for mut d in store.list()? {
            if !valid(&d.id) || d.avd_name != format!("enmulator_{}", d.id) {
                return Err("Invalid library entry".into());
            }
            d.status = if d.port == 0 { "stopped" } else { "offline" }.into();
            d.root_enabled = false;
            d.writable_system = false;
            store.update(&d)?;
        }
        Ok(store)
    }
    pub fn list(&self) -> Res<Vec<Device>> {
        let db = self.db.lock().map_err(error)?;
        let mut q = db
            .prepare("SELECT data FROM devices ORDER BY id")
            .map_err(error)?;
        let rows = q
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(error)?;
        rows.map(|s| serde_json::from_str(&s.map_err(error)?).map_err(error))
            .collect()
    }
    pub fn get(&self, id: &str) -> Option<Device> {
        let db = self.db.lock().ok()?;
        let raw: String = db
            .query_row("SELECT data FROM devices WHERE id=?", [id], |r| r.get(0))
            .ok()?;
        serde_json::from_str(&raw).ok()
    }
    pub fn insert(&self, d: &Device) -> Res<()> {
        self.insert_with_settings(d, &serde_json::json!({}))
    }
    pub fn insert_with_settings(&self, d: &Device, settings: &serde_json::Value) -> Res<()> {
        if !valid(&d.id) {
            return Err("Invalid ID".into());
        }
        let mut db = self.db.lock().map_err(error)?;
        let tx = db.transaction().map_err(error)?;
        tx.execute(
            "INSERT INTO devices VALUES(?,?)",
            params![d.id, serde_json::to_string(d).map_err(error)?],
        )
        .map_err(error)?;
        tx.execute(
            "INSERT INTO settings VALUES(?,?)",
            params![d.id, settings.to_string()],
        )
        .map_err(error)?;
        tx.commit().map_err(error)
    }
    pub fn update(&self, d: &Device) -> Res<()> {
        if self
            .db
            .lock()
            .map_err(error)?
            .execute(
                "UPDATE devices SET data=? WHERE id=?",
                params![serde_json::to_string(d).map_err(error)?, d.id],
            )
            .map_err(error)?
            != 1
        {
            return Err("Missing device".into());
        }
        Ok(())
    }
    pub fn remove(&self, id: &str) -> Res<()> {
        let mut db = self.db.lock().map_err(error)?;
        let tx = db.transaction().map_err(error)?;
        tx.execute("DELETE FROM settings WHERE id=?", [id])
            .map_err(error)?;
        tx.execute("DELETE FROM devices WHERE id=?", [id])
            .map_err(error)?;
        tx.commit().map_err(error)
    }
    pub fn event(&self, msg: &str) {
        if let Ok(db) = self.db.lock() {
            if let Err(e) = db.execute(
                "INSERT INTO events VALUES(?,?)",
                params![chrono::Local::now().to_rfc3339(), msg],
            ) {
                eprintln!("{e}")
            }
        }
    }
    pub fn history(&self) -> Res<Vec<String>> {
        let db = self.db.lock().map_err(error)?;
        let mut q = db
            .prepare("SELECT time || '  ' || message FROM events ORDER BY rowid DESC LIMIT 150")
            .map_err(error)?;
        let rows = q.query_map([], |row| row.get(0)).map_err(error)?;
        rows.collect::<Result<_, _>>().map_err(error)
    }
    pub fn preferences(
        &self,
        id: &str,
        value: Option<serde_json::Value>,
    ) -> Res<serde_json::Value> {
        let db = self.db.lock().map_err(error)?;
        if let Some(v) = value {
            db.execute(
                "INSERT OR REPLACE INTO settings VALUES(?,?)",
                params![id, v.to_string()],
            )
            .map_err(error)?;
            return Ok(v);
        }
        let json: String = db
            .query_row(
                "SELECT COALESCE((SELECT data FROM settings WHERE id=?),'{}')",
                [id],
                |r| r.get(0),
            )
            .map_err(error)?;
        serde_json::from_str(&json).map_err(error)
    }
    pub fn flag(&self, id: &str, key: &str, value: bool) -> Res<()> {
        let sql = match key {
            "root" => "UPDATE devices SET data=json_set(data,'$.root_enabled',json(?)) WHERE id=?",
            _ => "UPDATE devices SET data=json_set(data,'$.writable_system',json(?)) WHERE id=?",
        };
        self.db
            .lock()
            .map_err(error)?
            .execute(sql, params![value.to_string(), id])
            .map_err(error)?;
        Ok(())
    }
}
