//! Turning pictures into TF2 sprays.
//!
//! TF2 refuses sprays over 512 KB, so the goal is the most detail that fits:
//! 1024x1020 when each pixel is either solid or empty, 724x724 when the
//! picture has soft see-through parts, and smaller again for animations, which
//! TF2 always plays at 5 frames a second.

use crate::picture::{self, Fit, Frame};
use crate::vtf::{self, Alpha};
use image::RgbaImage;
use std::path::{Path, PathBuf};

const LIMIT: usize = 512 * 1024;
const MAX_FRAMES: usize = 40;
const FRAME_MILLIS: u32 = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct Spray {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub modified: Option<std::time::SystemTime>,
}

pub fn folder(tf2: &Path) -> PathBuf {
    tf2.join("tf").join("materials").join("vgui").join("logos")
}

pub fn list(tf2: &Path) -> Vec<Spray> {
    let Ok(entries) = std::fs::read_dir(folder(tf2)) else { return vec![] };
    let mut out: Vec<Spray> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("vtf")))
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            Some(Spray {
                name: e.path().file_stem()?.to_string_lossy().into_owned(),
                path: e.path(),
                bytes: meta.len(),
                modified: meta.modified().ok(),
            })
        })
        .collect();
    // Newest first, so the one just added is at the top.
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Fixes sprays in TF2's folder that would show as the error texture.
/// Returns how many it fixed.
pub fn repair_all(tf2: &Path) -> usize {
    list(tf2)
        .into_iter()
        .filter(|spray| {
            if spray.bytes > LIMIT as u64 {
                return false;
            }
            let Ok(mut bytes) = std::fs::read(&spray.path) else { return false };
            if !vtf::repair(&mut bytes) || bytes.len() > LIMIT {
                return false;
            }
            // Written beside it first, so a failure can't leave half a spray.
            let tmp = spray.path.with_extension("tmp");
            let done = std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &spray.path)).is_ok();
            if !done {
                let _ = std::fs::remove_file(&tmp);
            }
            done
        })
        .count()
}

/// Picks one source frame for every 1/5 second. Long animations are thinned
/// out evenly so they still loop.
fn at_five_fps(frames: Vec<Frame>) -> Vec<RgbaImage> {
    if frames.len() < 2 {
        return frames.into_iter().map(|f| f.image).collect();
    }
    let total: u32 = frames.iter().map(|f| f.millis).sum();
    let count = (total.div_ceil(FRAME_MILLIS) as usize).clamp(1, MAX_FRAMES);
    let step = total as f32 / count as f32;
    let mut out = Vec::with_capacity(count);
    let (mut i, mut ends) = (0, frames[0].millis as f32);
    for n in 0..count {
        let t = (n as f32 + 0.5) * step;
        while t >= ends && i + 1 < frames.len() {
            i += 1;
            ends += frames[i].millis as f32;
        }
        out.push(frames[i].image.clone());
    }
    out
}

fn alpha_kind(frames: &[RgbaImage]) -> Alpha {
    let (mut clear, mut soft, mut all) = (0usize, 0usize, 0usize);
    for p in frames.iter().flat_map(|f| f.pixels()) {
        all += 1;
        match p[3] {
            250.. => {}
            0..=5 => clear += 1,
            _ => soft += 1,
        }
    }
    // The odd smoothed edge pixel isn't worth halving the detail for.
    if soft * 50 > all {
        Alpha::Smooth
    } else if clear + soft > 0 {
        Alpha::OneBit
    } else {
        Alpha::None
    }
}

fn has_animation(frames: &[RgbaImage]) -> bool {
    frames.len() > 1
}

