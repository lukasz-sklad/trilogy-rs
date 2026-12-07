//! Saved games, as the PC release keeps them ([`trilogy_formats::save`]): ten slots, each a file `TRIL.SG0` to
//! `TRIL.SG9` (on the desktop in `trilogy-rs` of the user's data folder, where a DOS game's saves can be put too; in
//! the browser in its storage). Saving keeps the mission and what the player carries now, as the game's menu does;
//! loading starts that mission from its start with it.
//!
//! The screen lists the slots in the game's small font: their names, or the game's line for an unused one. Up and
//! down choose a slot, left and right go between saving and loading; saving, the first Enter names the slot (the
//! level's number, or the name it had) and the second saves.

use trilogy_formats::save::{self, Saved, Slot};

use crate::briefing::{self, Ink, Writer};
use crate::hud::{Art, Picture};
use crate::inventory::{Inventory, WEAPONS};

/// The slots.
pub const SLOTS: usize = 10;

/// Lines of the game's string table the screen writes: its two titles, and what went wrong.
pub mod line {
    pub const LOAD: usize = 102;
    pub const SAVE: usize = 104;
    pub const INVALID: usize = 128;
    pub const NOT_WRITTEN: usize = 129;
    pub const UNUSED: usize = 130;
}

/// The game's settings in a game saved here: as a new game has them (`TRILOGY.EXE` at 0x62ac, 0x62c8 and 0x6250 of
/// its data): difficulty 1, the second setting off, the third 3.
pub const NEW_SETTINGS: u8 = 0x61;
/// The settings' bit that says to leave them as they are.
const KEEP_SETTINGS: u8 = 0x80;

/// What is saved of mission `mission` with `inventory`, the game's settings `settings`.
pub fn saved(mission: u8, inventory: &Inventory, settings: u8) -> Saved {
    let byte = |count: u16| count.min(u16::from(u8::MAX)) as u8;
    let weapons = (0..WEAPONS)
        .filter(|&weapon| inventory.weapons[weapon])
        .fold(0u8, |bits, weapon| bits | 1 << weapon);
    Saved {
        mission,
        health: inventory.health,
        armour: inventory.armour,
        settings,
        weapons,
        weapon: inventory.weapon as u8,
        pistol_rounds: byte(inventory.rounds[0]),
        pistol_clips: byte(inventory.clips[0]),
        shotgun_rounds: byte(inventory.rounds[1]),
        pulse_rounds: inventory.rounds[2],
        pulse_clips: byte(inventory.clips[2]),
        fuel: inventory.rounds[3],
        smartgun_rounds: byte(inventory.rounds[4]),
        smartgun_clips: byte(inventory.clips[4]),
        grenades: byte(inventory.grenades),
        charges: byte(inventory.charges),
    }
}

/// What the player carries from a saved game, as the game takes it (0x3f120): the weapons saved with their rounds
/// and clips (no more than each holds), health, armour, grenades and charges; nothing of what belongs to a level.
pub fn inventory(saved: &Saved) -> Inventory {
    let mut inventory = Inventory {
        health: saved.health,
        armour: saved.armour,
        weapons: [false; WEAPONS],
        weapon: 0,
        rounds: [0; WEAPONS],
        clips: [0; WEAPONS],
        grenades: saved.grenades.into(),
        charges: saved.charges.into(),
        batteries: 0,
        goggles: 0,
        lamps: 0,
        tags: 0,
        mapper: false,
        hypo: 0,
        boots: 0,
        lamp_ticks: 0,
        goggles_ticks: 0,
        hurt_pause: 0,
        dead: false,
    };
    let carried: [(u16, u16); WEAPONS] = [
        (saved.pistol_rounds.into(), saved.pistol_clips.into()),
        (saved.shotgun_rounds.into(), 0),
        (saved.pulse_rounds, saved.pulse_clips.into()),
        (saved.fuel, 0),
        (saved.smartgun_rounds.into(), saved.smartgun_clips.into()),
    ];
    for (weapon, (rounds, clips)) in carried.into_iter().enumerate() {
        if saved.weapons & (1 << weapon) != 0 {
            inventory.carry(weapon, rounds, clips);
        }
    }
    if !inventory.select(usize::from(saved.weapon)) {
        inventory.weapon = (0..WEAPONS)
            .find(|&weapon| inventory.weapons[weapon])
            .unwrap_or(0);
    }
    inventory
}

