//! Finding TF2 and telling whether it's running.

use std::path::{Path, PathBuf};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const GAME_DIR: &str = "steamapps/common/Team Fortress 2";

pub fn is_tf2_dir(dir: &Path) -> bool {
    dir.join("tf").join("gameinfo.txt").is_file()
}

/// Accepts the TF2 folder, anything just inside it (`tf`, `tf/custom`), or a
/// Steam library that contains it.
pub fn resolve_tf2_dir(picked: &Path) -> Option<PathBuf> {
    picked
        .ancestors()
        .take(4)
        .map(Path::to_path_buf)
        .chain([picked.join(GAME_DIR), picked.join("common/Team Fortress 2"), picked.join("Team Fortress 2")])
        .find(|d| is_tf2_dir(d))
        .map(tidy)
}

/// Rebuilds a path with the system's own slashes. Windows' Recycle Bin and
/// Explorer don't accept `C:\Steam\steamapps/common`.
fn tidy(path: PathBuf) -> PathBuf {
    path.components().collect()
}

pub fn find_tf2() -> Option<PathBuf> {
    steam_roots().iter().flat_map(|root| libraries(root)).map(|lib| lib.join(GAME_DIR)).find(|d| is_tf2_dir(d)).map(tidy)
}

fn libraries(steam: &Path) -> Vec<PathBuf> {
    let mut out = vec![steam.to_path_buf()];
    if let Ok(text) = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
        out.extend(library_paths(&text));
    }
    out
}

fn library_paths(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|line| {
            let mut parts = line.trim().split('"').filter(|s| !s.trim().is_empty());
            let key = parts.next()?;
            // Older Steam versions wrote  "1"  "D:\\Games"  instead of "path".
            if !(key.eq_ignore_ascii_case("path") || key.bytes().all(|b| b.is_ascii_digit())) {
                return None;
            }
            let value = parts.next()?.replace("\\\\", "\\");
            value.contains(['/', '\\']).then(|| PathBuf::from(value))
        })
        .collect()
}

#[cfg(windows)]
fn steam_roots() -> Vec<PathBuf> {
    use winreg::{RegKey, enums::*};
    let read = |hive, key: &str, value: &str| -> Option<PathBuf> {
        let v: String = RegKey::predef(hive).open_subkey(key).ok()?.get_value(value).ok()?;
        Some(PathBuf::from(v))
    };
    [
        read(HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath"),
        read(HKEY_LOCAL_MACHINE, "SOFTWARE\\WOW6432Node\\Valve\\Steam", "InstallPath"),
        Some(PathBuf::from("C:\\Program Files (x86)\\Steam")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(not(windows))]
fn steam_roots() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    [
        ".local/share/Steam",
        ".steam/steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        "Library/Application Support/Steam",
    ]
    .iter()
    .map(|p| home.join(p))
    .collect()
}

pub fn launch() -> std::io::Result<()> {
    open::that_detached("steam://rungameid/440")
}

/// Checks for the game process. TF2 only reads `tf/custom` while starting.
pub struct GameWatch(Option<System>);

impl Default for GameWatch {
    fn default() -> Self {
        Self(System::new().ok())
    }
}

impl GameWatch {
    pub fn is_running(&mut self, tf2: &Path) -> bool {
        let Some(system) = &mut self.0 else { return false };
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
        );
        let root = tf2.to_string_lossy().replace('/', "\\").to_lowercase();
        system.processes().values().any(|p| {
            let name = p.name().to_string_lossy().to_lowercase();
            match name.as_str() {
                "tf_win64.exe" | "tf.exe" | "tf_linux64" => true,
                // Other Source games use this name too, so check where it lives.
                "hl2.exe" | "hl2_linux" => p
                    .exe()
                    .is_some_and(|e| e.to_string_lossy().replace('/', "\\").to_lowercase().starts_with(&root)),
                _ => false,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_library_formats() {
        let new = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t\t\"label\"\t\t\"\"\n\t\t\"apps\"\n\t\t{\n\t\t\t\"440\"\t\t\"123\"\n\t\t}\n\t}\n}";
        assert_eq!(library_paths(new), [PathBuf::from("D:\\SteamLibrary")]);
        assert_eq!(library_paths("\t\"1\"\t\t\"E:\\\\Games\""), [PathBuf::from("E:\\Games")]);
    }

    #[test]
    fn accepts_nearby_folders() {
        let t = tempfile::tempdir().unwrap();
        let game = t.path().join(GAME_DIR);
        std::fs::create_dir_all(game.join("tf/custom")).unwrap();
        std::fs::write(game.join("tf/gameinfo.txt"), "").unwrap();
        for p in [t.path().to_path_buf(), game.clone(), game.join("tf"), game.join("tf/custom")] {
            assert_eq!(resolve_tf2_dir(&p).as_deref(), Some(game.as_path()));
        }
        assert_eq!(resolve_tf2_dir(&t.path().join("nope")), None);
        let found = resolve_tf2_dir(t.path()).unwrap();
        assert!(!cfg!(windows) || !found.to_string_lossy().contains('/'), "{found:?}");
    }
}
