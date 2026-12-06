//! Where the game's files come from: a folder, a CD image (ISO 9660 with 2048-byte sectors, such as `.iso` or
//! the `.dmg` of digital releases, or raw 2352-byte sectors), its cue sheet, the files packed at the end of a file
//! (an AppImage with the game in it), or files held in memory (the browser). Paths are upper case with `/`
//! separators, as on the CD: `CD/SECT11/L111LEV.MAP`.

pub mod cue;
pub mod dir;
pub mod iso;
pub mod memory;
pub mod pack;

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

pub trait Source {
    /// Every file, normalised (see [`normalize`]), sorted.
    fn files(&self) -> Vec<String>;
    fn read(&mut self, path: &str) -> io::Result<Vec<u8>>;
    /// What this source is, for messages.
    fn describe(&self) -> String;
}

/// A path as sources store it: upper case, `/` separators, no ISO version (`;1`), no trailing dots (`NOEXT.`)
/// and no empty parts. A part made only of dots (`.`, `..`) is dropped, so a path never climbs out of its
/// source. Normalising twice gives the same path.
pub fn normalize(path: &str) -> String {
    path.split(['/', '\\'])
        .map(|part| {
            let part = part.split_once(';').map_or(part, |(name, _)| name);
            part.trim_end_matches('.').to_ascii_uppercase()
        })
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn not_found(path: &str, source: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("{path} is not in {source}"),
    )
}

/// A file every copy of the game has, used to find the game data inside a source.
pub const MARKER: &str = "GFX/FONT1GFX.BND";

/// The game data inside a source: the folder holding `GFX/`, `LANGUAGE/`, `SECT11/`... (`CD/` on the disc,
/// `TRILOGY/CD/` in an installed copy). Paths are relative to it.
pub struct GameData {
    inner: Box<dyn Source>,
    prefix: String,
}

impl GameData {
    pub fn new(inner: Box<dyn Source>) -> io::Result<Self> {
        let prefix = inner
            .files()
            .iter()
            .filter_map(|f| f.strip_suffix(MARKER))
            .filter(|p| p.is_empty() || p.ends_with('/'))
            .min_by_key(|p| p.len())
            .map(str::to_owned)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "no game data in {}: {MARKER} was not found",
                        inner.describe()
                    ),
                )
            })?;
        Ok(Self { inner, prefix })
    }

    /// Where the data was found inside the source (`CD/`, or empty).
    pub fn prefix(&self) -> &str {
        &self.prefix
    }
}

impl Source for GameData {
    fn files(&self) -> Vec<String> {
        self.inner
            .files()
            .into_iter()
            .filter_map(|f| f.strip_prefix(&self.prefix).map(str::to_owned))
            .collect()
    }

    fn read(&mut self, path: &str) -> io::Result<Vec<u8>> {
        let full = format!("{}{}", self.prefix, normalize(path));
        self.inner.read(&full)
    }

    fn describe(&self) -> String {
        if self.prefix.is_empty() {
            self.inner.describe()
        } else {
            format!(
                "{} ({})",
                self.inner.describe(),
                self.prefix.trim_end_matches('/')
            )
        }
    }
}

/// Opens a folder, a CD image, a cue sheet or a file with the game packed at its end (recognised by their
/// contents, whatever the extension).
pub fn open(path: &Path) -> io::Result<Box<dyn Source>> {
    if path.is_dir() {
        return Ok(Box::new(dir::DirSource::open(path)?));
    }
    let file = BufReader::new(File::open(path)?);
    if let Some(pack) = pack::PackSource::find(file, path.display().to_string())? {
        return Ok(Box::new(pack));
    }
    let mut head = Vec::new();
    File::open(path)?.take(64 * 1024).read_to_end(&mut head)?;
    if cue::looks_like_cue(&head) {
        return cue::open(path);
    }
    let file = BufReader::new(File::open(path)?);
    Ok(Box::new(iso::IsoSource::new(
        file,
        path.display().to_string(),
    )?))
}

/// [`open`], then find the game data inside.
pub fn open_game(path: &Path) -> io::Result<GameData> {
    GameData::new(open(path)?)
}

/// A CD image held whole in memory (the browser reads the file the player picks), named `name` in messages. A cue
/// sheet only names its image, so it cannot be opened this way: the image itself has to be given.
pub fn open_bytes(bytes: Vec<u8>, name: &str) -> io::Result<Box<dyn Source>> {
    if cue::looks_like_cue(&bytes[..bytes.len().min(64 * 1024)]) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name} is a cue sheet: open the image it names (.bin) instead"),
        ));
    }
    Ok(Box::new(iso::IsoSource::new(
        io::Cursor::new(bytes),
        name.to_owned(),
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use memory::MemorySource;

    #[test]
    fn normalizes_paths() {
        assert_eq!(
            normalize("\\cd\\Gfx\\font1gfx.bnd;1"),
            "CD/GFX/FONT1GFX.BND"
        );
        assert_eq!(normalize("/a//b/./NOEXT."), "A/B/NOEXT");
        assert_eq!(normalize("../x/../A../B"), "X/A/B");
        for path in [
            "A../B",
            "..\\..\\C.;1",
            "X.Y..;2/Z",
            "...",
            "SECT11/L111LEV.MAP",
        ] {
            let once = normalize(path);
            assert_eq!(normalize(&once), once, "{path}");
            assert!(
                once.is_empty()
                    || once
                        .split('/')
                        .all(|part| !part.is_empty() && !part.ends_with('.'))
            );
        }
    }

    #[test]
    fn finds_the_game_data() {
        let mut source = MemorySource::default();
        source.insert("README.TXT", b"x".to_vec());
        source.insert("CD/GFX/FONT1GFX.BND", b"font".to_vec());
        source.insert("CD/SECT11/L111LEV.MAP", b"map".to_vec());
        let mut game = GameData::new(Box::new(source)).unwrap();
        assert_eq!(game.prefix(), "CD/");
        assert_eq!(game.files(), vec!["GFX/FONT1GFX.BND", "SECT11/L111LEV.MAP"]);
        assert_eq!(game.read("sect11/l111lev.map").unwrap(), b"map");
        assert!(GameData::new(Box::new(MemorySource::default())).is_err());
    }

    #[test]
    fn opens_an_image_held_in_memory() {
        use iso::build::{Entry, directory, image};
        let mut sectors = vec![Vec::new(); 20];
        sectors[18] = directory(
            18,
            18,
            &[Entry {
                name: "A.TXT;1",
                lba: 19,
                size: 2,
                folder: false,
            }],
        );
        sectors[19] = b"hi".to_vec();
        let mut source = open_bytes(image(sectors, 18), "test.iso").unwrap();
        assert_eq!(source.files(), ["A.TXT"]);
        assert_eq!(source.read("a.txt").unwrap(), b"hi");
        let cue = b"FILE \"GAME.BIN\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n";
        let error = open_bytes(cue.to_vec(), "game.cue").err().unwrap();
        assert!(error.to_string().contains("cue sheet"));
        assert!(open_bytes(b"not an image".to_vec(), "x").is_err());
    }
}
