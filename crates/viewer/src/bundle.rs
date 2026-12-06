//! An AppImage with the player's own copy of the game in it: the AppImage this runs from, with the game's files
//! packed at its end (see [`trilogy_vfs::pack`]). Made from the menu (or `--make-appimage`) for the player alone:
//! it is never to be shared or published. Its update information is wiped, so that AppImage updaters (zsync) do
//! not turn it back into the AppImage without the game.

use std::fs::{self, File};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use anyhow::{Context, Result, bail};

/// What the AppImage with the game is called, beside the one it is made from. No version: it is the same file
/// after an update.
pub const FILE_NAME: &str = "trilogy-rs-with-game-x86_64.AppImage";
/// The ELF section where an AppImage keeps where it updates from.
const UPDATE_SECTION: &[u8] = b".upd_info";
/// What no copy of the game has, but a folder with one may, beside it: AppImages (with the game in them, made
/// before), the files they are written into first, and what updates them. Not packed.
const NOT_THE_GAMES: [&str; 3] = [".APPIMAGE", ".PART", ".ZSYNC"];

/// The AppImage this program runs from, if it does (its runtime says where, in `APPIMAGE`).
pub fn running_appimage() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// Whether the file at `path` has the game packed at its end.
pub fn holds_the_game(path: &Path) -> bool {
    File::open(path)
        .and_then(|mut file| trilogy_vfs::pack::length(&mut file))
        .is_ok_and(|length| length.is_some())
}

/// The AppImage this runs from, when the game is in it.
pub fn game_inside() -> Option<PathBuf> {
    running_appimage().filter(|path| holds_the_game(path))
}

/// Where an AppImage with the game can be made: beside the AppImage this runs from, when that one has no game in it.
pub fn offer() -> Option<PathBuf> {
    let appimage = running_appimage()?;
    (!holds_the_game(&appimage)).then(|| appimage.with_file_name(FILE_NAME))
}

/// How the making goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// Files of the game packed, of how many.
    Files(usize, usize),
    Done(PathBuf),
    Failed(String),
}

/// An AppImage with the game being made, on a thread of its own.
pub struct Making {
    progress: mpsc::Receiver<Progress>,
}

impl Making {
    /// Makes the AppImage at `out` from `appimage` and the copy of the game at `copy`.
    pub fn start(appimage: PathBuf, copy: PathBuf, out: PathBuf) -> Self {
        let (sender, progress) = mpsc::channel();
        std::thread::spawn(move || {
            let step = sender.clone();
            let result = make(&appimage, &copy, &out, |done, of| {
                let _ = step.send(Progress::Files(done, of));
            });
            let _ = sender.send(match result {
                Ok(()) => Progress::Done(out),
                Err(error) => Progress::Failed(format!("{error:#}")),
            });
        });
        Self { progress }
    }

    /// What happened since the last call.
    pub fn poll(&self) -> Vec<Progress> {
        self.progress.try_iter().collect()
    }
}

/// Makes the AppImage at `out`: `appimage` (without a game packed at its end, if it had one) with its update
/// information wiped, then the files of the copy of the game at `copy`, packed. Written beside `out` first, into a
/// new file of this making's own, so that a making cut short, or another at the same time, leaves no broken
/// AppImage. Only its owner may read it: the game is in it.
pub fn make(
    appimage: &Path,
    copy: &Path,
    out: &Path,
    progress: impl FnMut(usize, usize),
) -> Result<()> {
    make_with(appimage, copy, out, progress, opens)
}

/// Whether the game in the file at `path` opens as the viewer opens it: the level it starts at, with all it needs.
fn opens(path: &Path) -> Result<()> {
    let mut game = trilogy_vfs::open_game(path)?;
    let levels = crate::app::levels(&game);
    let first = crate::app::find_level(&levels, None)?;
    crate::app::load_scene(&mut game, &levels[first])?;
    Ok(())
}

