//! The briefing before a mission, as the PC game shows it (`TRILOGY.EXE`, its briefing screen at 0x3bf00 and the
//! text writer at 0x3c300): the chapter's picture over the whole 320×240 screen, the game's two heading lines, the
//! mission's text, and at the bottom what is happening, the level loading and then a key awaited; it comes up out
//! of black at the start and goes back to black at the key, as the game's screens do. All of it comes
//! from the player's copy: the picture from `GFX/COLONY.BND`, `PRISHOLD.BND` or `BONESHIP.BND`, the text from
//! `LANGUAGE/MISSION?.TXT`, the lines from the game's string table and the letters from the panels' small font
//! ([`hud::Art`]).
//!
//! The text is written as the game writes it: the line ends of the file are spaces, a line that is only `#` starts
//! a new paragraph, a word that would end past the right edge goes to the next line, and `&1` and `&0` turn bright
//! green on and off. As in the game, `!`, `$` and `%` are codes that are not written, and take the letter after
//! them with them.

use trilogy_formats::psxt;

use crate::clock::Clock;
use crate::hud::{self, Art, Picture};

/// Lines of the game's string table the briefing writes: the level loading, the key awaited, the two headings.
pub mod line {
    pub const LOADING: usize = 91;
    pub const CONTINUE: usize = 93;
    pub const INCOMING: usize = 94;
    pub const BRIEF: usize = 95;
}

/// Where the game writes them on the 320×240 screen (`TRILOGY.EXE` at 0x3bf00).
const INCOMING_AT: [i32; 2] = [10, 16];
const BRIEF_AT: [i32; 2] = [10, 34];
const TEXT_AT: [i32; 2] = [10, 66];
const LOADING_AT: [i32; 2] = [16, 220];
const CONTINUE_AT: [i32; 2] = [0, 220];

/// How the game lays text out (at 0x3c100 to 0x3c3ec): a word that would end past `RIGHT_EDGE` starts the next line,
/// `LINE_STEP` lower; nothing is written below `BOTTOM`; a paragraph starts `PARAGRAPH_STEP` lower; a space is
/// `SPACE` wide and a line end of the file `LINE_END`. A letter is `LETTER_HEIGHT` high, and the next starts two
/// past its width.
const RIGHT_EDGE: i32 = 312;
const BOTTOM: i32 = 220;
const LINE_STEP: i32 = 10;
const PARAGRAPH_STEP: i32 = 18;
const SPACE: i32 = 8;
const LINE_END: i32 = 6;
const LETTER_HEIGHT: u16 = 9;
const LETTER_GAP: i32 = 2;

/// The small font's rectangles: character `c` from `!` to `z` is rectangle `c - 9`; those of the file's code page
/// from 0x80 are rectangles from 343 on.
const FIRST_LETTER: u8 = b' ';
const LAST_LETTER: u8 = b'z';
const LETTER_RECT_OFFSET: usize = 9;
const ACCENTED_FIRST_RECT: usize = 343;

/// The most of a mission's text the game takes: its buffer is 500 bytes, the last a NUL.
const MOST_TEXT: usize = 499;

/// The colours the game tints the letters with, as the PlayStation does: 0x80 leaves a colour as it is. The text
/// and headings are green, dim (0x50) until `&1` and after `&0`; the key awaited is untinted, the level loading red.
const DIM: u8 = 0x50;
const BRIGHT: u8 = 0x80;
const UNTINTED: [u8; 3] = [0x80, 0x80, 0x80];
const RED: [u8; 3] = [0x80, 0, 0];

/// The game's ticks the screen stays black before the briefing comes up, and the steps it comes up in, one a tick
/// (`TRILOGY.EXE` at 0x76700); the steps it goes back to black in (at 0x76740), each taking off a 25th more of what
/// is left than the one before.
const DARK: u32 = 2;
const COMING: u32 = 5;
const GOING: u32 = 25;

