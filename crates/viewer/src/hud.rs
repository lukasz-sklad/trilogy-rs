//! What is shown over the level: the player's health, armour and ammunition in the game's own panels, and what the
//! game tells them, in its own words (`LANGUAGE/ENGL.BIN` and the others) and its own small font. Both come from
//! the player's copy (`LANGUAGE/PNL0GFX?.BND`, `PNL1` in the third section), in the language of its files.
//!
//! It is laid out on the screen the game was made for, 320×240, and drawn in whole pixels: as many times larger
//! as the window's height takes, what is on the left kept to the left edge, what is on the right to the right
//! edge and what is at the bottom to the bottom ([`Picture`]).

use std::collections::VecDeque;

use bytemuck::{Pod, Zeroable};
use trilogy_formats::psxt;

use crate::clock::{Clock, TICKS};
use crate::inventory::{Inventory, kind};
use crate::logic::Said;
use crate::weapons::{DrawnWeapon, Sprite, WeaponKey};

/// The screen the game was made for.
pub const WIDTH: u32 = 320;
pub const HEIGHT: u32 = 240;

/// Rectangles of the panel page, by number: the ammunition and health panels, the names of the rows below the
/// health panel, the first of the digits of the small font and of the large one.
const AMMUNITION_PANEL: usize = 173;
const HEALTH_PANEL: usize = 174;
const CHARGES_NAME: usize = 175;
const ARMOUR_NAME: usize = 176;
const HYPO_NAME: usize = 177;
const GRENADES_NAME: usize = 201;
const BOOTS_NAME: usize = 202;
const TRACKER_BAR: usize = 203;
const TRACKER_FIRST: usize = 205;
const SMALL_DIGITS: usize = 39;
const LARGE_DIGITS: usize = 130;
/// The small font: character `c` is rectangle `c - 9`, from `!` to `z`. A space is 4 wide; letters overlap by a
/// pixel.
const FONT: std::ops::RangeInclusive<char> = '!'..='z';
const FONT_FIRST_RECT: usize = 24;
const SPACE: i32 = 4;

/// Where things are on the 320×240 screen: the ammunition panel (on the left, at the bottom) and its number, the
/// health panel (on the right, at the top) and its number, the rows below it (charges or grenades, armour) with
/// their numbers, and the game's message. The message's place is the game's own; the panels' are as the game is
/// known to show them, not yet read from its own drawing.
const AMMUNITION_AT: [i32; 2] = [14, 211];
const AMMUNITION_NUMBER_AT: [i32; 2] = [18, 217];
const HEALTH_AT: [i32; 2] = [215, 19];
const HEALTH_NUMBER_AT: [i32; 2] = [221, 22];
const ROWS_AT: [i32; 2] = [221, 57];
const ROW_NUMBER_X: i32 = 281;
const ROW_STEP: i32 = 15;
const MESSAGE_AT: [i32; 2] = [16, 58];
/// A bonus mission's countdown, in the small font (`TRILOGY.EXE` at 0x62d60).
const COUNTDOWN_AT: [i32; 2] = [16, 19];
/// The motion tracker on the bottom right (`TRILOGY.EXE` at 0x61ca3..0x620ad): top/bottom bezel bars and
/// four mirrored 40×32 quadrants centred at `(264, 192)`.
const TRACKER_TOP_BAR_AT: [i32; 2] = [223, 155];
const TRACKER_AT: [i32; 2] = [224, 160];
const TRACKER_BOTTOM_BAR_AT: [i32; 2] = [223, 224];
const TRACKER_HALF_W: i32 = 40;
const TRACKER_HALF_H: i32 = 32;
const TRACKER_PAUSE: u8 = 32;
const BLIP_ACTIVE: [u8; 4] = [232, 255, 232, 255];
const BLIP_IDLE: [u8; 4] = [96, 236, 96, 255];

/// The lights in the panels: one for each round in the weapon (to 22), one for each 5 of health (to 20).
const HEALTH_A_LIGHT: u16 = 5;
/// The colours of the lights, lit and not (our own: how the game colours them has not been read yet).
const LIT: [u8; 4] = [32, 255, 32, 255];
const UNLIT: [u8; 4] = [0, 0, 0, 255];
/// The largest number shown: three digits.
const MOST_SHOWN: u32 = 999;

/// The countdown's inks (128 leaves a colour as it is): green, and with few seconds left red and yellow in turn,
/// eight ticks each. The game takes their strength from its table of lights, as in full light.
const COUNTDOWN_GREEN: [u8; 3] = [0, 0x80, 0];
const COUNTDOWN_RED: [u8; 3] = [0x80, 0, 0];
const COUNTDOWN_YELLOW: [u8; 3] = [0x80, 0x80, 0];
const UNTINTED: [u8; 3] = [0x80; 3];
const FEW_SECONDS: u32 = 17;
const FLASH_TICKS: u32 = 8;

/// The game's messages queued at most, the first shown, each for as many ticks as it has letters and this many
/// more.
const MESSAGES: usize = 4;
const MESSAGE_TICKS: u32 = 40;

/// Lines of the game's string table that it shows as messages (the same in each language's file).
mod line {
    pub const DOOR_OPENED: usize = 82;
    pub const DOOR_POWERED: usize = 83;
    pub const BATTERY_REQUIRED: usize = 87;
    /// The names of what is picked up, by kind: one for each, in order, up to the adrenaline (23); the lamp's
    /// after it.
    pub const FIRST_PICKUP: usize = 137;
}

