use crate::platform;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub folder: PathBuf,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub anonymous: bool,
    pub writable: bool,
    pub active_mode: bool,
    pub keep_awake: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            folder: platform::public_folder(),
            port: 2121,
            user: "retro".into(),
            password: new_password(),
            anonymous: false,
            writable: false,
            active_mode: false,
            keep_awake: true,
        }
    }
}

/// Ten characters without look-alikes, all easy to type on an old keyboard.
pub fn new_password() -> String {
    const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bytes = [0u8; 10];
    getrandom::fill(&mut bytes).expect("the system random generator is unavailable");
    bytes.iter().map(|b| LETTERS[(b % 32) as usize] as char).collect()
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read(platform::settings_file())
            // The name this had before it ran on anything but a Mac.
            .or_else(|_| std::fs::read(platform::home().join("Library/Application Support/Mac FTP Server/settings.json")))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Readable by this user only, since it holds the FTP password.
    pub fn save(&self) -> std::io::Result<()> {
        let path = platform::settings_file();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let part = path.with_extension("part");
        let _ = std::fs::remove_file(&part);
        let mut f = platform::create_private(&part)?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        drop(f);
        std::fs::rename(part, path)
    }
}