/// [`make`], with what tells whether the game in the file made opens, before it is put in place.
fn make_with(
    appimage: &Path,
    copy: &Path,
    out: &Path,
    progress: impl FnMut(usize, usize),
    check: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let mut game = trilogy_vfs::open_game(copy)?;
    // An AppImage whose game would not open is not made (nor put in place of one that does).
    if crate::app::levels(&game).is_empty() {
        bail!("no levels of the game are in {}", copy.display());
    }
    let files: Vec<String> = trilogy_vfs::Source::files(&game)
        .into_iter()
        .filter(|path| !NOT_THE_GAMES.iter().any(|end| path.ends_with(end)))
        .collect();
    let mut program = Vec::new();
    (|| {
        let mut file = File::open(appimage)?;
        let end = file.seek(SeekFrom::End(0))?;
        let packed = trilogy_vfs::pack::length(&mut file)?.unwrap_or(0);
        file.seek(SeekFrom::Start(0))?;
        file.take(end - packed).read_to_end(&mut program)
    })()
    .with_context(|| format!("reading {}", appimage.display()))?;
    let Some(section) = update_information(&program) else {
        bail!(
            "{} has no update information: is it an AppImage?",
            appimage.display()
        );
    };
    program[section].fill(0);
    static MAKINGS: AtomicUsize = AtomicUsize::new(0);
    let mut part = out.as_os_str().to_owned();
    part.push(format!(
        ".{}-{}.part",
        std::process::id(),
        MAKINGS.fetch_add(1, Ordering::Relaxed)
    ));
    let part = PathBuf::from(part);
    let file = private_file(&part).with_context(|| format!("creating {}", part.display()))?;
    let written = (|| -> Result<()> {
        let mut file = BufWriter::new(file);
        file.write_all(&program)?;
        trilogy_vfs::pack::write(&mut game, &files, &mut file, progress)?;
        let file = file.into_inner().map_err(|error| error.into_error())?;
        file.sync_all()?;
        drop(file);
        // One that works is not put aside for one whose game does not open.
        check(&part).context("the game in it does not open")?;
        fs::rename(&part, out).with_context(|| format!("naming it {}", out.display()))?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

/// A new file (never one there already, nor where a link points), that only its owner may read, write and run.
fn private_file(path: &Path) -> std::io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o700);
    let file = options.open(path)?;
    // As asked, whatever the umask took away when it was made.
    #[cfg(unix)]
    if let Err(error) = file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700)) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(file)
}