pub fn make(frames: Vec<Frame>, fit: Fit) -> Vec<u8> {
    let frames = at_five_fps(frames);
    let long = frames.iter().map(|f| f.width().max(f.height())).max().unwrap_or(1);
    // Judge see-through parts on a quick small version.
    let probe: Vec<_> = frames.iter().take(8).map(|f| picture::fit(f, fit, 128, 128)).collect();
    let alpha = match alpha_kind(&probe) {
        // Shrinking blurs hard edges, so check the original before calling them soft.
        Alpha::Smooth if alpha_kind(&frames) != Alpha::Smooth => Alpha::OneBit,
        kind => kind,
    };
    let block = if alpha == Alpha::Smooth { 16 } else { 8 };
    let (w, h, mips) = if has_animation(&frames) {
        let blocks = (LIMIT - vtf::HEADER) / frames.len() / block;
        let side = (blocks.isqrt() as u32 * 4).min(512).min(long.next_multiple_of(4).max(64));
        (side, side, false)
    } else if long <= 512 {
        // Blowing a small picture up adds nothing. Mips keep it clean from afar.
        let side = long.next_power_of_two().clamp(128, 512);
        (side, side, true)
    } else if alpha == Alpha::Smooth {
        (724, 724, false)
    } else {
        (1024, 1020, false)
    };
    let fitted: Vec<_> = frames.iter().map(|f| picture::fit(f, fit, w, h)).collect();
    let out = vtf::encode(&fitted, alpha, mips);
    debug_assert!(out.len() <= LIMIT);
    out
}

/// The game only lists sprays with plain names reliably.
fn clean_name(stem: &str) -> String {
    let mut s: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .take(32)
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let s = s.trim_matches('_');
    if s.is_empty() { "spray".into() } else { s.into() }
}

fn material(name: &str, animated: bool) -> String {
    let proxy = if animated {
        "\n\t\"Proxies\"\n\t{\n\t\t\"AnimatedTexture\"\n\t\t{\n\t\t\t\"animatedtexturevar\" \"$basetexture\"\n\t\t\t\"animatedtextureframenumvar\" \"$frame\"\n\t\t\t\"animatedtextureframerate\" \"5\"\n\t\t}\n\t}"
    } else {
        ""
    };
    format!(
        "\"UnlitGeneric\"\n{{\n\t\"$basetexture\" \"vgui/logos/{name}\"\n\t\"$translucent\" \"1\"\n\t\"$vertexcolor\" \"1\"\n\t\"$vertexalpha\" \"1\"\n\t\"$no_fullbright\" \"1\"\n\t\"$ignorez\" \"1\"{proxy}\n}}\n"
    )
}

/// Converts a picture and puts it where TF2's spray menu looks. Returns the
/// spray's name in the game.
pub fn add(tf2: &Path, source: &Path, fit: Fit) -> Result<String, String> {
    let dir = folder(tf2);
    let mut head = [0u8; 4];
    let is_vtf = std::fs::File::open(source).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok()
        && vtf::is_vtf(&head);
    let bytes = if is_vtf {
        if source.parent().and_then(|p| p.canonicalize().ok()) == dir.canonicalize().ok() {
            return Err("It's already one of your sprays.".into());
        }
        let bytes = std::fs::read(source).map_err(|e| format!("Couldn't open it: {e}"))?;
        if bytes.len() > LIMIT {
            return Err("This .vtf is over TF2's 512 KB limit. Drop the original picture instead.".into());
        }
        let mut bytes = bytes;
        vtf::repair(&mut bytes);
        bytes
    } else {
        make(picture::load(source, 600)?, fit)
    };
    let animated = u16::from_le_bytes([bytes[24], bytes[25]]) > 1;

    let ui = dir.join("ui");
    let trouble = |e: std::io::Error| format!("Couldn't save to TF2's spray folder: {e}");
    std::fs::create_dir_all(&ui).map_err(trouble)?;
    let wanted = clean_name(&source.file_stem().unwrap_or_default().to_string_lossy());
    let name = {
        let taken = |n: &str| dir.join(format!("{n}.vtf")).exists() || dir.join(format!("{n}.vmt")).exists();
        if taken(&wanted) { (2..).map(|i| format!("{wanted}_{i}")).find(|n| !taken(n)).unwrap() } else { wanted }
    };
    let text = material(&name, animated);
    std::fs::write(dir.join(format!("{name}.vmt")), &text).map_err(trouble)?;
    std::fs::write(ui.join(format!("{name}.vmt")), &text).map_err(trouble)?;
    std::fs::write(dir.join(format!("{name}.vtf")), &bytes).map_err(trouble)?;
    Ok(name)
}

