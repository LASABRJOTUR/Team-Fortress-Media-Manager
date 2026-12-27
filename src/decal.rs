//! The four items TF2's Decal Tool works on, and the same picture processing
//! the game does when it's applied. The steps, palettes and numbers follow
//! Valve's published source (source-sdk-2013, `custom_texture_tool.cpp`).

use crate::picture::{self, Fit};
use crate::vpk::GameFiles;
use image::{Rgba, RgbaImage};
use std::path::{Path, PathBuf};

/// The size TF2 puts on the item.
pub const FINAL: u32 = 128;
/// The game works at twice that before shrinking, so saving at this size loses
/// nothing.
pub const WORKING: u32 = 256;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Item {
    Objector,
    PhotoBadge,
    ClanPride,
    Flair,
}

impl Item {
    pub const ALL: [Item; 4] = [Item::Objector, Item::PhotoBadge, Item::ClanPride, Item::Flair];

    pub fn name(self) -> &'static str {
        match self {
            Item::Objector => "Conscientious Objector",
            Item::PhotoBadge => "Photo Badge",
            Item::ClanPride => "Clan Pride",
            Item::Flair => "Flair!",
        }
    }

    /// Whether a picture can keep its own colors on it.
    pub fn takes_full_color(self) -> bool {
        layer_files(self).is_some()
    }

    /// Whether it's pinned to a character, rather than held.
    pub fn is_cosmetic(self) -> bool {
        self != Item::Objector
    }

    pub fn describe(self) -> &'static str {
        match self {
            Item::Objector => "Melee weapon: a protest sign",
            Item::PhotoBadge => "Cosmetic: an ID card on the chest",
            Item::ClanPride => "Cosmetic: a medal on the chest",
            Item::Flair => "Cosmetic: a set of pin buttons",
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            Item::Objector => "objector_decal.png",
            Item::PhotoBadge => "photo_badge_decal.png",
            Item::ClanPride => "clan_pride_decal.png",
            Item::Flair => "flair_decal.png",
        }
    }

    pub fn model(self) -> &'static str {
        match self {
            Item::Objector => "models/workshop/weapons/c_models/c_picket/c_picket",
            Item::PhotoBadge => "models/player/items/all_class/photo_badge",
            Item::ClanPride => "models/player/items/all_class/stampable_medal",
            Item::Flair => "models/player/items/all_class/flair_heavy",
        }
    }

    /// A layer the game adds on top of the picture.
    fn overlay(self) -> Option<&'static str> {
        match self {
            Item::Flair => Some("flair_template_guide.png"),
            _ => None,
        }
    }
}

pub struct Overlay {
    image: RgbaImage,
    /// The mod folder it came from, if a mod replaces the game's own.
    pub from_mod: Option<String>,
}

const OVERLAY_DIR: &str = "scripts/items/custom_texture_blend_layers";

pub fn overlay(tf2: &Path, files: &GameFiles, item: Item) -> Option<Overlay> {
    let name = item.overlay()?;
    let read = |bytes: &[u8]| {
        let img = image::load_from_memory(bytes).ok()?.into_rgba8();
        (img.dimensions() == (FINAL, FINAL)).then_some(img)
    };
    // Loose files in tf/custom win over the game's, in alphabetical order.
    let mut mods: Vec<_> = std::fs::read_dir(tf2.join("tf").join("custom")).into_iter().flatten().flatten().collect();
    mods.sort_by_key(|e| e.file_name().to_ascii_lowercase());
    for m in mods {
        // Our own picture isn't part of how the item normally looks.
        if m.file_name().eq_ignore_ascii_case(MOD) && has_our_layer(tf2, item) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(m.path().join(OVERLAY_DIR).join(name))
            && let Some(image) = read(&bytes)
        {
            return Some(Overlay { image, from_mod: Some(m.file_name().to_string_lossy().into_owned()) });
        }
    }
    let image = read(&files.read(&format!("{OVERLAY_DIR}/{name}"))?)?;
    Some(Overlay { image, from_mod: None })
}

/// The mod folder full color pictures go in.
pub const MOD: &str = "userstuff";

