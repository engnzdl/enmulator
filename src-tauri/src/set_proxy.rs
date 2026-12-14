use crate::device::{atomic, error, Res};
use std::{collections::HashMap, path::PathBuf, sync::Mutex};
pub struct ProxyStore {
    proxies: Mutex<HashMap<String, ProxyConfig>>,
    path: PathBuf,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProxyConfig {
    pub host: String,
    pub port: u16,
    pub enabled: bool,
}
impl ProxyStore {
    pub fn new(path: PathBuf) -> Res<Self> {
        let proxies = if path.try_exists().map_err(error)? {
            serde_json::from_slice(&std::fs::read(&path).map_err(error)?).map_err(error)?
        } else {
            HashMap::new()
        };
        Ok(Self {
            path,
            proxies: Mutex::new(proxies),
        })
    }
    pub fn get(&self, id: &str) -> Option<ProxyConfig> {
        self.proxies.lock().ok()?.get(id).cloned()
    }
    pub fn save(&self, id: &str, value: Option<ProxyConfig>) -> Res<()> {
        let mut guard = self.proxies.lock().map_err(error)?;
        let mut data = guard.clone();
        if let Some(v) = value {
            data.insert(id.into(), v);
        } else if data.remove(id).is_none() {
            return Ok(());
        }
        atomic(
            &self.path,
            &serde_json::to_vec_pretty(&data).map_err(error)?,
        )?;
        *guard = data;
        Ok(())
    }
}
