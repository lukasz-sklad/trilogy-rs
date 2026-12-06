//! Where the player's copy of the game is when no path is given: the one used last (its path kept in the
//! configuration folder), or the first one found in the usual places: the desktop, downloads and documents folders
//! and `~/Games` first, then the rest of the home folder, memory cards and USB drives.

use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use trilogy_viewer::app::{self, note};

/// A CD image of the game is a few hundred megabytes: smaller or larger files of these kinds are something else.
const IMAGE_SIZES: std::ops::RangeInclusive<u64> = 50_000_000..=900_000_000;
const IMAGE_EXTENSIONS: [&str; 4] = ["iso", "dmg", "bin", "img"];
/// Folders that hold no copy of a game and can be large: build output, packages.
const SKIPPED: [&str; 4] = ["target", "node_modules", "proc", "sys"];
/// How deep to look below each place, and how many entries to look at in each (a home folder can be very large).
const DEPTH: usize = 6;
const ENTRIES: usize = 200_000;

/// The copy to open when none is given: the one used last if it still opens, else the first found (which is then
/// remembered).
pub fn game() -> Result<PathBuf> {
    if let Some(path) = saved_file().and_then(|file| read_saved(&file))
        && opens(&path)
    {
        note(&format!(
            "your copy of the game, as last time: {}",
            path.display()
        ));
        return Ok(path);
    }
    note("looking for your copy of the game…");
    let (first, rest) = places();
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
        bail!(
            "no copy of the game found in your home folder or on removable drives: give its path \
             (a CD image, its cue sheet or the game's folder), as in: trilogy-viewer /path/to/copy.iso"
        );
    };
    note(&format!("found: {}", path.display()));
    remember(&path);
    Ok(path)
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
    let line = text.lines().next()?.trim();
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
fn places() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let Some(home) = home() else {
        return (Vec::new(), removable());
    };
    let user_dirs = config_folder()
        .and_then(|folder| fs::read_to_string(folder.join("user-dirs.dirs")).ok())
        .unwrap_or_default();
    let mut first = likely_folders(&home, &user_dirs);
    first.retain(|folder| folder.is_dir());
    let mut rest = vec![home];
    rest.extend(removable());
    (first, rest)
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
/// CD image of a likely size, or a folder holding the game's files (`GFX/FONT1GFX.BND`, not looked into further).
/// Hidden and build folders are left out, and the ones given to skip; folders are looked through depth first in
/// order of their names.
struct Candidates {
    pending: Vec<(PathBuf, usize)>,
    ready: VecDeque<PathBuf>,
    skip: Vec<PathBuf>,
    entries: usize,
}

impl Candidates {
    fn new(place: &Path, skip: Vec<PathBuf>) -> Self {
        Self {
            pending: vec![(place.to_owned(), 0)],
            ready: VecDeque::new(),
            skip,
            entries: 0,
        }
    }

    /// Looks through `folder`: it is the game's, or what it holds is looked at.
    fn look(&mut self, folder: PathBuf, depth: usize) {
        let Ok(listing) = fs::read_dir(&folder) else {
            return;
        };
        let mut listing: Vec<_> = listing.flatten().collect();
        self.entries += listing.len();
        // Told by the folder's own listing: no lookup for a marker in every folder.
        let holds_the_game = listing.iter().any(|entry| {
            entry.file_name().eq_ignore_ascii_case("GFX")
                && ["FONT1GFX.BND", "font1gfx.bnd"]
                    .iter()
                    .any(|marker| entry.path().join(marker).is_file())
        });
        if holds_the_game {
            self.ready.push_back(folder);
            return;
        }
        listing.sort_by_key(|entry| entry.file_name());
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
                if depth < DEPTH && !SKIPPED.contains(&name.as_ref()) && !self.skip.contains(&path)
                {
                    folders.push(path);
                }
            } else if kind.is_file() && looks_like_an_image(&name, &entry) {
                self.ready.push_back(path);
            }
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
            if self.entries > ENTRIES {
                return None;
            }
            let (folder, depth) = self.pending.pop()?;
            self.look(folder, depth);
        }
    }
}

fn looks_like_an_image(name: &str, entry: &fs::DirEntry) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    IMAGE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
        && entry
            .metadata()
            .is_ok_and(|m| IMAGE_SIZES.contains(&m.len()))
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
    fn finds_images_of_a_likely_size_and_game_folders() {
        let home = scratch("find");
        file(&home.join("Games/alien.ISO"), 132_000_000);
        file(&home.join("Downloads/small.iso"), 1_000);
        file(&home.join("Downloads/huge.img"), 4_000_000_000);
        file(&home.join("Downloads/video.mkv"), 300_000_000);
        file(&home.join(".hidden/hidden.iso"), 132_000_000);
        file(&home.join("code/target/built.bin"), 132_000_000);
        file(&home.join("Copy/TRILOGY/GFX/FONT1GFX.BND"), 10);
        // Inside a game's folder nothing more is looked for.
        file(&home.join("Copy/TRILOGY/CD.ISO"), 132_000_000);
        file(&home.join("a/b/c/d/e/f/g/too-deep.iso"), 132_000_000);
        let found: Vec<_> = Candidates::new(&home, Vec::new()).collect();
        assert_eq!(
            found,
            [home.join("Copy/TRILOGY"), home.join("Games/alien.ISO")]
        );
        // A folder searched already is skipped.
        let found: Vec<_> = Candidates::new(&home, vec![home.join("Copy")]).collect();
        assert_eq!(found, [home.join("Games/alien.ISO")]);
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
        fs::write(&file, "\n").unwrap();
        assert_eq!(read_saved(&file), None);
        fs::remove_dir_all(&folder).unwrap();
    }
}
