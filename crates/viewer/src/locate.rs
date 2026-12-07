//! Where the player's copy of the game is when no path is given: the one used last (its path kept in the
//! configuration folder), or the first one found in the usual places: the desktop, downloads and documents folders
//! and `~/Games` first, then the rest of the home folder, memory cards and USB drives. Also what the menu shows to
//! choose one from: the places, and what in a folder may be a copy.

use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::app::{self, note};

/// A CD image of the game is a few hundred megabytes: smaller or larger files of these kinds are something else.
const IMAGE_SIZES: std::ops::RangeInclusive<u64> = 50_000_000..=900_000_000;
const IMAGE_EXTENSIONS: [&str; 4] = ["iso", "dmg", "bin", "img"];
/// A cue sheet, which names the image and where its data track starts in it, is short text: some are named `.dat`.
const SHEET_SIZES: std::ops::RangeInclusive<u64> = 1..=64 * 1024;
const SHEET_EXTENSIONS: [&str; 2] = ["cue", "dat"];
/// Folders that hold no copy of a game and can be large: build output, packages.
const SKIPPED: [&str; 4] = ["target", "node_modules", "proc", "sys"];
/// How deep to look below each place, and how many entries to look at in each (a home folder can be very large).
const DEPTH: usize = 6;
const ENTRIES: usize = 200_000;

/// The copy to open when none is given: the one used last if it still opens, else the first found (which is then
/// remembered). None when there is none to be found.
pub fn game() -> Option<PathBuf> {
    if let Some(path) = saved_file().and_then(|file| read_saved(&file))
        && opens(&path)
    {
        note(&format!(
            "your copy of the game, as last time: {}",
            path.display()
        ));
        return Some(path);
    }
    note("looking for your copy of the game…");
    let (first, rest) = search_places();
    let found = first
        .iter()
        .map(|place| Candidates::new(place, Vec::new()))
        .chain(
            rest.iter()
                .map(|place| Candidates::new(place, first.clone())),
        )
        .flatten()
        .find(|path| opens(path));
    let Some(path) = found else {
        note("no copy of the game found in your home folder or on removable drives");
        return None;
    };
    note(&format!("found: {}", path.display()));
    remember(&path);
    Some(path)
}

/// Keeps `path` as the copy to open next time (when it is not already), saying so if it cannot.
pub fn remember(path: &Path) {
    let Some(file) = saved_file() else { return };
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if read_saved(&file).as_deref() == Some(path.as_path()) {
        return;
    }
    if let Err(error) = save(&file, &path) {
        note(&format!(
            "could not remember the game's path in {}: {error}",
            file.display()
        ));
    }
}

fn config_folder() -> Option<PathBuf> {
    #[cfg(windows)]
    return std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    return std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".config")));
}

/// Where programs keep what they make for their user (saved games): the application data folder on Windows, else
/// `$XDG_DATA_HOME` or `~/.local/share`.
pub fn data_folder() -> Option<PathBuf> {
    #[cfg(windows)]
    return std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    return std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".local").join("share")));
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// The file keeping the path of the copy used last: `trilogy-rs/game` in the configuration folder.
fn saved_file() -> Option<PathBuf> {
    config_folder().map(|folder| folder.join("trilogy-rs").join("game"))
}

fn read_saved(file: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(file).ok()?;
    // A name can end in a space: only the line break goes.
    let line = text.lines().next()?;
    (!line.is_empty()).then(|| PathBuf::from(line))
}

fn save(file: &Path, path: &Path) -> io::Result<()> {
    let Some(text) = path.to_str() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the path is not UTF-8",
        ));
    };
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, format!("{text}\n"))
}

/// Whether `path` opens as the game, with levels in it.
fn opens(path: &Path) -> bool {
    trilogy_vfs::open_game(path).is_ok_and(|game| !app::levels(&game).is_empty())
}

/// Where to look: first the folders a copy is most likely in, then the rest (the home folder without those, and
/// removable drives: on SteamOS a memory card is under /run/media).
fn search_places() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let Some(home) = home() else {
        return (Vec::new(), removable());
    };
    let first = existing_likely_folders(&home);
    let mut rest = vec![home];
    rest.extend(removable());
    (first, rest)
}

fn existing_likely_folders(home: &Path) -> Vec<PathBuf> {
    let user_dirs = config_folder()
        .and_then(|folder| fs::read_to_string(folder.join("user-dirs.dirs")).ok())
        .unwrap_or_default();
    let mut folders = likely_folders(home, &user_dirs);
    folders.retain(|folder| folder.is_dir());
    folders
}

