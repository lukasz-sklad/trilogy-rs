//! The mission assessment, as the PC game shows it when a mission's exit is reached (`TRILOGY.EXE` at 0x3c6e0, the
//! screen drawn at 0x3a190): over the menus' picture, a title, then three rows (the aliens killed, the secret areas
//! found, what the mission asks done), each with its label, its share counting up one in a frame, and a bar of ten
//! steps filling as it goes; when all three are up, a line asking for a key. It comes up out of black and goes back
//! to black at the key, as the game's screens do. Bonus missions, and those the game ends otherwise, have none.
//!
//! All of it comes from the player's copy: the picture from `GFX/LOGOSGFX.BND`, the letters and the bar's frame from
//! the menus' font `GFX/FONT1GFX.BND`, the bar's colours from `PALS/NEWFONT.PAL` and the lines from the game's
//! string table.

use trilogy_formats::psxt;

use crate::briefing;
use crate::clock::Clock;
use crate::hud::{self, Picture};

/// Lines of the game's string table the screen writes: its title, the three rows' labels, the key awaited.
pub mod line {
    pub const TITLE: usize = 106;
    pub const ROWS: [usize; 3] = [107, 108, 109];
    pub const PRESS: usize = 110;
}

/// The files it is drawn from.
pub const PICTURE_FILE: &str = "GFX/LOGOSGFX.BND";
pub const FONT_FILE: &str = "GFX/FONT1GFX.BND";
pub const COLOURS_FILE: &str = "PALS/NEWFONT.PAL";
/// The menus' picture: the second of the file's two, on its last two pages (0x3b5a0, from its rectangle 7 on: the
/// file's are loaded from 5).
const PICTURE_PAGES: std::ops::RangeFrom<usize> = 2..;

/// The missions after which the game shows no assessment, besides the bonus missions (0x3c630).
const NONE_AFTER: [usize; 5] = [23, 25, 28, 31, 33];

/// Where the screen writes and draws (0x3a190): the title and the key's line centred, the rows' labels (more to the
/// left in Spanish), their shares and bars above them.
const TITLE_Y: i32 = 24;
const PRESS_Y: i32 = 210;
const ROW_Y: [i32; 3] = [70, 121, 172];
const LABEL_X: i32 = 26;
const LABEL_X_SPANISH: i32 = 16;
const SHARE_X: i32 = 110;
const SHARE_ABOVE: i32 = 8;
const BAR_X: i32 = 100;
const BAR_ABOVE: i32 = 12;
/// The bar (0x39f30): its ten steps from 5 in, each this wide (0x640c) and as high, a part of one for less than its
/// 10%; over them the font's picture of the bar's frame, its gaps showing them.
const STEPS_IN: i32 = 5;
const STEP_WIDTHS: [i32; 10] = [18, 18, 17, 17, 16, 16, 16, 16, 16, 15];
const STEP_HEIGHT: i32 = 34;
const BAR_FRAME: usize = 118;
/// The steps' colours: every third of the red to green ones at the start of the font's palette, from the third
/// (the game's palette from 194 on, 3 apart).
const FIRST_STEP_COLOUR: usize = 2;
const STEP_COLOUR_APART: usize = 3;

/// The tints (128 leaves the letters as they are): the title and the key's line green, the rows light grey
/// (0x3bb00, and 0x3a23d).
const GREEN: [u8; 3] = [0, 0x78, 0];
const GREY: [u8; 3] = [0x99, 0x99, 0x99];
const UNTINTED: u8 = 0x80;

/// The menus' font (0x3fd70, 0x3ffc0): a letter from ` ` to the end of ASCII is the rectangle of its place from the
/// space; the others of code page 850 are those this table names, with how far they move on; any other is a space.
const FIRST_LETTER: u8 = b' ';
const SPACE: i32 = 8;
const OTHER: (usize, i32) = (0, 7);
const ACCENTED: [(u8, usize, i32); 36] = [
    (0x80, 150, 8),
    (0x81, 145, 8),
    (0x82, 134, 8),
    (0x83, 127, 8),
    (0x84, 128, 8),
    (0x85, 130, 8),
    (0x86, 129, 8),
    (0x87, 135, 8),
    (0x88, 131, 8),
    (0x89, 132, 8),
    (0x8a, 133, 8),
    (0x8b, 136, 4),
    (0x8c, 137, 4),
    (0x8d, 138, 4),
    (0x8e, 151, 8),
    (0x8f, 152, 8),
    (0x90, 153, 8),
    (0x91, 157, 16),
    (0x92, 161, 16),
    (0x93, 140, 8),
    (0x94, 141, 8),
    (0x95, 142, 8),
    (0x96, 144, 8),
    (0x97, 146, 8),
    (0x98, 148, 8),
    (0x99, 154, 8),
    (0x9a, 155, 8),
    (0xa0, 163, 8),
    (0xa1, 139, 4),
    (0xa2, 143, 8),
    (0xa3, 147, 8),
    (0xa4, 149, 8),
    (0xa5, 156, 8),
    (0xa8, 159, 8),
    (0xad, 158, 8),
    (0xe1, 162, 8),
];

