//! Valve's texture format: just enough to show TF2's textures and write sprays.

use image::RgbaImage;
use texpresso::{Algorithm, Format, Params};

const DXT1: u32 = 13;
const DXT3: u32 = 14;
const DXT5: u32 = 15;
/// Read only. Source games show the error texture for files labelled this way,
/// so see-through pictures are written as `DXT1` with `ONE_BIT_FLAG` instead.
const DXT1_ONE_BIT_ALPHA: u32 = 20;
const ONE_BIT_FLAG: u32 = 0x1000;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn data_size(format: u32, w: usize, h: usize) -> Option<usize> {
    let blocks = w.div_ceil(4) * h.div_ceil(4);
    Some(match format {
        DXT1 | DXT1_ONE_BIT_ALPHA => blocks * 8,
        DXT3 | DXT5 => blocks * 16,
        0 | 1 | 11 | 12 | 16 => w * h * 4,
        2 | 3 => w * h * 3,
        4 | 17..=19 | 21 => w * h * 2,
        5 | 8 => w * h,
        _ => return None,
    })
}

pub fn is_vtf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"VTF\0")
}

/// Decodes the first frame at full size.
pub fn decode(b: &[u8]) -> Option<RgbaImage> {
    if !is_vtf(b) {
        return None;
    }
    let minor = u32_at(b, 8)?;
    let header = u32_at(b, 12)? as usize;
    let (w, h) = (u16_at(b, 16)? as usize, u16_at(b, 18)? as usize);
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return None;
    }
    let format = u32_at(b, 52)?;
    let size = data_size(format, w, h)?;
    // Mips are stored smallest first, so the full-size image is at the end:
    // the last `frames` images in the file, first frame first.
    let frames = u16_at(b, 24)?.max(1) as usize;
    let end = b.len();
    let start = if minor >= 3 {
        // Newer files can have other data after the image, so use the table.
        let count = u32_at(b, 68)? as usize;
        let image = (0..count.min(32)).find_map(|i| {
            let at = 80 + i * 8;
            (b.get(at..at + 3)? == [0x30, 0, 0]).then(|| u32_at(b, at + 4))?
        })? as usize;
        let mips = *b.get(56)? as usize;
        let mut skip = 0;
        for m in 1..mips {
            skip += data_size(format, (w >> m).max(1), (h >> m).max(1))? * frames;
        }
        image + skip
    } else {
        end.checked_sub(size * frames)?.max(header)
    };
    let data = b.get(start..start + size)?;
    let mut out = vec![0u8; w * h * 4];
    match format {
        DXT1 | DXT1_ONE_BIT_ALPHA => Format::Bc1.decompress(data, w, h, &mut out),
        DXT3 => Format::Bc2.decompress(data, w, h, &mut out),
        DXT5 => Format::Bc3.decompress(data, w, h, &mut out),
        _ => {
            let step = size / (w * h);
            for (px, d) in out.as_chunks_mut::<4>().0.iter_mut().zip(data.chunks_exact(step)) {
                px.copy_from_slice(&match format {
                    0 => [d[0], d[1], d[2], d[3]],
                    1 => [d[3], d[2], d[1], d[0]],
                    11 => [d[1], d[2], d[3], d[0]],
                    12 => [d[2], d[1], d[0], d[3]],
                    16 => [d[2], d[1], d[0], 255],
                    2 => [d[0], d[1], d[2], 255],
                    3 => [d[2], d[1], d[0], 255],
                    5 | 8 => [d[0], d[0], d[0], 255],
                    _ => return None,
                });
            }
        }
    }
    if format == DXT1 && u32_at(b, 20)? & ONE_BIT_FLAG == 0 {
        out.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
    }
    RgbaImage::from_raw(w as u32, h as u32, out)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Alpha {
    None,
    /// Each pixel is either there or not. Half the size of `Smooth`.
    OneBit,
    Smooth,
}

/// Bytes before the pixel data in the files we write.
pub const HEADER: usize = 80;

/// Fixes textures TF2 shows as the error texture: ones labelled in the format
/// it can't show, and ones earlier versions of this app wrote with no depth.
/// The pixels are untouched. Returns whether anything changed.
pub fn repair(bytes: &mut Vec<u8>) -> bool {
    if !is_vtf(bytes) || bytes.len() < HEADER {
        return false;
    }
    let mut changed = false;
    if u32_at(bytes, 52) == Some(DXT1_ONE_BIT_ALPHA) {
        let flags = u32_at(bytes, 20).unwrap_or(0) | ONE_BIT_FLAG;
        bytes[20..24].copy_from_slice(&flags.to_le_bytes());
        bytes[52..56].copy_from_slice(&DXT1.to_le_bytes());
        changed = true;
    }
    // Recognize the old header by everything this app put in it, so that
    // other people's textures are left alone.
    let ours = u32_at(bytes, 8) == Some(1)
        && u32_at(bytes, 12) == Some(64)
        && (0..3).all(|i| u32_at(bytes, 32 + i * 4) == Some(0.5f32.to_bits()))
        && u32_at(bytes, 57) == Some(u32::MAX)
        && bytes[61..64] == [0; 3];
    if ours {
        bytes[8] = 2;
        bytes[12] = HEADER as u8;
        bytes[63] = 1;
        bytes.splice(64..64, [0; HEADER - 64]);
        changed = true;
    }
    changed
}