/// The line of the game's string table it shows for what the player is told, if it shows one.
pub fn line(said: Said) -> Option<usize> {
    match said {
        Said::DoorOpened => Some(line::DOOR_OPENED),
        Said::DoorPowered => Some(line::DOOR_POWERED),
        Said::NeedsBattery => Some(line::BATTERY_REQUIRED),
        Said::PickedUp(what) => {
            // The second patch is shown as the first, and named so.
            let named = match what {
                kind::PATCH_TOO => kind::PATCH,
                kind::LAMP => kind::LAMP - 1,
                what => what,
            };
            Some(line::FIRST_PICKUP + usize::from(named))
        }
        _ => None,
    }
}

/// The page the panels and the small font are cut from, as colours (index 0 clear), and its rectangles.
#[derive(Debug, Clone)]
pub struct Art {
    pixels: Vec<[u8; 4]>,
    pub(crate) rects: Vec<psxt::Rect>,
    /// The lights of the ammunition panel and of the health panel, left to right: the pixels each lights, from
    /// the panel's corner.
    ammunition_lights: Vec<Vec<[i32; 2]>>,
    health_lights: Vec<Vec<[i32; 2]>>,
}

impl Art {
    /// The art on the first page of a panel file, if it has the panels.
    pub fn new(file: &psxt::TextureFile) -> Option<Self> {
        let page = file.pages.first()?;
        let colours = page.banks.first()?;
        let pixels = page
            .indices
            .iter()
            .map(|&index| match index {
                0 => [0; 4],
                index => colours
                    .get(usize::from(index))
                    .map_or([0; 4], |&c| psxt::rgba(c)),
            })
            .collect();
        let mut art = Self {
            pixels,
            rects: page.rects.clone(),
            ammunition_lights: Vec::new(),
            health_lights: Vec::new(),
        };
        art.ammunition_lights = art.lights(*art.rects.get(AMMUNITION_PANEL)?);
        art.health_lights = art.lights(*art.rects.get(HEALTH_PANEL)?);
        Some(art)
    }

    pub(crate) fn colour(&self, x: usize, y: usize) -> [u8; 4] {
        self.pixels
            .get(y * psxt::PAGE_SIZE + x)
            .copied()
            .unwrap_or_default()
    }

    /// The lights of a panel: the holes in it (clear pixels with the panel above and below them), those in
    /// columns side by side making one light.
    fn lights(&self, rect: psxt::Rect) -> Vec<Vec<[i32; 2]>> {
        let (x0, y0) = (usize::from(rect.x), usize::from(rect.y));
        let solid = |x: usize, y: usize| self.colour(x0 + x, y0 + y)[3] != 0;
        let mut lights: Vec<Vec<[i32; 2]>> = Vec::new();
        let mut last = false;
        let height = usize::from(rect.height);
        for x in 0..usize::from(rect.width) {
            let holes: Vec<[i32; 2]> = (0..height)
                .filter(|&y| {
                    !solid(x, y)
                        && (0..y).any(|above| solid(x, above))
                        && (y + 1..height).any(|below| solid(x, below))
                })
                .map(|y| [x as i32, y as i32])
                .collect();
            match (holes.is_empty(), last) {
                (true, _) => {}
                (false, true) => lights.last_mut().expect("a light").extend(holes.iter()),
                (false, false) => lights.push(holes.clone()),
            }
            last = !holes.is_empty();
        }
        lights
    }
}

/// What the panels show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    health: u16,
    armour: u16,
    boots: u16,
    hypo: u16,
    /// Rounds in the weapon in hand, and with its spare clips.
    rounds: u16,
    ammunition: u32,
    /// The row of charges, or with the pulse rifle in hand its grenades: the name's rectangle and the count.
    explosives: (usize, u16),
}

impl Status {
    pub fn of(inventory: &Inventory) -> Self {
        let (rounds, ammunition) = inventory.ammunition();
        let explosives = if inventory.weapon == usize::from(kind::PULSE_RIFLE) {
            (GRENADES_NAME, inventory.grenades)
        } else {
            (CHARGES_NAME, inventory.charges)
        };
        Self {
            health: inventory.health,
            armour: inventory.armour,
            boots: Inventory::timer_seconds(inventory.boots),
            hypo: Inventory::timer_seconds(inventory.hypo),
            rounds,
            ammunition,
            explosives,
        }
    }
}

/// The game's message being shown, and the ticks it has been.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Message {
    text: String,
    ticks: u32,
}

