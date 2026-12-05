//! An ISO 9660 CD image, read in place: 2048-byte sectors (`.iso`, the `.dmg` of digital releases) or raw
//! 2352-byte sectors (BIN images, Mode 1 or Mode 2 Form 1). Only the primary volume descriptor is used; the
//! game's names are 8.3 upper case, so no Joliet or Rock Ridge.

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom};

use crate::{Source, normalize, not_found};

const SECTOR: usize = 2048;
/// More folders than any CD holds: a bigger tree is a damaged or hostile image.
const MAX_FOLDERS: usize = 10_000;
/// A directory this large (hundreds of thousands of entries) is a damaged size field.
const MAX_DIRECTORY: u32 = 4 << 20;
/// All directories together: a CD's take well under a megabyte. This bounds the entries kept in memory.
const MAX_DIRECTORIES_TOTAL: u64 = 16 << 20;
/// ISO 9660 keeps a full path within 255 characters.
const MAX_PATH: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Cooked2048,
    Mode1Raw2352,
    Mode2Raw2352,
}

impl Layout {
    fn sector_size(self) -> u64 {
        match self {
            Layout::Cooked2048 => 2048,
            Layout::Mode1Raw2352 | Layout::Mode2Raw2352 => 2352,
        }
    }

    /// Where the 2048 bytes of user data start inside a sector.
    fn data_offset(self) -> u64 {
        match self {
            Layout::Cooked2048 => 0,
            Layout::Mode1Raw2352 => 16,
            Layout::Mode2Raw2352 => 24,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Extent {
    lba: u32,
    size: u32,
}

pub struct IsoSource<R> {
    reader: R,
    layout: Layout,
    name: String,
    volume: String,
    /// The image's length in bytes, to check extents against before reading them.
    length: u64,
    files: BTreeMap<String, Extent>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().expect("slice of 4"))
}

impl<R: Read + Seek> IsoSource<R> {
    pub fn new(mut reader: R, name: String) -> io::Result<Self> {
        let layout = [
            Layout::Cooked2048,
            Layout::Mode1Raw2352,
            Layout::Mode2Raw2352,
        ]
        .into_iter()
        .find(|&layout| {
            read_sector(&mut reader, layout, 16).is_ok_and(|s| &s[1..6] == b"CD001" && s[0] == 1)
        })
        .ok_or_else(|| invalid(format!("{name} is not an ISO 9660 image")))?;
        let primary = read_sector(&mut reader, layout, 16)?;
        let volume = String::from_utf8_lossy(&primary[40..72])
            .trim_matches(|c: char| c == '\0' || c.is_whitespace())
            .to_owned();
        let root = &primary[156..190];
        let length = reader.seek(SeekFrom::End(0))?;
        let mut source = Self {
            reader,
            layout,
            name,
            volume,
            length,
            files: BTreeMap::new(),
        };
        source.walk(Extent {
            lba: le32(root, 2),
            size: le32(root, 10),
        })?;
        Ok(source)
    }

    /// The volume label (`ALIEN_TRILOGY_PC`, for instance).
    pub fn volume(&self) -> &str {
        &self.volume
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    fn walk(&mut self, root: Extent) -> io::Result<()> {
        let mut pending = vec![(String::new(), root)];
        let mut seen = HashSet::new();
        let mut total = 0u64;
        while let Some((prefix, folder)) = pending.pop() {
            if !seen.insert(folder.lba) {
                continue; // a loop, or a folder linked twice
            }
            if seen.len() > MAX_FOLDERS {
                return Err(invalid(format!(
                    "more than {MAX_FOLDERS} folders: a damaged image?"
                )));
            }
            if folder.size > MAX_DIRECTORY {
                return Err(invalid(format!(
                    "folder {prefix:?} claims {} bytes: a damaged image?",
                    folder.size
                )));
            }
            total += u64::from(folder.size);
            if total > MAX_DIRECTORIES_TOTAL {
                return Err(invalid(format!(
                    "folders of more than {MAX_DIRECTORIES_TOTAL} bytes in all: a damaged image?"
                )));
            }
            let data = self.read_extent(folder)?;
            let mut at = 0;
            while at < data.len() {
                let length = data[at] as usize;
                if length == 0 {
                    at = (at / SECTOR + 1) * SECTOR; // records do not cross sectors: the rest is padding
                    continue;
                }
                if length < 34 || at + length > data.len() {
                    return Err(invalid(format!("damaged directory record in {prefix:?}")));
                }
                let record = &data[at..at + length];
                let name_length = record[32] as usize;
                let name = record
                    .get(33..33 + name_length)
                    .ok_or_else(|| invalid("directory name past its record"))?;
                at += length;
                if name == [0] || name == [1] {
                    continue; // "." and ".."
                }
                let path = normalize(&format!("{prefix}/{}", String::from_utf8_lossy(name)));
                if path.len() > MAX_PATH {
                    return Err(invalid(format!(
                        "a path of more than {MAX_PATH} bytes in {prefix:?}: a damaged image?"
                    )));
                }
                let extent = Extent {
                    lba: le32(record, 2),
                    size: le32(record, 10),
                };
                if record[25] & 2 != 0 {
                    pending.push((path, extent));
                } else {
                    self.files.insert(path, extent);
                }
            }
        }
        Ok(())
    }

    /// The extent's bytes, after checking that the image holds them, so that a damaged size cannot ask for
    /// gigabytes of memory.
    fn read_extent(&mut self, extent: Extent) -> io::Result<Vec<u8>> {
        let (lba, size) = (u64::from(extent.lba), u64::from(extent.size));
        let sectors = size.div_ceil(SECTOR as u64);
        let sector_size = self.layout.sector_size();
        let end = match (self.layout, sectors) {
            (_, 0) => 0,
            (Layout::Cooked2048, _) => lba * sector_size + size,
            // Whole sectors are read, the user data of the last one included.
            _ => (lba + sectors - 1) * sector_size + self.layout.data_offset() + SECTOR as u64,
        };
        if end > self.length {
            return Err(invalid(format!(
                "{size} bytes at sector {lba} run past the end of {} ({} bytes)",
                self.name, self.length
            )));
        }
        let size = extent.size as usize;
        let mut data = Vec::new();
        data.try_reserve_exact(size)
            .map_err(|_| invalid(format!("no memory for {size} bytes")))?;
        if self.layout == Layout::Cooked2048 {
            self.reader.seek(SeekFrom::Start(lba * sector_size))?;
            data.resize(size, 0);
            self.reader.read_exact(&mut data)?;
            return Ok(data);
        }
        let mut lba = lba;
        while data.len() < size {
            let sector = read_sector(&mut self.reader, self.layout, lba)?;
            let take = (size - data.len()).min(SECTOR);
            data.extend_from_slice(&sector[..take]);
            lba += 1;
        }
        Ok(data)
    }
}

fn read_sector<R: Read + Seek>(
    reader: &mut R,
    layout: Layout,
    lba: u64,
) -> io::Result<[u8; SECTOR]> {
    reader.seek(SeekFrom::Start(
        lba * layout.sector_size() + layout.data_offset(),
    ))?;
    let mut sector = [0; SECTOR];
    reader.read_exact(&mut sector)?;
    Ok(sector)
}

impl<R: Read + Seek> Source for IsoSource<R> {
    fn files(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    fn read(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let extent = *self
            .files
            .get(&normalize(path))
            .ok_or_else(|| not_found(path, &self.name))?;
        self.read_extent(extent)
    }

    fn describe(&self) -> String {
        format!("{} [{}]", self.name, self.volume)
    }
}

/// Builds small ISO images, for tests.
#[cfg(test)]
pub(crate) mod build {
    pub struct Entry<'a> {
        pub name: &'a str,
        pub lba: u32,
        pub size: u32,
        pub folder: bool,
    }

    fn record(name: &[u8], lba: u32, size: u32, folder: bool) -> Vec<u8> {
        let mut r = vec![0u8; 33];
        r[2..6].copy_from_slice(&lba.to_le_bytes());
        r[6..10].copy_from_slice(&lba.to_be_bytes());
        r[10..14].copy_from_slice(&size.to_le_bytes());
        r[14..18].copy_from_slice(&size.to_be_bytes());
        r[25] = if folder { 2 } else { 0 };
        r[32] = name.len() as u8;
        r.extend_from_slice(name);
        if r.len() % 2 == 1 {
            r.push(0);
        }
        r[0] = r.len() as u8;
        r
    }

    /// A directory sector: ".", "..", then `entries`.
    pub fn directory(own: u32, parent: u32, entries: &[Entry]) -> Vec<u8> {
        let mut out = record(&[0], own, 2048, true);
        out.extend(record(&[1], parent, 2048, true));
        for e in entries {
            out.extend(record(e.name.as_bytes(), e.lba, e.size, e.folder));
        }
        out.resize(2048, 0);
        out
    }

    /// `sectors` laid out from sector 0; sector 16 becomes the primary descriptor with its root at `root`.
    pub fn image(mut sectors: Vec<Vec<u8>>, root: u32) -> Vec<u8> {
        let mut primary = vec![0u8; 2048];
        primary[0] = 1;
        primary[1..6].copy_from_slice(b"CD001");
        primary[6] = 1;
        primary[40..44].copy_from_slice(b"TEST");
        primary[156..190].copy_from_slice(&record(&[0], root, 2048, true)[..34]);
        let mut terminator = vec![0u8; 2048];
        terminator[0] = 255;
        terminator[1..6].copy_from_slice(b"CD001");
        sectors[16] = primary;
        sectors[17] = terminator;
        sectors
            .into_iter()
            .flat_map(|mut s| {
                s.resize(2048, 0);
                s
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::build::*;
    use super::*;
    use std::io::Cursor;

    fn sample() -> Vec<u8> {
        let mut sectors = vec![Vec::new(); 22];
        sectors[18] = directory(
            18,
            18,
            &[
                Entry {
                    name: "CD",
                    lba: 19,
                    size: 2048,
                    folder: true,
                },
                Entry {
                    name: "README.TXT;1",
                    lba: 20,
                    size: 5,
                    folder: false,
                },
            ],
        );
        sectors[19] = directory(
            19,
            18,
            &[Entry {
                name: "BIG.BIN;1",
                lba: 20,
                size: 4096,
                folder: false,
            }],
        );
        sectors[20] = b"hello".to_vec();
        sectors[21] = vec![7; 2048];
        image(sectors, 18)
    }

    #[test]
    fn lists_and_reads_a_cooked_image() {
        let mut iso = IsoSource::new(Cursor::new(sample()), "test".into()).unwrap();
        assert_eq!(iso.layout(), Layout::Cooked2048);
        assert_eq!(iso.volume(), "TEST");
        assert_eq!(iso.files(), vec!["CD/BIG.BIN", "README.TXT"]);
        assert_eq!(iso.read("readme.txt").unwrap(), b"hello");
        let big = iso.read("CD/BIG.BIN").unwrap();
        assert_eq!(big.len(), 4096);
        assert_eq!(big[2048], 7);
        assert!(iso.read("MISSING").is_err());
    }

    #[test]
    fn reads_raw_2352_byte_sectors() {
        let cooked = sample();
        for (layout, offset) in [(Layout::Mode1Raw2352, 16), (Layout::Mode2Raw2352, 24)] {
            let raw: Vec<u8> = cooked
                .chunks(2048)
                .flat_map(|s| {
                    let mut sector = vec![0u8; 2352];
                    sector[offset..offset + 2048].copy_from_slice(s);
                    sector
                })
                .collect();
            let mut iso = IsoSource::new(Cursor::new(raw), "raw".into()).unwrap();
            assert_eq!(iso.layout(), layout);
            assert_eq!(iso.read("CD/BIG.BIN").unwrap()[4095], 7);
        }
    }

    #[test]
    fn refuses_extents_past_the_end() {
        let mut image = sample();
        // Give README.TXT's record in the root folder (sector 18) a size of 4 GiB - 1.
        let mut at = 18 * 2048;
        while &image[at + 33..at + 45] != b"README.TXT;1" {
            at += image[at] as usize;
        }
        image[at + 10..at + 14].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut iso = IsoSource::new(Cursor::new(image.clone()), "big".into()).unwrap();
        assert_eq!(
            iso.read("README.TXT").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        // The same size on the root folder itself.
        image[16 * 2048 + 156 + 10..16 * 2048 + 156 + 14].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(IsoSource::new(Cursor::new(image), "big root".into()).is_err());
    }

    #[test]
    fn rejects_other_files() {
        assert!(IsoSource::new(Cursor::new(vec![0u8; 40_000]), "zeros".into()).is_err());
    }
}
