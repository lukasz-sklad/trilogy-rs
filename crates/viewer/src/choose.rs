//! The menu where a copy of the game is chosen: shown when none was found, and at ☰ on a gamepad (O on the keyboard)
//! to open another. The places on the left (the home folder and the usual folders in it, memory cards and USB
//! drives, the whole disk), what a folder holds on the right: its folders, CD images and cue sheets. The mouse, the
//! keyboard and a gamepad all work, so it does in Steam's game mode too, where no file dialog opens.
//!
//! Keys: ↑ ↓ (Page Up, Page Down, Home, End) choose, ← → go between the places and the folder, Enter or Space opens,
//! Backspace goes up a folder, Esc back to the game (with none open: up a folder). Gamepad: the D-pad or the left
//! stick chooses, A opens, B goes up a folder, ☰ goes back to the game.

use std::fs;
use std::path::{Path, PathBuf};

use gilrs::Button;
use winit::keyboard::KeyCode;

use crate::bundle::Progress;
use crate::locate::{self, Place};
use crate::pad::PadInput;

/// The window behind the menu when no game is shown (#0b0d0c, as the page; linear, for an sRGB view).
pub const BACKGROUND: wgpu::Color = wgpu::Color {
    r: 0.0033,
    g: 0.0040,
    b: 0.0037,
    a: 1.0,
};
/// The page's green: what holds the game.
const GREEN: egui::Color32 = egui::Color32::from_rgb(0x8f, 0xd3, 0xb0);
/// How many rows Page Up and Page Down go.
const PAGE: isize = 8;
/// A direction held on a gamepad steps once, then after this long again and again, every so often.
const FIRST_REPEAT: f32 = 0.4;
const REPEAT: f32 = 0.1;
/// How far a stick leans to choose.
const LEAN: f32 = 0.5;

/// What was chosen in the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// This copy of the game, to be opened.
    Open(PathBuf),
    /// Back to the game shown.
    Back,
    /// An AppImage with the copy shown in it, to be made beside the one this runs from.
    MakeAppImage,
    Quit,
}

/// The menu's words, in the system's language where it has them (Polish, English).
pub struct Texts {
    pub window_title: &'static str,
    title: &'static str,
    none_found: &'static str,
    in_use: &'static str,
    places: &'static str,
    home: &'static str,
    whole_disk: &'static str,
    back: &'static str,
    make_appimage: &'static str,
    making: &'static str,
    made: &'static str,
    made_after: &'static str,
    not_made: &'static str,
    quit: &'static str,
    open_folder: &'static str,
    up: &'static str,
    nothing: &'static str,
    show_hidden: &'static str,
    hide_hidden: &'static str,
    cannot_read: &'static str,
    not_a_copy: &'static str,
    keys: &'static str,
    keys_with_game: &'static str,
}

const ENGLISH: Texts = Texts {
    window_title: "trilogy-rs: choose your copy of the game",
    title: "Choose your copy of Alien Trilogy",
    none_found: "No copy of the game was found on this computer. Show where it is: a CD image (.iso, .bin with its \
                 .cue, .img, .dmg) or the game's folder.",
    in_use: "Your copy: ",
    places: "Places",
    home: "Home folder",
    whole_disk: "Whole disk",
    back: "Back to the game",
    make_appimage: "Make an AppImage with the game",
    making: "Making an AppImage with your game in it…",
    made: "Done: ",
    made_after: ". Start that one from now on. Your copy of the game is in it: keep it to yourself, never share it.",
    not_made: "The AppImage with the game was not made: ",
    quit: "Quit",
    open_folder: "Open this folder: the game is in it",
    up: "Up a folder",
    nothing: "No folders or CD images here.",
    show_hidden: "Show the hidden ones",
    hide_hidden: "Leave the hidden ones out",
    cannot_read: "This folder cannot be read: ",
    not_a_copy: "this does not open as a copy of the game: ",
    keys: "⏶⏷ choose · ⏴⏵ places / folder · Enter or A: open · Backspace, Esc or B: up a folder",
    keys_with_game: "⏶⏷ choose · ⏴⏵ places / folder · Enter or A: open · Backspace or B: up a folder · \
                     Esc or ☰: back to the game",
};

