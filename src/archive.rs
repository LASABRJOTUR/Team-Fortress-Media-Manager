//! Unpacking downloads. Archives come from strangers, so nothing in one may be
//! written outside the folder we picked, and sizes are capped.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_FILES: usize = 100_000;

pub const EXTENSIONS: [&str; 3] = ["zip", "7z", "rar"];

pub fn extract(archive: &Path, dest: &Path) -> Result<(), String> {
    let mut magic = [0u8; 8];
    let read = File::open(archive)
        .and_then(|mut f| f.read(&mut magic))
        .map_err(|e| format!("Couldn't open the file: {e}"))?;
    std::fs::create_dir_all(dest).map_err(|e| format!("Couldn't unpack: {e}"))?;
    // Go by content, since downloads are often misnamed.
    match &magic[..read] {
        m if m.starts_with(b"PK") => zip(archive, dest),
        m if m.starts_with(b"7z\xBC\xAF\x27\x1C") => seven_zip(archive, dest),
        m if m.starts_with(b"Rar!\x1A\x07") => rar(archive, dest),
        _ => Err("It isn't a HUD folder, .zip, .7z or .rar file.".into()),
    }
}

/// Where an entry may be written, or `None` if it tries to escape.
fn safe_path(dest: &Path, name: &str) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    let mut out = dest.to_path_buf();
    for part in Path::new(&name).components() {
        match part {
            Component::Normal(p) if !p.to_string_lossy().contains(':') => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (out != dest).then_some(out)
}

/// Writes one entry, counting real bytes rather than trusting the header.
fn write_entry(from: &mut dyn Read, to: &Path, budget: &mut u64) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let written = io::copy(&mut from.take(*budget + 1), &mut File::create(to)?)?;
    if written > *budget {
        return Err(io::Error::other("the archive is larger than 2 GB unpacked"));
    }
    *budget -= written;
    Ok(())
}

fn zip(archive: &Path, dest: &Path) -> Result<(), String> {
    let bad = |e: &dyn std::fmt::Display| format!("The .zip couldn't be unpacked: {e}");
    let file = File::open(archive).map_err(|e| bad(&e))?;
    let mut zip = zip::ZipArchive::new(io::BufReader::new(file)).map_err(|e| bad(&e))?;
    if zip.len() > MAX_FILES {
        return Err("The .zip has too many files to be a HUD.".into());
    }
    let mut budget = MAX_BYTES;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| bad(&e))?;
        if entry.is_symlink() {
            continue;
        }
        let Ok(name) = entry.name().map(|n| n.into_owned()) else { continue };
        let is_dir = entry.is_dir() || name.ends_with('\\');
        let Some(path) = safe_path(dest, &name) else { continue };
        if is_dir {
            std::fs::create_dir_all(path).map_err(|e| bad(&e))?;
        } else {
            write_entry(&mut entry, &path, &mut budget).map_err(|e| bad(&e))?;
        }
    }
    Ok(())
}

fn seven_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    let mut budget = MAX_BYTES;
    let mut count = 0;
    sevenz_rust2::decompress_file_with_extract_fn(archive, dest, |entry, reader, _| {
        count += 1;
        if count > MAX_FILES {
            return Err(io::Error::other("too many files to be a HUD").into());
        }
        if let Some(path) = safe_path(dest, entry.name()) {
            if entry.is_directory() {
                std::fs::create_dir_all(path)?;
            } else {
                write_entry(reader, &path, &mut budget)?;
            }
        }
        Ok(true)
    })
    .map_err(|e| format!("The .7z couldn't be unpacked: {e}"))
}

/// Read by a RAR library written in Rust: the `tar` that comes with Windows
/// can't open many of these, and this way building needs no C++ compiler.
fn rar(archive: &Path, dest: &Path) -> Result<(), String> {
    let bad = |e: rars::Error| {
        let why = e.to_string();
        if why.to_lowercase().contains("password") {
            "This .rar needs a password. Unpack it yourself and drop the folder here instead.".to_string()
        } else {
            format!("The .rar couldn't be unpacked: {why}")
        }
    };
    let rar = rars::ArchiveReader::read_path(archive).map_err(bad)?;
    let mut options = rars::ArchiveReadOptions::default();
    options.max_total_output_bytes = Some(MAX_BYTES);
    options.rar50_dictionary_size_limit = Some(1 << 30);
    let mut count = 0;
    // We open every file ourselves and links are never handed to us, so the
    // archive can't pick where things go.
    rar.extract_to_with_options(options, |entry| {
        count += 1;
        if count > MAX_FILES {
            return Err(io::Error::other("too many files to be a HUD").into());
        }
        let Some(path) = safe_path(dest, &String::from_utf8_lossy(&entry.name)) else {
            return Ok(Box::new(io::sink()) as Box<dyn io::Write>);
        };
        if entry.is_directory {
            std::fs::create_dir_all(path)?;
            return Ok(Box::new(io::sink()) as Box<dyn io::Write>);
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Ok(Box::new(io::BufWriter::new(File::create(path)?)))
    })
    .map_err(bad)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn entries_cannot_escape() {
        let d = Path::new("dest");
        assert_eq!(safe_path(d, "a/b.res"), Some(d.join("a").join("b.res")));
        assert_eq!(safe_path(d, "a\\b.res"), Some(d.join("a").join("b.res")));
        for bad in ["../x", "a/../../x", "/etc/x", "C:/x", "C:\\x", "a/b:stream", "", "."] {
            assert_eq!(safe_path(d, bad), None, "{bad}");
        }
    }

    #[test]
    fn hostile_zip_stays_inside() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("x.zip");
        let mut z = zip::ZipWriter::new(File::create(&path).unwrap());
        let opt = zip::write::SimpleFileOptions::default();
        for name in ["../escaped.txt", "good/info.vdf"] {
            z.start_file(name, opt).unwrap();
            z.write_all(b"hi").unwrap();
        }
        z.finish().unwrap();
        let out = tmp.path().join("out");
        extract(&path, &out).unwrap();
        assert!(out.join("good/info.vdf").exists());
        assert!(!tmp.path().join("escaped.txt").exists());
    }

    #[test]
    fn rejects_other_files() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("notes.zip");
        std::fs::write(&f, "just text").unwrap();
        assert!(extract(&f, &tmp.path().join("o")).unwrap_err().contains(".7z"));
    }
}