/// A place the menu offers to look in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Home(PathBuf),
    /// One of the usual folders: the desktop, downloads, documents, games.
    Folder(PathBuf),
    /// A memory card, a USB drive, a disc: what is mounted under /run/media, /media or /mnt (another drive letter
    /// on Windows).
    Drive(PathBuf),
    /// The whole disk: / (C:\ on Windows).
    Root(PathBuf),
}

impl Place {
    pub fn path(&self) -> &Path {
        match self {
            Place::Home(path) | Place::Folder(path) | Place::Drive(path) | Place::Root(path) => {
                path
            }
        }
    }
}

/// The places the menu offers: the home folder and the usual folders in it, the drives, the whole disk.
pub fn places() -> Vec<Place> {
    let mut places = Vec::new();
    if let Some(home) = home() {
        places.extend(
            existing_likely_folders(&home)
                .into_iter()
                .map(Place::Folder),
        );
        places.insert(0, Place::Home(home));
    }
    places.extend(drives().into_iter().map(Place::Drive));
    #[cfg(windows)]
    places.push(Place::Root(PathBuf::from("C:\\")));
    #[cfg(not(windows))]
    places.push(Place::Root(PathBuf::from("/")));
    places
}

/// The drives mounted for the user: a folder under /run/media, /media or /mnt (or one level deeper, in the user's
/// own folder there) that is on another device than the folder it is in.
#[cfg(unix)]
fn drives() -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let device = |path: &Path| fs::metadata(path).ok().map(|m| m.dev());
    let sorted = |folder: &Path| {
        let mut folders: Vec<PathBuf> = fs::read_dir(folder)
            .map(|listing| listing.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        folders.retain(|path| path.is_dir());
        folders.sort();
        folders
    };
    let mut drives = Vec::new();
    for base in removable() {
        let Some(outer) = device(&base) else { continue };
        for folder in sorted(&base) {
            let Some(inner) = device(&folder) else {
                continue;
            };
            if inner != outer {
                drives.push(folder);
                continue;
            }
            for deeper in sorted(&folder) {
                if device(&deeper).is_some_and(|d| d != inner) {
                    drives.push(deeper);
                }
            }
        }
    }
    drives
}

/// The drive letters there are besides C:.
#[cfg(windows)]
fn drives() -> Vec<PathBuf> {
    (b'D'..=b'Z')
        .map(|letter| PathBuf::from(format!("{}:\\", letter as char)))
        .filter(|drive| drive.is_dir())
        .collect()
}

#[cfg(not(any(unix, windows)))]
fn drives() -> Vec<PathBuf> {
    Vec::new()
}

/// Whether `folder` holds the game's files: a `GFX` folder with the game's first font in it (named in any case).
pub fn holds_the_game(folder: &Path) -> bool {
    let Ok(listing) = fs::read_dir(folder) else {
        return false;
    };
    let mut left = ENTRIES;
    listing.flatten().any(|entry| {
        entry.file_name().eq_ignore_ascii_case("GFX")
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
            && holds_the_marker(&entry.path(), &mut left)
    })
}

/// Whether the menu shows a file to choose: a CD image (of any size: the player knows best), or what may be a cue
/// sheet.
pub fn shown(name: &str, entry: &fs::DirEntry) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    let extension = extension.to_ascii_lowercase();
    if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        return true;
    }
    SHEET_EXTENSIONS.contains(&extension.as_str())
        && entry
            .metadata()
            .is_ok_and(|m| SHEET_SIZES.contains(&m.len()))
}

fn removable() -> Vec<PathBuf> {
    #[cfg(windows)]
    return Vec::new();
    #[cfg(not(windows))]
    return ["/run/media", "/media", "/mnt"].map(PathBuf::from).to_vec();
}

