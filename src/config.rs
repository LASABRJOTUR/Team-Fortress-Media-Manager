//! The few things that can't be read back from the TF2 folder itself.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Keys are lowercase folder names, because Windows folder names ignore case.
#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The "Team Fortress 2" folder, if it was picked by hand.
    pub tf2_dir: Option<PathBuf>,
    /// Display names chosen by the user. The folder itself is never renamed,
    /// because many HUDs refer to their own folder name.
    pub names: BTreeMap<String, String>,
    /// Folders this app put in place, so they count as HUDs even when they
    /// have an unusual layout.
    pub managed: BTreeSet<String>,
    /// Folders in `tf/custom` the user said are not HUDs.
    pub ignored: BTreeSet<String>,
}

impl Config {
    fn path() -> Option<PathBuf> {
        Some(dirs::config_dir()?.join("Team Fortress Media Manager").join("config.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::path() else { return Ok(()) };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Write beside the real file first so a crash can't leave half a config.
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }
}
