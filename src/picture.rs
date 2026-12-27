//! Loading pictures people drop in, and fitting them into a square.

use image::codecs::gif::GifDecoder;
use image::imageops::{self, FilterType};
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageReader, Rgba, RgbaImage};
use std::io::{BufReader, Cursor};
use std::path::Path;

pub const EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "bmp", "tga", "webp"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fit {
    /// Show all of it, with empty space at the sides.
    Whole,
    /// Fill the square and cut off what sticks out.
    Crop,
    Stretch,
}

pub struct Frame {
    pub image: RgbaImage,
    pub millis: u32,
}

const NOT_AN_IMAGE: &str = "It isn't a picture this app can read. Use PNG, JPG, GIF, BMP, TGA or WebP.";
const MAX_FILE: u64 = 100_000_000;

/// Loads a picture, and every frame of an animated GIF.
pub fn load(path: &Path, max_frames: usize) -> Result<Vec<Frame>, String> {
    let size = path.metadata().map_err(|e| format!("Couldn't open it: {e}"))?.len();
    if path.is_dir() || size > MAX_FILE {
        return Err(NOT_AN_IMAGE.into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't open it: {e}"))?;
    if bytes.starts_with(b"GIF8")
        && max_frames > 1
        && let Ok(decoder) = GifDecoder::new(Cursor::new(&bytes))
    {
        let frames: Vec<Frame> = decoder
            .into_frames()
            .take(max_frames)
            .map_while(Result::ok)
            .map(|f| {
                let (n, d) = f.delay().numer_denom_ms();
                let millis = n / d.max(1);
                // Browsers treat very short delays as 100 ms, and so do GIF makers.
                Frame { millis: if millis < 20 { 100 } else { millis }, image: f.into_buffer() }
            })
            .collect();
        if !frames.is_empty() {
            return Ok(frames);
        }
    }
    let mut reader = ImageReader::new(BufReader::new(Cursor::new(&bytes)));
    if let Ok(format) = image::ImageFormat::from_path(path) {
        reader.set_format(format); // TGA has no signature to detect
    }
    let reader = reader.with_guessed_format().map_err(|_| NOT_AN_IMAGE)?;
    let mut decoder = reader.into_decoder().map_err(|_| NOT_AN_IMAGE)?;
    // Phone photos are often stored sideways with a note to turn them.
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| NOT_AN_IMAGE)?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(vec![Frame { image: img.into_rgba8(), millis: 0 }])
}

/// Resizes without letting the hidden color of see-through pixels bleed into
/// the edges.
pub fn resize(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    if img.pixels().all(|p| p[3] == 255) {
        return imageops::resize(img, w, h, FilterType::Lanczos3);
    }
    let mut pre = image::Rgba32FImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y).0.map(|v| v as f32 / 255.0);
        Rgba([p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]])
    });
    pre = imageops::resize(&pre, w, h, FilterType::Triangle);
    RgbaImage::from_fn(w, h, |x, y| {
        let p = pre.get_pixel(x, y).0;
        let a = p[3].max(1e-6);
        Rgba([p[0] / a, p[1] / a, p[2] / a, p[3]].map(|v| (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8))
    })
}

/// Fits a picture into `w` x `h`, which is treated as square even if it isn't
/// quite (TF2 stretches it back). Empty space is transparent.
pub fn fit(img: &RgbaImage, fit: Fit, w: u32, h: u32) -> RgbaImage {
    let (iw, ih) = img.dimensions();
    match fit {
        Fit::Stretch => resize(img, w, h),
        Fit::Crop => {
            let side = iw.min(ih);
            let cut = imageops::crop_imm(img, (iw - side) / 2, (ih - side) / 2, side, side).to_image();
            resize(&cut, w, h)
        }
        Fit::Whole => {
            let long = iw.max(ih) as f32;
            let nw = ((iw as f32 / long * w as f32).round() as u32).clamp(1, w);
            let nh = ((ih as f32 / long * h as f32).round() as u32).clamp(1, h);
            let small = resize(img, nw, nh);
            if (nw, nh) == (w, h) {
                return small;
            }
            let mut out = RgbaImage::new(w, h);
            imageops::replace(&mut out, &small, ((w - nw) / 2) as i64, ((h - nh) / 2) as i64);
            out
        }
    }
}

/// Puts a solid color behind see-through pixels.
pub fn flatten(img: &mut RgbaImage, back: [u8; 3]) {
    for p in img.pixels_mut() {
        let a = p[3] as f32 / 255.0;
        for (c, b) in back.iter().enumerate() {
            p[c] = (p[c] as f32 * a + *b as f32 * (1.0 - a)).round() as u8;
        }
        p[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits() {
        let wide = RgbaImage::from_pixel(200, 100, Rgba([10, 20, 30, 255]));
        let whole = fit(&wide, Fit::Whole, 64, 64);
        assert_eq!(whole.get_pixel(32, 2)[3], 0);
        assert_eq!(whole.get_pixel(32, 32).0, [10, 20, 30, 255]);
        for f in [Fit::Crop, Fit::Stretch] {
            assert!(fit(&wide, f, 64, 64).pixels().all(|p| p.0 == [10, 20, 30, 255]));
        }
    }

    #[test]
    fn clear_pixels_do_not_stain_edges() {
        let img = RgbaImage::from_fn(8, 8, |x, _| if x < 4 { Rgba([255, 255, 255, 255]) } else { Rgba([0, 0, 0, 0]) });
        assert!(resize(&img, 6, 6).pixels().filter(|p| p[3] > 20).all(|p| p[0] > 250));
    }
}