/// Where the briefing is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The picture and the headings coming up out of black: the ticks since it began.
    Coming(u32),
    /// The mission's text, and the level loading.
    Loading,
    /// The level has loaded: a key or a button is awaited.
    Waiting,
    /// Going to black: the ticks since the key.
    Going(u32),
    /// Over: the level begins.
    Over,
}

/// The briefing of a mission.
#[derive(Debug, Clone)]
pub struct Briefing {
    art: Art,
    /// The chapter's picture, 320×240 RGBA (empty: black).
    picture: Vec<[u8; 4]>,
    text: Vec<u8>,
    /// The game's string table, a line's bytes in the file's code page each.
    lines: Vec<Vec<u8>>,
    phase: Phase,
    clock: Clock,
    /// What the last picture showed, and for what window.
    drawn: Option<(Phase, (u32, u32))>,
}

impl Briefing {
    /// Mission text `text` (as [`text`] gives it) over the chapter's `picture` (as [`picture`] gives it), written
    /// with `art`'s small font; `lines` is the game's string table, split at its NULs.
    pub fn new(art: Art, picture: Vec<[u8; 4]>, text: Vec<u8>, lines: Vec<Vec<u8>>) -> Self {
        Self {
            art,
            picture,
            text,
            lines,
            phase: Phase::Coming(0),
            clock: Clock::default(),
            drawn: None,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Runs the briefing on by `seconds`: it comes up and goes back to black a tick at a time.
    pub fn run(&mut self, seconds: f32) {
        for _ in 0..self.clock.run(seconds) {
            self.phase = match self.phase {
                Phase::Coming(ticks) if up(ticks) => Phase::Loading,
                Phase::Coming(ticks) => Phase::Coming(ticks + 1),
                Phase::Going(ticks) if gone(ticks) => Phase::Over,
                Phase::Going(ticks) => Phase::Going(ticks + 1),
                phase => phase,
            };
        }
    }

    /// Whether the level is to load now: the briefing says it is loading, and has been shown saying it.
    pub fn loading(&self) -> bool {
        self.phase == Phase::Loading && self.drawn.is_some_and(|(phase, _)| phase == Phase::Loading)
    }

    /// The level has loaded (or there was none to load): a key is awaited.
    pub fn loaded(&mut self) {
        if self.phase == Phase::Loading {
            self.phase = Phase::Waiting;
        }
    }

    /// A key or a button: once the level has loaded, the briefing goes.
    pub fn press(&mut self) {
        if self.phase == Phase::Waiting {
            self.phase = Phase::Going(0);
        }
    }

    pub fn over(&self) -> bool {
        self.phase == Phase::Over
    }

    /// How bright the screen is: coming up a fifth at a time after the dark, going down by the steps of
    /// [`GOING`].
    fn brightness(&self) -> f32 {
        match self.phase {
            Phase::Coming(ticks) => coming(ticks),
            Phase::Going(ticks) => going(ticks),
            Phase::Over => 0.0,
            Phase::Loading | Phase::Waiting => 1.0,
        }
    }

    /// The picture for a window of `size`: the game's screen in the middle, black around it; `None` when it would
    /// be the one drawn last.
    pub fn draw(&mut self, size: (u32, u32)) -> Option<Picture> {
        let drawn = (self.phase, size);
        if self.drawn == Some(drawn) {
            return None;
        }
        self.drawn = Some(drawn);
        let (mut picture, origin) = screen(size);
        let width = hud::WIDTH as usize;
        for (n, &colour) in self.picture.iter().enumerate() {
            let (x, y) = ((n % width) as i32, (n / width) as i32);
            picture.put(origin[0] + x, origin[1] + y, colour);
        }
        let line = |n: usize| self.lines.get(n).map_or(&[][..], Vec::as_slice);
        let mut writer = Writer::new(&mut picture, &self.art, origin);
        // As the game: the headings alone while the screen comes up, then the text with what is happening below.
        writer.write(line(line::INCOMING), INCOMING_AT, Ink::Green);
        writer.write(line(line::BRIEF), BRIEF_AT, Ink::Green);
        match self.phase {
            Phase::Coming(_) => {}
            Phase::Loading => {
                writer.write(&self.text, TEXT_AT, Ink::Green);
                writer.write(line(line::LOADING), LOADING_AT, Ink::Red);
            }
            Phase::Waiting | Phase::Going(_) | Phase::Over => {
                writer.write(&self.text, TEXT_AT, Ink::Green);
                writer.write(line(line::CONTINUE), CONTINUE_AT, Ink::Untinted);
            }
        }
        dim(&mut picture, self.brightness());
        Some(picture)
    }
}

/// How bright a screen of the game is `ticks` into coming up out of black (0x76700): dark for two frames, then up
/// in five steps.
pub(crate) fn coming(ticks: u32) -> f32 {
    ticks.saturating_sub(DARK - 1).min(COMING) as f32 / COMING as f32
}

/// Whether a screen coming up out of black is up `ticks` into it.
pub(crate) fn up(ticks: u32) -> bool {
    ticks + 1 >= DARK + COMING
}

/// How bright a screen of the game is `ticks` into going to black (0x76740): 25 steps, each taking its share of
/// what is left.
pub(crate) fn going(ticks: u32) -> f32 {
    (0..=ticks.min(GOING - 1))
        .map(|step| (GOING - step) as f32 / GOING as f32)
        .product()
}

/// Whether a screen going to black is black `ticks` into it.
pub(crate) fn gone(ticks: u32) -> bool {
    ticks + 1 >= GOING
}

/// Makes `picture` as bright as `brightness` says (1: as it is).
pub(crate) fn dim(picture: &mut Picture, brightness: f32) {
    if brightness < 1.0 {
        for pixel in picture.pixels.as_chunks_mut::<4>().0 {
            for value in &mut pixel[..3] {
                *value = (f32::from(*value) * brightness) as u8;
            }
        }
    }
}

/// A black picture for a window of `size`, and where the game's 320×240 screen is in it: in the middle.
pub(crate) fn screen(size: (u32, u32)) -> (Picture, [i32; 2]) {
    let mut picture = Picture::new(size);
    picture.pixels.as_chunks_mut::<4>().0.fill([0, 0, 0, 255]);
    let origin = [
        (picture.width as i32 - hud::WIDTH as i32) / 2,
        (picture.height as i32 - hud::HEIGHT as i32) / 2,
    ];
    (picture, origin)
}

/// Mission `mission`'s text in a briefings file: what lies between its pair of `*` (the first pair is the first
/// mission's), at most 499 bytes, as the game takes it (at 0x3b2f0).
pub fn text(file: &[u8], mission: usize) -> Option<Vec<u8>> {
    let mut stars = file
        .iter()
        .enumerate()
        .filter(|&(_, &b)| b == b'*')
        .map(|(at, _)| at)
        .skip(mission * 2);
    let (open, close) = (stars.next()?, stars.next()?);
    let text = &file[open + 1..close];
    Some(text[..text.len().min(MOST_TEXT)].to_vec())
}

/// The chapter's picture of mission `mission`: the colony's for the first twelve, the prison's for the next ten,
/// the ship's for the rest (as `TRILOGY.EXE` picks it, at 0x3bd01).
pub fn picture_file(mission: usize) -> &'static str {
    match mission {
        0..12 => "GFX/COLONY.BND",
        12..22 => "GFX/PRISHOLD.BND",
        _ => "GFX/BONESHIP.BND",
    }
}

/// A picture over the whole screen as 320×240 RGBA: the first rectangle of each of `pages`, side by side (a
/// chapter's picture: all the pages of its file).
pub fn picture(pages: &[psxt::Page]) -> Vec<[u8; 4]> {
    let (width, height) = (hud::WIDTH as usize, hud::HEIGHT as usize);
    let mut pixels = vec![[0, 0, 0, 255]; width * height];
    let mut left = 0;
    for page in pages {
        let Some(rect) = page.rects.first() else {
            continue;
        };
        // As in a level: on a 4-bit page the rectangle picks a palette bank; an 8-bit page has one.
        let bank = match page.depth {
            psxt::Depth::Bits4 => usize::from(rect.palette).min(page.banks.len().saturating_sub(1)),
            psxt::Depth::Bits8 => 0,
        };
        let Some(colours) = page.banks.get(bank) else {
            continue;
        };
        for y in 0..usize::from(rect.height).min(height) {
            for x in 0..usize::from(rect.width) {
                if left + x >= width {
                    break;
                }
                let at = (usize::from(rect.y) + y) * psxt::PAGE_SIZE + usize::from(rect.x) + x;
                let colour = page
                    .indices
                    .get(at)
                    .and_then(|&index| colours.get(usize::from(index)));
                if let Some(&colour) = colour {
                    let [r, g, b, _] = psxt::rgba(colour);
                    pixels[y * width + left + x] = [r, g, b, 255];
                }
            }
        }
        left += usize::from(rect.width);
    }
    pixels
}

/// What the letters are tinted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ink {
    /// Green, dim or bright as the text says.
    Green,
    Untinted,
    Red,
}