/// What is drawn over the level, in screen pixels `scale` times larger: `width` × `height` of them, RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub scale: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Picture {
    /// A clear picture for a window of `size`: as many times larger than the game's screen as its height takes,
    /// and as wide as the window.
    pub(crate) fn new(size: (u32, u32)) -> Self {
        let scale = (size.1 / HEIGHT).max(1);
        let (width, height) = (size.0.div_ceil(scale).max(1), size.1.div_ceil(scale).max(1));
        Self {
            scale,
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
        }
    }

    /// Where a point of the game's screen is: kept to the right edge (`right`) or the bottom (`bottom`).
    fn at(&self, [x, y]: [i32; 2], right: bool, bottom: bool) -> [i32; 2] {
        [
            x + if right {
                self.width as i32 - WIDTH as i32
            } else {
                0
            },
            y + if bottom {
                self.height as i32 - HEIGHT as i32
            } else {
                0
            },
        ]
    }

    pub(crate) fn put(&mut self, x: i32, y: i32, colour: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.pixels[at..at + 4].copy_from_slice(&colour);
    }

    /// Draws rectangle `rect` of the art with its corner at `at`, its clear pixels left as they are. Returns how
    /// wide it is (0 when there is no such rectangle).
    fn sprite(&mut self, art: &Art, rect: usize, at: [i32; 2]) -> i32 {
        self.tinted(art, rect, at, UNTINTED)
    }

    /// Draws rectangle `rect` with optional horizontal (`flip_x`) and vertical (`flip_y`) mirroring.
    fn sprite_flipped(
        &mut self,
        art: &Art,
        rect: usize,
        [x, y]: [i32; 2],
        flip_x: bool,
        flip_y: bool,
    ) {
        let Some(r) = art.rects.get(rect) else {
            return;
        };
        let w = i32::from(r.width);
        let h = i32::from(r.height);
        for dy in 0..h {
            let sy = if flip_y { h - 1 - dy } else { dy };
            for dx in 0..w {
                let sx = if flip_x { w - 1 - dx } else { dx };
                let colour = art.colour(
                    usize::from(r.x) + sx as usize,
                    usize::from(r.y) + sy as usize,
                );
                if colour[3] != 0 {
                    self.put(x + dx, y + dy, colour);
                }
            }
        }
    }

    /// Draws an RGBA sprite (such as a weapon frame) with its corner at `[x, y]`, skipping clear pixels.
    fn sprite_rgba(&mut self, sprite: &Sprite, [x, y]: [i32; 2]) {
        for dy in 0..sprite.height {
            for dx in 0..sprite.width {
                let colour = sprite.pixels[(dy * sprite.width + dx) as usize];
                if colour[3] != 0 {
                    self.put(x + dx as i32, y + dy as i32, colour);
                }
            }
        }
    }

    /// Draws rectangle `rect` as [`Picture::sprite`] does, tinted by `ink` (128 for each leaves it as it is).
    fn tinted(&mut self, art: &Art, rect: usize, [x, y]: [i32; 2], ink: [u8; 3]) -> i32 {
        let Some(r) = art.rects.get(rect) else {
            return 0;
        };
        for dy in 0..r.height {
            for dx in 0..r.width {
                let colour = art.colour(
                    usize::from(r.x) + usize::from(dx),
                    usize::from(r.y) + usize::from(dy),
                );
                if colour[3] != 0 {
                    let [r, g, b, a] = colour;
                    let tint = |value: u8, by: u8| {
                        (u16::from(value) * u16::from(by) / 0x80).min(255) as u8
                    };
                    let colour = [tint(r, ink[0]), tint(g, ink[1]), tint(b, ink[2]), a];
                    self.put(x + i32::from(dx), y + i32::from(dy), colour);
                }
            }
        }
        i32::from(r.width)
    }

    /// Writes `number` (to 999) in three digits from `first` (the rectangle of 0), from `at`.
    fn number(&mut self, art: &Art, first: usize, number: u32, [mut x, y]: [i32; 2]) {
        let number = number.min(MOST_SHOWN);
        for divisor in [100, 10, 1] {
            let digit = (number / divisor % 10) as usize;
            x += self.sprite(art, first + digit, [x, y]) - 1;
        }
    }

    /// Writes `text` in the small font from `at`, tinted by `ink`. Letters it does not have are written without
    /// their accents, or left as a space.
    fn text(&mut self, art: &Art, text: &str, [mut x, y]: [i32; 2], ink: [u8; 3]) {
        for letter in text.chars().map(plain) {
            let rect = FONT
                .contains(&letter)
                .then(|| FONT_FIRST_RECT + (letter as usize - *FONT.start() as usize))
                .filter(|&rect| rect < art.rects.len());
            x += match rect {
                Some(rect) => self.tinted(art, rect, [x, y], ink) - 1,
                None => SPACE,
            };
        }
    }

    /// Lights the first `lit` lights of a panel drawn at `at`, the others dark.
    fn lights(&mut self, lights: &[Vec<[i32; 2]>], lit: usize, [x, y]: [i32; 2]) {
        for (n, light) in lights.iter().enumerate() {
            let colour = if n < lit { LIT } else { UNLIT };
            for [dx, dy] in light {
                self.put(x + dx, y + dy, colour);
            }
        }
    }
}

/// A letter without its accent, for a font without accents.
fn plain(letter: char) -> char {
    match letter {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'À' | 'Á' | 'Â' | 'Ä' | 'Ã' | 'Å' => 'A',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
        'Ò' | 'Ó' | 'Ô' | 'Ö' | 'Õ' => 'O',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'ç' => 'c',
        'Ç' => 'C',
        'ñ' => 'n',
        'Ñ' => 'N',
        letter => letter,
    }
}

/// One enemy contact on the motion tracker, in pixels relative to the tracker's centre (`(0, 0)`):
/// `+x` right, `+y` down (`-y` straight ahead), and `active` when moving/alerted (or a colonist).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blip {
    pub x: i8,
    pub y: i8,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrackerKey {
    frame: u8,
    blips: Vec<Blip>,
}

