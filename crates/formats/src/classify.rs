//! What a file is, from its path and its first bytes, and a check that its reader accepts it.

use crate::{Error, Result};
use crate::{bank, iff, level, palette, psxt, sound, tables, text};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    TexturePages,
    SpriteBank,
    ModelBank,
    Level,
    VgaPalette,
    DepthCueTable,
    TintTable,
    Sound,
    SoundList,
    MissionText,
    Credits,
    StringTable,
    SpriteClut,
    DemoRecording,
    Movie,
    Unknown,
}

/// `path` is relative to the game data folder, upper case, with `/` separators (`SECT11/L111LEV.MAP`).
pub fn classify(path: &str, data: &[u8]) -> Kind {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
    if iff::is_form(data) {
        let kind: iff::FourCc = data[8..12].try_into().expect("is_form checked 12 bytes");
        if &kind == b"PSXT" {
            return Kind::TexturePages;
        }
        if bank::count_in_kind(&kind).is_some() {
            if extension == "MAP" {
                return Kind::Level;
            }
            // A bank holds models when it has `Mnnn` entries; colour tables (`Cnnn`) may come first.
            let models = iff::parse(data).is_ok_and(|form| !form.numbered(b"M").is_empty());
            return if models {
                Kind::ModelBank
            } else {
                Kind::SpriteBank
            };
        }
        return Kind::Unknown;
    }
    match (folder, extension) {
        (_, "PAL") => Kind::VgaPalette,
        (_, "DPQ") => Kind::DepthCueTable,
        (_, "TNT") => Kind::TintTable,
        (_, "RAW") => Kind::Sound,
        (_, "AVI") => Kind::Movie,
        ("SFX", "TXT") => Kind::SoundList,
        ("LANGUAGE", "TXT") => Kind::MissionText,
        ("LANGUAGE", "BIN") => Kind::StringTable,
        ("GFX", "TXT") if name == "CREDITS.TXT" => Kind::Credits,
        ("GFX", "BIN") if name.starts_with("DEMO") => Kind::DemoRecording,
        ("NME", "BIN") if name == "SPRCLUT.BIN" => Kind::SpriteClut,
        _ => Kind::Unknown,
    }
}

/// Reads the file with its kind's reader and says in one line what it found.
pub fn check(kind: Kind, data: &[u8]) -> Result<String> {
    Ok(match kind {
        Kind::TexturePages => {
            let file = psxt::parse(data)?;
            let rects: usize = file.pages.iter().map(|p| p.rects.len()).sum();
            let four_bit = file
                .pages
                .iter()
                .filter(|p| p.depth == psxt::Depth::Bits4)
                .count();
            format!(
                "{} pages ({four_bit} at 4 bits), {rects} rectangles",
                file.pages.len()
            )
        }
        Kind::SpriteBank | Kind::ModelBank => {
            let bank = bank::parse(data)?;
            format!(
                "{} entries, {} colour tables",
                bank.entries.len(),
                bank.colour_tables.len()
            )
        }
        Kind::Level => {
            let level = level::parse(data)?;
            let map = level::parse_map(level.map)?;
            let damaged = map
                .faces
                .iter()
                .filter(|f| f.corners(map.vertices.len()).is_none())
                .count();
            format!(
                "{}×{} cells, {} vertices, {} faces ({damaged} damaged), {} pickups, {} objects, {} doors, \
                 {} lifts, {} actions, {} commands, {} other chunks",
                map.grid.width,
                map.grid.depth,
                map.vertices.len(),
                map.faces.len(),
                map.pickups()?.len(),
                map.objects()?.len(),
                map.doors()?.len(),
                map.lifts()?.len(),
                map.actions()?.len(),
                map.commands()?.len(),
                level.extra.len()
            )
        }
        Kind::VgaPalette => format!("{} colours", palette::parse_vga(data)?.len()),
        Kind::DepthCueTable => format!(
            "{} rows",
            tables::ShadeTable::parse(data, tables::DEPTH_CUE_ROWS)?.rows()
        ),
        Kind::TintTable => format!(
            "{} rows",
            tables::ShadeTable::parse(data, tables::TINT_ROWS)?.rows()
        ),
        Kind::Sound => {
            if data.is_empty() {
                return Err(Error::new("empty sound"));
            }
            format!(
                "{:.2} s at {} Hz",
                data.len() as f64 / sound::DEFAULT_RATE as f64,
                sound::DEFAULT_RATE
            )
        }
        Kind::SoundList => format!(
            "{} sounds",
            sound::parse_sound_list(&text::decode_cp850(data))?.len()
        ),
        Kind::MissionText | Kind::Credits => {
            format!("{} lines", text::decode_cp850(data).lines().count())
        }
        Kind::StringTable => format!("{} strings", text::parse_string_table(data).len()),
        Kind::SpriteClut | Kind::DemoRecording => format!("{} bytes, not decoded yet", data.len()),
        Kind::Movie => {
            if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"AVI " {
                return Err(Error::new("not a RIFF AVI file"));
            }
            format!("AVI, {} bytes, not decoded yet", data.len())
        }
        Kind::Unknown => return Err(Error::new("unknown kind of file")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_files_apart() {
        assert_eq!(
            classify("GFX/X.BND", &iff::build(b"PSXT", &[])),
            Kind::TexturePages
        );
        assert_eq!(
            classify("SECT11/L111LEV.MAP", &iff::build(b"0000", &[])),
            Kind::Level
        );
        assert_eq!(
            classify("NME/X.BND", &iff::build(b"0001", &[(b"F000", &[0])])),
            Kind::SpriteBank
        );
        assert_eq!(
            classify("GFX/X.BND", &iff::build(b"0001", &[(b"M000", &[0])])),
            Kind::ModelBank
        );
        assert_eq!(
            classify(
                "GFX/X.B16",
                &iff::build(b"0001", &[(b"C000", &[0]), (b"M000", &[0])])
            ),
            Kind::ModelBank
        );
        assert_eq!(classify("SFX/111SFX.TXT", b"x"), Kind::SoundList);
        assert_eq!(classify("PALS/A.PAL", b"x"), Kind::VgaPalette);
        assert_eq!(classify("README.TXT", b"x"), Kind::Unknown);
    }

    #[test]
    fn checks_with_the_right_reader() {
        assert_eq!(
            check(Kind::VgaPalette, &[0, 0, 0, 63, 63, 63]).unwrap(),
            "2 colours"
        );
        assert!(check(Kind::DepthCueTable, &[0; 10]).is_err());
        assert!(check(Kind::Unknown, &[]).is_err());
    }
}