/// Writes text as the game does, on the game's screen at `origin` of the picture.
pub(crate) struct Writer<'a> {
    picture: &'a mut Picture,
    art: &'a Art,
    origin: [i32; 2],
    ink: Ink,
    /// The green of the text now.
    green: u8,
    /// Where lines start, and where the next letter goes.
    margin: i32,
    x: i32,
    y: i32,
}

impl<'a> Writer<'a> {
    /// Writes on `picture` with `art`'s small font, the game's screen at `origin` of it.
    pub(crate) fn new(picture: &'a mut Picture, art: &'a Art, origin: [i32; 2]) -> Self {
        Self {
            picture,
            art,
            origin,
            ink: Ink::Green,
            green: DIM,
            margin: 0,
            x: 0,
            y: 0,
        }
    }

    /// Writes `text` from `at` (0x3c300): word by word, a word that would end past the right edge on the next line,
    /// nothing below the bottom.
    pub(crate) fn write(&mut self, text: &[u8], [x, y]: [i32; 2], ink: Ink) {
        (self.margin, self.x, self.y) = (x, x, y);
        self.ink = ink;
        self.green = DIM;
        let byte = |at: usize| text.get(at).copied().unwrap_or(0);
        // What is not written before the first word.
        let mut at = 0;
        loop {
            match byte(at) {
                b' ' | b'#' | b'\n' | b'\r' => at += 1,
                b'!' | b'$' | b'%' => at += 2,
                _ => break,
            }
        }
        while byte(at) != 0 {
            if self.x + self.measure(text, at) > RIGHT_EDGE {
                self.x = self.margin;
                self.y += LINE_STEP;
            }
            if self.y > BOTTOM {
                return;
            }
            at = self.word(text, at);
        }
    }