/// Motion tracker sweep wave state machine (`TRILOGY.EXE` at 0x619d0..0x61a4a): stepped every 15 Hz across
/// 8 expansion frames with a short inter-frame hold and a 32-step pause between sweeps.
#[derive(Debug, Clone, Copy, Default)]
struct TrackerSweep {
    odd: bool,
    frame: u8,
    hold: u8,
    pause: u8,
}

impl TrackerSweep {
    fn step(&mut self) {
        self.odd = !self.odd;
        if !self.odd {
            return;
        }
        if self.pause > 0 {
            self.pause -= 1;
            return;
        }
        if self.hold > 0 {
            self.hold -= 1;
            return;
        }
        self.frame = (self.frame + 1) & 7;
        self.hold = 1;
        if self.frame == 0 {
            self.pause = TRACKER_PAUSE;
        }
    }
}

/// The panels and the game's messages.
#[derive(Debug, Clone, Default)]
pub struct Hud {
    art: Option<Art>,
    /// The game's string table, in the language of the copy's files.
    lines: Vec<String>,
    messages: VecDeque<Message>,
    sweep: TrackerSweep,
    clock: Clock,
    /// What the last picture showed, and for what window.
    drawn: Option<Drawn>,
}

/// What a picture shows: the panels' status, the weapon sprite, the motion tracker, the message, a bonus
/// mission's countdown, and for what window.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Drawn {
    status: Option<Status>,
    weapon: Option<WeaponKey>,
    tracker: Option<TrackerKey>,
    message: Option<String>,
    countdown: Option<Countdown>,
    size: (u32, u32),
}

/// What a bonus mission's countdown shows (`TRILOGY.EXE` at 0x62d60): the seconds left in two digits, a second
/// going once it is over; green, then from 17 seconds on red and yellow in turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Countdown {
    digits: [u8; 2],
    ink: [u8; 3],
}

impl Countdown {
    /// With `ticks` of the game left.
    pub fn new(ticks: u32) -> Self {
        let seconds = ticks.div_ceil(TICKS as u32).min(99);
        let ink = if seconds > FEW_SECONDS {
            COUNTDOWN_GREEN
        } else if ticks / FLASH_TICKS % 2 == 1 {
            COUNTDOWN_YELLOW
        } else {
            COUNTDOWN_RED
        };
        Self {
            digits: [b'0' + (seconds / 10) as u8, b'0' + (seconds % 10) as u8],
            ink,
        }
    }

    /// With `seconds` left.
    pub fn seconds(seconds: f32) -> Self {
        Self::new((seconds.max(0.0) * TICKS).ceil() as u32)
    }
}

impl Hud {
    /// The panels drawn with `art` (none: nothing is drawn), the messages from the game's string table `lines`.
    pub fn new(art: Option<Art>, lines: Vec<String>) -> Self {
        Self {
            art,
            lines,
            ..Self::default()
        }
    }

    /// Forgets what the last picture showed: the next is drawn whatever it shows (something else was drawn over
    /// the HUD's layer since).
    pub fn forget(&mut self) {
        self.drawn = None;
    }

    /// The player is told `said`: if the game shows it, it is queued (while fewer than four are).
    pub fn say(&mut self, said: Said) {
        let Some(text) = line(said).and_then(|line| self.lines.get(line)) else {
            return;
        };
        if self.messages.len() < MESSAGES && !text.trim().is_empty() {
            self.messages.push_back(Message {
                text: text.trim().to_owned(),
                ticks: 0,
            });
        }
    }

    /// The message shown now.
    pub fn message(&self) -> Option<&str> {
        self.messages.front().map(|message| message.text.as_str())
    }

    /// Runs the messages and motion tracker sweep on by `seconds`.
    pub fn update(&mut self, seconds: f32) {
        for _ in 0..self.clock.run(seconds) {
            self.sweep.step();
            let Some(shown) = self.messages.front_mut() else {
                continue;
            };
            shown.ticks += 1;
            if shown.ticks >= shown.text.chars().count() as u32 + MESSAGE_TICKS {
                self.messages.pop_front();
            }
        }
    }

    /// The picture for a window of `size`, with the panels showing `status` (none: no panels, as while flying),
    /// the `weapon` in hand behind them, optional motion tracker `blips`, and a bonus mission's `countdown`,
    /// unless it would be the one drawn last.
    pub fn draw(
        &mut self,
        status: Option<Status>,
        weapon: Option<DrawnWeapon<'_>>,
        tracker: Option<&[Blip]>,
        countdown: Option<Countdown>,
        size: (u32, u32),
    ) -> Option<Picture> {
        let tracker_key = status.and(tracker).map(|blips| TrackerKey {
            frame: self.sweep.frame,
            blips: blips.to_vec(),
        });
        let drawn = Drawn {
            status,
            weapon: weapon.filter(|_| status.is_some()).map(|w| w.key),
            tracker: tracker_key,
            message: self.message().map(str::to_owned),
            countdown,
            size,
        };
        if self.drawn.as_ref() == Some(&drawn) {
            return None;
        }
        let mut picture = Picture::new(size);
        if status.is_some()
            && let Some(weapon) = weapon
        {
            let at = [
                picture.width as i32 / 2 + weapon.offset[0] + weapon.sprite.left,
                picture.height as i32 + weapon.offset[1] + weapon.sprite.top,
            ];
            picture.sprite_rgba(weapon.sprite, at);
        }
        if let Some(art) = &self.art {
            if let Some(status) = status {
                panels(&mut picture, art, status);
            }
            if let Some(tracker) = &drawn.tracker {
                draw_tracker(&mut picture, art, tracker.frame, &tracker.blips);
            }
            if let Some(message) = &drawn.message {
                let at = picture.at(MESSAGE_AT, false, false);
                picture.text(art, message, at, UNTINTED);
            }
            if let Some(countdown) = countdown {
                let at = picture.at(COUNTDOWN_AT, false, false);
                let digits = String::from_utf8_lossy(&countdown.digits);
                picture.text(art, &digits, at, countdown.ink);
            }
        }
        self.drawn = Some(drawn);
        Some(picture)
    }
}

