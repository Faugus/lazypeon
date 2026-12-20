use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub struct Paths {
    pub config: PathBuf,
}

impl Paths {
    pub fn resolve(given: Option<PathBuf>) -> Paths {
        let config = given
            .or_else(|| std::env::var_os("LAZYPEON_CONFIG_PATH").map(PathBuf::from))
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| {
                std::env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .unwrap_or_else(|| home().join(".config"))
                    .join("lazypeon")
            });
        Paths { config }
    }

    pub fn installed(&self) -> PathBuf {
        self.config.join("installed.json")
    }

    pub fn launch(&self) -> PathBuf {
        self.config.join("launch")
    }
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Installed {
    pub product: String,
    pub title: String,
    pub install_path: PathBuf,
    pub version: String,
    pub region: String,
    pub locale: String,
    #[serde(default)]
    pub executable: Option<PathBuf>,
    #[serde(default)]
    pub launch_arguments: Vec<String>,
    #[serde(default)]
    pub sso_arguments: Vec<String>,
}

pub fn load_installed(paths: &Paths) -> BTreeMap<String, Installed> {
    fs::read(paths.installed())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_installed(paths: &Paths, installed: &BTreeMap<String, Installed>) -> io::Result<()> {
    let text = serde_json::to_vec_pretty(installed).map_err(io::Error::other)?;
    write_atomic(&paths.installed(), &text)
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("file");
    let temp = dir.join(format!(".{name}.{}", std::process::id()));
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}