/// Whether the game shows the assessment after mission `mission`.
pub fn shown_after(mission: usize) -> bool {
    crate::campaign::time(mission).is_none() && !NONE_AFTER.contains(&mission)
}

/// The menus' font and the pictures in its file: the first page's pixels (index 0 clear), and its rectangles.
#[derive(Debug, Clone)]
pub struct Font {
    pixels: Vec<[u8; 4]>,
    rects: Vec<psxt::Rect>,
}

impl Font {
    /// The font on the first page of `file`.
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
        Some(Self {
            pixels,
            rects: page.rects.clone(),
        })
    }

    /// The rectangle a byte of text is drawn from, if the file has it, and how far the next letter is on.
    fn letter(&self, byte: u8) -> (Option<psxt::Rect>, i32) {
        let (rect, advance) = match byte {
            FIRST_LETTER..0x80 => {
                let rect = usize::from(byte - FIRST_LETTER);
                let width = self.rects.get(rect).map_or(0, |r| i32::from(r.width));
                (rect, width - 1)
            }
            _ => ACCENTED
                .iter()
                .find(|&&(code, _, _)| code == byte)
                .map_or(OTHER, |&(_, rect, advance)| (rect, advance)),
        };
        (self.rects.get(rect).copied(), advance)
    }

    /// How wide `text` is written (0x3ffc0).
    pub fn measure(&self, text: &[u8]) -> i32 {
        text.iter()
            .map(|&byte| match byte {
                b' ' => SPACE,
                _ => self.letter(byte).1,
            })
            .sum()
    }

    /// Draws rectangle `rect` with its top left at `at`, tinted by `tint` (128 for each leaves it as it is).
    fn draw(&self, picture: &mut Picture, rect: psxt::Rect, [x, y]: [i32; 2], tint: [u8; 3]) {
        for row in 0..i32::from(rect.height) {
            for column in 0..i32::from(rect.width) {
                let at = (usize::from(rect.y) + row as usize) * psxt::PAGE_SIZE
                    + usize::from(rect.x)
                    + column as usize;
                let Some(&[r, g, b, a]) = self.pixels.get(at) else {
                    continue;
                };
                if a == 0 {
                    continue;
                }
                let tinted = |value: u8, by: u8| {
                    (u16::from(value) * u16::from(by) / u16::from(UNTINTED)).min(255) as u8
                };
                let colour = [
                    tinted(r, tint[0]),
                    tinted(g, tint[1]),
                    tinted(b, tint[2]),
                    255,
                ];
                picture.put(x + column, y + row, colour);
            }
        }
    }

    /// Writes `text` from `at`, tinted by `tint` (0x3fef0).
    pub fn write(&self, picture: &mut Picture, text: &[u8], [mut x, y]: [i32; 2], tint: [u8; 3]) {
        for &byte in text {
            if byte == b' ' {
                x += SPACE;
                continue;
            }
            let (rect, advance) = self.letter(byte);
            if let Some(rect) = rect {
                self.draw(picture, rect, [x, y], tint);
            }
            x += advance;
        }
    }
}

/// Where the assessment is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Coming up out of black, this many frames in, the shares counting already.
    Coming(u32),
    /// Up, the shares counting.
    Counting,
    /// All counted: a key is awaited.
    Waiting,
    /// Going to black after the key, this many frames in.
    Going(u32),
    Over,
}

/// The mission assessment on the screen.
#[derive(Debug, Clone)]
pub struct Assessment {
    font: Font,
    /// The menus' picture, 320×240.
    picture: Vec<[u8; 4]>,
    /// The bar's ten colours.
    colours: [[u8; 3]; 10],
    lines: Vec<Vec<u8>>,
    label_x: i32,
    /// The shares to show, and how far each has counted.
    shares: [u8; 3],
    counted: [u8; 3],
    phase: Phase,
    clock: Clock,
    /// What the last picture showed, while nothing has changed since.
    drawn: Option<(Phase, [u8; 3], (u32, u32))>,
}