/// Draws the panels showing `status`.
fn panels(picture: &mut Picture, art: &Art, status: Status) {
    let at = picture.at(AMMUNITION_AT, false, true);
    picture.lights(&art.ammunition_lights, usize::from(status.rounds), at);
    picture.sprite(art, AMMUNITION_PANEL, at);
    let at = picture.at(AMMUNITION_NUMBER_AT, false, true);
    picture.number(art, SMALL_DIGITS, status.ammunition, at);

    let at = picture.at(HEALTH_AT, true, false);
    let lit = usize::from(status.health / HEALTH_A_LIGHT);
    picture.lights(&art.health_lights, lit, at);
    picture.sprite(art, HEALTH_PANEL, at);
    let at = picture.at(HEALTH_NUMBER_AT, true, false);
    picture.number(art, LARGE_DIGITS, u32::from(status.health), at);

    let mut row = ROWS_AT[1];
    for (name, count) in [
        status.explosives,
        (ARMOUR_NAME, status.armour),
        (BOOTS_NAME, status.boots),
        (HYPO_NAME, status.hypo),
    ] {
        if count == 0 {
            continue;
        }
        let at = picture.at([ROWS_AT[0], row], true, false);
        picture.sprite(art, name, at);
        let at = picture.at([ROW_NUMBER_X, row], true, false);
        picture.number(art, SMALL_DIGITS, u32::from(count), at);
        row += ROW_STEP;
    }
}

