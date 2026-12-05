//! Cue sheets: the text file that names a CD image's files and tracks. Digital releases may give it another
//! extension, so it is recognised by its contents. The data track is the first one with a `MODE...` type; it is
//! read from its `INDEX 01` on, inside the image file the sheet names next to it.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path};

use crate::Source;
use crate::iso::IsoSource;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueFile {
    pub name: String,
    pub kind: String,
    pub tracks: Vec<CueTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueTrack {
    pub number: u32,
    pub mode: String,
    /// Where the track starts in its file (`INDEX 01`), in sectors (1/75 s).
    pub start: Option<u32>,
}

impl CueTrack {
    /// The bytes a sector takes in the file: `MODE1/2048` → 2048, `MODE2/2352` → 2352.
    pub fn sector_size(&self) -> u64 {
        self.mode
            .split_once('/')
            .and_then(|(_, size)| size.parse().ok())
            .unwrap_or(2352)
    }
}

/// The commands a cue sheet is made of.
const COMMANDS: [&str; 12] = [
    "REM",
    "CATALOG",
    "CDTEXTFILE",
    "FILE",
    "FLAGS",
    "INDEX",
    "ISRC",
    "PERFORMER",
    "POSTGAP",
    "PREGAP",
    "SONGWRITER",
    "TITLE",
];

/// A line's command, upper case, and the rest of it; spaces or tabs may separate them.
fn command(line: &str) -> (String, &str) {
    let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    (command.to_ascii_uppercase(), rest.trim_start())
}

/// Text whose lines are cue commands, with at least one file and one track.
pub fn looks_like_cue(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    let text = String::from_utf8_lossy(head);
    let (mut file, mut track) = (false, false);
    for (i, line) in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .enumerate()
    {
        let (command, _) = command(line);
        match command.as_str() {
            "FILE" => file = true,
            "TRACK" => track = true,
            _ if i == 0 && !COMMANDS.contains(&command.as_str()) => return false,
            _ => {}
        }
    }
    file && track
}

/// `mm:ss:ff`, in sectors.
fn msf(text: &str) -> Option<u32> {
    let mut parts = text.split(':').map(|p| p.parse::<u32>().ok());
    let (m, s, f) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || s >= 60 || f >= 75 {
        return None;
    }
    m.checked_mul(60)?
        .checked_add(s)?
        .checked_mul(75)?
        .checked_add(f)
}

pub fn parse(text: &str) -> Result<Vec<CueFile>, String> {
    let mut files: Vec<CueFile> = Vec::new();
    for line in text.lines().map(str::trim) {
        match command(line) {
            (c, rest) if c == "FILE" => {
                let (name, kind) = if let Some(quoted) = rest.strip_prefix('"') {
                    let end = quoted
                        .find('"')
                        .ok_or_else(|| format!("unclosed quote in {line:?}"))?;
                    (&quoted[..end], quoted[end + 1..].trim())
                } else {
                    let (name, kind) = rest
                        .rsplit_once(char::is_whitespace)
                        .ok_or_else(|| format!("no file type in {line:?}"))?;
                    (name.trim_end(), kind)
                };
                files.push(CueFile {
                    name: name.to_owned(),
                    kind: kind.to_ascii_uppercase(),
                    tracks: Vec::new(),
                });
            }
            (c, rest) if c == "TRACK" => {
                let mut parts = rest.split_whitespace();
                let number = parts
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or_else(|| format!("bad track in {line:?}"))?;
                let mode = parts.next().unwrap_or_default().to_ascii_uppercase();
                let file = files
                    .last_mut()
                    .ok_or_else(|| format!("track before any file: {line:?}"))?;
                file.tracks.push(CueTrack {
                    number,
                    mode,
                    start: None,
                });
            }
            (c, rest) if c == "INDEX" => {
                let mut parts = rest.split_whitespace();
                if parts.next().and_then(|n| n.parse::<u32>().ok()) != Some(1) {
                    continue;
                }
                let start = parts
                    .next()
                    .and_then(msf)
                    .ok_or_else(|| format!("bad index in {line:?}"))?;
                let track = files
                    .last_mut()
                    .and_then(|f| f.tracks.last_mut())
                    .ok_or_else(|| format!("index before any track: {line:?}"))?;
                track.start = Some(start);
            }
            _ => {}
        }
    }
    if files.is_empty() {
        return Err("no FILE lines".into());
    }
    Ok(files)
}

/// The data track, and the image file holding it.
pub fn data_track(files: &[CueFile]) -> Option<(&CueFile, &CueTrack)> {
    files.iter().find_map(|f| {
        f.tracks
            .iter()
            .find(|t| t.mode.starts_with("MODE"))
            .map(|t| (f, t))
    })
}

/// A reader that starts `base` bytes into another, so that a track's sector 0 is at position 0.
struct Offset<R> {
    inner: R,
    base: u64,
}

impl<R: Read> Read for Offset<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for Offset<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let pos = match pos {
            SeekFrom::Start(at) => SeekFrom::Start(
                self.base
                    .checked_add(at)
                    .ok_or_else(|| invalid("seek past the end"))?,
            ),
            other => other,
        };
        self.inner
            .seek(pos)?
            .checked_sub(self.base)
            .ok_or_else(|| invalid("seek before the start of the track"))
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub fn open(cue: &Path) -> io::Result<Box<dyn Source>> {
    let text = String::from_utf8_lossy(&std::fs::read(cue)?).into_owned();
    let files = parse(&text).map_err(|e| invalid(format!("{}: {e}", cue.display())))?;
    let (data, track) = data_track(&files)
        .ok_or_else(|| invalid(format!("{} names no data track", cue.display())))?;
    // The image must sit in the sheet's folder or below it.
    let name = data.name.replace('\\', "/");
    let relative = Path::new(&name);
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(invalid(format!(
            "{} names {:?}, outside its folder",
            cue.display(),
            data.name
        )));
    }
    let image = cue.parent().unwrap_or(Path::new("")).join(relative);
    let base = u64::from(track.start.unwrap_or(0))
        .checked_mul(track.sector_size())
        .ok_or_else(|| invalid(format!("{}: the data track starts too far", cue.display())))?;
    let mut inner = BufReader::new(File::open(&image)?);
    inner.seek(SeekFrom::Start(base))?;
    Ok(Box::new(IsoSource::new(
        Offset { inner, base },
        image.display().to_string(),
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = "FILE \"game.img\" BINARY\r\n  TRACK 01 MODE1/2048\r\n    INDEX 01 00:00:00\r\n\
                         FILE \"Music\\track02.ogg\" MP3\r\n  TRACK 02 AUDIO\r\n    INDEX 01 00:00:00\r\n";

    #[test]
    fn finds_the_data_track() {
        assert!(looks_like_cue(SHEET.as_bytes()));
        assert!(!looks_like_cue(b"\x00\x01binary"));
        assert!(!looks_like_cue(
            b"some text\nwith FILE \"x\" and TRACK words\n"
        ));
        let files = parse(SHEET).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].name, "Music\\track02.ogg");
        assert_eq!(
            files[1].tracks[0],
            CueTrack {
                number: 2,
                mode: "AUDIO".into(),
                start: Some(0)
            }
        );
        let (file, track) = data_track(&files).unwrap();
        assert_eq!(file.name, "game.img");
        assert_eq!(track.sector_size(), 2048);
    }

    #[test]
    fn reads_remarks_tabs_and_bare_names() {
        let sheet = "REM GENRE Game\r\nREM DATE 1996\r\nFILE\tgame data.bin BINARY\r\n\tTRACK\t01\tMODE2/2352\r\n\
                     \t\tINDEX\t00\t00:00:00\r\n\t\tINDEX\t01\t00:02:10\r\n";
        assert!(looks_like_cue(sheet.as_bytes()));
        let files = parse(sheet).unwrap();
        assert_eq!(files[0].name, "game data.bin");
        assert_eq!(files[0].kind, "BINARY");
        let track = &files[0].tracks[0];
        assert_eq!((track.number, track.mode.as_str()), (1, "MODE2/2352"));
        assert_eq!(track.start, Some(2 * 75 + 10));
        assert!(parse("FILE \"a.bin\" BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:61:00\n").is_err());
    }

    fn temp_folder(name: &str) -> std::path::PathBuf {
        let folder =
            std::env::temp_dir().join(format!("trilogy-vfs-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn sample_image() -> Vec<u8> {
        use crate::iso::build::*;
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
        sectors[19] = b"ok".to_vec();
        image(sectors, 18)
    }

    #[test]
    fn opens_the_image_a_cue_names() {
        let folder = temp_folder("cue");
        std::fs::write(folder.join("game.img"), sample_image()).unwrap();
        std::fs::write(folder.join("game.dat"), SHEET).unwrap();
        let mut source = crate::open(&folder.join("game.dat")).unwrap();
        assert_eq!(source.read("A.TXT").unwrap(), b"ok");
        let here = SHEET.replace("\"game.img\"", "\".\\game.img\"");
        std::fs::write(folder.join("here.cue"), here).unwrap();
        assert!(crate::open(&folder.join("here.cue")).is_ok());
        let far =
            "FILE \"game.img\" BINARY\n  TRACK 01 MODE1/99999999999999\n    INDEX 01 99:59:74\n";
        std::fs::write(folder.join("far.cue"), far).unwrap();
        let error = crate::open(&folder.join("far.cue")).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn starts_reading_at_index_01() {
        let folder = temp_folder("cue-index");
        let mut image = vec![0xEEu8; 3 * 2048]; // three sectors before the track
        image.extend(sample_image());
        std::fs::write(folder.join("game.img"), image).unwrap();
        let sheet = "FILE \"game.img\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:03\n";
        std::fs::write(folder.join("game.cue"), sheet).unwrap();
        let mut source = crate::open(&folder.join("game.cue")).unwrap();
        assert_eq!(source.read("A.TXT").unwrap(), b"ok");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn refuses_images_outside_its_folder() {
        let folder = temp_folder("cue-outside");
        for name in ["../game.img", "/etc/game.img", "sub/../../game.img"] {
            let sheet = format!("FILE \"{name}\" BINARY\n  TRACK 01 MODE1/2048\n");
            std::fs::write(folder.join("game.cue"), sheet).unwrap();
            let error = crate::open(&folder.join("game.cue")).err().unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{name}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