    /// How wide the word from `at` is (0x3c100): its letters and a pixel after each.
    fn measure(&self, text: &[u8], mut at: usize) -> i32 {
        let mut width = 0;
        while let Some(&byte) = text.get(at) {
            at += 1;
            match byte {
                0 | b' ' | b'\r' => break,
                b'\n' | b'#' => {}
                b'!' | b'$' | b'%' | b'&' => at += 1,
                letter => width += self.letter(letter).map_or(0, |(_, width)| width) + 1,
            }
        }
        width
    }

    /// Writes the word from `at`, and what follows it (0x3c170). Returns where the next word starts.
    fn word(&mut self, text: &[u8], mut at: usize) -> usize {
        let byte = |at: usize| text.get(at).copied().unwrap_or(0);
        loop {
            let letter = byte(at);
            if letter == 0 {
                return at;
            }
            at += 1;
            match letter {
                b'!' | b'$' | b'%' => at += 1,
                b'&' => {
                    self.green = if byte(at) == b'0' { DIM } else { BRIGHT };
                    at += 1;
                }
                b'#' | b'\n' => {}
                b' ' => {
                    self.x += SPACE;
                    if byte(at) == b'\r' {
                        return self.line_end(text, at + 1);
                    }
                    return at;
                }
                b'\r' => return self.line_end(text, at),
                letter => self.letter_at(letter),
            }
        }
    }

