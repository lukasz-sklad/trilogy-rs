//! The game's files packed one after another, with an index and a footer at the very end of a file. trilogy-rs puts
//! one at the end of an AppImage made with the player's own copy of the game in it: the AppImage starts as before
//! (nothing after its file system is read when it starts), and the pack is found from the file's end, whatever is
//! before it.
//!
//! Layout, numbers little endian: the files' contents, one after another; the index, for each file its path
//! (normalised, see [`crate::normalize`]) as a u16 length and the bytes, then where its contents start in the pack
//! (u64) and how long they are (u64); the footer: where the index starts in the pack (u64), how many files there are
//! (u32), how long the pack is with its footer (u64), and [`MAGIC`].

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom, Write};

use crate::{Source, normalize};

/// What a pack's last bytes are.
pub const MAGIC: [u8; 8] = *b"TRLGYPK1";
/// The footer's length: index start, file count, pack length, magic.
const FOOTER: u64 = 8 + 4 + 8 + 8;
/// More files than a copy of the game has many times over: a count above it is a damaged pack.
const MAX_FILES: u32 = 100_000;
/// An index longer than this (a copy of the game's is some tens of kilobytes) is a damaged one.
const MAX_INDEX: u64 = 16 << 20;

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// The length of the pack at the end of `file` (footer included), or None when it does not end with one. A pack
/// said to be longer than its file is an error.
pub fn length(file: &mut (impl Read + Seek)) -> io::Result<Option<u64>> {
    let Some(footer) = footer(file)? else {
        return Ok(None);
    };
    if footer.length > footer.end || footer.length < FOOTER {
        return Err(invalid(
            "the game packed at the file's end is damaged (its length)".to_owned(),
        ));
    }
    Ok(Some(footer.length))
}

struct Footer {
    /// The file's length.
    end: u64,
    index_at: u64,
    count: u32,
    length: u64,
}

fn footer(file: &mut (impl Read + Seek)) -> io::Result<Option<Footer>> {
    let end = file.seek(SeekFrom::End(0))?;
    if end < FOOTER {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(end - FOOTER))?;
    let mut bytes = [0; FOOTER as usize];
    file.read_exact(&mut bytes)?;
    let (numbers, magic) = bytes.split_at(20);
    if magic != MAGIC {
        return Ok(None);
    }
    let u64_at = |at: usize| u64::from_le_bytes(numbers[at..at + 8].try_into().expect("8 bytes"));
    Ok(Some(Footer {
        end,
        index_at: u64_at(0),
        count: u32::from_le_bytes(numbers[8..12].try_into().expect("4 bytes")),
        length: u64_at(12),
    }))
}

/// The files of a pack at the end of a file.
pub struct PackSource<R> {
    inner: R,
    /// Where the pack starts in the file.
    start: u64,
    /// Each file's start in the pack, and length.
    files: BTreeMap<String, (u64, u64)>,
    name: String,
}

impl<R: Read + Seek> PackSource<R> {
    /// The pack at the end of `inner` (named `name` in messages), or None when it does not end with one. A damaged
    /// pack is an error.
    pub fn find(mut inner: R, name: String) -> io::Result<Option<Self>> {
        let Some(footer) = footer(&mut inner)? else {
            return Ok(None);
        };
        let damaged = |what: &str| {
            invalid(format!(
                "{name}: the game packed at its end is damaged ({what})"
            ))
        };
        if footer.length > footer.end || footer.length < FOOTER {
            return Err(damaged("its length"));
        }
        let contents = footer.length - FOOTER;
        if footer.index_at > contents || footer.count > MAX_FILES {
            return Err(damaged("its footer"));
        }
        // Each entry is at least 18 bytes.
        let index_length = contents - footer.index_at;
        if index_length > MAX_INDEX || index_length < u64::from(footer.count) * 18 {
            return Err(damaged("its index's length"));
        }
        let start = footer.end - footer.length;
        inner.seek(SeekFrom::Start(start + footer.index_at))?;
        let mut index = vec![0; index_length as usize];
        inner.read_exact(&mut index)?;
        let mut rest = index.as_slice();
        let mut take = |count: usize| {
            let (taken, left) = rest
                .split_at_checked(count)
                .ok_or_else(|| damaged("its index"))?;
            rest = left;
            Ok::<_, io::Error>(taken)
        };
        let mut files = BTreeMap::new();
        for _ in 0..footer.count {
            let path_length = u16::from_le_bytes(take(2)?.try_into().expect("2 bytes"));
            let path = std::str::from_utf8(take(path_length.into())?)
                .map_err(|_| damaged("a path"))?
                .to_owned();
            let numbers = take(16)?;
            let offset = u64::from_le_bytes(numbers[..8].try_into().expect("8 bytes"));
            let length = u64::from_le_bytes(numbers[8..].try_into().expect("8 bytes"));
            if offset
                .checked_add(length)
                .is_none_or(|end| end > footer.index_at)
            {
                return Err(damaged("a file's place"));
            }
            files.insert(normalize(&path), (offset, length));
        }
        if !rest.is_empty() {
            return Err(damaged("its index's end"));
        }
        Ok(Some(Self {
            inner,
            start,
            files,
            name,
        }))
    }
}

impl<R: Read + Seek> Source for PackSource<R> {
    fn files(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    fn read(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let &(offset, length) = self.files.get(&normalize(path)).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("{path} is not in {}", self.name),
            )
        })?;
        self.inner.seek(SeekFrom::Start(self.start + offset))?;
        // Within the file: checked when the index was read.
        let mut contents = vec![0; length as usize];
        self.inner.read_exact(&mut contents)?;
        Ok(contents)
    }

    fn describe(&self) -> String {
        self.name.clone()
    }
}