const POLISH: Texts = Texts {
    window_title: "trilogy-rs: wybierz swoją kopię gry",
    title: "Wybierz swoją kopię Alien Trilogy",
    none_found: "Nie znalazłem na tym komputerze kopii gry. Wskaż, gdzie jest: obraz płyty (.iso, .bin z plikiem \
                 .cue, .img, .dmg) albo folder z grą.",
    in_use: "Twoja kopia: ",
    places: "Miejsca",
    home: "Katalog domowy",
    whole_disk: "Cały dysk",
    back: "Wróć do gry",
    make_appimage: "Stwórz AppImage z grą",
    making: "Tworzę AppImage z Twoją grą w środku…",
    made: "Gotowe: ",
    made_after: ". Od teraz uruchamiaj ten plik. Jest w nim Twoja kopia gry: zachowaj go dla siebie, nikomu go nie \
                 udostępniaj.",
    not_made: "Nie udało się stworzyć AppImage z grą: ",
    quit: "Zakończ",
    open_folder: "Otwórz ten folder: jest w nim gra",
    up: "Folder wyżej",
    nothing: "Nie ma tu folderów ani obrazów płyt.",
    show_hidden: "Pokaż ukryte",
    hide_hidden: "Nie pokazuj ukrytych",
    cannot_read: "Nie da się odczytać folderu: ",
    not_a_copy: "to nie otwiera się jako kopia gry: ",
    keys: "⏶⏷ wybór · ⏴⏵ miejsca / folder · Enter lub A: otwórz · Backspace, Esc lub B: folder wyżej",
    keys_with_game: "⏶⏷ wybór · ⏴⏵ miejsca / folder · Enter lub A: otwórz · Backspace lub B: folder wyżej · \
                     Esc lub ☰: wróć do gry",
};

/// The words in the system's language.
pub fn texts() -> &'static Texts {
    if speaks_polish(|name| std::env::var(name).ok()) {
        &POLISH
    } else {
        &ENGLISH
    }
}

/// Whether the language the system is set to, as the first of `LC_ALL`, `LC_MESSAGES` and `LANG` that is set says
/// (read through `variable`), is Polish.
fn speaks_polish(variable: impl Fn(&str) -> Option<String>) -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| variable(name).filter(|value| !value.is_empty()))
        .is_some_and(|language| language.starts_with("pl"))
}

/// Pixels to a point for the menu in a window `height` pixels high: as the system asks, and at least so large that
/// it fills a TV or a Steam Deck's screen as it does a window 800 pixels high.
pub fn scale(height: u32, system: f32) -> f32 {
    (height as f32 / 800.0).max(system).max(1.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Places = 0,
    Folder = 1,
}

/// A line of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Back,
    Place(Place),
    MakeAppImage,
    Quit,
    /// The folder shown holds the game.
    ThisFolder,
    Up,
    Folder(PathBuf),
    File(PathBuf),
    /// Shows the hidden folders and CD images (their names begin with a dot), how many there are, or leaves them
    /// out again.
    Hidden(usize),
}

impl Row {
    fn path(&self) -> Option<&Path> {
        match self {
            Row::Place(place) => Some(place.path()),
            Row::Folder(path) | Row::File(path) => Some(path),
            _ => None,
        }
    }
}

/// A direction held: one step at once, then after a moment one every so often.
#[derive(Debug, Default)]
struct Repeat {
    direction: i8,
    waited: f32,
}

impl Repeat {
    /// The step to take now, with `direction` held (-1, 0 or 1) for the `seconds` since the last call.
    fn step(&mut self, direction: i8, seconds: f32) -> i8 {
        if direction != self.direction {
            self.direction = direction;
            self.waited = 0.0;
            return direction;
        }
        if direction == 0 {
            return 0;
        }
        self.waited += seconds;
        if self.waited < FIRST_REPEAT {
            return 0;
        }
        self.waited -= REPEAT;
        direction
    }
}

pub struct Chooser {
    texts: &'static Texts,
    places: Vec<Row>,
    folder: PathBuf,
    /// What the folder holds that is shown.
    entries: Vec<Row>,
    side: Side,
    /// The row chosen on each side.
    selected: [usize; 2],
    /// Whether hidden folders and CD images are shown.
    show_hidden: bool,
    /// Above the rows: why the menu is open, or why a copy did not open.
    message: String,
    problem: bool,
    /// The message tells of something done.
    done: bool,
    /// The selection moved: it is scrolled into view.
    moved: bool,
    /// Up or down held on a gamepad.
    vertical: Repeat,
    /// Left or right held on a gamepad (the side changes once each time).
    across: i8,
}