    /// After a line end of the file: a space, or with a line of `#` (an empty one) after it a new paragraph.
    fn line_end(&mut self, text: &[u8], mut at: usize) -> usize {
        loop {
            match text.get(at).copied().unwrap_or(0) {
                b'\n' | b'#' => at += 1,
                b'!' | b'$' | b'%' => at += 2,
                b'\r' => {
                    self.x = self.margin;
                    self.y += PARAGRAPH_STEP;
                    return at + 1;
                }
                _ => {
                    self.x += LINE_END;
                    return at;
                }
            }
        }
    }

    /// The small font's rectangle for byte `letter`, and how wide the game draws it (0x60a70): a letter one pixel
    /// narrower than its rectangle (`i`, `I`, `l` and `.` as wide), one of the code page's upper half as wide.
    fn letter(&self, letter: u8) -> Option<(usize, i32)> {
        let (rect, narrower) = match letter {
            0x80.. => (ACCENTED_FIRST_RECT + usize::from(letter - 0x80), false),
            FIRST_LETTER..=LAST_LETTER => (
                usize::from(letter) - LETTER_RECT_OFFSET,
                !matches!(letter, b'i' | b'I' | b'l' | b'.'),
            ),
            _ => return None,
        };
        let width = i32::from(self.art.rects.get(rect)?.width) - i32::from(narrower);
        Some((rect, width))
    }

