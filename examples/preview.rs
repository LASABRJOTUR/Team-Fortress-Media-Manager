//! Renders every decal item to PNG: cargo run --example preview -- <TF2 folder> <picture> <out folder>
use std::path::Path;
use tfmm::{decal, model, picture, vpk};

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let (tf2, out) = (Path::new(&args[1]), Path::new(&args[3]));
    let files = vpk::GameFiles::open(tf2);
    let source = picture::load(Path::new(&args[2]), 1).expect("picture").remove(0).image;
    let mut prepared = picture::fit(&source, picture::Fit::Crop, decal::WORKING, decal::WORKING);
    picture::flatten(&mut prepared, [255; 3]);
    for item in decal::Item::ALL {
        let Some(m) = model::Model::load(&files, item.model()) else {
            println!("{}: model not found", item.name());
            continue;
        };
        let overlay = decal::overlay(tf2, &files, item);
        println!("{}: overlay {:?}", item.name(), overlay.as_ref().map(|o| &o.from_mod));
        for (tag, palette) in [("plain", None), ("tf2", Some(5))] {
            let skin = decal::in_game(&prepared, palette, decal::Match::Brightness, overlay.as_ref());
            for (side, yaw) in [("front", 0.0), ("turned", 0.7), ("back", std::f32::consts::PI)] {
                let view = model::View { yaw, pitch: 0.15, zoom: 1.0, shift: [0.0; 2] };
                let t = std::time::Instant::now();
                let img = model::render(&m, &skin, view, 440, 440);
                if side == "front" { println!("  {:?}", t.elapsed()); }
                img.save(out.join(format!("{item:?}_{tag}_{side}.png"))).unwrap();
            }
        }
    }
}