/// The desktop, downloads and documents folders as `user-dirs.dirs` names them (in the system's language), else
/// their English names, and the games folders.
fn likely_folders(home: &Path, user_dirs: &str) -> Vec<PathBuf> {
    let named = |key: &str, default: &str| {
        user_dirs
            .lines()
            .find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
            .map(|value| value.trim().trim_matches('"'))
            .and_then(|value| match value.strip_prefix("$HOME") {
                Some(rest) => Some(home.join(rest.trim_start_matches('/'))),
                None => value.starts_with('/').then(|| PathBuf::from(value)),
            })
            .unwrap_or_else(|| home.join(default))
    };
    let mut folders = vec![
        named("XDG_DESKTOP_DIR", "Desktop"),
        named("XDG_DOWNLOAD_DIR", "Downloads"),
        named("XDG_DOCUMENTS_DIR", "Documents"),
        home.join("Games"),
        home.join("games"),
    ];
    // The home folder itself is the rest's to search.
    folders.retain(|folder| folder != home);
    folders.dedup();
    folders
}

/// What under a place looks like a copy of the game, before it is opened to be sure, found as it is looked for: a
/// CD image of a likely size, a cue sheet, or a folder holding the game's files (`GFX/FONT1GFX.BND`, in any case).
/// In each folder its images come first, then the folder itself, then what is in its folders: these are looked through
/// depth first in order of their names, and only when asked for more, so a game's folder that opens is not looked
/// into. Hidden and build folders are left out, and the ones given to skip.
struct Candidates {
    pending: Vec<(PathBuf, usize)>,
    ready: VecDeque<PathBuf>,
    skip: Vec<PathBuf>,
    /// How many more entries may be looked at.
    left: usize,
}

impl Candidates {
    fn new(place: &Path, skip: Vec<PathBuf>) -> Self {
        Self {
            pending: vec![(place.to_owned(), 0)],
            ready: VecDeque::new(),
            skip,
            left: ENTRIES,
        }
    }

    /// Looks through `folder`: what in it may be a copy is made ready, and its folders are left for later.
    fn look(&mut self, folder: PathBuf, depth: usize) {
        let Ok(listing) = fs::read_dir(&folder) else {
            return;
        };
        // Not more than is left to look at, even of a folder of millions.
        let mut listing: Vec<_> = listing.flatten().take(self.left).collect();
        self.left -= listing.len();
        listing.sort_by_key(|entry| entry.file_name());
        let mut holds_the_game = false;
        let mut folders = Vec::new();
        for entry in listing {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                holds_the_game |=
                    name.eq_ignore_ascii_case("GFX") && holds_the_marker(&path, &mut self.left);
                if depth < DEPTH && !SKIPPED.contains(&name.as_ref()) && !self.skip.contains(&path)
                {
                    folders.push(path);
                }
            } else if kind.is_file() && may_be_a_copy(&name, &entry) {
                self.ready.push_back(path);
            }
        }
        if holds_the_game {
            self.ready.push_back(folder);
        }
        // Depth first, in name order: the stack takes the last pushed first.
        self.pending
            .extend(folders.into_iter().rev().map(|path| (path, depth + 1)));
    }
}

impl Iterator for Candidates {
    type Item = PathBuf;

    fn next(&mut self) -> Option<PathBuf> {
        loop {
            if let Some(found) = self.ready.pop_front() {
                return Some(found);
            }
            if self.left == 0 {
                return None;
            }
            let (folder, depth) = self.pending.pop()?;
            self.look(folder, depth);
        }
    }
}

/// Whether a `GFX` folder holds the game's first font, named in any case (the game's files are found so). What it
/// looks at counts against the entries `left` to look at.
fn holds_the_marker(gfx: &Path, left: &mut usize) -> bool {
    let Ok(listing) = fs::read_dir(gfx) else {
        return false;
    };
    for entry in listing.flatten() {
        if *left == 0 {
            return false;
        }
        *left -= 1;
        if entry.file_name().eq_ignore_ascii_case("FONT1GFX.BND") {
            return true;
        }
    }
    false
}

