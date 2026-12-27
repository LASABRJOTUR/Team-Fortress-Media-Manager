//! The HUD list itself. HUDs that are off live in `Team Fortress 2/HUD Library`
//! and the one that is on lives in `tf/custom`, so switching is just a folder
//! rename, and any edits made to a HUD stay with it.

use crate::archive;
use crate::config::Config;
use crate::detect;
use crate::files::{self, copy_dir, free_name, has_entry, move_dir};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

const STORE: &str = "HUD Library";
const STAGING: &str = ".incoming-";

#[derive(Debug, Clone, PartialEq)]
pub struct Hud {
    pub path: PathBuf,
    pub folder: String,
    pub name: String,
    pub active: bool,
    pub problem: Option<&'static str>,
    /// Found in `tf/custom` rather than put there by this app.
    pub found: bool,
}

/// A HUD that has been unpacked but not added to the list yet.
#[derive(Debug, Clone)]
pub struct Staged {
    dir: PathBuf,
    pub folder: String,
    /// Deletes the temporary files once nothing refers to them.
    _temp: Arc<TempDir>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OnConflict {
    Replace,
    KeepBoth,
}

pub struct Library {
    pub custom: PathBuf,
    pub store: PathBuf,
}

pub fn key(folder: &str) -> String {
    folder.to_lowercase()
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

/// Turns a failed move into advice someone can act on.
fn explain(e: &io::Error, what: &str) -> String {
    if files::is_locked(e) {
        format!("{what} is in use. Close TF2 and any windows open in that folder, then try again.")
    } else {
        format!("Couldn't move {what}: {e}")
    }
}

impl Library {
    pub fn new(tf2: &Path) -> Self {
        Self { custom: tf2.join("tf").join("custom"), store: tf2.join(STORE) }
    }

    pub fn prepare(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.custom)?;
        std::fs::create_dir_all(&self.store)?;
        // Left over if the app was closed while adding a HUD.
        for dir in subfolders(&self.store) {
            if file_name(&dir).starts_with(STAGING) {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        Ok(())
    }

    /// Always read from disk, so changes made in Explorer show up too.
    pub fn scan(&self, config: &Config) -> Vec<Hud> {
        let make = |path: PathBuf, active| {
            let folder = file_name(&path);
            let name = config.names.get(&key(&folder)).cloned().unwrap_or_else(|| folder.clone());
            let found = active && !config.managed.contains(&key(&folder));
            Hud { problem: detect::problem(&path), path, folder, name, active, found }
        };
        let on = subfolders(&self.custom).into_iter().filter(|p| {
            let k = key(&file_name(p));
            k != "workshop"
                && !config.ignored.contains(&k)
                && (config.managed.contains(&k) || detect::is_full_hud(p))
        });
        let off = subfolders(&self.store).into_iter().filter(|p| !file_name(p).starts_with('.'));
        let mut huds: Vec<_> =
            on.map(|p| make(p, true)).chain(off.map(|p| make(p, false))).collect();
        huds.sort_by_cached_key(|h| (h.name.to_lowercase(), h.path.clone()));
        huds
    }

    /// Turns `target` on and every other HUD off. `None` means the default TF2
    /// HUD. If any step fails, the earlier ones are undone.
    pub fn switch(&self, target: Option<&Path>, config: &mut Config) -> Result<(), String> {
        let huds = self.scan(config);
        let target = match target {
            Some(path) => {
                Some(huds.iter().find(|h| h.path == path).ok_or("That HUD's folder is gone.")?)
            }
            None => None,
        };
        if let Some(t) = target.filter(|t| !t.active) {
            // Something that isn't in the list can still hold this name.
            let holder = has_entry(&self.custom, &t.folder);
            if holder.is_some_and(|p| !huds.iter().any(|h| h.path == p)) {
                return Err(format!(
                    "The custom folder already has something else called {}. Move or rename it first.",
                    t.folder
                ));
            }
        }
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut step = |from: &Path, to: PathBuf, what: &str| -> Result<(), String> {
            match move_dir(from, &to) {
                Ok(()) => {
                    done.push((from.to_path_buf(), to));
                    Ok(())
                }
                Err(e) => {
                    for (from, to) in done.drain(..).rev() {
                        let _ = move_dir(&to, &from);
                    }
                    Err(explain(&e, what))
                }
            }
        };
        for hud in huds.iter().filter(|h| h.active && target.is_none_or(|t| t.path != h.path)) {
            step(&hud.path, self.store.join(free_name(&hud.folder, &[&self.store])), &hud.name)?;
        }
        if let Some(t) = target.filter(|t| !t.active) {
            step(&t.path, self.custom.join(&t.folder), &t.name)?;
            config.managed.insert(key(&t.folder));
            config.ignored.remove(&key(&t.folder));
        }
        Ok(())
    }

    /// Unpacks or copies whatever was dropped and finds the HUDs in it.
    pub fn stage(&self, source: &Path) -> Result<Vec<Staged>, String> {
        let trouble = |e: io::Error| format!("Couldn't copy it: {e}");
        // Windows can hand us differently spelled paths for the same place.
        let real = source.canonicalize().map_err(trouble)?;
        for ours in [&self.custom, &self.store] {
            if ours.canonicalize().is_ok_and(|ours| real.starts_with(&ours) || ours.starts_with(&real)) {
                return Err("It's already in your TF2 folder, so there's nothing to add.".into());
            }
        }
        let temp = tempfile::Builder::new().prefix(STAGING).tempdir_in(&self.store).map_err(trouble)?;
        let temp = Arc::new(temp);
        let is_dir = source.is_dir();
        let (root, fallback) = if is_dir {
            (source.to_path_buf(), file_name(source))
        } else {
            let root = temp.path().join("unpacked");
            archive::extract(source, &root)?;
            files::remove_links(&root);
            (root, source.file_stem().unwrap_or_default().to_string_lossy().into_owned())
        };
        let found = detect::find_huds(&root);
        if found.is_empty() {
            return Err("No HUD found inside. A HUD has a resource or scripts folder in it.".into());
        }
        let mut staged = Vec::new();
        for (i, hud) in found.iter().enumerate() {
            let folder = detect::folder_name(hud, hud == &root, &fallback);
            let dir = if is_dir {
                let copy = temp.path().join(format!("copy-{i}"));
                copy_dir(hud, &copy).map_err(trouble)?;
                copy
            } else {
                hud.clone()
            };
            staged.push(Staged { dir, folder, _temp: temp.clone() });
        }
        Ok(staged)
    }

    fn existing(&self, folder: &str) -> Option<PathBuf> {
        has_entry(&self.store, folder).or_else(|| has_entry(&self.custom, folder))
    }

    pub fn conflicts(&self, staged: &Staged) -> bool {
        self.existing(&staged.folder).is_some()
    }

    /// Puts a staged HUD in the list, switched off (or on, if it replaces the
    /// one that's on). Returns the folder name it ended up with.
    pub fn add(&self, staged: &Staged, how: OnConflict) -> Result<String, String> {
        let old = self.existing(&staged.folder);
        let (Some(old), OnConflict::Replace) = (old, how) else {
            let folder = free_name(&staged.folder, &[&self.store, &self.custom]);
            move_dir(&staged.dir, &self.store.join(&folder)).map_err(|e| explain(&e, &folder))?;
            return Ok(folder);
        };
        // Step the old copy aside, put the new one in, then recycle the old one.
        let aside_name = free_name(&format!("{}-old", staged.folder), &[&self.store, &self.custom]);
        let aside = self.store.join(aside_name);
        move_dir(&old, &aside).map_err(|e| explain(&e, &staged.folder))?;
        let place = old.with_file_name(&staged.folder);
        if let Err(e) = move_dir(&staged.dir, &place) {
            let _ = move_dir(&aside, &old);
            return Err(explain(&e, &staged.folder));
        }
        // If recycling fails the old copy just stays in the list as "-old".
        let _ = trash::delete(&aside);
        Ok(staged.folder.clone())
    }

    /// Sends a HUD to the Recycle Bin.
    pub fn remove(&self, path: &Path) -> Result<(), String> {
        if path.parent() != Some(&self.custom) && path.parent() != Some(&self.store) {
            return Err("That folder isn't in the HUD list.".into());
        }
        trash::delete(path).map_err(|_| {
            "Couldn't move it to the Recycle Bin. Close TF2 and any windows open in that folder, then try again."
                .into()
        })
    }
}