/// The settings to go on with after loading a game saved with `saved`, the game's being `now`.
pub fn settings(saved: u8, now: u8) -> u8 {
    if saved & KEEP_SETTINGS != 0 {
        now
    } else {
        saved
    }
}

/// The file of slot `slot`, as the game names it.
pub fn file_name(slot: usize) -> String {
    format!("TRIL.SG{slot}")
}

/// The bytes of slot `slot`'s file, if there is one.
pub fn read(slot: usize) -> Option<Vec<u8>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let folder = crate::locate::data_folder()?.join("trilogy-rs");
        std::fs::read(folder.join(file_name(slot))).ok()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let text = storage()?.get_item(&storage_key(slot)).ok()??;
        from_hex(&text)
    }
}

/// Keeps `file` as slot `slot`'s.
pub fn write(slot: usize, file: &[u8]) -> anyhow::Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use anyhow::Context;
        let folder = crate::locate::data_folder()
            .context("no folder for saved games")?
            .join("trilogy-rs");
        std::fs::create_dir_all(&folder).with_context(|| format!("making {}", folder.display()))?;
        // Written beside it first and then put in its place: a save that fails half-way leaves the slot's game.
        let path = folder.join(file_name(slot));
        let written = folder.join(format!("{}.new", file_name(slot)));
        // Made anew, never opened where it is: one left by a failed save (or a link put there) goes first.
        let _ = std::fs::remove_file(&written);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&written)
            .and_then(|mut new| std::io::Write::write_all(&mut new, file))
            .with_context(|| format!("writing {}", written.display()))?;
        std::fs::rename(&written, &path).with_context(|| format!("replacing {}", path.display()))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let text: String = file.iter().map(|b| format!("{b:02x}")).collect();
        storage()
            .ok_or_else(|| anyhow::anyhow!("the browser keeps nothing for the page"))?
            .set_item(&storage_key(slot), &text)
            .map_err(|_| anyhow::anyhow!("the browser did not keep the saved game"))
    }
}

#[cfg(target_arch = "wasm32")]
fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}

#[cfg(target_arch = "wasm32")]
fn storage_key(slot: usize) -> String {
    format!("trilogy-rs/{}", file_name(slot))
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn from_hex(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

/// The names of the slots' saved games (`None`: unused), as the game reads them when it starts (0x3f580).
pub fn names() -> [Option<Vec<u8>>; SLOTS] {
    std::array::from_fn(|slot| read(slot).map(|file| save::name(&file)))
}

/// Bytes of noise for a saved game's file: anything will do, as in the game.
pub fn noise() -> impl FnMut() -> u8 {
    let mut state = web_time::SystemTime::now()
        .duration_since(web_time::SystemTime::UNIX_EPOCH)
        .map_or(0x2545_f491, |time| time.as_nanos() as u64)
        | 1;
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 24) as u8
    }
}

/// A saved game as a file: `name` and what is saved.
pub fn file(name: &[u8], saved: Saved) -> [u8; save::FILE_SIZE] {
    save::write(
        &Slot {
            name: name.to_vec(),
            saved,
        },
        noise(),
    )
}

/// What was chosen on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    Save { slot: usize, name: Vec<u8> },
    Load { slot: usize },
}

/// Where the screen writes: its titles, the first slot and how far apart they are, what went wrong. Ours: the
/// game's own menu is not drawn yet.
const SAVE_AT: [i32; 2] = [10, 16];
const LOAD_AT: [i32; 2] = [170, 16];
const FIRST_SLOT_AT: [i32; 2] = [30, 50];
const SLOT_STEP: i32 = 16;
const PROBLEM_AT: [i32; 2] = [16, 220];
/// The longest name the game lets a slot be given (at 0x3eaf7; the file would have room for 21 letters).
const LONGEST_NAME: usize = 20;

/// The screen where a game is saved or loaded.
#[derive(Debug, Clone)]
pub struct Screen {
    art: Art,
    /// The game's string table, a line's bytes each.
    lines: Vec<Vec<u8>>,
    pub saving: bool,
    names: [Option<Vec<u8>>; SLOTS],
    pub selected: usize,
    /// The name being given to the slot chosen, while saving.
    pub editing: Option<Vec<u8>>,
    /// The line of the string table saying what went wrong, if something did.
    pub problem: Option<usize>,
    /// The window the last picture was for, while nothing has changed since.
    drawn: Option<(u32, u32)>,
}