/// Draws the motion tracker bezel, 4-quadrant sweep wave, and enemy blips on the bottom right.
fn draw_tracker(picture: &mut Picture, art: &Art, frame: u8, blips: &[Blip]) {
    let rect = TRACKER_FIRST + usize::from(frame & 7);
    if rect >= art.rects.len() || TRACKER_BAR >= art.rects.len() {
        return;
    }
    let top_bar = picture.at(TRACKER_TOP_BAR_AT, true, true);
    picture.sprite_flipped(art, TRACKER_BAR, top_bar, false, true);
    let bottom_bar = picture.at(TRACKER_BOTTOM_BAR_AT, true, true);
    picture.sprite_flipped(art, TRACKER_BAR, bottom_bar, false, false);

    let [x0, y0] = picture.at(TRACKER_AT, true, true);
    picture.sprite_flipped(art, rect, [x0, y0], false, false);
    picture.sprite_flipped(art, rect, [x0 + TRACKER_HALF_W, y0], true, false);
    picture.sprite_flipped(art, rect, [x0, y0 + TRACKER_HALF_H], false, true);
    picture.sprite_flipped(
        art,
        rect,
        [x0 + TRACKER_HALF_W, y0 + TRACKER_HALF_H],
        true,
        true,
    );

    let cx = x0 + TRACKER_HALF_W;
    let cy = y0 + TRACKER_HALF_H;
    let max_x = x0 + TRACKER_HALF_W * 2;
    let max_y = y0 + TRACKER_HALF_H * 2;
    for blip in blips {
        let colour = if blip.active { BLIP_ACTIVE } else { BLIP_IDLE };
        let bx = cx + i32::from(blip.x) - 1;
        let by = cy + i32::from(blip.y) - 1;
        for dy in 0..2 {
            for dx in 0..2 {
                let px = bx + dx;
                let py = by + dy;
                if (x0..max_x).contains(&px) && (y0..max_y).contains(&py) {
                    picture.put(px, py, colour);
                }
            }
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Place {
    /// How many screen pixels each of the picture's is, each way.
    scale: f32,
    padding: [f32; 3],
}

/// Draws the picture over what is drawn already.
pub struct Layer {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    place: wgpu::Buffer,
    /// The picture's texture, its size, and the bind group that has it.
    image: Option<(wgpu::Texture, (u32, u32), wgpu::BindGroup)>,
}

impl Layer {
    /// A layer for views of `format` (an sRGB one).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hud"),
            source: wgpu::ShaderSource::Wgsl(include_str!("hud.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hud"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hud"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hud"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let place = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hud place"),
            size: std::mem::size_of::<Place>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            layout,
            place,
            image: None,
        }
    }

    /// Takes up `picture`, to be drawn from now on.
    pub fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, picture: &Picture) {
        let size = (picture.width, picture.height);
        let extent = wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        };
        if self.image.as_ref().is_none_or(|(_, had, _)| *had != size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("hud"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&Default::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("hud"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.place.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                ],
            });
            self.image = Some((texture, size, group));
        }
        let Some((texture, _, _)) = &self.image else {
            return;
        };
        queue.write_texture(
            texture.as_image_copy(),
            &picture.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.0 * 4),
                rows_per_image: Some(size.1),
            },
            extent,
        );
        let place = Place {
            scale: picture.scale as f32,
            padding: [0.0; 3],
        };
        queue.write_buffer(&self.place, 0, bytemuck::bytes_of(&place));
    }

    /// Draws the picture over `view`.
    pub fn draw(&self, device: &wgpu::Device, queue: &wgpu::Queue, view: &wgpu::TextureView) {
        let Some((_, _, group)) = &self.image else {
            return;
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("hud"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page with a panel of three lights (each a column of holes, two of them side by side), the digits and the
    /// letters of the font as plain blocks, each two wide.
    fn art() -> Art {
        let mut indices = vec![0u8; psxt::PAGE_SIZE * psxt::PAGE_SIZE];
        let mut rects = vec![
            psxt::Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
                palette: 0
            };
            260
        ];
        // The panels: 8 wide and 5 high at (0, 100), solid but for holes at columns 1, 3 and 4 and 6, rows 1 to 3.
        for y in 0..5 {
            for x in 0..8 {
                let hole = (1..4).contains(&y) && matches!(x, 1 | 3 | 4 | 6);
                indices[(100 + y) * psxt::PAGE_SIZE + x] = if hole { 0 } else { 2 };
            }
        }
        for panel in [AMMUNITION_PANEL, HEALTH_PANEL] {
            rects[panel] = psxt::Rect {
                x: 0,
                y: 100,
                width: 8,
                height: 5,
                palette: 0,
            };
        }
        // Each glyph and digit: a 2×3 block of colour 1 at (20, 0).
        for y in 0..3 {
            for x in 20..22 {
                indices[y * psxt::PAGE_SIZE + x] = 1;
            }
        }
        for rect in rects.iter_mut().take(130).skip(SMALL_DIGITS) {
            *rect = psxt::Rect {
                x: 20,
                y: 0,
                width: 2,
                height: 3,
                palette: 0,
            };
        }
        let mut colours = vec![0u16; 256];
        colours[1] = 0x7fff;
        colours[2] = 0x001f;
        let file = psxt::TextureFile {
            info: Vec::new(),
            pages: vec![psxt::Page {
                number: 0,
                depth: psxt::Depth::Bits8,
                indices,
                banks: vec![colours],
                rects,
            }],
        };
        Art::new(&file).unwrap()
    }

    fn pixel(picture: &Picture, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * picture.width + x) * 4) as usize;
        picture.pixels[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn a_panel_has_a_light_for_each_run_of_holes() {
        let art = art();
        let widths: Vec<usize> = art.ammunition_lights.iter().map(Vec::len).collect();
        assert_eq!(widths, [3, 6, 3]);
    }

    #[test]
    fn the_picture_is_the_game_screen_in_whole_pixels_kept_to_the_edges() {
        // 1280×800: three times larger, 427×267.
        let picture = Picture::new((1280, 800));
        assert_eq!(
            (picture.scale, picture.width, picture.height),
            (3, 427, 267)
        );
        assert_eq!(picture.at([215, 19], true, false), [322, 19]);
        assert_eq!(picture.at([14, 211], false, true), [14, 238]);
        // Smaller than the game's screen: as it is.
        assert_eq!(Picture::new((200, 100)).scale, 1);
    }

    #[test]
    fn the_panels_show_the_rounds_and_the_health() {
        let mut hud = Hud::new(Some(art()), Vec::new());
        let mut inventory = Inventory::default();
        inventory.rounds[0] = 2;
        inventory.health = 7;
        let picture = hud
            .draw(Some(Status::of(&inventory)), None, None, None, (320, 240))
            .unwrap();
        // Two rounds: the first two lights lit, the third not.
        let [x, y] = AMMUNITION_AT.map(|v| v as u32);
        assert_eq!(pixel(&picture, x + 1, y + 2), LIT);
        assert_eq!(pixel(&picture, x + 4, y + 2), LIT);
        assert_eq!(pixel(&picture, x + 6, y + 2), UNLIT);
        assert_eq!(pixel(&picture, x, y), psxt::rgba(0x001f));
        // Health 7: one light of 5.
        let [x, y] = HEALTH_AT.map(|v| v as u32);
        assert_eq!(pixel(&picture, x + 1, y + 2), LIT);
        assert_eq!(pixel(&picture, x + 3, y + 2), UNLIT);
        // The same again: nothing new to draw; a bigger window: drawn anew.
        assert!(
            hud.draw(Some(Status::of(&inventory)), None, None, None, (320, 240))
                .is_none()
        );
        assert!(
            hud.draw(Some(Status::of(&inventory)), None, None, None, (640, 480))
                .is_some()
        );
        // Without panels: clear.
        let picture = hud.draw(None, None, None, None, (320, 240)).unwrap();
        assert!(picture.pixels.iter().all(|&byte| byte == 0));
    }

    #[test]
    fn messages_are_the_game_s_own_lines_each_shown_for_a_while() {
        let mut lines = vec![String::new(); 200];
        lines[line::BATTERY_REQUIRED] = "No".into();
        lines[line::FIRST_PICKUP + 7] = "Bat".into();
        lines[line::FIRST_PICKUP + 24] = "Lamp".into();
        let mut hud = Hud::new(None, lines);
        hud.say(Said::Locked);
        assert_eq!(hud.message(), None);
        hud.say(Said::NeedsBattery);
        hud.say(Said::PickedUp(kind::BATTERY));
        hud.say(Said::PickedUp(kind::LAMP));
        // An empty line is not shown; and no more than four wait.
        hud.say(Said::DoorOpened);
        hud.say(Said::NeedsBattery);
        hud.say(Said::NeedsBattery);
        assert_eq!(hud.message(), Some("No"));
        let ticks = |hud: &mut Hud, ticks: usize| {
            for _ in 0..ticks {
                hud.update(1.0 / 30.0);
            }
        };
        // "No" is shown for 42 ticks.
        ticks(&mut hud, 41);
        assert_eq!(hud.message(), Some("No"));
        ticks(&mut hud, 1);
        assert_eq!(hud.message(), Some("Bat"));
        ticks(&mut hud, 43);
        assert_eq!(hud.message(), Some("Lamp"));
        ticks(&mut hud, 44);
        assert_eq!(hud.message(), Some("No"));
        ticks(&mut hud, 42);
        assert_eq!(hud.message(), None);
    }

    #[test]
    fn a_message_is_written_in_the_small_font() {
        let mut lines = vec![String::new(); 200];
        lines[line::BATTERY_REQUIRED] = "Ab 1".into();
        let mut hud = Hud::new(Some(art()), lines);
        hud.say(Said::NeedsBattery);
        let picture = hud.draw(None, None, None, None, (320, 240)).unwrap();
        let [x, y] = MESSAGE_AT.map(|v| v as u32);
        // A, b (1 apart: they overlap by a pixel), a space of 4, then 1.
        let written: Vec<u32> = (x..x + 12)
            .filter(|&column| pixel(&picture, column, y)[3] != 0)
            .collect();
        assert_eq!(written, [x, x + 1, x + 2, x + 6, x + 7]);
    }

    #[test]
    fn a_bonus_mission_counts_down_in_green_then_in_red_and_yellow() {
        // A second goes once it is over.
        let digits = |ticks| Countdown::new(ticks).digits;
        assert_eq!(digits(1800), *b"60");
        assert_eq!(digits(1771), *b"60");
        assert_eq!(digits(1770), *b"59");
        assert_eq!(digits(1), *b"01");
        assert_eq!(digits(0), *b"00");
        assert_eq!(Countdown::seconds(9.5).digits, *b"10");
        // From 17 seconds on, red and yellow in turn, eight ticks each.
        let inks = [511, 510, 503, 495].map(|ticks| Countdown::new(ticks).ink);
        assert_eq!(
            inks,
            [
                COUNTDOWN_GREEN,
                COUNTDOWN_YELLOW,
                COUNTDOWN_RED,
                COUNTDOWN_YELLOW
            ]
        );
    }

    #[test]
    fn the_countdown_is_written_in_the_small_font_at_the_top_left() {
        let mut hud = Hud::new(Some(art()), Vec::new());
        let picture = hud
            .draw(None, None, None, Some(Countdown::new(1800)), (320, 240))
            .unwrap();
        let [x, y] = COUNTDOWN_AT.map(|v| v as u32);
        // Two digits a pixel apart (they overlap by one), white ones tinted green.
        assert_eq!(pixel(&picture, x, y), [0, 255, 0, 255]);
        assert_eq!(pixel(&picture, x + 2, y), [0, 255, 0, 255]);
        assert_eq!(pixel(&picture, x + 3, y)[3], 0);
        // The same second is not drawn again; the next one is.
        let size = (320, 240);
        assert!(
            hud.draw(None, None, None, Some(Countdown::new(1790)), size)
                .is_none()
        );
        assert!(
            hud.draw(None, None, None, Some(Countdown::new(1770)), size)
                .is_some()
        );
    }

    #[test]
    fn the_game_names_what_is_picked_up() {
        assert_eq!(line(Said::PickedUp(kind::PISTOL)), Some(137));
        assert_eq!(line(Said::PickedUp(kind::ADRENALINE)), Some(160));
        assert_eq!(
            line(Said::PickedUp(kind::PATCH_TOO)),
            line(Said::PickedUp(kind::PATCH))
        );
        assert_eq!(line(Said::PickedUp(kind::LAMP)), Some(161));
        assert_eq!(line(Said::Exit), None);
    }

    #[test]
    fn boots_and_hypo_rows_appear_below_armour_when_active() {
        let mut art = art();
        for rect in [ARMOUR_NAME, HYPO_NAME, BOOTS_NAME] {
            art.rects[rect] = psxt::Rect {
                x: 20,
                y: 0,
                width: 2,
                height: 3,
                palette: 0,
            };
        }
        let mut hud = Hud::new(Some(art), Vec::new());
        let mut inventory = Inventory {
            armour: 50,
            boots: 600,
            hypo: 300,
            ..Default::default()
        };
        let picture = hud
            .draw(Some(Status::of(&inventory)), None, None, None, (320, 240))
            .unwrap();
        // Armour at row 0 (y = 57), boots at row 1 (y = 72), hypo at row 2 (y = 87).
        let x = ROWS_AT[0] as u32;
        for step in 0..3 {
            let y = (ROWS_AT[1] + step * ROW_STEP) as u32;
            assert_ne!(pixel(&picture, x, y)[3], 0, "row {step}");
        }
        assert_eq!(pixel(&picture, x, (ROWS_AT[1] + 3 * ROW_STEP) as u32)[3], 0);

        // When boots and hypo run out, those rows disappear.
        inventory.boots = 0;
        inventory.hypo = 0;
        let picture = hud
            .draw(Some(Status::of(&inventory)), None, None, None, (320, 240))
            .unwrap();
        assert_ne!(pixel(&picture, x, ROWS_AT[1] as u32)[3], 0);
        assert_eq!(pixel(&picture, x, (ROWS_AT[1] + ROW_STEP) as u32)[3], 0);
    }

    #[test]
    fn weapon_sprite_is_drawn_and_invalidates_cache_when_changed() {
        let mut hud = Hud::default();
        let inventory = Inventory::default();
        let sprite = Sprite {
            left: -2,
            top: -4,
            width: 4,
            height: 4,
            pixels: vec![[200, 100, 50, 255]; 16],
        };
        let drawn = DrawnWeapon {
            sprite: &sprite,
            offset: [0, 0],
            key: (0, crate::weapons::Mode::Idle, 0, 0, 0),
        };
        let picture = hud
            .draw(
                Some(Status::of(&inventory)),
                Some(drawn),
                None,
                None,
                (320, 240),
            )
            .unwrap();
        assert_eq!(pixel(&picture, 158, 236), [200, 100, 50, 255]);
        // Same weapon key: nothing new to draw.
        assert!(
            hud.draw(
                Some(Status::of(&inventory)),
                Some(drawn),
                None,
                None,
                (320, 240),
            )
            .is_none()
        );
        // Changed offset: drawn anew.
        let moved = DrawnWeapon {
            offset: [0, 1],
            key: (0, crate::weapons::Mode::Idle, 0, 0, 1),
            ..drawn
        };
        assert!(
            hud.draw(
                Some(Status::of(&inventory)),
                Some(moved),
                None,
                None,
                (320, 240),
            )
            .is_some()
        );
    }

    #[test]
    fn motion_tracker_draws_quadrants_bezels_blips_and_advances_sweep() {
        let mut base = art();
        // Mark bezel bar (82×5 at (30, 0), bottom row bright only in column 1 so flip_y is observable)
        // and quadrant frame templates at (0..10, 40..44) inside a 256×256 page.
        base.rects[TRACKER_BAR] = psxt::Rect {
            x: 30,
            y: 0,
            width: 82,
            height: 5,
            palette: 0,
        };
        base.pixels[4 * psxt::PAGE_SIZE + 31] = [10, 200, 10, 255];

        // Put a distinct corner pixel at (0, 0) of each tracker quadrant rect so mirroring across all 4 quadrants is verified.
        for frame in 0..8u8 {
            let x = 40 + (frame as usize % 4) * 42;
            let y = 10 + (frame as usize / 4) * 34;
            base.pixels[y * psxt::PAGE_SIZE + x] = [0, 40 + frame * 10, 0, 255];
            let idx = TRACKER_FIRST + usize::from(frame);
            base.rects[idx] = psxt::Rect {
                x: x as u8,
                y: y as u8,
                width: TRACKER_HALF_W as u16,
                height: TRACKER_HALF_H as u16,
                palette: 0,
            };
        }

        let mut hud = Hud::new(Some(base), Vec::new());
        let status = Some(Status::of(&Inventory::default()));
        let blips = [
            Blip {
                x: 0,
                y: -10,
                active: true,
            },
            Blip {
                x: 10,
                y: 0,
                active: false,
            },
        ];

        let picture = hud
            .draw(status, None, Some(&blips), None, (320, 240))
            .unwrap();
        // Top bezel is flipped vertically (row 4 maps to y=155); bottom bezel is unflipped (row 4 maps to y=228).
        assert_eq!(pixel(&picture, 224, 155), [10, 200, 10, 255]);
        assert_eq!(pixel(&picture, 224, 228), [10, 200, 10, 255]);
        // Mirrored quadrant outer corners all sample local (0, 0) of frame 0 ([0, 40, 0, 255]).
        assert_eq!(pixel(&picture, 224, 160), [0, 40, 0, 255]);
        assert_eq!(pixel(&picture, 303, 160), [0, 40, 0, 255]);
        assert_eq!(pixel(&picture, 224, 223), [0, 40, 0, 255]);
        assert_eq!(pixel(&picture, 303, 223), [0, 40, 0, 255]);
        // Blips around tracker centre (264, 192).
        assert_eq!(pixel(&picture, 263, 181), BLIP_ACTIVE);
        assert_eq!(pixel(&picture, 264, 182), BLIP_ACTIVE);
        assert_eq!(pixel(&picture, 273, 191), BLIP_IDLE);
        // Same state does not redraw.
        assert!(
            hud.draw(status, None, Some(&blips), None, (320, 240))
                .is_none()
        );
        // Stepping 1/15 s (2 ticks at 30 Hz) updates the sweep frame (frame 0 -> frame 1) even without queued messages.
        hud.update(1.0 / 15.0);
        let next = hud
            .draw(status, None, Some(&blips), None, (320, 240))
            .unwrap();
        assert_eq!(pixel(&next, 224, 160), [0, 50, 0, 255]);
    }
}