/// A CD image of a likely size, or what may be a cue sheet.
fn may_be_a_copy(name: &str, entry: &fs::DirEntry) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    let extension = extension.to_ascii_lowercase();
    let sizes = if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        IMAGE_SIZES
    } else if SHEET_EXTENSIONS.contains(&extension.as_str()) {
        SHEET_SIZES
    } else {
        return false;
    };
    entry.metadata().is_ok_and(|m| sizes.contains(&m.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty folder of the test's own under the system's temporary folder.
    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("trilogy-locate-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A file of `size` bytes that takes no room (sparse).
    fn file(path: &Path, size: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(path).unwrap().set_len(size).unwrap();
    }

    #[test]
    fn finds_images_of_a_likely_size_cue_sheets_and_game_folders() {
        let home = scratch("find");
        file(&home.join("Games/alien.ISO"), 132_000_000);
        file(&home.join("Downloads/small.iso"), 1_000);
        file(&home.join("Downloads/huge.img"), 4_000_000_000);
        file(&home.join("Downloads/video.mkv"), 300_000_000);
        file(&home.join("Downloads/large.cue"), 1_000_000);
        file(&home.join(".hidden/hidden.iso"), 132_000_000);
        file(&home.join("code/target/built.bin"), 132_000_000);
        // The game's files, named in any case: an image beside them comes first, and what is in its folders after.
        file(&home.join("Copy/Trilogy/Gfx/Font1Gfx.Bnd"), 10);
        file(&home.join("Copy/Trilogy/CD.ISO"), 132_000_000);
        file(&home.join("Copy/Trilogy/Backup/disc.cue"), 200);
        file(&home.join("a/b/c/d/e/f/g/too-deep.iso"), 132_000_000);
        let found: Vec<_> = Candidates::new(&home, Vec::new()).collect();
        assert_eq!(
            found,
            [
                home.join("Copy/Trilogy/CD.ISO"),
                home.join("Copy/Trilogy"),
                home.join("Copy/Trilogy/Backup/disc.cue"),
                home.join("Games/alien.ISO"),
            ]
        );
        // A folder searched already is skipped.
        let found: Vec<_> = Candidates::new(&home, vec![home.join("Copy")]).collect();
        assert_eq!(found, [home.join("Games/alien.ISO")]);
        // Looking is over once a game's folder opens: nothing in it is looked through.
        let mut candidates = Candidates::new(&home, Vec::new());
        assert_eq!(candidates.nth(1), Some(home.join("Copy/Trilogy")));
        assert!(candidates.ready.is_empty());
        assert!(
            candidates
                .pending
                .contains(&(home.join("Copy/Trilogy/Backup"), 3))
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn looks_at_no_more_entries_than_allowed() {
        let home = scratch("many");
        for n in 0..5 {
            file(&home.join(format!("many/{n}.iso")), 132_000_000);
        }
        let mut candidates = Candidates::new(&home, Vec::new());
        candidates.left = 4;
        // The folder `many` is one, so three images are left.
        assert_eq!(candidates.count(), 3);
        // Looking for the game's marker counts too.
        for n in 0..5 {
            file(&home.join(format!("GFX/{n}.BND")), 10);
        }
        let mut left = 3;
        assert!(!holds_the_marker(&home.join("GFX"), &mut left));
        assert_eq!(left, 0);
        file(&home.join("Gfx2/font1gfx.bnd"), 10);
        let mut left = 10;
        assert!(holds_the_marker(&home.join("Gfx2"), &mut left));
        assert_eq!(left, 9);
        let mut left = 0;
        assert!(!holds_the_marker(&home.join("Gfx2"), &mut left));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn looks_first_where_the_system_keeps_downloads_and_documents() {
        let home = Path::new("/home/gracz");
        let user_dirs = "# written by xdg-user-dirs-update\n\
                         XDG_DESKTOP_DIR=\"$HOME/Pulpit\"\n\
                         XDG_DOWNLOAD_DIR=\"$HOME/Pobrane\"\n\
                         XDG_DOCUMENTS_DIR=\"$HOME\"\n";
        assert_eq!(
            likely_folders(home, user_dirs),
            [
                home.join("Pulpit"),
                home.join("Pobrane"),
                home.join("Games"),
                home.join("games"),
            ]
        );
        // Without the file, the English names.
        assert_eq!(
            likely_folders(home, "")[..3],
            [
                home.join("Desktop"),
                home.join("Downloads"),
                home.join("Documents"),
            ]
        );
    }

    #[test]
    fn remembers_a_path() {
        let folder = scratch("saved");
        let file = folder.join("config/trilogy-rs/game");
        assert_eq!(read_saved(&file), None);
        save(&file, Path::new("/games/alien trilogy.iso")).unwrap();
        assert_eq!(
            read_saved(&file),
            Some(PathBuf::from("/games/alien trilogy.iso"))
        );
        // A name can end in a space.
        save(&file, Path::new("/games/Copy ")).unwrap();
        assert_eq!(read_saved(&file), Some(PathBuf::from("/games/Copy ")));
        fs::write(&file, "\n").unwrap();
        assert_eq!(read_saved(&file), None);
        fs::remove_dir_all(&folder).unwrap();
    }
}
