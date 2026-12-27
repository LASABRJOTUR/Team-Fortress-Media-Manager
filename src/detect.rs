//! Working out what is a HUD, where it starts, and what its folder must be called.

use crate::files::walk;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Finds `rel` under `dir`, ignoring case (HUD authors aren't consistent, and
/// Windows doesn't care).
pub fn find_ci(dir: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = dir.to_path_buf();
    for part in rel.split('/') {
        let exact = cur.join(part);
        cur = if exact.exists() {
            exact
        } else {
            std::fs::read_dir(&cur)
                .ok()?
                .flatten()
                .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(part))?
                .path()
        };
    }
    Some(cur)
}

/// A full HUD: it replaces the HUD layout or the HUD's fonts and colors.
/// Hitsounds, crosshair packs, model mods and so on don't have these.
pub fn is_full_hud(dir: &Path) -> bool {
    find_ci(dir, "scripts/hudlayout.res").is_some()
        || find_ci(dir, "resource/clientscheme.res").is_some()
}

/// Anything that could plausibly be a HUD. Only used for things the user
/// dropped on the window, where they've already told us it is one.
fn could_be_hud(dir: &Path) -> bool {
    is_full_hud(dir)
        || find_ci(dir, "resource/ui").is_some_and(|p| p.is_dir())
        || info_vdf(dir).is_some_and(|i| i.ui_version.is_some())
}

/// Finds HUD folders inside `root`, which may be the HUD itself, a wrapper
/// folder around it, or a pack of several.
pub fn find_huds(root: &Path) -> Vec<PathBuf> {
    let mut level = vec![root.to_path_buf()];
    let mut partial = Vec::new();
    for _ in 0..6 {
        let full: Vec<_> = level.iter().filter(|d| is_full_hud(d)).cloned().collect();
        if !full.is_empty() {
            return full;
        }
        // Remember the shallowest partial match, but keep looking: an "extras"
        // folder can sit higher up than the real HUD.
        if partial.is_empty() {
            partial = level.iter().filter(|d| could_be_hud(d)).cloned().collect();
        }
        let mut next = Vec::new();
        for dir in &level {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            for e in entries.flatten() {
                let name = e.file_name();
                if e.file_type().is_ok_and(|t| t.is_dir()) && name != ".git" && name != "__MACOSX" {
                    next.push(e.path());
                }
            }
        }
        if next.is_empty() {
            break;
        }
        next.sort();
        level = next;
    }
    partial
}

#[derive(Debug, Default, PartialEq)]
pub struct InfoVdf {
    pub name: Option<String>,
    pub ui_version: Option<u32>,
}

pub fn info_vdf(dir: &Path) -> Option<InfoVdf> {
    let bytes = std::fs::read(find_ci(dir, "info.vdf")?).ok()?;
    Some(parse_info(&String::from_utf8_lossy(&bytes)))
}

fn parse_info(text: &str) -> InfoVdf {
    let mut tokens = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let mut rest = line.trim_start();
        while !rest.is_empty() && !rest.starts_with("//") {
            let (token, after) = if let Some(quoted) = rest.strip_prefix('"') {
                quoted.split_once('"').unwrap_or((quoted, ""))
            } else if rest.starts_with(['{', '}']) {
                rest.split_at(1)
            } else {
                let end = rest
                    .find(|c: char| c.is_whitespace() || "{}\"".contains(c))
                    .unwrap_or(rest.len());
                rest.split_at(end)
            };
            tokens.push(token);
            rest = after.trim_start();
        }
    }
    InfoVdf {
        name: tokens
            .first()
            .filter(|t| !t.is_empty() && **t != "{")
            .map(|t| t.to_string()),
        ui_version: tokens
            .windows(2)
            .find(|w| w[0].eq_ignore_ascii_case("ui_version"))
            .and_then(|w| w[1].trim().parse().ok()),
    }
}

/// TF2 ignores the interface files of a HUD without `ui_version 3`.
pub const UI_VERSION: u32 = 3;

pub fn problem(dir: &Path) -> Option<&'static str> {
    match info_vdf(dir) {
        None => Some("No info.vdf file, so TF2 may not load this HUD."),
        Some(i) if i.ui_version.is_none_or(|v| v < UI_VERSION) => {
            Some("Made for an older TF2, so it may not load.")
        }
        _ => None,
    }
}

