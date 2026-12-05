//! The work behind `trilogy-tools`, as a library so the tests can run it on a real copy of the game.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::BufWriter;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use trilogy_formats::classify::{self, Kind};
use trilogy_formats::{palette, psxt, sound, text};
use trilogy_vfs::Source;

#[derive(Debug, Default, Clone)]
pub struct Tally {
    pub files: usize,
    pub bytes: u64,
    pub failed: usize,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub path: String,
    pub kind: Kind,
    /// What the reader found, or why it failed.
    pub note: String,
}

#[derive(Debug, Default, Clone)]
pub struct ScanReport {
    pub by_kind: BTreeMap<Kind, Tally>,
    pub passed: Vec<Finding>,
    pub failed: Vec<Finding>,
}

/// Reads every file of the game data with the reader its kind calls for. A file that cannot be read is
/// reported as failed, and the scan goes on.
pub fn scan(source: &mut dyn Source) -> Result<ScanReport> {
    let mut report = ScanReport::default();
    for path in source.files() {
        let data = source.read(&path);
        let kind = classify::classify(&path, data.as_deref().unwrap_or_default());
        let tally = report.by_kind.entry(kind).or_default();
        tally.files += 1;
        let data = match data {
            Ok(data) => data,
            Err(error) => {
                tally.failed += 1;
                report.failed.push(Finding {
                    path,
                    kind,
                    note: format!("not read: {error}"),
                });
                continue;
            }
        };
        tally.bytes += data.len() as u64;
        match classify::check(kind, &data) {
            Ok(note) => report.passed.push(Finding { path, kind, note }),
            Err(error) => {
                tally.failed += 1;
                report.failed.push(Finding {
                    path,
                    kind,
                    note: error.to_string(),
                });
            }
        }
    }
    Ok(report)
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ExportReport {
    pub written: usize,
    pub skipped: usize,
}

/// `path` as a path under `out`, or `None` if a part of it could leave `out` or name a drive or a stream
/// (`..`, `C:`, a root).
fn inside(out: &Path, path: &str) -> Option<PathBuf> {
    let mut target = out.to_path_buf();
    for part in path.split('/') {
        let mut components = Path::new(part).components();
        let plain = matches!(components.next(), Some(Component::Normal(_)))
            && components.next().is_none()
            && !part.contains([':', '\\']);
        if !plain {
            return None;
        }
        target.push(part);
    }
    Some(target)
}

/// Writes what can be looked at or listened to into `out`, mirroring the data's folders: texture pages and
/// palettes as PNG, sounds as WAV (at `rate`), texts as UTF-8. Nothing is written outside `out`: a file whose
/// name would lead there is skipped.
pub fn export(source: &mut dyn Source, out: &Path, rate: u32) -> Result<ExportReport> {
    let mut report = ExportReport::default();
    for path in source.files() {
        let Some(target) = inside(out, &path) else {
            report.skipped += 1;
            continue;
        };
        let data = source
            .read(&path)
            .with_context(|| format!("reading {path}"))?;
        let with = |suffix: &str| {
            let mut name = OsString::from(target.as_os_str());
            name.push(suffix);
            PathBuf::from(name)
        };
        let written = match classify::classify(&path, &data) {
            Kind::TexturePages => {
                let file = psxt::parse(&data).with_context(|| format!("reading {path}"))?;
                for page in &file.pages {
                    for bank in 0..page.banks.len() {
                        let bank_suffix = if page.banks.len() > 1 {
                            format!(".B{bank}")
                        } else {
                            String::new()
                        };
                        let name = with(&format!(".TP{:02}{bank_suffix}.png", page.number));
                        let size = psxt::PAGE_SIZE as u32;
                        write_png(&name, size, size, &page.to_rgba(bank))?;
                        report.written += 1;
                    }
                }
                0
            }
            Kind::VgaPalette => {
                let colours =
                    palette::parse_vga(&data).with_context(|| format!("reading {path}"))?;
                let (width, height, pixels) = swatch(&colours);
                write_png(&with(".png"), width, height, &pixels)?;
                1
            }
            Kind::Sound => {
                let wav = sound::wav(&data, rate).with_context(|| format!("reading {path}"))?;
                write(&with(".wav"), &wav)?
            }
            Kind::SoundList | Kind::MissionText | Kind::Credits => {
                write(&with(".utf8.txt"), text::decode_cp850(&data).as_bytes())?
            }
            Kind::StringTable => write(
                &with(".utf8.txt"),
                text::parse_string_table(&data).join("\n").as_bytes(),
            )?,
            _ => {
                report.skipped += 1;
                0
            }
        };
        report.written += written;
    }
    Ok(report)
}

/// Colours as 8×8 squares, 16 to a row.
fn swatch(colours: &[[u8; 3]]) -> (u32, u32, Vec<u8>) {
    const CELL: usize = 8;
    let rows = colours.len().div_ceil(16);
    let (width, height) = (16 * CELL, rows * CELL);
    let mut pixels = vec![0u8; width * height * 4];
    for (i, colour) in colours.iter().enumerate() {
        let (cx, cy) = (i % 16 * CELL, i / 16 * CELL);
        for y in cy..cy + CELL {
            for x in cx..cx + CELL {
                let at = (y * width + x) * 4;
                pixels[at..at + 4].copy_from_slice(&[colour[0], colour[1], colour[2], 255]);
            }
        }
    }
    (width as u32, height as u32, pixels)
}

fn write(path: &Path, data: &[u8]) -> Result<usize> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, data).with_context(|| format!("writing {}", path.display()))?;
    Ok(1)
}

fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let file = fs::File::create(path).with_context(|| format!("writing {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::iff;
    use trilogy_vfs::memory::MemorySource;

    fn sample() -> MemorySource {
        let mut clut = 1u32.to_le_bytes().to_vec();
        clut.extend(std::iter::repeat_n([0xff, 0x7f], 256).flatten());
        let mut source = MemorySource::default();
        source.insert(
            "GFX/TEST.BND",
            iff::build(b"PSXT", &[(b"TP00", &vec![1u8; 65536]), (b"CL00", &clut)]),
        );
        source.insert("PALS/TEST.PAL", vec![0, 0, 0, 63, 0, 0]);
        source.insert("SFX/0001TEST.RAW", vec![0x80; 100]);
        source.insert("NOTES.DOC", vec![1, 2, 3]);
        source
    }

    #[test]
    fn scan_reports_each_kind() {
        let report = scan(&mut sample()).unwrap();
        assert_eq!(report.passed.len(), 3);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].kind, Kind::Unknown);
        assert_eq!(report.by_kind[&Kind::TexturePages].files, 1);
    }

    #[test]
    fn export_writes_pictures_and_sounds() {
        let out = std::env::temp_dir().join(format!("trilogy-tools-export-{}", std::process::id()));
        let report = export(&mut sample(), &out, 11_025).unwrap();
        assert_eq!(report.written, 3);
        assert_eq!(report.skipped, 1);
        assert!(out.join("GFX").join("TEST.BND.TP00.png").is_file());
        assert!(out.join("PALS").join("TEST.PAL.png").is_file());
        assert!(out.join("SFX").join("0001TEST.RAW.wav").is_file());
        fs::remove_dir_all(&out).unwrap();
    }

    #[test]
    fn export_stays_inside_its_folder() {
        let out = Path::new("out");
        assert_eq!(
            inside(out, "SFX/A.RAW"),
            Some(out.join("SFX").join("A.RAW"))
        );
        for path in [
            "C:/A.RAW",
            "SFX/C:A.RAW",
            "A\\..\\B.RAW",
            "/A.RAW",
            "../A.RAW",
            "SFX/..",
        ] {
            assert_eq!(inside(out, path), None, "{path}");
        }
    }

    /// A source with one file that cannot be read.
    struct Broken(MemorySource);

    impl Source for Broken {
        fn files(&self) -> Vec<String> {
            let mut files = self.0.files();
            files.push("SFX/GONE.RAW".into());
            files
        }
        fn read(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
            self.0.read(path)
        }
        fn describe(&self) -> String {
            "broken".into()
        }
    }

    #[test]
    fn scan_goes_on_after_a_read_error() {
        let report = scan(&mut Broken(sample())).unwrap();
        assert_eq!(report.passed.len(), 3);
        assert_eq!(report.failed.len(), 2);
        let gone = report
            .failed
            .iter()
            .find(|f| f.path == "SFX/GONE.RAW")
            .unwrap();
        assert_eq!(gone.kind, Kind::Sound);
        assert!(gone.note.starts_with("not read"));
        assert_eq!(report.by_kind[&Kind::Sound].failed, 1);
    }
}
