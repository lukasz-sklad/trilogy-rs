//! Cue sheets: the text file that names a CD image's files and tracks. Digital releases may give it another
//! extension, so it is recognised by its contents. The data track is the first one with a `MODE...` type.

use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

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
}

/// Text that names files and tracks.
pub fn looks_like_cue(head: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(head) else {
        return false;
    };
    let upper = text.to_ascii_uppercase();
    upper.trim_start().starts_with("FILE") || (upper.contains("FILE \"") && upper.contains("TRACK"))
}

pub fn parse(text: &str) -> Result<Vec<CueFile>, String> {
    let mut files: Vec<CueFile> = Vec::new();
    for line in text.lines().map(str::trim) {
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("FILE ") {
            let rest = &line[5..];
            let (name, kind) = if let Some(quoted) = rest.strip_prefix('"') {
                let end = quoted
                    .find('"')
                    .ok_or_else(|| format!("unclosed quote in {line:?}"))?;
                (&quoted[..end], quoted[end + 1..].trim())
            } else {
                rest.rsplit_once(' ')
                    .ok_or_else(|| format!("no file type in {line:?}"))?
            };
            files.push(CueFile {
                name: name.to_owned(),
                kind: kind.to_ascii_uppercase(),
                tracks: Vec::new(),
            });
        } else if upper.starts_with("TRACK ") {
            let mut parts = line.split_whitespace().skip(1);
            let number = parts
                .next()
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| format!("bad track in {line:?}"))?;
            let mode = parts.next().unwrap_or_default().to_ascii_uppercase();
            let file = files
                .last_mut()
                .ok_or_else(|| format!("track before any file: {line:?}"))?;
            file.tracks.push(CueTrack { number, mode });
        }
    }
    if files.is_empty() {
        return Err("no FILE lines".into());
    }
    Ok(files)
}

/// The image file holding the data track, relative to the cue sheet's folder.
pub fn data_file(files: &[CueFile]) -> Option<&CueFile> {
    files
        .iter()
        .find(|f| f.tracks.iter().any(|t| t.mode.starts_with("MODE")))
}

pub fn open(cue: &Path) -> io::Result<Box<dyn Source>> {
    let text = std::fs::read_to_string(cue)?;
    let files = parse(&text).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {e}", cue.display()),
        )
    })?;
    let data = data_file(&files).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} names no data track", cue.display()),
        )
    })?;
    let folder = cue.parent().map(Path::to_path_buf).unwrap_or_default();
    let image: PathBuf = folder.join(data.name.replace('\\', "/"));
    let reader = BufReader::new(File::open(&image)?);
    Ok(Box::new(IsoSource::new(
        reader,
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
        let files = parse(SHEET).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].name, "Music\\track02.ogg");
        assert_eq!(
            files[1].tracks[0],
            CueTrack {
                number: 2,
                mode: "AUDIO".into()
            }
        );
        assert_eq!(data_file(&files).unwrap().name, "game.img");
    }

    #[test]
    fn opens_the_image_a_cue_names() {
        use crate::iso::build::*;
        let folder = std::env::temp_dir().join(format!("trilogy-vfs-cue-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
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
        std::fs::write(folder.join("game.img"), image(sectors, 18)).unwrap();
        std::fs::write(folder.join("game.dat"), SHEET).unwrap();
        let mut source = crate::open(&folder.join("game.dat")).unwrap();
        assert_eq!(source.read("A.TXT").unwrap(), b"ok");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
