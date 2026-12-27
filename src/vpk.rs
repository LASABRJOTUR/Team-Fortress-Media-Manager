//! Reading files out of TF2's .vpk archives. Read-only.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

struct Entry {
    archive: u16,
    offset: u32,
    length: u32,
    /// The first few bytes can be stored in the index itself.
    preload: Vec<u8>,
}

/// One `name_dir.vpk` index plus its numbered `name_000.vpk` data files.
pub struct Vpk {
    dir_file: PathBuf,
    data_start: u32,
    entries: HashMap<String, Entry>,
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n)?;
        self.0 = tail;
        Some(head)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn string(&mut self) -> Option<String> {
        let end = self.0.iter().position(|&b| b == 0)?;
        let s = String::from_utf8_lossy(&self.0[..end]).into_owned();
        self.0 = &self.0[end + 1..];
        Some(s)
    }
}

impl Vpk {
    pub fn open(dir_file: &Path) -> Option<Self> {
        let bytes = std::fs::read(dir_file).ok()?;
        let mut c = Cursor(&bytes);
        if c.u32()? != 0x55AA_1234 {
            return None;
        }
        let version = c.u32()?;
        let tree_size = c.u32()?;
        let header = if version == 2 { 28 } else { 12 };
        c = Cursor(bytes.get(header..)?);
        let mut entries = HashMap::new();
        loop {
            let ext = c.string()?;
            if ext.is_empty() {
                break;
            }
            loop {
                let folder = c.string()?;
                if folder.is_empty() {
                    break;
                }
                loop {
                    let name = c.string()?;
                    if name.is_empty() {
                        break;
                    }
                    let _crc = c.u32()?;
                    let preload = c.u16()? as usize;
                    let (archive, offset, length) = (c.u16()?, c.u32()?, c.u32()?);
                    let _end = c.u16()?;
                    let preload = c.take(preload)?.to_vec();
                    let path = if folder == " " { format!("{name}.{ext}") } else { format!("{folder}/{name}.{ext}") };
                    entries.insert(path.to_lowercase(), Entry { archive, offset, length, preload });
                }
            }
        }
        Some(Self { dir_file: dir_file.to_path_buf(), data_start: header as u32 + tree_size, entries })
    }

    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        let entry = self.entries.get(&path.replace('\\', "/").to_lowercase())?;
        let mut out = entry.preload.clone();
        if entry.length > 0 {
            let (file, offset) = if entry.archive == 0x7FFF {
                (self.dir_file.clone(), entry.offset.checked_add(self.data_start)?)
            } else {
                let name = self.dir_file.file_name()?.to_str()?.strip_suffix("_dir.vpk")?;
                (self.dir_file.with_file_name(format!("{name}_{:03}.vpk", entry.archive)), entry.offset)
            };
            let mut f = File::open(file).ok()?;
            f.seek(SeekFrom::Start(offset.into())).ok()?;
            f.take(entry.length.into()).read_to_end(&mut out).ok()?;
            if out.len() != entry.preload.len() + entry.length as usize {
                return None;
            }
        }
        Some(out)
    }
}

/// The game's own content.
pub struct GameFiles(Vec<Vpk>);

impl GameFiles {
    pub fn open(tf2: &Path) -> Self {
        let tf = tf2.join("tf");
        Self(["tf2_misc_dir.vpk", "tf2_textures_dir.vpk"].iter().filter_map(|n| Vpk::open(&tf.join(n))).collect())
    }

    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0.iter().find_map(|v| v.read(path))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