impl Screen {
    /// Saving (else loading) in slots named `names`, written with `art`'s small font and the game's lines `lines`.
    pub fn new(
        art: Art,
        lines: Vec<Vec<u8>>,
        names: [Option<Vec<u8>>; SLOTS],
        saving: bool,
    ) -> Self {
        Self {
            art,
            lines,
            saving,
            names,
            selected: 0,
            editing: None,
            problem: None,
            drawn: None,
        }
    }

    fn changed(&mut self) {
        self.drawn = None;
    }

    pub fn up(&mut self) {
        if self.editing.is_none() {
            self.selected = (self.selected + SLOTS - 1) % SLOTS;
            self.problem = None;
            self.changed();
        }
    }

    pub fn down(&mut self) {
        if self.editing.is_none() {
            self.selected = (self.selected + 1) % SLOTS;
            self.problem = None;
            self.changed();
        }
    }

    /// From saving to loading, or back.
    pub fn switch(&mut self) {
        if self.editing.is_none() {
            self.saving = !self.saving;
            self.problem = None;
            self.changed();
        }
    }

    /// A character typed: added to the name being given, if it has room and is one the game takes (a letter, a
    /// digit or a space: 0x3d470).
    pub fn typed(&mut self, letter: char) {
        if let Some(name) = &mut self.editing
            && name.len() < LONGEST_NAME
            && (letter.is_ascii_alphanumeric() || letter == ' ')
        {
            name.push(letter as u8);
            self.changed();
        }
    }

    /// Takes the last letter off the name being given.
    pub fn back(&mut self) {
        if let Some(name) = &mut self.editing {
            name.pop();
            self.changed();
        }
    }

    /// Enter: saving, names the slot chosen (`new_name` if it is unused), then saves it; loading, loads it if it is
    /// used.
    pub fn confirm(&mut self, new_name: &[u8]) -> Option<Chosen> {
        self.problem = None;
        self.changed();
        if !self.saving {
            return self.names[self.selected].is_some().then_some(Chosen::Load {
                slot: self.selected,
            });
        }
        match self.editing.take() {
            None => {
                let name = self.names[self.selected].as_deref().unwrap_or(new_name);
                self.editing = Some(name[..name.len().min(LONGEST_NAME)].to_vec());
                None
            }
            Some(name) => Some(Chosen::Save {
                slot: self.selected,
                name,
            }),
        }
    }

    /// Esc: stops naming the slot; else says the screen is to close.
    pub fn cancel(&mut self) -> bool {
        self.changed();
        self.editing.take().is_none()
    }

    /// Something went wrong: line `line` of the string table says what.
    pub fn failed(&mut self, line: usize) {
        self.problem = Some(line);
        self.changed();
    }