impl Chooser {
    /// The menu, in the folder of `copy` (with it chosen) if there is one, else in the home folder. With
    /// `over_a_game` it goes back to the game shown (`copy`).
    pub fn new(copy: Option<&Path>, over_a_game: bool) -> Self {
        let mut places = Vec::new();
        if over_a_game {
            places.push(Row::Back);
        }
        places.extend(locate::places().into_iter().map(Row::Place));
        places.push(Row::Quit);
        Self::with(texts(), places, copy)
    }

    fn with(texts: &'static Texts, places: Vec<Row>, copy: Option<&Path>) -> Self {
        // A path given from where the program was started is taken from there (whether or not there is anything).
        let copy = copy.map(|copy| std::path::absolute(copy).unwrap_or_else(|_| copy.to_owned()));
        let copy = copy.as_deref();
        let home = places.iter().find_map(|row| match row {
            Row::Place(Place::Home(home)) => Some(home.clone()),
            _ => None,
        });
        let folder = copy
            .and_then(Path::parent)
            .filter(|folder| folder.is_dir())
            .map(Path::to_owned)
            .or(home)
            .unwrap_or_else(|| PathBuf::from("/"));
        let over_a_game = places.first() == Some(&Row::Back);
        let message = match copy {
            Some(copy) if over_a_game => format!("{}{}", texts.in_use, copy.display()),
            _ => texts.none_found.to_owned(),
        };
        let mut chooser = Self {
            texts,
            places,
            folder: folder.clone(),
            entries: Vec::new(),
            side: Side::Folder,
            selected: [0; 2],
            show_hidden: false,
            message,
            problem: false,
            done: false,
            moved: true,
            vertical: Repeat::default(),
            across: 0,
        };
        chooser.enter(folder, copy);
        chooser
    }