/// Only two items add a layer of their own after the Decal Tool has recolored
/// a picture: the file to replace, and the plain white picture to hand the
/// tool. That layer is the one way to get a picture's own colors onto an item.
fn layer_files(item: Item) -> Option<(&'static str, &'static str)> {
    match item {
        Item::Objector => Some(("paper_overlay.png", "pick_for_sign.png")),
        Item::Flair => Some(("flair_template_guide.png", "pick_for_flair.png")),
        _ => None,
    }
}

/// The lightest color of the Decal Tool's second set, which is what it makes
/// of plain white with that set chosen.
const WHITE: [u8; 3] = [254, 255, 228];

pub struct Layer {
    /// The picture to choose in the Decal Tool.
    pub pick: &'static str,
    pub folder: PathBuf,
    /// Another folder in `tf/custom` with its own copy, which TF2 reads first.
    pub beaten_by: Option<String>,
}

// One part at a time: the Recycle Bin rejects mixed slashes on Windows.
fn layer_dir(root: PathBuf) -> PathBuf {
    OVERLAY_DIR.split('/').fold(root, |p, part| p.join(part))
}

/// Makes `picture` the layer TF2 adds to `item`, so it keeps its colors. Any
/// picture already there goes to the Recycle Bin.
pub fn install_layer(tf2: &Path, item: Item, picture: &RgbaImage) -> Result<Layer, String> {
    let (name, pick) = layer_files(item).ok_or("TF2 always recolors this item.")?;
    let custom = tf2.join("tf").join("custom");
    let dir = layer_dir(custom.join(MOD));
    let failed = |e: &dyn std::fmt::Display| format!("Couldn't write the picture: {e}");
    std::fs::create_dir_all(&dir).map_err(|e| failed(&e))?;

    let mut layer = picture.clone();
    // The buttons' layer is multiplied over what the tool made of white, which
    // is slightly yellow. Make up for that here.
    if item == Item::Flair {
        for p in layer.pixels_mut() {
            for (c, white) in WHITE.iter().enumerate() {
                p[c] = (p[c] as f32 * 255.0 / *white as f32).round().min(255.0) as u8;
            }
        }
    }
    let white = RgbaImage::from_pixel(FINAL, FINAL, Rgba([255; 4]));
    for (name, image) in [(pick, &white), (name, &layer)] {
        // Write the new one first, so a failure can't leave neither.
        let mut new = tempfile::Builder::new().suffix(".tmp").tempfile_in(&dir).map_err(|e| failed(&e))?;
        image.write_to(&mut new, image::ImageFormat::Png).map_err(|e| failed(&e))?;
        let to = dir.join(name);
        if to.symlink_metadata().is_ok() {
            trash::delete(&to).map_err(|_| "Couldn't remove the picture that's there now. Close TF2 and try again.".to_string())?;
        }
        new.persist(&to).map_err(|e| failed(&e.error))?;
    }

    let mine = MOD.to_ascii_lowercase();
    let beaten_by = std::fs::read_dir(&custom)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| layer_dir(e.path()).join(name).is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.to_ascii_lowercase() < mine)
        .min_by_key(|name| name.to_ascii_lowercase());
    Ok(Layer { pick, folder: dir, beaten_by })
}

/// Every picture in TF2's folders that stands in for one of the decal layers,
/// whichever mod or person put it there, plus this app's white ones.
pub fn find_layers(tf2: &Path) -> Vec<PathBuf> {
    let game = tf2.join("tf");
    let mut roots = vec![game.clone()];
    roots.extend(std::fs::read_dir(game.join("custom")).into_iter().flatten().flatten().map(|e| e.path()));
    roots.sort();
    let names = [Item::Objector, Item::Flair].into_iter().filter_map(layer_files).flat_map(|(a, b)| [a, b]);
    let names: Vec<_> = names.collect();
    roots
        .into_iter()
        .flat_map(|root| {
            let dir = layer_dir(root);
            names.iter().map(move |n| dir.join(n))
        })
        .filter(|p| p.is_file())
        .collect()
}