/// Where in an ELF file (64-bit, little endian, as an x86-64 AppImage's runtime is) its update information is: the
/// `.upd_info` section's bytes. None when it is no such file or has no such section.
fn update_information(elf: &[u8]) -> Option<Range<usize>> {
    let bytes = |at: usize, count: usize| elf.get(at..at.checked_add(count)?);
    let u16_at = |at| Some(u16::from_le_bytes(bytes(at, 2)?.try_into().ok()?) as usize);
    let u32_at = |at| Some(u32::from_le_bytes(bytes(at, 4)?.try_into().ok()?) as usize);
    let u64_at = |at| usize::try_from(u64::from_le_bytes(bytes(at, 8)?.try_into().ok()?)).ok();
    // "\x7fELF", 64-bit, little endian.
    if bytes(0, 6)? != b"\x7fELF\x02\x01" {
        return None;
    }
    let headers = u64_at(0x28)?;
    let header_size = u16_at(0x3a)?;
    let count = u16_at(0x3c)?;
    let names = u16_at(0x3e)?;
    let header = |index: usize| headers.checked_add(index.checked_mul(header_size)?);
    // A section's name (in the names section) and its bytes.
    let section = |index: usize| {
        let at = header(index)?;
        let offset = u64_at(at.checked_add(24)?)?;
        let size = u64_at(at.checked_add(32)?)?;
        bytes(offset, size)?;
        Some((u32_at(at)?, offset..offset + size))
    };
    let (_, names) = section(names)?;
    (0..count).find_map(|index| {
        let (name, range) = section(index)?;
        let name_at = names.start.checked_add(name)?;
        let name = elf.get(name_at..names.end)?.split(|&b| b == 0).next()?;
        (name == UPDATE_SECTION).then_some(range)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 64-bit ELF file with no program in it: a names section and an update information section, as an
    /// AppImage's runtime has.
    fn elf_with_update_information() -> Vec<u8> {
        let names = b"\0.shstrtab\0.upd_info\0";
        let update = b"gh-releases-zsync|someone|something|latest|x.zsync\0\0\0\0\0\0";
        let names_at = 64;
        let update_at = names_at + names.len();
        let headers_at = update_at + update.len();
        let mut elf = vec![0; headers_at + 3 * 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[0x28..0x30].copy_from_slice(&(headers_at as u64).to_le_bytes());
        elf[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        elf[0x3c..0x3e].copy_from_slice(&3u16.to_le_bytes());
        elf[0x3e..0x40].copy_from_slice(&1u16.to_le_bytes());
        elf[names_at..update_at].copy_from_slice(names);
        elf[update_at..headers_at].copy_from_slice(update);
        let mut header = |index: usize, name: u32, offset: usize, size: usize| {
            let at = headers_at + index * 64;
            elf[at..at + 4].copy_from_slice(&name.to_le_bytes());
            elf[at + 24..at + 32].copy_from_slice(&(offset as u64).to_le_bytes());
            elf[at + 32..at + 40].copy_from_slice(&(size as u64).to_le_bytes());
        };
        header(1, 1, names_at, names.len());
        header(2, 11, update_at, update.len());
        elf
    }

    #[test]
    fn finds_the_update_information_in_an_elf_file() {
        let elf = elf_with_update_information();
        let found = update_information(&elf).unwrap();
        assert!(elf[found.clone()].starts_with(b"gh-releases-zsync|"));
        assert_eq!(found.len(), 56);
        // Not an ELF file, or one cut short anywhere: none, and no panic.
        assert_eq!(update_information(b"#!/bin/sh\n"), None);
        for end in 0..elf.len() {
            let _ = update_information(&elf[..end]);
        }
        let mut damaged = elf.clone();
        damaged[0x28..0x30].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(update_information(&damaged), None);
    }

    /// The game is found in the file made (the synthetic copy has no level to load).
    fn packed(path: &Path) -> Result<()> {
        trilogy_vfs::open_game(path)?;
        Ok(())
    }

    #[test]
    fn makes_an_appimage_with_the_game_packed_at_its_end() {
        let folder = std::env::temp_dir().join(format!("trilogy-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let copy = folder.join("copy");
        fs::create_dir_all(copy.join("GFX")).unwrap();
        fs::create_dir_all(copy.join("SECT11")).unwrap();
        fs::write(copy.join("GFX/FONT1GFX.BND"), b"font").unwrap();
        fs::write(copy.join("SECT11/L111LEV.MAP"), b"map").unwrap();
        // One made before, kept in the game's folder: not packed.
        fs::write(copy.join("Old.AppImage"), b"old").unwrap();
        let appimage = folder.join("trilogy-rs-0.1.0-x86_64.AppImage");
        fs::write(&appimage, elf_with_update_information()).unwrap();
        let out = folder.join(FILE_NAME);
        let mut steps = 0;
        make_with(&appimage, &copy, &out, |_, _| steps += 1, packed).unwrap();
        assert_eq!(steps, 2);
        let parts = fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".part"))
            .count();
        assert_eq!(parts, 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&out).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        let made = fs::read(&out).unwrap();
        // The program as it was, its update information wiped, and the game after it.
        let program = elf_with_update_information();
        let section = update_information(&program).unwrap();
        assert!(made[section.clone()].iter().all(|&b| b == 0));
        assert_eq!(made[..section.start], program[..section.start]);
        assert!(holds_the_game(&out));
        let mut game = trilogy_vfs::open_game(&out).unwrap();
        assert_eq!(
            trilogy_vfs::Source::read(&mut game, "SECT11/L111LEV.MAP").unwrap(),
            b"map"
        );
        assert_eq!(
            trilogy_vfs::Source::files(&game),
            ["GFX/FONT1GFX.BND", "SECT11/L111LEV.MAP"]
        );
        // Made again from the one with the game: the game is not packed twice.
        let again = folder.join("again.AppImage");
        make_with(&out, &copy, &again, |_, _| {}, packed).unwrap();
        assert_eq!(fs::read(&again).unwrap().len(), made.len());
        // A copy with no levels in it is not made into one.
        fs::remove_file(copy.join("SECT11/L111LEV.MAP")).unwrap();
        let error = make_with(&appimage, &copy, &again, |_, _| {}, packed).unwrap_err();
        assert!(format!("{error}").contains("no levels"));
        assert_eq!(fs::read(&again).unwrap().len(), made.len());
        // Nor is one whose game does not open: the one there stays, and nothing is left beside it.
        fs::write(copy.join("SECT11/L111LEV.MAP"), b"map").unwrap();
        let error = make_with(
            &appimage,
            &copy,
            &again,
            |_, _| {},
            |_| bail!("no textures"),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("does not open: no textures"));
        assert_eq!(fs::read(&again).unwrap().len(), made.len());
        let parts = fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".part"))
            .count();
        assert_eq!(parts, 0);
        fs::remove_dir_all(&folder).unwrap();
    }
}