/// Writes a texture. `frames` must all be the same size. `mips` is for
/// power-of-two images only.
pub fn encode(frames: &[RgbaImage], alpha: Alpha, mips: bool) -> Vec<u8> {
    const CLAMP: u32 = 0x4 | 0x8;
    const NO_MIP: u32 = 0x100;
    const NO_LOD: u32 = 0x200;
    let (w, h) = frames[0].dimensions();
    let levels = if mips { w.max(h).ilog2() + 1 } else { 1 };
    let (format, codec, flags) = match alpha {
        Alpha::None => (DXT1, Format::Bc1, 0),
        Alpha::OneBit => (DXT1, Format::Bc1, ONE_BIT_FLAG),
        Alpha::Smooth => (DXT5, Format::Bc3, 0x2000),
    };
    let flags = flags | CLAMP | NO_LOD | if mips { 0 } else { NO_MIP };

    let mut out = Vec::new();
    out.extend(b"VTF\0");
    // 7.2, the first version whose header says how deep the texture is. TF2
    // refuses one that leaves the depth at zero.
    for v in [7u32, 2, HEADER as u32] {
        out.extend(v.to_le_bytes());
    }
    out.extend((w as u16).to_le_bytes());
    out.extend((h as u16).to_le_bytes());
    out.extend(flags.to_le_bytes());
    out.extend((frames.len() as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes()); // first frame
    out.extend([0; 4]);
    for _ in 0..3 {
        out.extend(0.5f32.to_le_bytes()); // average color, unused here
    }
    out.extend([0; 4]);
    out.extend(1f32.to_le_bytes()); // bump scale
    out.extend(format.to_le_bytes());
    out.push(levels as u8);
    out.extend(u32::MAX.to_le_bytes()); // no low-res thumbnail
    out.extend([0, 0]); // thumbnail size
    out.extend(1u16.to_le_bytes()); // depth
    out.resize(HEADER, 0);

    let params = Params { algorithm: Algorithm::ClusterFit, weigh_colour_by_alpha: alpha != Alpha::None, ..Default::default() };
    for level in (0..levels).rev() {
        for frame in frames {
            let (mw, mh) = ((w >> level).max(1), (h >> level).max(1));
            let small;
            let img = if level == 0 {
                frame
            } else {
                small = image::imageops::resize(frame, mw, mh, image::imageops::FilterType::Triangle);
                &small
            };
            let at = out.len();
            out.resize(at + codec.compressed_size(mw as usize, mh as usize), 0);
            codec.compress(img, mw as usize, mh as usize, params, &mut out[at..]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let img = RgbaImage::from_fn(64, 64, |x, y| {
            image::Rgba([(x * 4) as u8, (y * 4) as u8, 90, if x < 32 { 255 } else { 0 }])
        });
        for (alpha, mips) in [(Alpha::None, false), (Alpha::OneBit, true), (Alpha::Smooth, true)] {
            let bytes = encode(&[img.clone(), img.clone()], alpha, mips);
            let back = decode(&bytes).unwrap();
            assert_eq!(back.dimensions(), (64, 64));
            let p = back.get_pixel(10, 40);
            assert!(p[0].abs_diff(40) < 12 && p[1].abs_diff(160) < 12, "{alpha:?} {p:?}");
            assert_eq!(back.get_pixel(50, 5)[3], if alpha == Alpha::None { 255 } else { 0 });
        }
    }

    #[test]
    fn textures_are_ones_tf2_will_load() {
        let img = RgbaImage::from_fn(16, 16, |x, _| image::Rgba([200, 0, 0, if x < 8 { 255 } else { 0 }]));
        let good = encode(&[img], Alpha::OneBit, false);
        assert_eq!((u32_at(&good, 52), u32_at(&good, 20).unwrap() & ONE_BIT_FLAG), (Some(DXT1), ONE_BIT_FLAG));
        assert_eq!((u32_at(&good, 8), u16_at(&good, 63)), (Some(2), Some(1)));

        // What version 1.0 wrote.
        let mut old = good.clone();
        old.drain(64..HEADER);
        old[8] = 1;
        old[12] = 64;
        old[63] = 0;
        old[52] = DXT1_ONE_BIT_ALPHA as u8;
        assert!(repair(&mut old));
        assert_eq!(old, good);
        assert!(!repair(&mut old));
    }

    #[test]
    fn garbage_is_refused() {
        assert!(decode(b"VTF\0junk").is_none());
        let mut b = encode(&[RgbaImage::new(16, 16)], Alpha::None, false);
        b.truncate(80);
        assert!(decode(&b).is_none());
    }
}