/// Sends those pictures to the Recycle Bin. Returns how many went.
pub fn clear_layers(tf2: &Path, chosen: &[PathBuf]) -> Result<usize, String> {
    // Looked up again, so nothing else can be removed through this.
    let mut gone = 0;
    for file in find_layers(tf2).iter().filter(|f| chosen.contains(f)) {
        trash::delete(file).map_err(|_| {
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            format!("Removed {gone}, but couldn't remove {name}. Close TF2 and try again.")
        })?;
        gone += 1;
    }
    Ok(gone)
}

/// Whether this app put a full color picture in the way of `item`'s own layer.
fn has_our_layer(tf2: &Path, item: Item) -> bool {
    layer_files(item).is_some_and(|(_, pick)| layer_dir(tf2.join("tf").join("custom").join(MOD)).join(pick).is_file())
}

/// Takes a full color picture back out, so the item gets the Decal Tool's
/// colors again. Returns whether there was one.
pub fn remove_layer(tf2: &Path, item: Item) -> Result<bool, String> {
    let Some((name, pick)) = layer_files(item).filter(|_| has_our_layer(tf2, item)) else { return Ok(false) };
    let dir = layer_dir(tf2.join("tf").join("custom").join(MOD));
    for file in [name, pick].map(|f| dir.join(f)) {
        if file.is_file() {
            trash::delete(&file).map_err(|_| "Couldn't remove the full color picture. Close TF2 and try again.".to_string())?;
        }
    }
    Ok(true)
}

/// Which picture goes in each quarter of a Flair! sheet: top left, top right,
/// bottom left, bottom right.
pub type Order = [usize; 4];

/// The pictures in turn, going round again if there are fewer than four.
pub fn starting_order(pictures: usize) -> Order {
    std::array::from_fn(|i| i % pictures.max(1))
}

/// The picture file the Decal Tool should be given. `pictures` has one entry,
/// or up to four for Flair!, whose buttons each show one quarter of the image,
/// arranged by `order`.
pub fn prepare(pictures: &[RgbaImage], item: Item, fit: Fit, order: Order) -> RgbaImage {
    const PAPER: Rgb = [255, 255, 255];
    let mut out = if item == Item::Flair {
        let half = WORKING / 2;
        let mut sheet = RgbaImage::new(WORKING, WORKING);
        for i in 0..4u32 {
            let one = picture::fit(&pictures[order[i as usize] % pictures.len()], fit, half, half);
            image::imageops::replace(&mut sheet, &one, (i % 2 * half).into(), (i / 2 * half).into());
        }
        sheet
    } else {
        picture::fit(&pictures[0], fit, WORKING, WORKING)
    };
    // The Decal Tool ignores transparency and shows whatever color is hidden
    // underneath, so fill it in properly.
    picture::flatten(&mut out, PAPER);
    out
}

type Rgb = [u8; 3];