/// Picks the folder name a HUD should have inside `tf/custom`.
///
/// Plenty of HUDs hard-code paths such as `../../custom/flawhud/resource/...`
/// in their config files, so a GitHub download called `flawhud-master` loads
/// but its customization menu silently does nothing. If the HUD refers to
/// itself by name, that name wins. `fallback` is the archive's name, used when
/// the HUD's files sit loose at the top of the archive.
pub fn folder_name(hud: &Path, is_archive_root: bool, fallback: &str) -> String {
    const GENERIC: [&str; 8] = ["tf", "custom", "hud", "huds", "src", "files", "main", "master"];
    let own = hud.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let raw = if is_archive_root || GENERIC.contains(&own.to_lowercase().as_str()) {
        fallback
    } else {
        &own
    };
    let cleaned = strip_branch(raw);

    let refs = self_references(hud);
    let info_name = info_vdf(hud).and_then(|i| i.name).unwrap_or_default();
    let own_key = squash(cleaned);
    let info_key = squash(&info_name);
    // A reference that matches the download's name or the HUD's declared name
    // is certain. Otherwise accept it only if it clearly dominates.
    let matching = refs.iter().find(|(name, _)| {
        let key = squash(name);
        key == squash(raw) || key == own_key || key == info_key
            || (key.len() >= 4 && own_key.starts_with(&key))
    });
    let total: usize = refs.iter().map(|r| r.1).sum();
    let chosen = matching.or_else(|| refs.first().filter(|r| r.1 >= 5 && r.1 * 10 >= total * 8));
    sanitize(chosen.map_or(cleaned, |r| &r.0))
}

/// Counts `custom/<name>/` in the HUD's config and layout files, most used first.
fn self_references(hud: &Path) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, (String, usize)> = HashMap::new();
    walk(hud, &mut |path, meta| {
        let relevant = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("cfg") || e.eq_ignore_ascii_case("res"));
        if !relevant || meta.len() > 2_000_000 {
            return;
        }
        let Ok(bytes) = std::fs::read(path) else { return };
        for name in custom_paths(&String::from_utf8_lossy(&bytes)) {
            counts.entry(name.to_lowercase()).or_insert_with(|| (name.to_string(), 0)).1 += 1;
        }
    });
    let mut list: Vec<_> = counts.into_values().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

fn custom_paths(text: &str) -> Vec<&str> {
    const NOT_NAMES: [&str; 6] = ["resource", "scripts", "materials", "sound", "cfg", "workshop"];
    let is_sep = |c: char| c == '/' || c == '\\';
    // ASCII lowercasing keeps byte offsets lined up with `text`.
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    for (at, word) in lower.match_indices("custom") {
        // "customizations/..." and "#custom/..." are not tf/custom.
        if !lower[..at].ends_with(is_sep) && !lower[..at].ends_with([' ', '"', '\t']) {
            continue;
        }
        let after = &text[at + word.len()..];
        let rest = after.trim_start_matches(is_sep);
        if rest.len() == after.len() {
            continue;
        }
        let Some(end) = rest.find(|c: char| is_sep(c) || c == '"' || c.is_whitespace()) else { continue };
        let name = &rest[..end];
        let plain = !name.is_empty()
            && !name.starts_with(['#', '_', '.', '<', '%'])
            && !NOT_NAMES.contains(&name.to_ascii_lowercase().as_str());
        if plain && rest[end..].starts_with(is_sep) {
            out.push(name);
        }
    }
    out
}

/// Drops the branch name GitHub adds to downloads.
fn strip_branch(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for suffix in ["-master", "-main", "-head"] {
        if lower.ends_with(suffix) && name.len() > suffix.len() {
            return &name[..name.len() - suffix.len()];
        }
    }
    name
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Makes a string safe as a Windows folder name.
pub fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    match cleaned {
        "" => "hud".into(),
        // tf/custom/workshop belongs to the game.
        _ if reserved || cleaned.eq_ignore_ascii_case("workshop") => format!("{cleaned}_hud"),
        _ => cleaned.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_vdf_styles_seen_in_real_huds() {
        let v = |t: &str| parse_info(t);
        assert_eq!(v("7hud\n{\n\t\"ui_version\"\t\"3\"\n}"), InfoVdf { name: Some("7hud".into()), ui_version: Some(3) });
        assert_eq!(v("\"m0rehud\" {\"ui_version\"\t\"3\"}").ui_version, Some(3));
        assert_eq!(v("\"FRAGMENT\"\r\n{\r\n \"UI_VERSION\" \"3\"\r\n}").ui_version, Some(3));
        assert_eq!(v("// \"x\"\n\"old\"{ ui_version 1 }"), InfoVdf { name: Some("old".into()), ui_version: Some(1) });
        assert_eq!(v(""), InfoVdf::default());
    }

    #[test]
    fn reads_self_references() {
        let t = r#"echo #base ../../custom/flawhud/resource/ui/x.res; "..\custom\abc\cfg" custom/resource/y  #customization/_enabled/custom/#z/a customizations/q/r "#;
        assert_eq!(custom_paths(t), ["flawhud", "abc"]);
    }

    #[test]
    fn names() {
        assert_eq!(strip_branch("budhud-master"), "budhud");
        assert_eq!(strip_branch("my-main-hud"), "my-main-hud");
        assert_eq!(sanitize("../evil"), "_evil");
        assert_eq!(sanitize("CON"), "CON_hud");
        assert_eq!(sanitize("..."), "hud");
        assert_eq!(sanitize("a:b"), "a_b");
    }
}