    /// The menu's words.
    pub fn texts(&self) -> &'static Texts {
        self.texts
    }

    /// Offers to make an AppImage with the copy shown in it (a row above quitting).
    pub fn offer_appimage(mut self) -> Self {
        let at = self.places.len() - usize::from(self.places.last() == Some(&Row::Quit));
        self.places.insert(at, Row::MakeAppImage);
        self
    }

    /// Says how the making of the AppImage with the game goes.
    pub fn show_making(&mut self, progress: &Progress) {
        let texts = self.texts;
        (self.message, self.problem, self.done) = match progress {
            Progress::Files(done, of) if *of > 0 => (
                format!("{} {}%", texts.making, done * 100 / of),
                false,
                false,
            ),
            Progress::Files(..) => (texts.making.to_owned(), false, false),
            Progress::Done(path) => (
                format!("{}{}{}", texts.made, path.display(), texts.made_after),
                false,
                true,
            ),
            Progress::Failed(error) => (format!("{}{error}", texts.not_made), true, false),
        };
    }

    /// Whether there is a game to go back to.
    fn over_a_game(&self) -> bool {
        self.places.first() == Some(&Row::Back)
    }

    /// Says why `path` did not open.
    pub fn problem(&mut self, path: &Path, error: &anyhow::Error) {
        self.message = format!("{}: {}{error:#}", path.display(), self.texts.not_a_copy);
        self.problem = true;
        self.done = false;
    }

    /// Shows what `folder` holds, with `select` chosen if it is there, else the way to open the folder as the game,
    /// else the first folder or CD image in it. A folder that cannot be read is not gone into.
    fn enter(&mut self, folder: PathBuf, select: Option<&Path>) {
        let listing = match fs::read_dir(&folder) {
            Ok(listing) => listing,
            Err(error) => {
                self.message = format!("{}{}: {error}", self.texts.cannot_read, folder.display());
                self.problem = true;
                return;
            }
        };
        let mut folders = Vec::new();
        let mut files = Vec::new();
        let mut hidden = 0;
        for entry in listing.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = entry.path();
            // A link to a folder is a folder.
            let folder = path.is_dir();
            if !folder && !locate::shown(&name, &entry) {
                continue;
            }
            if name.starts_with('.') {
                hidden += 1;
                if !self.show_hidden {
                    continue;
                }
            }
            if folder {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
        let by_name = |path: &PathBuf| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
        };
        folders.sort_by_key(by_name);
        files.sort_by_key(by_name);
        let mut entries = Vec::new();
        if locate::holds_the_game(&folder) {
            entries.push(Row::ThisFolder);
        }
        if folder.parent().is_some() {
            entries.push(Row::Up);
        }
        entries.extend(folders.into_iter().map(Row::Folder));
        entries.extend(files.into_iter().map(Row::File));
        if hidden > 0 {
            entries.push(Row::Hidden(hidden));
        }
        self.selected[Side::Folder as usize] = select
            .and_then(|select| entries.iter().position(|row| row.path() == Some(select)))
            .or_else(|| {
                entries
                    .iter()
                    .position(|row| !matches!(row, Row::Up | Row::Hidden(_)))
            })
            .unwrap_or(0);
        self.entries = entries;
        self.folder = folder;
        self.side = Side::Folder;
        self.moved = true;
    }

    fn up(&mut self) {
        if let Some(parent) = self.folder.parent() {
            let from = self.folder.clone();
            self.enter(parent.to_owned(), Some(&from));
        }
    }

    fn rows(&self, side: Side) -> &[Row] {
        match side {
            Side::Places => &self.places,
            Side::Folder => &self.entries,
        }
    }

    fn step(&mut self, by: isize) {
        let count = self.rows(self.side).len() as isize;
        if count == 0 {
            return;
        }
        let selected = &mut self.selected[self.side as usize];
        *selected = (*selected as isize).saturating_add(by).clamp(0, count - 1) as usize;
        self.moved = true;
    }

    fn go_to(&mut self, side: Side) {
        if !self.rows(side).is_empty() {
            self.side = side;
            self.moved = true;
        }
    }

    /// Does what the chosen row is for.
    fn activate(&mut self) -> Option<Choice> {
        let row = self
            .rows(self.side)
            .get(self.selected[self.side as usize])?
            .clone();
        match row {
            Row::Back => return Some(Choice::Back),
            Row::MakeAppImage => return Some(Choice::MakeAppImage),
            Row::Quit => return Some(Choice::Quit),
            Row::ThisFolder => return Some(Choice::Open(self.folder.clone())),
            Row::File(path) => return Some(Choice::Open(path)),
            Row::Place(place) => self.enter(place.path().to_owned(), None),
            Row::Folder(path) => self.enter(path, None),
            Row::Up => self.up(),
            Row::Hidden(_) => {
                self.show_hidden = !self.show_hidden;
                self.enter(self.folder.clone(), None);
                // Where it was, to switch back at once.
                if let Some(at) = self
                    .entries
                    .iter()
                    .position(|row| matches!(row, Row::Hidden(_)))
                {
                    self.selected[Side::Folder as usize] = at;
                }
            }
        }
        None
    }

    /// Esc: back to the game, or with none, up a folder.
    fn back(&mut self) -> Option<Choice> {
        if self.over_a_game() {
            return Some(Choice::Back);
        }
        self.up();
        None
    }

    /// What a key pressed (or held: `repeat`) does.
    pub fn key(&mut self, key: KeyCode, repeat: bool) -> Option<Choice> {
        match key {
            KeyCode::ArrowUp => self.step(-1),
            KeyCode::ArrowDown => self.step(1),
            KeyCode::PageUp => self.step(-PAGE),
            KeyCode::PageDown => self.step(PAGE),
            KeyCode::Home => self.step(isize::MIN),
            KeyCode::End => self.step(isize::MAX),
            KeyCode::ArrowLeft => self.go_to(Side::Places),
            KeyCode::ArrowRight => self.go_to(Side::Folder),
            // Not again and again while held.
            _ if repeat => {}
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => return self.activate(),
            KeyCode::Backspace => self.up(),
            KeyCode::Escape => return self.back(),
            _ => {}
        }
        None
    }

    /// What the gamepads did in the `seconds` since the last frame.
    pub fn pad(&mut self, input: &PadInput, seconds: f32) -> Option<Choice> {
        let [across, ahead] = input.moving;
        let vertical = if input.forward || ahead > LEAN {
            -1
        } else if input.back || ahead < -LEAN {
            1
        } else {
            0
        };
        let step = self.vertical.step(vertical, seconds);
        if step != 0 {
            self.step(step.into());
        }
        let sideways = if input.turn_left || across < -LEAN {
            -1
        } else if input.turn_right || across > LEAN {
            1
        } else {
            0
        };
        if sideways != self.across {
            self.across = sideways;
            match sideways {
                -1 => self.go_to(Side::Places),
                1 => self.go_to(Side::Folder),
                _ => {}
            }
        }
        for button in &input.buttons {
            let choice = match button {
                Button::South => self.activate(),
                Button::East => {
                    self.up();
                    None
                }
                Button::Start => self.over_a_game().then_some(Choice::Back),
                _ => None,
            };
            if choice.is_some() {
                return choice;
            }
        }
        None
    }

    /// Lays the menu out, and says what was clicked.
    pub fn ui(&mut self, ui: &mut egui::Ui) -> Option<Choice> {
        let texts = self.texts;
        // Over the game, the game shows through, darkened.
        let fill = if self.over_a_game() {
            egui::Color32::from_black_alpha(220)
        } else {
            ui.visuals().panel_fill
        };
        let mut clicked = None;
        egui::Panel::top("menu message")
            .frame(egui::Frame::side_top_panel(ui.style()).fill(fill))
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.heading(texts.title);
                let message = egui::RichText::new(&self.message);
                ui.label(if self.problem {
                    message.color(ui.visuals().error_fg_color)
                } else if self.done {
                    message.color(GREEN)
                } else {
                    message
                });
                ui.add_space(4.0);
            });
        egui::Panel::bottom("menu keys")
            .frame(egui::Frame::side_top_panel(ui.style()).fill(fill))
            .show(ui, |ui| {
                ui.add_space(2.0);
                ui.weak(if self.over_a_game() {
                    texts.keys_with_game
                } else {
                    texts.keys
                });
                ui.add_space(2.0);
            });
        let width = (ui.available_width() * 0.3).clamp(160.0, 320.0);
        egui::Panel::left("menu places")
            .resizable(false)
            .exact_size(width)
            .frame(egui::Frame::side_top_panel(ui.style()).fill(fill))
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.strong(texts.places);
                self.rows_ui(ui, Side::Places, &mut clicked);
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).fill(fill))
            .show(ui, |ui| {
                ui.strong(self.folder.display().to_string());
                if !self
                    .entries
                    .iter()
                    .any(|row| matches!(row, Row::Folder(_) | Row::File(_)))
                {
                    ui.weak(texts.nothing);
                }
                self.rows_ui(ui, Side::Folder, &mut clicked);
            });
        self.moved = false;
        let (side, index) = clicked?;
        self.side = side;
        self.selected[side as usize] = index;
        self.activate()
    }

    /// The rows of one side, one under another across its width, scrolled if they do not fit.
    fn rows_ui(&self, ui: &mut egui::Ui, side: Side, clicked: &mut Option<(Side, usize)>) {
        egui::ScrollArea::vertical()
            .id_salt(side as usize)
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    for (index, row) in self.rows(side).iter().enumerate() {
                        let selected = self.side == side && self.selected[side as usize] == index;
                        let response = ui.add(egui::Button::selectable(selected, self.label(row)));
                        if selected && self.moved {
                            response.scroll_to_me(Some(egui::Align::Center));
                        }
                        if response.clicked() {
                            *clicked = Some((side, index));
                        }
                    }
                });
            });
    }

    fn label(&self, row: &Row) -> egui::RichText {
        let texts = self.texts;
        let name = |path: &Path| {
            path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        };
        let text = match row {
            Row::Back => format!("⏴ {}", texts.back),
            Row::Place(Place::Home(_)) => format!("🏠 {}", texts.home),
            Row::Place(Place::Folder(path)) => format!("📁 {}", name(path)),
            Row::Place(Place::Drive(path)) => format!("💾 {}", name(path)),
            Row::Place(Place::Root(path)) => format!("🖴 {} ({})", texts.whole_disk, path.display()),
            Row::MakeAppImage => format!("📦 {}", texts.make_appimage),
            Row::Quit => format!("🗙 {}", texts.quit),
            Row::ThisFolder => {
                return egui::RichText::new(format!("▶ {}", texts.open_folder)).color(GREEN);
            }
            Row::Up => format!("⏶ {}", texts.up),
            Row::Folder(path) => format!("📁 {}", name(path)),
            Row::File(path) => format!("💿 {}", name(path)),
            Row::Hidden(_) if self.show_hidden => format!("👁 {}", texts.hide_hidden),
            Row::Hidden(count) => format!("👁 {} ({count})", texts.show_hidden),
        };
        egui::RichText::new(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("trilogy-choose-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn file(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    fn places(home: &Path, over_a_game: bool) -> Vec<Row> {
        let mut places = Vec::new();
        if over_a_game {
            places.push(Row::Back);
        }
        places.push(Row::Place(Place::Home(home.to_owned())));
        places.push(Row::Quit);
        places
    }

    #[test]
    fn shows_folders_then_cd_images_and_goes_in_and_out() {
        let home = scratch("browse");
        file(&home.join("b/inside.txt"));
        file(&home.join("A/inside.txt"));
        file(&home.join("notes.txt"));
        file(&home.join("Disc.ISO"));
        file(&home.join(".hidden/x.iso"));
        let mut chooser = Chooser::with(&ENGLISH, places(&home, false), None);
        assert_eq!(chooser.folder, home);
        assert_eq!(
            chooser.entries,
            [
                Row::Up,
                Row::Folder(home.join("A")),
                Row::Folder(home.join("b")),
                Row::File(home.join("Disc.ISO")),
                Row::Hidden(1),
            ]
        );
        // The first folder is chosen, not the way up. Down to `b` (held), into it, and back up: `b` is chosen again.
        assert_eq!(chooser.selected[Side::Folder as usize], 1);
        chooser.key(KeyCode::ArrowDown, true);
        assert_eq!(chooser.key(KeyCode::Enter, false), None);
        assert_eq!(chooser.folder, home.join("b"));
        assert_eq!(chooser.entries, [Row::Up]);
        // Esc with no game goes up a folder.
        assert_eq!(chooser.key(KeyCode::Escape, false), None);
        assert_eq!(chooser.folder, home);
        assert_eq!(chooser.selected[Side::Folder as usize], 2);
        // The hidden ones, shown and left out again; the row stays chosen.
        chooser.key(KeyCode::End, false);
        chooser.key(KeyCode::Enter, false);
        assert_eq!(chooser.entries[1], Row::Folder(home.join(".hidden")));
        assert_eq!(chooser.entries[chooser.selected[1]], Row::Hidden(1));
        chooser.key(KeyCode::Enter, false);
        assert_eq!(chooser.entries.len(), 5);
        // A CD image is chosen to be opened, but not again and again while Enter is held.
        chooser.key(KeyCode::ArrowUp, false);
        assert_eq!(chooser.key(KeyCode::Enter, true), None);
        assert_eq!(
            chooser.key(KeyCode::Enter, false),
            Some(Choice::Open(home.join("Disc.ISO")))
        );
        // The places: home, then quitting.
        chooser.key(KeyCode::ArrowLeft, false);
        chooser.key(KeyCode::PageDown, false);
        assert_eq!(chooser.key(KeyCode::Space, false), Some(Choice::Quit));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_game_folder_is_opened_from_inside_and_the_menu_goes_back_to_the_game() {
        let home = scratch("game");
        file(&home.join("Trilogy/Gfx/font1gfx.bnd"));
        let copy = home.join("Trilogy");
        let mut chooser = Chooser::with(&ENGLISH, places(&home, true), Some(&copy));
        assert!(chooser.message.ends_with(&copy.display().to_string()));
        // The copy shown is chosen, in its folder.
        assert_eq!(
            chooser.entries[chooser.selected[1]],
            Row::Folder(copy.clone())
        );
        assert_eq!(chooser.key(KeyCode::Enter, false), None);
        assert_eq!(chooser.entries[0], Row::ThisFolder);
        assert_eq!(
            chooser.key(KeyCode::Enter, false),
            Some(Choice::Open(copy.clone()))
        );
        assert_eq!(chooser.key(KeyCode::Escape, false), Some(Choice::Back));
        // ☰ goes back to the game too, and only when there is one.
        let start = PadInput {
            buttons: vec![Button::Start],
            ..Default::default()
        };
        assert_eq!(chooser.pad(&start, 0.0), Some(Choice::Back));
        let mut without = Chooser::with(&ENGLISH, places(&home, false), None);
        assert_eq!(without.pad(&start, 0.0), None);
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn an_appimage_with_the_game_is_offered_above_quitting_and_its_making_told() {
        let home = scratch("appimage");
        let mut chooser = Chooser::with(&ENGLISH, places(&home, true), None).offer_appimage();
        assert_eq!(chooser.places[chooser.places.len() - 2], Row::MakeAppImage);
        chooser.key(KeyCode::ArrowLeft, false);
        chooser.key(KeyCode::End, false);
        chooser.key(KeyCode::ArrowUp, false);
        assert_eq!(
            chooser.key(KeyCode::Enter, false),
            Some(Choice::MakeAppImage)
        );
        chooser.show_making(&Progress::Files(0, 0));
        assert_eq!(chooser.message, ENGLISH.making);
        chooser.show_making(&Progress::Files(1, 3));
        assert!(chooser.message.ends_with(" 33%"));
        chooser.show_making(&Progress::Done(home.join("game.AppImage")));
        assert!(chooser.done && !chooser.problem);
        assert!(chooser.message.contains("game.AppImage"));
        chooser.show_making(&Progress::Failed("no room".into()));
        assert!(chooser.problem && !chooser.done);
        assert!(chooser.message.ends_with("no room"));
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_copy_named_from_where_the_program_started_is_found_there() {
        let here = std::env::current_dir().unwrap();
        let chooser = Chooser::with(&ENGLISH, Vec::new(), Some(Path::new("missing.iso")));
        assert_eq!(chooser.folder, here);
    }

    #[test]
    fn a_gamepad_chooses_with_the_d_pad_or_the_stick() {
        let home = scratch("pad");
        for name in ["a", "b", "c", "d"] {
            file(&home.join(name).join("x"));
        }
        let mut chooser = Chooser::with(&ENGLISH, places(&home, false), None);
        let stick_down = PadInput {
            moving: [0.0, -0.9],
            ..Default::default()
        };
        // `a` first. At once one step, then nothing until it has been held a while, then one every so often.
        assert_eq!(chooser.selected[1], 1);
        chooser.pad(&stick_down, 0.016);
        assert_eq!(chooser.selected[1], 2);
        chooser.pad(&stick_down, 0.3);
        assert_eq!(chooser.selected[1], 2);
        chooser.pad(&stick_down, 0.15);
        assert_eq!(chooser.selected[1], 3);
        chooser.pad(&stick_down, 0.1);
        assert_eq!(chooser.selected[1], 4);
        // Let go, then the D-pad up: one step.
        chooser.pad(&PadInput::default(), 0.016);
        let up = PadInput {
            forward: true,
            ..Default::default()
        };
        chooser.pad(&up, 0.016);
        assert_eq!(chooser.selected[1], 3);
        // A goes into the folder chosen (`c`), B back up.
        let press = |button| PadInput {
            buttons: vec![button],
            ..Default::default()
        };
        chooser.pad(&press(Button::South), 0.016);
        assert_eq!(chooser.folder, home.join("c"));
        chooser.pad(&press(Button::East), 0.016);
        assert_eq!(chooser.folder, home);
        // Left to the places, once however long it is held.
        let left = PadInput {
            turn_left: true,
            ..Default::default()
        };
        chooser.pad(&left, 0.016);
        assert_eq!(chooser.side, Side::Places);
        chooser.pad(&left, 1.0);
        assert_eq!(chooser.side, Side::Places);
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_language_is_the_systems() {
        let set = |values: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                values
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert!(speaks_polish(set(&[("LANG", "pl_PL.UTF-8")])));
        assert!(!speaks_polish(set(&[("LANG", "en_US.UTF-8")])));
        assert!(!speaks_polish(set(&[
            ("LC_ALL", "C"),
            ("LANG", "pl_PL.UTF-8")
        ])));
        assert!(speaks_polish(set(&[
            ("LC_ALL", ""),
            ("LANG", "pl_PL.UTF-8")
        ])));
        assert!(!speaks_polish(set(&[])));
    }

    #[test]
    fn the_menu_is_large_enough_on_a_tv() {
        assert_eq!(scale(800, 1.0), 1.0);
        assert_eq!(scale(2160, 1.0), 2.7);
        assert_eq!(scale(600, 1.0), 1.0);
        assert_eq!(scale(1080, 2.0), 2.0);
    }
}