/// Sends a spray's files to the Recycle Bin.
pub fn remove(tf2: &Path, spray: &Path) -> Result<(), String> {
    let dir = folder(tf2);
    if spray.parent() != Some(&dir) {
        return Err("That isn't in TF2's spray folder.".into());
    }
    let vmt = spray.with_extension("vmt");
    let ui = dir.join("ui").join(vmt.file_name().unwrap_or_default());
    let files: Vec<_> = [spray.to_path_buf(), vmt, ui].into_iter().filter(|p| p.is_file()).collect();
    trash::delete_all(files).map_err(|_| "Couldn't move the spray to the Recycle Bin. Close TF2 and try again.".into())
}

pub fn thumbnail(path: &Path) -> Option<RgbaImage> {
    let img = vtf::decode(&std::fs::read(path).ok()?)?;
    Some(picture::resize(&img, 96, 96))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn one(img: RgbaImage) -> Vec<Frame> {
        vec![Frame { image: img, millis: 0 }]
    }
    fn dims(v: &[u8]) -> (u16, u16, u32) {
        (u16::from_le_bytes([v[16], v[17]]), u16::from_le_bytes([v[18], v[19]]), u32::from_le_bytes(v[52..56].try_into().unwrap()))
    }

    #[test]
    fn everything_fits_the_limit() {
        let solid = make(one(RgbaImage::from_pixel(1600, 900, Rgba([200, 60, 20, 255]))), Fit::Crop);
        assert_eq!((dims(&solid), solid.len()), ((1024, 1020, 13), 522_320));
        let padded = make(one(RgbaImage::from_pixel(1600, 900, Rgba([200, 60, 20, 255]))), Fit::Whole);
        assert_eq!(dims(&padded), (1024, 1020, 13));
        let soft = make(one(RgbaImage::from_fn(900, 900, |x, _| Rgba([9, 9, 9, (x / 4) as u8]))), Fit::Whole);
        assert_eq!((dims(&soft), soft.len()), ((724, 724, 15), 524_256));
        let small = make(one(RgbaImage::from_pixel(300, 300, Rgba([1, 2, 3, 255]))), Fit::Whole);
        assert_eq!(dims(&small), (512, 512, 13));
        for v in [solid, padded, soft, small] {
            assert!(v.len() <= LIMIT);
        }
    }

    #[test]
    fn animations() {
        let frame = |i: u8| Frame { image: RgbaImage::from_pixel(400, 400, Rgba([i * 8, 0, 0, 255])), millis: 50 };
        // 24 frames at 50 ms is 1.2 s, which is 6 frames at 5 fps.
        let v = make((0..24).map(frame).collect(), Fit::Whole);
        assert_eq!(u16::from_le_bytes([v[24], v[25]]), 6);
        let long = make((0..240).map(|i| Frame { millis: 100, ..frame((i % 30) as u8) }).collect(), Fit::Whole);
        assert_eq!(u16::from_le_bytes([long[24], long[25]]), 40);
        assert!(v.len() <= LIMIT && long.len() <= LIMIT);
    }

    #[test]
    fn installs_without_overwriting() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("My Cool Pic!.png");
        RgbaImage::from_pixel(64, 64, Rgba([1, 2, 3, 255])).save(&src).unwrap();
        assert_eq!(add(t.path(), &src, Fit::Whole).unwrap(), "my_cool_pic");
        assert_eq!(add(t.path(), &src, Fit::Whole).unwrap(), "my_cool_pic_2");
        let dir = folder(t.path());
        for f in ["my_cool_pic.vtf", "my_cool_pic.vmt", "ui/my_cool_pic.vmt"] {
            assert!(dir.join(f).is_file(), "{f}");
        }
        assert_eq!(list(t.path()).len(), 2);
        assert!(thumbnail(&dir.join("my_cool_pic.vtf")).is_some());
    }
}