/// The color sets in the Decal Tool, in the same order.
pub const PALETTES: [&[Rgb]; 8] = [
    &[[54, 38, 0], [236, 236, 217]],
    &[[54, 38, 0], [137, 131, 116], [236, 236, 217], [254, 255, 228]],
    &[[186, 80, 34], [243, 231, 194]],
    &[[186, 80, 34], [217, 162, 121], [243, 231, 194], [255, 247, 220]],
    &[[101, 72, 54], [229, 150, 73]],
    &[[101, 72, 54], [161, 100, 47], [229, 150, 73], [255, 207, 154]],
    &[[88, 84, 80], [160, 84, 72], [216, 212, 192]],
    &[[54, 38, 0], [163, 110, 0], [215, 171, 2], [197, 192, 171]],
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Match {
    Brightness,
    Color,
}

fn lab(c: Rgb) -> [f32; 3] {
    let l = c.map(|v| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    });
    let x = l[0] * 0.4124 + l[1] * 0.3576 + l[2] * 0.1805;
    let y = l[0] * 0.2126 + l[1] * 0.7152 + l[2] * 0.0722;
    let z = l[0] * 0.0193 + l[1] * 0.1192 + l[2] * 0.9505;
    let f = |t: f32| {
        const D: f32 = 6.0 / 29.0;
        if t > D * D * D { t.cbrt() } else { t / (3.0 * D * D) + 4.0 / 29.0 }
    };
    let (fx, fy, fz) = (f(x / 0.9505), f(y), f(z / 1.089));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Where each color's brightness range ends, spread evenly as in the game.
fn stops(count: usize) -> Vec<i32> {
    (0..=count).map(|i| (i * 255 / count) as i32).collect()
}

/// Brightness to color, with a short blend where two colors meet.
fn gradient(colors: &[Rgb]) -> [Rgb; 256] {
    let stops = stops(colors.len());
    let mut points = Vec::new();
    for (i, &c) in colors.iter().enumerate() {
        let (mut l, mut r) = (stops[i], stops[i + 1]);
        let push = (r - l).min(8) / 2;
        if i > 0 {
            l += push;
        }
        if i + 1 < colors.len() {
            r -= push;
        }
        points.push((l, c));
        points.push((r, c));
    }
    std::array::from_fn(|v| {
        let v = v as i32;
        let right = points.iter().position(|p| p.0 > v).unwrap_or(points.len() - 1).max(1);
        let ((lv, lc), (rv, rc)) = (points[right - 1], points[right]);
        let t = if rv > lv { ((v - lv) as f32 / (rv - lv) as f32).clamp(0.0, 1.0) } else { 1.0 };
        std::array::from_fn(|i| (lc[i] as f32 + (rc[i] as f32 - lc[i] as f32) * t) as u8)
    })
}

/// The game's "Team Fortressize!" step.
fn recolor(img: &mut RgbaImage, colors: &[Rgb], how: Match) {
    match how {
        Match::Brightness => {
            let ramp = gradient(colors);
            for p in img.pixels_mut() {
                let l = lab([p[0], p[1], p[2]])[0];
                let c = ramp[(l * 2.55 + 0.5).clamp(0.0, 255.0) as usize];
                *p = Rgba([c[0], c[1], c[2], 255]);
            }
        }
        Match::Color => {
            let stops = stops(colors.len());
            let weight: Vec<f32> = stops.windows(2).map(|w| (w[1] - w[0]) as f32).collect();
            let total = weight.iter().sum::<f32>() * 1.05;
            let swatches: Vec<_> = colors.iter().map(|&c| lab(c)).collect();
            for p in img.pixels_mut() {
                let here = lab([p[0], p[1], p[2]]);
                let distance = |i: usize| {
                    let s = swatches[i];
                    let d: f32 = (0..3).map(|k| (here[k] - s[k]).powi(2)).sum();
                    d.sqrt() * (total - weight[i])
                };
                let best = (0..colors.len()).min_by(|&a, &b| distance(a).total_cmp(&distance(b))).unwrap_or(0);
                let c = colors[best];
                *p = Rgba([c[0], c[1], c[2], 255]);
            }
        }
    }
}

/// What ends up on the item. `prepared` is the picture we save; `palette`
/// is `None` for the untouched colors.
pub fn in_game(prepared: &RgbaImage, palette: Option<usize>, how: Match, overlay: Option<&Overlay>) -> RgbaImage {
    let mut img = picture::resize(prepared, WORKING, WORKING);
    if let Some(i) = palette {
        recolor(&mut img, PALETTES[i % PALETTES.len()], how);
    }
    let mut img = picture::resize(&img, FINAL, FINAL);
    if let Some(o) = overlay {
        for (p, s) in img.pixels_mut().zip(o.image.pixels()) {
            let a = s[3] as f32 / 255.0;
            for i in 0..3 {
                let (d, s) = (p[i] as f32, s[i] as f32);
                // The button guide is multiplied over the picture.
                p[i] = (d + (d * s / 255.0 - d) * a).round() as u8;
            }
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_maps_to_dark() {
        let img = RgbaImage::from_fn(256, 256, |x, _| if x < 128 { Rgba([5, 5, 5, 255]) } else { Rgba([250, 250, 250, 255]) });
        for how in [Match::Brightness, Match::Color] {
            for (i, colors) in PALETTES.iter().enumerate() {
                let out = in_game(&img, Some(i), how, None);
                assert_eq!(out.dimensions(), (128, 128));
                let p = out.get_pixel(10, 10);
                let p = [p[0], p[1], p[2]];
                // By color, near-black can be closer to a paler, grayer shade.
                assert!(if how == Match::Brightness { p == colors[0] } else { colors.contains(&p) }, "{how:?} palette {i}");
            }
        }
    }

    #[test]
    fn flair_gets_one_picture_per_button() {
        let c = |r| RgbaImage::from_pixel(50, 50, Rgba([r, 0, 0, 255]));
        let out = prepare(&[c(10), c(20), c(30), c(40)], Item::Flair, Fit::Crop, starting_order(4));
        let at = |x, y| out.get_pixel(x, y)[0];
        assert_eq!([at(60, 60), at(190, 60), at(60, 190), at(190, 190)], [10, 20, 30, 40]);
        let moved = prepare(&[c(10), c(20)], Item::Flair, Fit::Crop, [1, 1, 0, 1]);
        assert_eq!([(60, 60), (190, 60), (60, 190), (190, 190)].map(|(x, y)| moved.get_pixel(x, y)[0]), [20, 20, 10, 20]);
        let clear = prepare(&[RgbaImage::new(10, 10)], Item::PhotoBadge, Fit::Crop, [0; 4]);
        assert_eq!(clear.get_pixel(5, 5).0, [255; 4]);
    }

    #[test]
    fn finds_decal_pictures_in_every_folder() {
        let tf2 = tempfile::tempdir().unwrap();
        let custom = tf2.path().join("tf").join("custom");
        let put = |folder: &str, name: &str| {
            let dir = layer_dir(custom.join(folder));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name), "x").unwrap();
            dir.join(name)
        };
        let ours = [put("userstuff", "paper_overlay.png"), put("userstuff", "pick_for_flair.png")];
        let theirs = put("some_mod", "flair_template_guide.png");
        put("some_mod", "keep_me.png");
        let found = find_layers(tf2.path());
        assert_eq!(found.len(), 3);
        assert!(ours.iter().chain([&theirs]).all(|p| found.contains(p)));
    }

    #[test]
    fn full_color_goes_in_and_comes_out() {
        let tf2 = tempfile::tempdir().unwrap();
        let dir = layer_dir(tf2.path().join("tf").join("custom").join(MOD));
        let art = RgbaImage::from_pixel(FINAL, FINAL, Rgba([30, 120, 220, 255]));
        for item in [Item::Objector, Item::Flair] {
            let (name, pick) = layer_files(item).unwrap();
            // Twice, to replace what's there.
            install_layer(tf2.path(), item, &art).unwrap();
            assert_eq!(install_layer(tf2.path(), item, &art).unwrap().pick, pick);
            let read = |f| image::open(dir.join(f)).unwrap().into_rgba8();
            // What TF2 makes of it: the white picture in the second colors,
            // with the layer added.
            let white = in_game(&read(pick), Some(1), Match::Brightness, None);
            let got = if item == Item::Flair {
                let layer = Overlay { image: read(name), from_mod: None };
                in_game(&read(pick), Some(1), Match::Brightness, Some(&layer))
            } else {
                assert_eq!(white.get_pixel(5, 5).0[..3], WHITE);
                read(name)
            };
            assert!(got.get_pixel(5, 5).0.iter().zip([30, 120, 220, 255]).all(|(a, b)| a.abs_diff(b) <= 1));
            assert!(remove_layer(tf2.path(), item).unwrap());
            assert!(!dir.join(name).exists() && !remove_layer(tf2.path(), item).unwrap());
        }
        assert!(install_layer(tf2.path(), Item::PhotoBadge, &art).is_err());
    }

    #[test]
    fn gradient_covers_every_color() {
        for colors in PALETTES {
            let g = gradient(colors);
            assert_eq!((g[0], g[255]), (colors[0], colors[colors.len() - 1]));
            assert!(colors.iter().all(|c| g.contains(c)));
        }
    }
}