    /// Draws `letter` where the next goes, tinted, and moves on past it.
    fn letter_at(&mut self, letter: u8) {
        let Some((rect, width)) = self.letter(letter) else {
            self.x += LETTER_GAP;
            return;
        };
        let r = self.art.rects[rect];
        let tint = match self.ink {
            Ink::Green => [0, self.green, 0],
            Ink::Untinted => UNTINTED,
            Ink::Red => RED,
        };
        for dy in 0..r.height.min(LETTER_HEIGHT) {
            for dx in 0..(width.max(0) as u16).min(r.width) {
                let [red, green, blue, alpha] = self.art.colour(
                    usize::from(r.x) + usize::from(dx),
                    usize::from(r.y) + usize::from(dy),
                );
                if alpha == 0 {
                    continue;
                }
                let tinted =
                    |value: u8, by: u8| (u32::from(value) * u32::from(by) / 0x80).min(255) as u8;
                self.picture.put(
                    self.origin[0] + self.x + i32::from(dx),
                    self.origin[1] + self.y + i32::from(dy),
                    [
                        tinted(red, tint[0]),
                        tinted(green, tint[1]),
                        tinted(blue, tint[2]),
                        255,
                    ],
                );
            }
        }
        self.x += width + LETTER_GAP;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A panel page whose every rectangle is a letter 4 wide and 9 high: its first three columns white, the last
    /// clear. A letter is drawn 3 wide and the next starts 5 on (`i`, `I`, `l` and `.` 4 wide, 6 on), and is
    /// measured 4 (5).
    pub(crate) fn art() -> Art {
        let mut indices = vec![0u8; psxt::PAGE_SIZE * psxt::PAGE_SIZE];
        for y in 0..9 {
            for x in 0..3 {
                indices[y * psxt::PAGE_SIZE + x] = 1;
            }
        }
        let rect = psxt::Rect {
            x: 0,
            y: 0,
            width: 4,
            height: 9,
            palette: 0,
        };
        let mut colours = vec![0u16; 256];
        colours[1] = 0x7fff;
        let file = psxt::TextureFile {
            info: Vec::new(),
            pages: vec![psxt::Page {
                number: 0,
                depth: psxt::Depth::Bits8,
                indices,
                banks: vec![colours],
                rects: vec![rect; ACCENTED_FIRST_RECT + 128],
            }],
        };
        Art::new(&file).expect("the panels")
    }

    /// `text` written from `at` on the game's screen, alone (a window of its size), as `ink`.
    fn written(text: &[u8], at: [i32; 2], ink: Ink) -> Picture {
        let mut picture = Picture::new((hud::WIDTH, hud::HEIGHT));
        let art = art();
        Writer::new(&mut picture, &art, [0, 0]).write(text, at, ink);
        picture
    }

    fn pixel(picture: &Picture, x: i32, y: i32) -> [u8; 4] {
        let at = (y as usize * picture.width as usize + x as usize) * 4;
        picture.pixels[at..at + 4].try_into().expect("a pixel")
    }

    /// Where letters start on row `y` from `x` on: a lit column after a clear one.
    fn starts(picture: &Picture, y: i32) -> Vec<i32> {
        (0..picture.width as i32)
            .filter(|&x| {
                pixel(picture, x, y)[3] != 0 && (x == 0 || pixel(picture, x - 1, y)[3] == 0)
            })
            .collect()
    }

    #[test]
    fn a_missions_text_is_between_its_pair_of_stars() {
        let file = b"1.1.1 One\n*\nfirst\n*\nnote\n2.1.1 Two\n*second*\n";
        assert_eq!(text(file, 0).as_deref(), Some(&b"\nfirst\n"[..]));
        assert_eq!(text(file, 1).as_deref(), Some(&b"second"[..]));
        assert_eq!(text(file, 2), None);
        // No more than the game's buffer holds.
        let long = [b"*".as_slice(), &[b'a'; 600], b"*"].concat();
        assert_eq!(text(&long, 0).map(|text| text.len()), Some(MOST_TEXT));
    }

    #[test]
    fn each_chapter_has_its_picture() {
        assert_eq!(picture_file(0), "GFX/COLONY.BND");
        assert_eq!(picture_file(11), "GFX/COLONY.BND");
        assert_eq!(picture_file(12), "GFX/PRISHOLD.BND");
        assert_eq!(picture_file(21), "GFX/PRISHOLD.BND");
        assert_eq!(picture_file(22), "GFX/BONESHIP.BND");
        assert_eq!(picture_file(34), "GFX/BONESHIP.BND");
    }

    #[test]
    fn a_chapters_pages_lie_side_by_side_in_their_own_colours() {
        let page = |depth, banks: Vec<Vec<u16>>, palette| {
            let mut indices = vec![0u8; psxt::PAGE_SIZE * psxt::PAGE_SIZE];
            indices[..2].fill(1);
            psxt::Page {
                number: 0,
                depth,
                indices,
                banks,
                rects: vec![psxt::Rect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 1,
                    palette,
                }],
            }
        };
        let colours = |colour: u16, count| {
            let mut bank = vec![0u16; count];
            bank[1] = colour;
            bank
        };
        let file = psxt::TextureFile {
            info: Vec::new(),
            pages: vec![
                // An 8-bit page: its rectangle's palette is the page's number.
                page(psxt::Depth::Bits8, vec![colours(0x001f, 256)], 7),
                // A 4-bit page: its rectangle picks the second bank.
                page(
                    psxt::Depth::Bits4,
                    vec![colours(0x03e0, 16), colours(0x7c00, 16)],
                    1,
                ),
            ],
        };
        let pixels = picture(&file.pages);
        assert_eq!(pixels.len(), (hud::WIDTH * hud::HEIGHT) as usize);
        assert_eq!(
            &pixels[..5],
            [
                [255, 0, 0, 255],
                [255, 0, 0, 255],
                [0, 0, 255, 255],
                [0, 0, 255, 255],
                [0, 0, 0, 255]
            ]
        );
    }

