use serde::{Deserialize, Serialize};

use std::fs;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Config {
    pub sdk_path: Option<String>,
    pub devices_dir: String,
    pub api_server_port: u16,
    pub default_headless: bool,
    pub auto_start_api: bool,
    pub default_api_level: u8,
    pub default_abi: String,
    pub default_tag: String,
    #[serde(default)]
    pub api_token: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sdk_path: None,
            devices_dir: "devices".to_string(),
            api_server_port: 8080,
            default_headless: false,
            auto_start_api: false,
            default_api_level: 34,
            default_abi: native_abi().into(),
            default_tag: "google_apis".to_string(),
            api_token: String::new(),
        }
    }
}

/// Generate a random 64-char hex token for REST API authentication.
fn generate_token() -> String {
    use rand::Rng;
    let bytes: [u8; 32] = rand::thread_rng().gen();
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

pub fn native_abi() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64-v8a"
    } else {
        "x86_64"
    }
}
pub fn load(path: &std::path::Path) -> Result<Config, String> {
    use crate::device::error;
    let mut cfg: Config = if path.try_exists().map_err(error)? {
        serde_json::from_slice(&fs::read(path).map_err(error)?).map_err(error)?
    } else {
        Config::default()
    };
    if cfg.api_token.is_empty() {
        cfg.api_token = generate_token();
        save(path, &cfg)?
    }
    Ok(cfg)
}
pub fn save(path: &std::path::Path, cfg: &Config) -> Result<(), String> {
    crate::device::atomic(
        path,
        &serde_json::to_vec_pretty(cfg).map_err(crate::device::error)?,
    )
}