impl Assessment {
    /// The assessment of `shares` (the aliens killed, the secret areas found, what the mission asks done, in
    /// percent), written with `font` over the menus' picture `pages`, the bar coloured from `palette` (the font's,
    /// red to green first), with the game's `lines` in the language of letter `language`.
    pub fn new(
        font: Font,
        pages: &[psxt::Page],
        palette: &[[u8; 3]],
        lines: Vec<Vec<u8>>,
        language: char,
        shares: [u8; 3],
    ) -> Self {
        let colours = std::array::from_fn(|step| {
            palette
                .get(FIRST_STEP_COLOUR + STEP_COLOUR_APART * step)
                .copied()
                .unwrap_or_default()
        });
        Self {
            font,
            picture: briefing::picture(pages.get(PICTURE_PAGES).unwrap_or_default()),
            colours,
            lines,
            label_x: if language == 'S' {
                LABEL_X_SPANISH
            } else {
                LABEL_X
            },
            shares: shares.map(|share| share.min(100)),
            counted: [0; 3],
            phase: Phase::Coming(0),
            clock: Clock::default(),
            drawn: None,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn over(&self) -> bool {
        self.phase == Phase::Over
    }

    /// Runs on by `seconds`: one frame of the game a tick, each counting the first share not yet up by one.
    pub fn run(&mut self, seconds: f32) {
        for _ in 0..self.clock.run(seconds) {
            if matches!(self.phase, Phase::Coming(_) | Phase::Counting)
                && let Some(row) = (0..3).find(|&row| self.counted[row] < self.shares[row])
            {
                self.counted[row] += 1;
            }
            self.phase = match self.phase {
                Phase::Coming(ticks) if briefing::up(ticks) => Phase::Counting,
                Phase::Coming(ticks) => Phase::Coming(ticks + 1),
                Phase::Counting if self.counted == self.shares => Phase::Waiting,
                Phase::Going(ticks) if briefing::gone(ticks) => Phase::Over,
                Phase::Going(ticks) => Phase::Going(ticks + 1),
                phase => phase,
            };
        }
    }

    /// A key or a button: once all is counted, the assessment goes.
    pub fn press(&mut self) {
        if self.phase == Phase::Waiting {
            self.phase = Phase::Going(0);
        }
    }

    fn brightness(&self) -> f32 {
        match self.phase {
            Phase::Coming(ticks) => briefing::coming(ticks),
            Phase::Going(ticks) => briefing::going(ticks),
            Phase::Over => 0.0,
            Phase::Counting | Phase::Waiting => 1.0,
        }
    }

    /// The picture for a window of `size`: the game's screen in the middle, black around it; `None` when it would
    /// be the one drawn last.
    pub fn draw(&mut self, size: (u32, u32)) -> Option<Picture> {
        let drawn = (self.phase, self.counted, size);
        if self.drawn == Some(drawn) {
            return None;
        }
        self.drawn = Some(drawn);
        let (mut picture, origin) = briefing::screen(size);
        let width = hud::WIDTH as usize;
        for (n, &colour) in self.picture.iter().enumerate() {
            let (x, y) = ((n % width) as i32, (n / width) as i32);
            picture.put(origin[0] + x, origin[1] + y, colour);
        }
        let at = |[x, y]: [i32; 2]| [origin[0] + x, origin[1] + y];
        let line = |n: usize| self.lines.get(n).map_or(&[][..], Vec::as_slice);
        let centred = |text: &[u8]| (hud::WIDTH as i32 - self.font.measure(text)) / 2;
        // As the game's ordering of what it draws has it: the bars over the picture, the letters over all.
        for (row, &y) in ROW_Y.iter().enumerate() {
            self.bar(&mut picture, self.counted[row], at([BAR_X, y - BAR_ABOVE]));
        }
        let title = line(line::TITLE);
        self.font
            .write(&mut picture, title, at([centred(title), TITLE_Y]), GREEN);
        for (row, &y) in ROW_Y.iter().enumerate() {
            self.font.write(
                &mut picture,
                line(line::ROWS[row]),
                at([self.label_x, y]),
                GREY,
            );
            let share = format!("{}%", self.counted[row]);
            self.font.write(
                &mut picture,
                share.as_bytes(),
                at([SHARE_X, y - SHARE_ABOVE]),
                GREY,
            );
        }
        if matches!(self.phase, Phase::Waiting | Phase::Going(_) | Phase::Over) {
            let press = line(line::PRESS);
            self.font
                .write(&mut picture, press, at([centred(press), PRESS_Y]), GREEN);
        }
        briefing::dim(&mut picture, self.brightness());
        Some(picture)
    }

    /// The bar of `share` percent with its top left at `at` (0x39f30): a step for each 10%, a part of one for the
    /// rest, the frame over them.
    fn bar(&self, picture: &mut Picture, share: u8, [x, y]: [i32; 2]) {
        let mut left = x + STEPS_IN;
        let mut rest = i32::from(share);
        for (step, &width) in STEP_WIDTHS.iter().enumerate() {
            if rest <= 0 {
                break;
            }
            let shown = if rest > 9 {
                width
            } else {
                width * rest * 10 / 100
            };
            let [r, g, b] = self.colours[step];
            for row in 0..STEP_HEIGHT {
                for column in 0..shown {
                    picture.put(left + column, y + row, [r, g, b, 255]);
                }
            }
            left += width;
            rest -= 10;
        }
        if let Some(&frame) = self.font.rects.get(BAR_FRAME) {
            self.font.draw(picture, frame, [x, y], [UNTINTED; 3]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font page whose every rectangle is 8 wide (moving 7 on) and 16 high, all white.
    fn font() -> Font {
        let rects = (0..=BAR_FRAME)
            .map(|n| psxt::Rect {
                x: (n % 32 * 8) as u8,
                y: (n / 32 * 16) as u8,
                width: 8,
                height: 16,
                palette: 0,
            })
            .collect();
        Font {
            pixels: vec![[255; 4]; psxt::PAGE_SIZE * psxt::PAGE_SIZE],
            rects,
        }
    }

    fn assessment(shares: [u8; 3]) -> Assessment {
        let palette: Vec<[u8; 3]> = (0..64).map(|n| [n as u8, 0, 0]).collect();
        Assessment::new(font(), &[], &palette, vec![b"x".to_vec(); 120], 'E', shares)
    }

    #[test]
    fn letters_move_on_by_their_width_but_one_and_others_by_the_table() {
        let font = font();
        assert_eq!(font.measure(b"AB"), 14);
        assert_eq!(font.measure(b"A B"), 22);
        // An accented letter by the table, one the table does not name as a space.
        assert_eq!(font.measure(&[0x91]), 16);
        assert_eq!(font.measure(&[0xff]), 7);
    }

    #[test]
    fn shares_count_up_one_a_frame_one_row_after_the_other_then_a_key_is_awaited() {
        let mut assessment = assessment([2, 0, 3]);
        let tick = 1.0 / crate::clock::TICKS;
        for expected in [[1, 0, 0], [2, 0, 0], [2, 0, 1], [2, 0, 2], [2, 0, 3]] {
            assessment.run(tick);
            assert_eq!(assessment.counted, expected);
        }
        // Counting goes on while the screen comes up; a key before it is up and all is counted does nothing.
        assessment.press();
        assert!(matches!(assessment.phase(), Phase::Coming(_)));
        assessment.run(1.0);
        assert_eq!(assessment.phase(), Phase::Waiting);
        assert_eq!(assessment.counted, [2, 0, 3]);
        assessment.press();
        assessment.run(1.0);
        assert!(assessment.over());
    }

    #[test]
    fn with_nothing_to_count_the_screen_still_comes_up_before_the_key() {
        let mut assessment = assessment([0; 3]);
        assessment.run(1.0 / crate::clock::TICKS);
        assert!(matches!(assessment.phase(), Phase::Coming(_)));
        assessment.run(1.0);
        assert_eq!(assessment.phase(), Phase::Waiting);
    }

    #[test]
    fn the_bar_has_a_step_a_tenth_coloured_in_turn_and_a_part_for_the_rest() {
        let mut assessment = assessment([0; 3]);
        assert_eq!(assessment.colours[0], [2, 0, 0]);
        assert_eq!(assessment.colours[9], [29, 0, 0]);
        // Without the frame, to see the steps under it.
        assessment.font.rects.truncate(BAR_FRAME);
        let mut picture = Picture::new((320, 240));
        assessment.bar(&mut picture, 25, [0, 100]);
        let red = |x: i32| picture.pixels[((110 * 320 + x) * 4) as usize];
        // From 5: 18 of the first colour, 18 of the second, then 8 of the third's 17 for the 5% left.
        assert_eq!(
            [
                red(4),
                red(5),
                red(22),
                red(23),
                red(40),
                red(41),
                red(48),
                red(49)
            ],
            [0, 2, 2, 5, 5, 8, 8, 0]
        );
        // Nothing under the steps' height.
        assert_eq!(picture.pixels[((134 * 320 + 5) * 4) as usize], 0);
        assert_eq!(picture.pixels[((133 * 320 + 5) * 4) as usize], 2);
    }

    #[test]
    fn the_frame_goes_over_the_bar() {
        let assessment = assessment([0; 3]);
        let mut picture = Picture::new((320, 240));
        assessment.bar(&mut picture, 100, [0, 100]);
        // This font's frame is all white, 8 by 16.
        assert_eq!(picture.pixels[((110 * 320 + 5) * 4) as usize], 255);
        assert_eq!(picture.pixels[((110 * 320 + 8) * 4) as usize], 2);
    }

    #[test]
    fn bonus_missions_and_some_others_have_no_assessment() {
        assert!(shown_after(0));
        assert!(!shown_after(2));
        assert!(!shown_after(23));
        assert!(shown_after(22));
    }
}