    #[test]
    fn letters_and_words_are_spaced_as_the_game_spaces_them() {
        // Two past each letter, 8 for a space, 6 for a line end of the file; codes and `#` take no room.
        let picture = written(b"ab cd\r\nef!xg$yi.j", [10, 66], Ink::Untinted);
        assert_eq!(
            starts(&picture, 66),
            [10, 15, 28, 33, 44, 49, 54, 59, 65, 71]
        );
        // What comes before the first word is not written.
        let picture = written(b" #\r\n!xab", [10, 66], Ink::Untinted);
        assert_eq!(starts(&picture, 66), [10, 15]);
    }

    #[test]
    fn a_word_past_the_right_edge_goes_to_the_next_line_and_an_empty_line_starts_a_paragraph() {
        // A word of 60 letters ends at 310; the next would end past 312.
        let long = [vec![b'a'; 60], b" ab".to_vec()].concat();
        let picture = written(&long, [10, 66], Ink::Untinted);
        assert_eq!(starts(&picture, 76), [10, 15]);
        let picture = written(b"ab\r\n#\r\ncd", [10, 66], Ink::Untinted);
        assert_eq!(starts(&picture, 66), [10, 15]);
        assert_eq!(starts(&picture, 84), [10, 15]);
        // Nothing below the bottom.
        let picture = written(&long, [10, 215], Ink::Untinted);
        assert_eq!(starts(&picture, 216).len(), 60);
        assert!((225..hud::HEIGHT as i32).all(|y| starts(&picture, y).is_empty()));
    }

    #[test]
    fn text_is_dim_green_but_where_it_says_bright_and_the_lines_below_have_their_colours() {
        let picture = written(b"a&1b&0c", [0, 0], Ink::Green);
        assert_eq!(pixel(&picture, 0, 0), [0, 159, 0, 255]);
        assert_eq!(pixel(&picture, 5, 0), [0, 255, 0, 255]);
        assert_eq!(pixel(&picture, 10, 0), [0, 159, 0, 255]);
        assert_eq!(
            pixel(&written(b"a", [0, 0], Ink::Red), 0, 0),
            [255, 0, 0, 255]
        );
        assert_eq!(
            pixel(&written(b"a", [0, 0], Ink::Untinted), 0, 0),
            [255, 255, 255, 255]
        );
        // A letter of the code page's upper half is drawn as wide as its rectangle.
        assert_eq!(
            starts(&written(&[0xe9, b'a'], [0, 0], Ink::Untinted), 0),
            [0, 6]
        );
    }

    #[test]
    fn the_briefing_comes_up_waits_for_the_level_and_a_key_and_goes() {
        let lines = vec![Vec::new(); 100];
        let mut briefing = Briefing::new(art(), Vec::new(), b"text".to_vec(), lines);
        let tick = 1.0 / crate::clock::TICKS;
        let drawn = |briefing: &mut Briefing| briefing.draw((hud::WIDTH, hud::HEIGHT));
        assert_eq!(briefing.brightness(), 0.0);
        briefing.run(tick * 2.0);
        assert_eq!(briefing.brightness(), 0.2);
        briefing.run(tick * 5.0);
        assert_eq!(briefing.phase(), Phase::Loading);
        // The level loads once the briefing has been shown saying so; a key before it has does nothing.
        assert!(!briefing.loading());
        briefing.press();
        assert!(drawn(&mut briefing).is_some());
        assert!(drawn(&mut briefing).is_none());
        assert!(briefing.loading());
        briefing.loaded();
        assert_eq!(briefing.phase(), Phase::Waiting);
        briefing.run(10.0);
        assert_eq!(briefing.phase(), Phase::Waiting);
        briefing.press();
        assert_eq!(briefing.brightness(), 1.0);
        briefing.run(tick);
        assert!((briefing.brightness() - 0.96).abs() < 1e-6);
        briefing.run(tick * 23.0);
        assert!(!briefing.over());
        briefing.run(tick);
        assert!(briefing.over());
    }
}