    /// The picture for a window of `size`, `None` when it would be the one drawn last.
    pub fn draw(&mut self, size: (u32, u32)) -> Option<Picture> {
        if self.drawn == Some(size) {
            return None;
        }
        self.drawn = Some(size);
        let (mut picture, origin) = briefing::screen(size);
        let line = |n: usize| self.lines.get(n).map_or(&[][..], Vec::as_slice);
        let bright = |text: &[u8]| [b"&1".as_slice(), text].concat();
        let mut writer = Writer::new(&mut picture, &self.art, origin);
        // The titles: the one in use bright.
        let (save, load) = (line(line::SAVE), line(line::LOAD));
        let (save, load) = if self.saving {
            (bright(save), load.to_vec())
        } else {
            (save.to_vec(), bright(load))
        };
        writer.write(&save, SAVE_AT, Ink::Green);
        writer.write(&load, LOAD_AT, Ink::Green);
        for (slot, name) in self.names.iter().enumerate() {
            let name = match (&self.editing, slot == self.selected) {
                (Some(editing), true) => [editing.as_slice(), b"_"].concat(),
                _ => name.clone().unwrap_or_else(|| line(line::UNUSED).to_vec()),
            };
            let text = [format!("{slot}  ").as_bytes(), &name].concat();
            let text = if slot == self.selected {
                bright(&text)
            } else {
                text
            };
            let at = [FIRST_SLOT_AT[0], FIRST_SLOT_AT[1] + SLOT_STEP * slot as i32];
            writer.write(&text, at, Ink::Green);
        }
        if let Some(problem) = self.problem {
            writer.write(line(problem), PROBLEM_AT, Ink::Red);
        }
        Some(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::kind;

    fn carrying() -> Inventory {
        let mut inventory = Inventory {
            health: 77,
            armour: 40,
            ..Inventory::default()
        };
        inventory.take(kind::SHOTGUN, 12, 0);
        inventory.take(kind::SMARTGUN, 30, 2);
        inventory.select(4);
        inventory.grenades = 3;
        inventory.charges = 2;
        inventory.batteries = 2;
        inventory.tags = 1;
        inventory.mapper = true;
        inventory
    }

    #[test]
    fn what_the_player_carries_comes_back_but_for_what_belongs_to_the_level() {
        let inventory = carrying();
        let saved = saved(7, &inventory, NEW_SETTINGS);
        assert_eq!(saved.mission, 7);
        assert_eq!(saved.weapons, 0b10011);
        assert_eq!(saved.weapon, 4);
        let file = file(b"Slot", saved);
        let read = save::read(&file).expect("reads back");
        assert_eq!(read.name, b"Slot");
        let mut expected = inventory.clone();
        expected.next_level();
        assert_eq!(super::inventory(&read.saved), expected);
    }

    #[test]
    fn a_saved_game_gives_no_more_than_the_weapons_hold_and_a_weapon_carried_in_hand() {
        let saved = Saved {
            weapons: 0b00101,
            weapon: 1,
            pistol_rounds: 200,
            pistol_clips: 50,
            pulse_rounds: 1000,
            pulse_clips: 0,
            shotgun_rounds: 90,
            health: 100,
            ..Saved::default()
        };
        let inventory = inventory(&saved);
        assert_eq!(inventory.weapons, [true, false, true, false, false]);
        assert_eq!((inventory.rounds[0], inventory.clips[0]), (15, 9));
        assert_eq!(inventory.rounds[2], 100);
        // The shotgun is not carried: its rounds are not given, and the pistol is in hand.
        assert_eq!(inventory.rounds[1], 0);
        assert_eq!(inventory.weapon, 0);
    }

    #[test]
    fn settings_saved_to_be_kept_are_not_taken() {
        assert_eq!(settings(0x21, NEW_SETTINGS), 0x21);
        assert_eq!(settings(0x80 | 0x22, NEW_SETTINGS), NEW_SETTINGS);
    }

    fn screen(saving: bool) -> Screen {
        let mut names: [Option<Vec<u8>>; SLOTS] = Default::default();
        names[1] = Some(b"Old".to_vec());
        let lines = vec![b"x".to_vec(); 140];
        Screen::new(briefing::tests::art(), lines, names, saving)
    }

    #[test]
    fn saving_names_the_slot_then_saves_it() {
        let mut screen = screen(true);
        assert_eq!(screen.confirm(b"1.1.2"), None);
        assert_eq!(screen.editing.as_deref(), Some(&b"1.1.2"[..]));
        screen.back();
        screen.typed('3');
        screen.typed('ł');
        screen.typed('-');
        assert_eq!(
            screen.confirm(b"1.1.2"),
            Some(Chosen::Save {
                slot: 0,
                name: b"1.1.3".to_vec()
            })
        );
        // A used slot keeps its name to start with; moving is not possible while naming.
        screen.down();
        assert_eq!(screen.confirm(b"1.1.2"), None);
        screen.down();
        assert_eq!(screen.selected, 1);
        assert_eq!(screen.editing.as_deref(), Some(&b"Old"[..]));
        for _ in 0..30 {
            screen.typed('y');
        }
        assert_eq!(screen.editing.as_ref().map(Vec::len), Some(LONGEST_NAME));
        assert!(!screen.cancel());
        assert!(screen.cancel());
    }

    #[test]
    fn loading_takes_only_a_used_slot() {
        let mut screen = screen(false);
        assert_eq!(screen.confirm(b""), None);
        screen.up();
        assert_eq!(screen.selected, SLOTS - 1);
        screen.down();
        screen.down();
        assert_eq!(screen.confirm(b""), Some(Chosen::Load { slot: 1 }));
        screen.switch();
        assert!(screen.saving);
    }

    #[test]
    fn the_screen_is_drawn_again_only_when_something_changed() {
        let mut screen = screen(true);
        assert!(screen.draw((320, 240)).is_some());
        assert!(screen.draw((320, 240)).is_none());
        screen.down();
        assert!(screen.draw((320, 240)).is_some());
        screen.failed(line::NOT_WRITTEN);
        assert!(screen.draw((320, 240)).is_some());
    }

    #[test]
    fn stored_text_is_read_back_as_bytes() {
        assert_eq!(from_hex("00ff7f"), Some(vec![0, 255, 127]));
        assert_eq!(from_hex("0"), None);
        assert_eq!(from_hex("zz"), None);
    }
}