/// Writes the `files` of `source` (as [`Source::files`] names them) into `out` as a pack, telling `progress` how
/// many files are done of how many. Returns the pack's length.
pub fn write(
    source: &mut dyn Source,
    files: &[String],
    out: &mut impl Write,
    mut progress: impl FnMut(usize, usize),
) -> io::Result<u64> {
    let count = u32::try_from(files.len())
        .ok()
        .filter(|&count| count <= MAX_FILES)
        .ok_or_else(|| invalid(format!("{} files are too many to pack", files.len())))?;
    let mut index = Vec::new();
    let mut offset = 0u64;
    for (done, path) in files.iter().enumerate() {
        let contents = source.read(path)?;
        out.write_all(&contents)?;
        let name = u16::try_from(path.len())
            .map_err(|_| invalid(format!("{path}: the path is too long to pack")))?;
        index.extend_from_slice(&name.to_le_bytes());
        index.extend_from_slice(path.as_bytes());
        index.extend_from_slice(&offset.to_le_bytes());
        index.extend_from_slice(&(contents.len() as u64).to_le_bytes());
        offset += contents.len() as u64;
        progress(done + 1, files.len());
    }
    // Longer, it would not be read back.
    if index.len() as u64 > MAX_INDEX {
        return Err(invalid(format!(
            "the paths of {} files are too long to pack",
            files.len()
        )));
    }
    out.write_all(&index)?;
    let length = offset + index.len() as u64 + FOOTER;
    out.write_all(&offset.to_le_bytes())?;
    out.write_all(&count.to_le_bytes())?;
    out.write_all(&length.to_le_bytes())?;
    out.write_all(&MAGIC)?;
    Ok(length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemorySource;
    use std::io::Cursor;

    /// A program's bytes, then a pack of a few files.
    fn packed() -> Vec<u8> {
        let mut source = MemorySource::default();
        source.insert("GFX/FONT1GFX.BND", b"font".to_vec());
        source.insert("SECT11/L111LEV.MAP", vec![7; 1000]);
        source.insert("EMPTY.TXT", Vec::new());
        let mut file = b"\x7fELF and a file system".to_vec();
        let mut steps = Vec::new();
        let files = source.files();
        let length = write(&mut source, &files, &mut file, |done, of| {
            steps.push((done, of))
        })
        .unwrap();
        assert_eq!(steps, [(1, 3), (2, 3), (3, 3)]);
        assert_eq!(length as usize, file.len() - 22);
        file
    }

    #[test]
    fn a_pack_at_a_files_end_is_read_back() {
        let file = packed();
        assert_eq!(
            length(&mut Cursor::new(&file)).unwrap(),
            Some(file.len() as u64 - 22)
        );
        let mut pack = PackSource::find(Cursor::new(file), "test".into())
            .unwrap()
            .unwrap();
        assert_eq!(
            pack.files(),
            ["EMPTY.TXT", "GFX/FONT1GFX.BND", "SECT11/L111LEV.MAP"]
        );
        assert_eq!(pack.read("gfx/font1gfx.bnd").unwrap(), b"font");
        assert_eq!(pack.read("SECT11/L111LEV.MAP").unwrap(), vec![7; 1000]);
        assert_eq!(pack.read("EMPTY.TXT").unwrap(), b"");
        assert!(pack.read("NOT/THERE").is_err());
        // The game is found in it as in a folder.
        assert!(crate::GameData::new(Box::new(pack)).is_ok());
    }

    #[test]
    fn a_file_without_a_pack_has_none() {
        assert!(
            PackSource::find(Cursor::new(b"\x7fELF".to_vec()), "x".into())
                .unwrap()
                .is_none()
        );
        assert!(
            PackSource::find(Cursor::new(Vec::new()), "x".into())
                .unwrap()
                .is_none()
        );
        assert_eq!(length(&mut Cursor::new(vec![0; 100])).unwrap(), None);
    }

    #[test]
    fn a_pack_too_long_to_be_read_back_is_not_written() {
        let mut source = MemorySource::default();
        // 16500 index entries of 1018 bytes: more than its 16 MiB.
        for number in 0..16_500 {
            source.insert(&format!("{number:0>1000}"), Vec::new());
        }
        let files = source.files();
        assert!(write(&mut source, &files, &mut Vec::new(), |_, _| {}).is_err());
    }

    #[test]
    fn a_damaged_pack_is_an_error_not_a_panic() {
        let file = packed();
        // Every byte of the index and the footer changed in turn (the magic aside, which makes it no pack).
        let index_from = file.len() - 28 - (2 + 9 + 16) - (2 + 16 + 16) - (2 + 18 + 16);
        for at in index_from..file.len() - 8 {
            for value in [0x00, 0xff, 0x80] {
                let mut damaged = file.clone();
                damaged[at] = value;
                if let Ok(Some(mut pack)) = PackSource::find(Cursor::new(damaged), "x".into()) {
                    for path in pack.files() {
                        let _ = pack.read(&path);
                    }
                }
            }
        }
        // Cut short anywhere: what is left is no pack, or a damaged one.
        for end in 0..file.len() {
            let mut cut = file[..end].to_vec();
            cut.extend_from_slice(&MAGIC);
            let _ = PackSource::find(Cursor::new(cut), "x".into());
        }
        // A pack longer than its file.
        let mut long = file.clone();
        let at = long.len() - 16;
        long[at..at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(length(&mut Cursor::new(&long)).is_err());
        assert!(PackSource::find(Cursor::new(long), "x".into()).is_err());
    }
}
