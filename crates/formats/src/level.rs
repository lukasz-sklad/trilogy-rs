//! Levels (`SECTnn/LnnnLEV.MAP`): a FORM of kind `0000` holding the map (`MAP0`) and further numbered chunks
//! (`D000`..., `L000`...). The map's textures are in the same folder, in `nnnGFX.BIN`.
//!
//! The map (`MAP0`, little-endian) starts with a 36-byte header: the counts of vertices, faces, and the grid's
//! width and depth in cells (16-bit each), then the player's start cell (x, z; 16-bit each) and the counts of the
//! tables after the grid. Then come the vertices (x, y, z and a zero, 16-bit signed each; y points up), the faces
//! (four 32-bit vertex numbers, the fourth -1 on a triangle, a 16-bit texture number, flags and light, 20 bytes
//! in all; the last face is all -1), and the grid: 16 bytes a cell, row by row along x. Cell `(x, z)` spans
//! `CELL_SIZE` world units centred on `x * 512 - width * 256 + 256` (z likewise). The tables after the grid
//! follow one another, each a count of fixed-size records ([`Map::objects`], [`Map::doors`], [`Map::lifts`],
//! [`Map::actions`], [`Map::commands`], [`Map::lights`], [`Map::animations`]; the others are kept as bytes). A
//! door's model is chunk `Dnnn` of the level file, a lift's `Lnnn`, both read by [`parse_model`].
//!
//! What happens in a level is told by its actions: a cell names one that runs when the player walks into it
//! ([`Cell::action`]), and a switch on a wall (an object, [`MapObject`]) is turned on by one. An action runs a
//! chain of commands, each changing a door, a lift, a light, an animated texture or an object.

use std::ops::Range;

use crate::iff::{self, Chunk};
use crate::{Error, Result, u16le, u32le};

/// A cell's side in world units.
pub const CELL_SIZE: i32 = 512;
const HEADER: usize = 36;
const VERTEX: usize = 8;
const FACE: usize = 20;
const CELL: usize = 16;

#[derive(Debug, Clone)]
pub struct LevelFile<'a> {
    pub map: &'a [u8],
    /// The other chunks, in file order.
    pub extra: Vec<Chunk<'a>>,
}

impl<'a> LevelFile<'a> {
    /// The model of door number `model` ([`Door::model`]): chunk `Dnnn`, if the level has it.
    pub fn door_model(&self, model: u8) -> Option<&'a [u8]> {
        self.chunk(&format!("D{model:03}"))
    }

    /// The model of lift number `model` ([`Lift::model`]): chunk `Lnnn`, if the level has it.
    pub fn lift_model(&self, model: u8) -> Option<&'a [u8]> {
        self.chunk(&format!("L{model:03}"))
    }

    fn chunk(&self, id: &str) -> Option<&'a [u8]> {
        self.extra
            .iter()
            .find(|c| c.id == id.as_bytes())
            .map(|c| c.data)
    }
}

pub fn parse(data: &[u8]) -> Result<LevelFile<'_>> {
    let form = iff::parse(data)?;
    if &form.kind != b"0000" {
        return Err(Error::new(format!(
            "FORM kind {} is not a level",
            iff::fourcc(&form.kind)
        )));
    }
    let mut maps = form.chunks.iter().filter(|c| &c.id == b"MAP0");
    let map = maps.next().ok_or_else(|| Error::new("no MAP0 chunk"))?.data;
    if maps.next().is_some() {
        return Err(Error::new("more than one MAP0 chunk"));
    }
    let extra = form
        .chunks
        .iter()
        .filter(|c| &c.id != b"MAP0")
        .copied()
        .collect();
    Ok(LevelFile { map, extra })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vertex {
    pub x: i16,
    pub y: i16,
    pub z: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Face {
    /// Vertex numbers as stored: -1 for the missing fourth corner of a triangle.
    pub vertices: [i32; 4],
    /// The texture's number among the rectangles of the level's texture file, in page order.
    pub texture: u16,
    /// How the face is drawn: 2 mirrors the texture; animated and see-through faces have their own values.
    pub flags: u8,
    pub light: u8,
}

impl Face {
    /// The face's corners as vertex numbers below `vertex_count`: three or four of them, or `None` for a face
    /// that does not name a triangle or a quad of the vertices (the map's or a model's).
    pub fn corners(&self, vertex_count: usize) -> Option<([usize; 4], usize)> {
        let count = if self.vertices[3] == -1 { 3 } else { 4 };
        let mut corners = [0usize; 4];
        for (corner, &vertex) in corners.iter_mut().zip(&self.vertices[..count]) {
            *corner = usize::try_from(vertex).ok().filter(|&v| v < vertex_count)?;
        }
        Some((corners, count))
    }

    pub fn see_through(&self) -> bool {
        matches!(self.flags, 12 | 13 | 14 | 30 | 32 | 34)
    }

    /// The texture number picks an entry of an animation, not a rectangle.
    pub fn animated(&self) -> bool {
        matches!(self.flags, 8 | 10 | 26 | 28 | 30 | 32)
    }
}

/// One cell of the grid, as its 16 bytes: those known are read by the methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell(pub [u8; 16]);

impl Cell {
    /// The first of the faces that cover the cell from above and below (its floor and ceiling), if any.
    pub fn face(&self) -> Option<u32> {
        u32::try_from(i32::from_le_bytes([
            self.0[0], self.0[1], self.0[2], self.0[3],
        ]))
        .ok()
    }

    /// The secret area the cell is part of, numbered from 1; 0 for none.
    pub fn secret(&self) -> u8 {
        self.0[5]
    }

    /// The floor's height in world units.
    pub fn floor(&self) -> i32 {
        i32::from(self.0[11]) * 32
    }

    /// The ceiling's height in world units. A 0 in the file stands for 48 steps of 32 (1536) above the floor, as
    /// the game fills it in when the level loads (in a byte, so that it wraps past 255 as there).
    pub fn ceiling(&self) -> i32 {
        let steps = match self.0[13] {
            0 => self.0[11].wrapping_add(48),
            steps => steps,
        };
        i32::from(steps) * 32
    }

    /// What the cell is (byte 10): 0 plain floor, 1 and 20 to 24 solid ([`Cell::solid`]), 6 a door, 25 to 28 a
    /// wall cut diagonally (half the cell is solid), 45 to 48 half raised by a step, 49 to 56 ramps
    /// ([`Grid::floor_at`]; 53 to 56 also carry the player along).
    pub fn kind(&self) -> u8 {
        self.0[10]
    }

    /// The action that runs when the player walks into the cell (byte 15): a number in [`Map::actions`], 0 for
    /// none.
    pub fn action(&self) -> u8 {
        self.0[15]
    }

    /// Whether the game counts the cell as solid when the level starts: kinds 1 and 20 to 24. Doors change their
    /// cells' kind as they open and close.
    pub fn solid(&self) -> bool {
        matches!(self.kind(), 1 | 20..=24)
    }

    /// Whether an intact map object (crate, barrel, barrier, prop) occupies this cell and blocks walking.
    pub fn blocked_by_object(&self) -> bool {
        self.0[12] != 0
    }

    /// The map object occupying this cell, by its number in the map's objects table (byte 4, as the game writes it
    /// when it places the object). Meaningful only while [`Cell::blocked_by_object`].
    pub fn object(&self) -> Option<u8> {
        (self.0[4] != 255).then_some(self.0[4])
    }

    /// Marks the cell as occupied by map object `index` of `kind` (bytes 4 and 12), blocking walking and shots.
    pub fn set_object(&mut self, index: u8, kind: u8) {
        self.0[4] = index;
        self.0[12] = kind;
    }

    /// Clears the occupancy mark (byte 12) when the object is destroyed; the object's number stays, as the game
    /// leaves it.
    pub fn clear_object(&mut self) {
        self.0[12] = 0;
    }
}

/// The grid of cells, which says where the floor and ceiling are: what walking goes by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grid {
    pub width: u16,
    pub depth: u16,
    /// `width` × `depth` cells, row by row along x.
    pub cells: Vec<Cell>,
}

impl Grid {
    pub fn cell(&self, x: u16, z: u16) -> Option<&Cell> {
        if x >= self.width || z >= self.depth {
            return None;
        }
        self.cells
            .get(usize::from(z) * usize::from(self.width) + usize::from(x))
    }

    /// The world position of a cell's centre on its floor, (x, y, z): on a half step or a ramp, the floor's height
    /// there ([`Grid::floor_at`]).
    pub fn cell_centre(&self, x: u16, z: u16) -> (i32, i32, i32) {
        let half = CELL_SIZE / 2;
        let (cx, cz) = (
            i32::from(x) * CELL_SIZE - i32::from(self.width) * half + half,
            i32::from(z) * CELL_SIZE - i32::from(self.depth) * half + half,
        );
        let floor = self
            .floor_at(cx, cz)
            .or_else(|| self.cell(x, z).map(Cell::floor))
            .unwrap_or(0);
        (cx, floor, cz)
    }

    /// A world position counted from the grid's corner, in 64 bits so that no position overflows.
    fn corner_offset(&self, x: i32, z: i32) -> (i64, i64) {
        let half = i64::from(CELL_SIZE / 2);
        (
            i64::from(x) + i64::from(self.width) * half,
            i64::from(z) + i64::from(self.depth) * half,
        )
    }

    /// Which cell, (x, z), is under a world position.
    pub fn locate(&self, x: i32, z: i32) -> Option<(u16, u16)> {
        let (gx, gz) = self.corner_offset(x, z);
        let size = i64::from(CELL_SIZE);
        let column = u16::try_from(gx.div_euclid(size)).ok()?;
        let row = u16::try_from(gz.div_euclid(size)).ok()?;
        (column < self.width && row < self.depth).then_some((column, row))
    }

    /// The cell under a world position, and the position inside it (0 to 511 along x and z).
    pub fn cell_at(&self, x: i32, z: i32) -> Option<(&Cell, i32, i32)> {
        let (column, row) = self.locate(x, z)?;
        let (gx, gz) = self.corner_offset(x, z);
        let size = i64::from(CELL_SIZE);
        // Below CELL_SIZE, so it fits.
        Some((
            self.cell(column, row)?,
            gx.rem_euclid(size) as i32,
            gz.rem_euclid(size) as i32,
        ))
    }

    /// A cell to change, as a door does when it opens and closes.
    pub fn cell_mut(&mut self, x: u16, z: u16) -> Option<&mut Cell> {
        if x >= self.width || z >= self.depth {
            return None;
        }
        self.cells
            .get_mut(usize::from(z) * usize::from(self.width) + usize::from(x))
    }

    /// Clears stale file object-block bytes across the grid before runtime prop placement.
    pub fn clear_object_blocks(&mut self) {
        for cell in &mut self.cells {
            cell.0[12] = 0;
        }
    }

    /// The floor's height at a world position: the cell's floor, a step higher on the raised half of a half
    /// step, along the slope on a ramp. `None` outside the grid.
    pub fn floor_at(&self, x: i32, z: i32) -> Option<i32> {
        let (cell, lx, lz) = self.cell_at(x, z)?;
        let half = CELL_SIZE / 2;
        let rise = match cell.kind() {
            // Half steps: one half of the cell is 128 higher.
            45 if lz > half => 128,
            46 if lx <= half => 128,
            47 if lx > half => 128,
            48 if lz <= half => 128,
            // Ramps, 128 across the cell: up along +z, down along +x, up along +x, down along +z.
            49 | 53 => lz / 4,
            50 | 54 => (CELL_SIZE - lx) / 4 - 128,
            51 | 55 => lx / 4,
            52 | 56 => (CELL_SIZE - lz) / 4 - 128,
            _ => 0,
        };
        Some(cell.floor() + rise)
    }
}

#[derive(Debug, Clone)]
pub struct Map<'a> {
    pub grid: Grid,
    /// The player's start cell, (x, z).
    pub start: (u16, u16),
    pub vertices: Vec<Vertex>,
    /// The faces, without the all -1 one that ends them.
    pub faces: Vec<Face>,
    /// The header's remaining bytes (12 to 36): counts of the tables after the grid.
    pub counts: [u8; 24],
    /// The tables after the grid, not decoded yet.
    pub tables: &'a [u8],
}

/// One record of the doors table, 8 bytes. Byte 5 is filled in by the game with the floor of the door's cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Door {
    /// The cell the door is placed from, (x, z). It closes that cell, the one before it and the two after it along
    /// its line ([`Door::cells`]).
    pub cell: (u8, u8),
    /// 64: open when the level starts.
    pub flags: u8,
    /// How long the door stays open, in fours of the game's ticks (30 a second; 90 ticks at least); 0: it stays
    /// open once opened.
    pub hold: u8,
    /// Switch presses the door needs before it opens; 0: none.
    pub lock: u8,
    /// Which way the door faces, in eighths of a turn: 0, 2, 4 or 6.
    pub rotation: u8,
    /// Its model: chunk `Dnnn` of the level file ([`LevelFile::door_model`]).
    pub model: u8,
}

impl Door {
    pub fn starts_open(&self) -> bool {
        self.flags & 64 != 0
    }

    /// Whether the door's cells run along z (it is walked through along x).
    pub fn along_z(&self) -> bool {
        self.rotation & 2 != 0
    }

    /// The four cells the door closes, (x, z), those outside the grid left out.
    pub fn cells(&self, grid: &Grid) -> Vec<(u16, u16)> {
        let (x, z) = (i32::from(self.cell.0), i32::from(self.cell.1));
        (-1..=2)
            .map(|o| {
                if self.along_z() {
                    (x, z + o)
                } else {
                    (x + o, z)
                }
            })
            .filter_map(|(x, z)| Some((u16::try_from(x).ok()?, u16::try_from(z).ok()?)))
            .filter(|&(x, z)| x < grid.width && z < grid.depth)
            .collect()
    }

    /// The door's middle in the world, (x, z): on the line between its cell and the next one along it.
    pub fn centre(&self, grid: &Grid) -> (i32, i32) {
        let (x, _, z) = grid.cell_centre(u16::from(self.cell.0), u16::from(self.cell.1));
        let half = CELL_SIZE / 2;
        if self.along_z() {
            (x, z + half)
        } else {
            (x + half, z)
        }
    }
}

/// A lift (16 bytes): a rectangle of cells whose floor goes between two heights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lift {
    /// The rectangle's first cell, (x, z), and its size in cells along x and z.
    pub cell: (u8, u8),
    pub size: (u8, u8),
    /// How far the top is above the bottom, in steps of 32. The bottom is the floor of the first cell.
    pub rise: u8,
    /// 1: up when the level starts; 16: twice as fast.
    pub flags: u8,
    /// Not 0: it goes back after `hold` from either end; 0: only when it is away from where it started.
    pub returns: u8,
    /// Game ticks (30 a second) it waits before it goes back; 0: it stays.
    pub hold: u8,
    /// Switch presses it needs before it moves.
    pub switches: u8,
    /// Switch presses it has when the level starts.
    pub pressed: u8,
    /// Its model: chunk `Lnnn` of the level file ([`LevelFile::lift_model`]). Some lifts have none.
    pub model: u8,
}

impl Lift {
    pub fn starts_up(&self) -> bool {
        self.flags & 1 != 0
    }

    pub fn fast(&self) -> bool {
        self.flags & 16 != 0
    }

    /// Whether its whole rectangle is inside the grid.
    fn fits(&self, grid: &Grid) -> bool {
        let (x, z) = (u16::from(self.cell.0), u16::from(self.cell.1));
        let (width, depth) = (u16::from(self.size.0), u16::from(self.size.1));
        x < grid.width && z < grid.depth && x + width <= grid.width && z + depth <= grid.depth
    }

    /// The cells of its rectangle, (x, z); `None` when the rectangle is not inside the grid.
    pub fn cells(&self, grid: &Grid) -> Option<Vec<(u16, u16)>> {
        if !self.fits(grid) {
            return None;
        }
        let (x, z) = (u16::from(self.cell.0), u16::from(self.cell.1));
        let (width, depth) = (u16::from(self.size.0), u16::from(self.size.1));
        Some(
            (z..z + depth)
                .flat_map(|cz| (x..x + width).map(move |cx| (cx, cz)))
                .collect(),
        )
    }

    /// Its bottom and top floors in steps of 32, as the cells keep them (a byte: the top wraps as the game's does);
    /// `None` when the rectangle is not inside the grid.
    pub fn floors(&self, grid: &Grid) -> Option<(u8, u8)> {
        if !self.fits(grid) {
            return None;
        }
        let bottom = grid.cell(u16::from(self.cell.0), u16::from(self.cell.1))?.0[11];
        Some((bottom, bottom.wrapping_add(self.rise)))
    }
}

/// One light (28 bytes). A face names its light by the low 7 bits of its light byte. Colours are RGB as the
/// PlayStation shades a texture: 128 leaves it as it is, 255 nearly doubles it, 0 makes it black.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Light(pub [u8; 28]);

impl Light {
    /// Colour `n` of four (bytes 0, 4, 8 and 12): 0 when the light is off, 1 when it is on; in mode 4 each corner
    /// of a face takes one.
    pub fn colour(&self, n: usize) -> [u8; 3] {
        let at = (n & 3) * 4;
        [self.0[at], self.0[at + 1], self.0[at + 2]]
    }

    /// 0: steady; 1: comes on, then goes off and on again `repeats` times; 2: blinks at random; 3: on and off for
    /// set times; 4: a colour for each corner; 5: blinks at random, faster.
    pub fn mode(&self) -> u8 {
        self.0[24]
    }

    pub fn on(&self) -> bool {
        self.0[25] != 0
    }

    fn word(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.0[at], self.0[at + 1]])
    }

    /// Game ticks (30 a second) before it changes next.
    pub fn timer(&self) -> u16 {
        self.word(16)
    }

    /// Mode 1: how many more times it goes off.
    pub fn repeats(&self) -> u16 {
        self.word(18)
    }

    /// Ticks it stays on (modes 1 and 3), and off.
    pub fn on_ticks(&self) -> u16 {
        self.word(20)
    }

    pub fn off_ticks(&self) -> u16 {
        self.word(22)
    }

    /// Whether it waits on switches (presses so far, byte 26, are not those it needs, byte 27): then it keeps its
    /// starting state.
    pub fn waiting(&self) -> bool {
        self.0[26] != self.0[27]
    }
}

/// An animated texture's slot: a face with an animated flag ([`Face::animated`]) names a slot by its texture
/// number, and shows the frame the slot's script has reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationSlot {
    /// Which script, in the order the scripts come; `None` (65535 in the file): none.
    pub script: Option<u16>,
    /// The script runs once switches have brought `progress` up to `required`.
    pub progress: u8,
    pub required: u8,
}

/// A step of an animation script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Show this texture (a number as a face's).
    Frame(u16),
    /// Go back to the script's first step.
    Restart,
    /// Show each frame from here on for this many game ticks (30 a second).
    Ticks(u8),
    /// The same, for a number of ticks drawn at random from 1 to this.
    RandomTicks(u8),
    /// The animation ends on the frame it shows.
    Stop,
    /// A command not known.
    Unknown(u16),
}

impl Step {
    /// A step from its 16-bit value: a frame, or with the top bit set a command.
    pub fn from_value(value: u16) -> Self {
        if value & 0x8000 == 0 {
            return Step::Frame(value);
        }
        match value & 0x7fff {
            1 => Step::Restart,
            2 => Step::Ticks(1),
            3 => Step::Ticks(2),
            4 => Step::Ticks(3),
            5 => Step::Ticks(4),
            6 => Step::Ticks(16),
            7 => Step::RandomTicks(4),
            8 => Step::RandomTicks(8),
            9 => Step::RandomTicks(16),
            10 => Step::RandomTicks(32),
            11 => Step::Stop,
            other => Step::Unknown(other),
        }
    }
}

/// A level's animated textures: its slots and the scripts they run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Animations {
    pub slots: Vec<AnimationSlot>,
    pub scripts: Vec<Vec<Step>>,
}

impl Animations {
    /// Every frame slot `slot` can show: the frames of its script, in order. None for a slot that is not there or
    /// names no script there is.
    pub fn frames(&self, slot: usize) -> impl Iterator<Item = u16> + '_ {
        self.slots
            .get(slot)
            .and_then(|slot| slot.script)
            .and_then(|script| self.scripts.get(usize::from(script)))
            .into_iter()
            .flatten()
            .filter_map(|step| match step {
                Step::Frame(frame) => Some(*frame),
                _ => None,
            })
    }
}

/// An object placed on the map (16 bytes): a crate, a barrel, a locker, a switch on a wall... The game knows it by
/// its kind; those that switch are [`MapObject::switch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapObject {
    /// The cell it stands in, (x, z).
    pub cell: (u8, u8),
    pub kind: u8,
    /// Which way it faces, in eighths of a turn, as a door does (byte 14).
    pub rotation: u8,
    /// All its bytes, those not known too.
    pub bytes: [u8; 16],
}

impl MapObject {
    /// Whether it is a switch the player turns on (an action's command does it): a panel on a wall, kinds 22, 24,
    /// 26 and 27 (22 and 26 take a battery), or a pod, kind 32.
    pub fn switch(&self) -> bool {
        matches!(self.kind, 22 | 24 | 26 | 27 | 32)
    }

    /// Whether it takes a battery to turn on.
    pub fn takes_a_battery(&self) -> bool {
        matches!(self.kind, 22 | 26)
    }

    /// Record flags (byte 3); bit 1 (`2`) indicates `drop1` spawns a waiting enemy rather than a pickup.
    pub fn flags(&self) -> u8 {
        self.bytes[3]
    }

    /// Whether destroying this object spawns a waiting enemy (`drop1`) instead of dropping a pickup.
    pub fn spawns_enemy(&self) -> bool {
        self.bytes[3] & 2 != 0
    }

    /// Base hit-point factor (byte 4).
    pub fn health_base(&self) -> u8 {
        self.bytes[4]
    }

    /// Primary drop index (byte 6), or `None` when 255.
    pub fn drop1(&self) -> Option<usize> {
        (self.bytes[6] != 255).then_some(usize::from(self.bytes[6]))
    }

    /// Secondary pickup drop index (byte 7), or `None` when 255.
    pub fn drop2(&self) -> Option<usize> {
        (self.bytes[7] != 255).then_some(usize::from(self.bytes[7]))
    }

    /// Cell footprint `(width, depth)` for multi-cell barriers (`21`, `28`, `29`), at least `(1, 1)`.
    pub fn footprint(&self) -> (u8, u8) {
        (self.bytes[8].max(1), self.bytes[9].max(1))
    }

    /// Range of level map faces belonging to this object (bytes 10..14).
    pub fn faces(&self) -> Range<usize> {
        let first = usize::from(u16::from_le_bytes([self.bytes[10], self.bytes[11]]));
        let count = usize::from(u16::from_le_bytes([self.bytes[12], self.bytes[13]]));
        first..first.saturating_add(count)
    }

    /// Whether this object is a destructible target (crate, canister, barrel, barrier, screen, grate).
    pub fn destructible(&self) -> bool {
        matches!(self.kind, 20 | 21 | 23 | 25 | 28 | 29)
    }

    /// Whether this object is built from level map faces rather than an `OBJ3D.BND` model.
    pub fn barrier(&self) -> bool {
        matches!(self.kind, 21 | 28 | 29)
    }

    /// Whether this object is a decorative 3D prop (`33..=37`), which no mission counts; the game can still wreck
    /// them, as it does any object standing in a cell.
    pub fn decorative(&self) -> bool {
        matches!(self.kind, 33..=37)
    }
}

/// Something to pick up (8 bytes): a weapon, ammunition, a battery, a medikit... Those with [`Pickup::needs`] 0 lie
/// in the level from its start; the others come out once the commands that name them (or a crate broken open, or an
/// enemy killed) have counted that many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pickup {
    /// The cell it lies in the middle of, (x, z).
    pub cell: (u8, u8),
    /// What it is (byte 2): 0 to 4 the weapons, then ammunition and the rest ([`Pickup::kind`] numbers them).
    pub kind: u8,
    /// How much of it: rounds, fuel, health or armour (byte 3).
    pub amount: u8,
    /// A second amount: the spare clips that come with a weapon or with its ammunition (byte 4).
    pub reserve: u8,
    /// How many counts bring it out (byte 6); 0: it is there from the start.
    pub needs: u8,
    /// All its bytes, those not known too.
    pub bytes: [u8; 8],
}

/// An enemy (20 bytes), or a vent of steam or flame, which the enemies' code runs too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enemy {
    /// What it is (byte 0): 1 to 14 the enemies, 16 to 19 the vents.
    pub kind: u8,
    /// All its bytes, those not known yet too.
    pub bytes: [u8; 20],
}

impl Enemy {
    /// Grid cell `(x, z)` where this enemy is placed.
    pub fn cell(&self) -> (u8, u8) {
        (self.bytes[1], self.bytes[2])
    }

    /// Initial octant facing (`0..8`, 512 angle units per step).
    pub fn facing(&self) -> u8 {
        self.bytes[4]
    }

    /// Base health factor from the map record.
    pub fn health_base(&self) -> u8 {
        self.bytes[5]
    }

    /// Spawn count already accumulated when the level starts.
    pub fn counted(&self) -> u8 {
        self.bytes[7]
    }

    /// Total spawn counts required to activate this enemy (`counted == needs` spawns immediately).
    pub fn needs(&self) -> u8 {
        self.bytes[8]
    }

    /// Horizontal detection distance in world units.
    pub fn detect_range(&self) -> u16 {
        u16::from_le_bytes([self.bytes[12], self.bytes[13]])
    }

    /// Walking step speed parameter from the map record.
    pub fn speed(&self) -> u16 {
        u16::from_le_bytes([self.bytes[14], self.bytes[15]])
    }

    /// Preferred engagement / attack range in world units.
    pub fn attack_range(&self) -> u16 {
        u16::from_le_bytes([self.bytes[18], self.bytes[19]])
    }

    /// Whether this record is a steam or flame vent (`16..=19`).
    pub fn is_vent(&self) -> bool {
        matches!(self.kind, 16..=19)
    }

    /// Pickup record dropped on death (byte 6), `None` for eggs (`1`), Queen (`7`), vents, or `255`.
    pub fn drop_pickup(&self) -> Option<usize> {
        (!matches!(self.kind, 1 | 7) && (1..=14).contains(&self.kind) && self.bytes[6] != 255)
            .then_some(usize::from(self.bytes[6]))
    }

    /// Signed vertical placement offset in 32-unit steps for vents (`16..=19`, byte 6).
    pub fn vent_offset(&self) -> i8 {
        self.bytes[6] as i8
    }

    /// Vent nozzle orientation octant (`0..8`, byte 4).
    pub fn vent_facing(&self) -> u8 {
        self.bytes[4]
    }
}

/// Who runs an action ([`Action::by`]): the player, walking into a cell that names it or using a switch.
pub const BY_PLAYER: u8 = 1;
/// A shot flying into a cell that names it.
pub const BY_SHOT: u8 = 2;

/// An action (4 bytes): a chain of commands. Action 0 is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Action {
    /// Who may run it: [`BY_PLAYER`], [`BY_SHOT`], both, or none (an unused record).
    pub by: u8,
    /// Its first command, in [`Map::commands`]; 255: none.
    pub first: u8,
    /// How many times it runs; 255: every time.
    pub runs: u8,
}

/// A command (4 bytes): what it does to what, and the command after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    /// What it does ([`Command::op`] lists them).
    pub op: u8,
    /// The command after it; 255: the chain ends.
    pub next: u8,
    /// By how much: switch presses it adds.
    pub delta: u8,
    /// To which: a door, lift, light, animation slot or object, by its number in its table.
    pub target: u8,
}

impl Command {
    /// Adds `delta` presses to light `target`.
    pub const LIGHT: u8 = 0;
    /// Adds `delta` presses to door `target`'s lock; it opens once it has all it needs.
    pub const UNLOCK_DOOR: u8 = 1;
    /// Brings a pickup out.
    pub const PICKUP: u8 = 2;
    /// Brings an enemy out.
    pub const ENEMY: u8 = 3;
    /// Turns object `target` on (a switch: only when the player uses it).
    pub const SWITCH: u8 = 4;
    /// Adds the last press a lift needs.
    pub const LAST_LIFT_PRESS: u8 = 5;
    /// Adds the last press a door needs (only when the player uses it).
    pub const OPEN_DOOR: u8 = 6;
    /// Adds `delta` presses to lift `target`; it moves once it has all it needs.
    pub const LIFT: u8 = 7;
    /// Ends the level.
    pub const EXIT: u8 = 8;
    /// Adds `delta` presses to animation slot `target`.
    pub const ANIMATION: u8 = 9;
    /// Does nothing.
    pub const NOTHING: u8 = 255;
}

/// Where the tables after the grid that are read are, as byte ranges of [`Map::tables`].
struct Layout {
    enemies: Range<usize>,
    pickups: Range<usize>,
    objects: Range<usize>,
    doors: Range<usize>,
    lifts: Range<usize>,
    actions: Range<usize>,
    commands: Range<usize>,
    lights: Range<usize>,
    slots: Range<usize>,
    steps: Range<usize>,
}

impl Map<'_> {
    /// A count from the header: the byte at `at` (counted from the header's start), or the 16-bit number there.
    fn count(&self, at: usize, wide: bool) -> usize {
        let i = at - 12;
        if wide {
            usize::from(u16::from_le_bytes([self.counts[i], self.counts[i + 1]]))
        } else {
            usize::from(self.counts[i])
        }
    }

    /// The tables after the grid follow one another, in this order: the enemies' paths (8 bytes a record, not read
    /// yet), the enemies (20), the pickups (8), the objects (16), the doors (8), the lifts (16), the actions (4), the
    /// commands (4), the lights (28), the animation slots (4) and the animation steps (4). The header counts the
    /// records of each.
    fn layout(&self) -> Layout {
        // (header byte of the count, whether it is 16-bit, record size)
        let order = [
            (12, false, 8),
            (14, true, 20),
            (16, true, 8),
            (18, true, 16),
            (20, true, 8),
            (22, true, 16),
            (28, false, 4),
            (29, false, 4),
            (13, false, 28),
            (26, true, 4),
            (30, true, 4),
        ];
        let mut at = 0;
        let ranges: Vec<Range<usize>> = order
            .iter()
            .map(|&(count, wide, size)| {
                let start = at;
                at += self.count(count, wide) * size;
                start..at
            })
            .collect();
        Layout {
            enemies: ranges[1].clone(),
            pickups: ranges[2].clone(),
            objects: ranges[3].clone(),
            doors: ranges[4].clone(),
            lifts: ranges[5].clone(),
            actions: ranges[6].clone(),
            commands: ranges[7].clone(),
            lights: ranges[8].clone(),
            slots: ranges[9].clone(),
            steps: ranges[10].clone(),
        }
    }

    /// The bytes of one table, `size` bytes a record.
    fn table(&self, name: &str, range: Range<usize>, size: usize) -> Result<&[u8]> {
        self.tables.get(range.clone()).ok_or_else(|| {
            Error::new(format!(
                "{} {name} from byte {} of the tables after the grid need {} bytes, there are {}",
                range.len() / size,
                range.start,
                range.end,
                self.tables.len()
            ))
        })
    }

    /// The enemies table.
    pub fn enemies(&self) -> Result<Vec<Enemy>> {
        let records = self.table("enemies", self.layout().enemies, 20)?;
        Ok(records
            .as_chunks::<20>()
            .0
            .iter()
            .map(|r| Enemy {
                kind: r[0],
                bytes: *r,
            })
            .collect())
    }

    /// The pickups table.
    pub fn pickups(&self) -> Result<Vec<Pickup>> {
        let records = self.table("pickups", self.layout().pickups, 8)?;
        Ok(records
            .as_chunks::<8>()
            .0
            .iter()
            .map(|r| Pickup {
                cell: (r[0], r[1]),
                kind: r[2],
                amount: r[3],
                reserve: r[4],
                needs: r[6],
                bytes: *r,
            })
            .collect())
    }

    /// The objects table.
    pub fn objects(&self) -> Result<Vec<MapObject>> {
        let records = self.table("objects", self.layout().objects, 16)?;
        Ok(records
            .as_chunks::<16>()
            .0
            .iter()
            .map(|r| MapObject {
                cell: (r[0], r[1]),
                kind: r[2],
                rotation: r[14],
                bytes: *r,
            })
            .collect())
    }

    /// The actions table.
    pub fn actions(&self) -> Result<Vec<Action>> {
        let records = self.table("actions", self.layout().actions, 4)?;
        Ok(records
            .as_chunks::<4>()
            .0
            .iter()
            .map(|r| Action {
                by: r[0],
                first: r[1],
                runs: r[2],
            })
            .collect())
    }

    /// The commands table.
    pub fn commands(&self) -> Result<Vec<Command>> {
        let records = self.table("commands", self.layout().commands, 4)?;
        Ok(records
            .as_chunks::<4>()
            .0
            .iter()
            .map(|r| Command {
                op: r[0],
                next: r[1],
                delta: r[2],
                target: r[3],
            })
            .collect())
    }

    /// The lifts table.
    pub fn lifts(&self) -> Result<Vec<Lift>> {
        let records = self.table("lifts", self.layout().lifts, 16)?;
        Ok(records
            .as_chunks::<16>()
            .0
            .iter()
            .map(|r| Lift {
                cell: (r[0], r[1]),
                size: (r[2], r[3]),
                rise: r[5],
                flags: r[7],
                returns: r[8],
                hold: r[9],
                switches: r[10],
                pressed: r[11],
                model: r[12],
            })
            .collect())
    }

    /// The lights table.
    pub fn lights(&self) -> Result<Vec<Light>> {
        let records = self.table("lights", self.layout().lights, 28)?;
        Ok(records
            .as_chunks::<28>()
            .0
            .iter()
            .map(|r| Light(*r))
            .collect())
    }

    /// The animated textures: the slots (4 bytes each: script, progress, required) and the steps of all scripts
    /// (4 bytes each: a script number, then a step's value). The steps of one script come together; scripts are
    /// numbered in the order they come.
    pub fn animations(&self) -> Result<Animations> {
        let layout = self.layout();
        let slots = self
            .table("animation slots", layout.slots, 4)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|s| AnimationSlot {
                script: Some(u16::from_le_bytes([s[0], s[1]])).filter(|&n| n != u16::MAX),
                progress: s[2],
                required: s[3],
            })
            .collect();
        let mut scripts: Vec<Vec<Step>> = Vec::new();
        let mut current = None;
        for step in self
            .table("animation steps", layout.steps, 4)?
            .as_chunks::<4>()
            .0
        {
            let script = u16::from_le_bytes([step[0], step[1]]);
            if current != Some(script) {
                scripts.push(Vec::new());
                current = Some(script);
            }
            if let Some(last) = scripts.last_mut() {
                last.push(Step::from_value(u16::from_le_bytes([step[2], step[3]])));
            }
        }
        Ok(Animations { slots, scripts })
    }

    /// The doors table.
    pub fn doors(&self) -> Result<Vec<Door>> {
        let records = self.table("doors", self.layout().doors, 8)?;
        Ok(records
            .as_chunks::<8>()
            .0
            .iter()
            .map(|r| Door {
                cell: (r[0], r[1]),
                flags: r[2],
                hold: r[3],
                lock: r[4],
                rotation: r[6],
                model: r[7],
            })
            .collect())
    }
}

/// A model (`OBJ1`), such as a door: faces as in the map, then vertices, in its own coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub vertices: Vec<Vertex>,
    pub faces: Vec<Face>,
}

/// Reads a model: `OBJ1`, 8 bytes not read, the face count and the vertex count (32-bit each), the faces (20 bytes
/// each, as in the map, with the top bit of flags and light left out), then the vertices (8 bytes each).
pub fn parse_model(data: &[u8]) -> Result<Model> {
    if data.get(..4) != Some(b"OBJ1") {
        return Err(Error::new("not an OBJ1 model"));
    }
    let face_count = u32le(data, 12)? as usize;
    let vertex_count = u32le(data, 16)? as usize;
    let needed = 20 + face_count as u64 * FACE as u64 + vertex_count as u64 * VERTEX as u64;
    if needed != data.len() as u64 {
        return Err(Error::new(format!(
            "{face_count} faces and {vertex_count} vertices need {needed} bytes, the model has {}",
            data.len()
        )));
    }
    let faces_at = 20;
    let vertices_at = faces_at + face_count * FACE;
    let faces = data[faces_at..vertices_at]
        .as_chunks::<FACE>()
        .0
        .iter()
        .map(|f| {
            let corner =
                |c: usize| i32::from_le_bytes([f[c * 4], f[c * 4 + 1], f[c * 4 + 2], f[c * 4 + 3]]);
            Face {
                vertices: [corner(0), corner(1), corner(2), corner(3)],
                texture: u16::from_le_bytes([f[16], f[17]]),
                flags: f[18] & 127,
                light: f[19] & 127,
            }
        })
        .collect();
    let vertices = data[vertices_at..]
        .as_chunks::<VERTEX>()
        .0
        .iter()
        .map(|v| Vertex {
            x: i16::from_le_bytes([v[0], v[1]]),
            y: i16::from_le_bytes([v[2], v[3]]),
            z: i16::from_le_bytes([v[4], v[5]]),
        })
        .collect();
    Ok(Model { vertices, faces })
}

/// Reads a `MAP0` chunk. Faces are checked when used ([`Face::corners`]): one damaged face does not lose the level.
pub fn parse_map(map: &[u8]) -> Result<Map<'_>> {
    if map.len() < HEADER {
        return Err(Error::new(format!(
            "{} bytes, shorter than the {HEADER}-byte header",
            map.len()
        )));
    }
    let word = |at| u16le(map, at).map(usize::from);
    let (vertex_count, face_count) = (word(0)?, word(2)?);
    let (width, depth) = (u16le(map, 4)?, u16le(map, 6)?);
    // In 64 bits: a 65535 × 65535 grid does not fit a 32-bit size.
    let needed = HEADER as u64
        + vertex_count as u64 * VERTEX as u64
        + face_count as u64 * FACE as u64
        + u64::from(width) * u64::from(depth) * CELL as u64;
    if needed > map.len() as u64 {
        return Err(Error::new(format!(
            "{vertex_count} vertices, {face_count} faces and {width}×{depth} cells need {needed} bytes, the map has {}",
            map.len()
        )));
    }
    let vertices_at = HEADER;
    let faces_at = vertices_at + vertex_count * VERTEX;
    let cells_at = faces_at + face_count * FACE;
    let tables_at = needed as usize; // no more than the map's length
    let signed = |at: usize| u16le(map, at).map(|v| v as i16);
    let vertices = (0..vertex_count)
        .map(|i| {
            let at = vertices_at + i * VERTEX;
            Ok(Vertex {
                x: signed(at)?,
                y: signed(at + 2)?,
                z: signed(at + 4)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut faces = (0..face_count)
        .map(|i| {
            let at = faces_at + i * FACE;
            let corner = |c: usize| u32le(map, at + c * 4).map(|v| v as i32);
            Ok(Face {
                vertices: [corner(0)?, corner(1)?, corner(2)?, corner(3)?],
                texture: u16le(map, at + 16)?,
                flags: map[at + 18],
                light: map[at + 19],
            })
        })
        .collect::<Result<Vec<_>>>()?;
    match faces.pop() {
        None => {
            return Err(Error::new(
                "no faces: not even the all -1 face that ends them",
            ));
        }
        Some(last) if last.vertices != [-1; 4] => {
            return Err(Error::new(format!(
                "face {} (byte {}) should be the all -1 face that ends the faces, it names vertices {:?}",
                face_count - 1,
                faces_at + (face_count - 1) * FACE,
                last.vertices
            )));
        }
        Some(_) => {}
    }
    let cells = map[cells_at..tables_at]
        .as_chunks::<CELL>()
        .0
        .iter()
        .map(|c| Cell(*c))
        .collect();
    let start = (u16le(map, 8)?, u16le(map, 10)?);
    if start.0 >= width || start.1 >= depth {
        return Err(Error::new(format!(
            "the start cell {start:?} is outside the {width}×{depth} grid"
        )));
    }
    Ok(Map {
        grid: Grid {
            width,
            depth,
            cells,
        },
        start,
        vertices,
        faces,
        counts: map[12..HEADER].try_into().expect("24 bytes"),
        tables: &map[tables_at..],
    })
}

/// Builds small maps, for tests (here and in other crates).
pub mod build {
    /// Adds a doors table (8-byte records) to a map made by [`map`], which has no other tables.
    pub fn doors(map: &mut Vec<u8>, records: &[[u8; 8]]) {
        tables(map, records, &[], &[], &[], &[]);
    }

    /// Adds the tables that are read to a map made by [`map`], which has none: doors, lifts, lights, animation
    /// slots and animation steps.
    pub fn tables(
        map: &mut Vec<u8>,
        doors: &[[u8; 8]],
        lifts: &[[u8; 16]],
        lights: &[[u8; 28]],
        slots: &[[u8; 4]],
        steps: &[[u8; 4]],
    ) {
        all(
            map,
            &Tables {
                doors,
                lifts,
                lights,
                slots,
                steps,
                ..Tables::default()
            },
        );
    }

    /// The tables that are read, as their records' bytes.
    #[derive(Debug, Default)]
    pub struct Tables<'a> {
        pub enemies: &'a [[u8; 20]],
        pub pickups: &'a [[u8; 8]],
        pub objects: &'a [[u8; 16]],
        pub doors: &'a [[u8; 8]],
        pub lifts: &'a [[u8; 16]],
        pub actions: &'a [[u8; 4]],
        pub commands: &'a [[u8; 4]],
        pub lights: &'a [[u8; 28]],
        pub slots: &'a [[u8; 4]],
        pub steps: &'a [[u8; 4]],
    }

    /// Adds `tables` to a map made by [`map`], which has none.
    pub fn all(map: &mut Vec<u8>, tables: &Tables) {
        let wide = |map: &mut Vec<u8>, at: usize, count: usize| {
            map[at..at + 2].copy_from_slice(&(count as u16).to_le_bytes());
        };
        wide(map, 14, tables.enemies.len());
        wide(map, 16, tables.pickups.len());
        wide(map, 18, tables.objects.len());
        wide(map, 20, tables.doors.len());
        wide(map, 22, tables.lifts.len());
        map[28] = tables.actions.len() as u8;
        map[29] = tables.commands.len() as u8;
        map[13] = tables.lights.len() as u8;
        wide(map, 26, tables.slots.len());
        wide(map, 30, tables.steps.len());
        map.extend(tables.enemies.iter().flatten());
        map.extend(tables.pickups.iter().flatten());
        map.extend(tables.objects.iter().flatten());
        map.extend(tables.doors.iter().flatten());
        map.extend(tables.lifts.iter().flatten());
        map.extend(tables.actions.iter().flatten());
        map.extend(tables.commands.iter().flatten());
        map.extend(tables.lights.iter().flatten());
        map.extend(tables.slots.iter().flatten());
        map.extend(tables.steps.iter().flatten());
    }

    /// An `OBJ1` model.
    pub fn model(vertices: &[[i16; 3]], faces: &[([i32; 4], u16, u8)]) -> Vec<u8> {
        let mut out = b"OBJ1".to_vec();
        out.extend([0; 8]);
        out.extend((faces.len() as u32).to_le_bytes());
        out.extend((vertices.len() as u32).to_le_bytes());
        for (corners, texture, flags) in faces {
            for c in corners {
                out.extend(c.to_le_bytes());
            }
            out.extend(texture.to_le_bytes());
            out.extend([*flags, 0]);
        }
        for v in vertices {
            for c in v {
                out.extend(c.to_le_bytes());
            }
            out.extend([0, 0]);
        }
        out
    }

    /// A `MAP0` with the given vertices and faces (corners, texture, flags; the all -1 face is added), a `width`
    /// × `depth` grid of empty cells and the start cell (0, 0).
    pub fn map(
        vertices: &[[i16; 3]],
        faces: &[([i32; 4], u16, u8)],
        width: u16,
        depth: u16,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        for v in [vertices.len() as u16, faces.len() as u16 + 1, width, depth] {
            out.extend(v.to_le_bytes());
        }
        out.resize(36, 0);
        for v in vertices {
            for c in v {
                out.extend(c.to_le_bytes());
            }
            out.extend([0, 0]);
        }
        for (corners, texture, flags) in faces.iter().chain([&([-1; 4], 0xffff, 0xff)]) {
            for c in corners {
                out.extend(c.to_le_bytes());
            }
            out.extend(texture.to_le_bytes());
            out.extend([*flags, 0]);
        }
        let mut cell = [0u8; 16];
        cell[..4].copy_from_slice(&(-1i32).to_le_bytes());
        for _ in 0..usize::from(width) * usize::from(depth) {
            out.extend(cell);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_enemies_pickups_objects_actions_and_commands_between_the_other_tables() {
        let mut data = build::map(&[], &[], 2, 1);
        let mut switch = [0u8; 16];
        switch[..3].copy_from_slice(&[1, 0, 24]);
        switch[14] = 6;
        let mut crate_ = [0u8; 16];
        crate_[2] = 25;
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[[5; 20]],
                pickups: &[[1, 0, 7, 1, 1, 0, 0, 0], [0, 0, 20, 25, 1, 0, 2, 15]],
                objects: &[switch, crate_],
                doors: &[[1, 0, 0, 0, 2, 0, 2, 0]],
                actions: &[[0, 255, 255, 0], [1, 0, 1, 0]],
                commands: &[[4, 1, 1, 0], [1, 255, 1, 0]],
                lights: &[[0; 28]],
                ..build::Tables::default()
            },
        );
        // The second cell runs action 1.
        let second = 36 + 20 + 16;
        data[second + 15] = 1;
        let map = parse_map(&data).unwrap();
        assert_eq!(map.grid.cell(1, 0).unwrap().action(), 1);
        assert_eq!(map.grid.cell(0, 0).unwrap().action(), 0);
        let objects = map.objects().unwrap();
        assert_eq!(
            (objects[0].cell, objects[0].kind, objects[0].rotation),
            ((1, 0), 24, 6)
        );
        assert!(objects[0].switch() && !objects[0].takes_a_battery());
        assert!(!objects[1].switch());
        let enemies = map.enemies().unwrap();
        assert_eq!((enemies.len(), enemies[0].kind), (1, 5));
        let pickups = map.pickups().unwrap();
        assert_eq!(
            (pickups[0].cell, pickups[0].kind, pickups[0].needs),
            ((1, 0), 7, 0)
        );
        assert_eq!(
            (
                pickups[1].kind,
                pickups[1].amount,
                pickups[1].reserve,
                pickups[1].needs
            ),
            (20, 25, 1, 2)
        );
        assert_eq!(map.doors().unwrap()[0].lock, 2);
        assert_eq!(
            map.actions().unwrap(),
            [
                Action {
                    by: 0,
                    first: 255,
                    runs: 255
                },
                Action {
                    by: BY_PLAYER,
                    first: 0,
                    runs: 1
                },
            ]
        );
        assert_eq!(
            map.commands().unwrap(),
            [
                Command {
                    op: Command::SWITCH,
                    next: 1,
                    delta: 1,
                    target: 0
                },
                Command {
                    op: Command::UNLOCK_DOOR,
                    next: 255,
                    delta: 1,
                    target: 0
                },
            ]
        );
        assert_eq!(map.lights().unwrap().len(), 1);
    }

    #[test]
    fn splits_the_map_from_the_rest() {
        let data = iff::build(
            b"0000",
            &[(b"MAP0", &[1, 2, 3, 4]), (b"D000", &[5]), (b"L003", &[6])],
        );
        let level = parse(&data).unwrap();
        assert_eq!(level.map, &[1, 2, 3, 4]);
        assert_eq!(level.extra.len(), 2);
        assert_eq!(level.door_model(0), Some(&[5][..]));
        assert_eq!(level.lift_model(3), Some(&[6][..]));
        assert_eq!((level.door_model(3), level.lift_model(0)), (None, None));
        assert!(parse(&iff::build(b"0000", &[(b"D000", &[5])])).is_err());
    }

    #[test]
    fn reads_vertices_faces_and_cells() {
        let vertices = [[0, 0, 0], [512, 0, 0], [512, 0, 512], [-512, 1024, 0]];
        let faces = [
            ([0, 1, 2, 3], 7, 2),
            ([0, 1, 2, -1], 1, 0),
            ([0, -1, 9, -1], 0, 0),
        ];
        let mut data = build::map(&vertices, &faces, 2, 3);
        let cell = |x: usize, z: usize| 36 + 4 * 8 + 4 * 20 + (z * 2 + x) * 16;
        data[cell(1, 2)..cell(1, 2) + 4].copy_from_slice(&1i32.to_le_bytes());
        data[cell(1, 2) + 11] = 4;
        data[cell(1, 2) + 13] = 40;
        data[8] = 1;
        data[10] = 2;
        let map = parse_map(&data).unwrap();
        assert_eq!(
            map.vertices[3],
            Vertex {
                x: -512,
                y: 1024,
                z: 0
            }
        );
        assert_eq!(map.faces.len(), 3);
        assert_eq!(map.faces[0].texture, 7);
        assert_eq!(map.faces[0].corners(4), Some(([0, 1, 2, 3], 4)));
        assert_eq!(map.faces[1].corners(4), Some(([0, 1, 2, 0], 3)));
        assert_eq!(map.faces[2].corners(4), None);
        assert_eq!(map.faces[0].corners(3), None);
        assert_eq!(map.start, (1, 2));
        let start = map.grid.cell(1, 2).unwrap();
        assert_eq!(
            (start.face(), start.floor(), start.ceiling()),
            (Some(1), 128, 1280)
        );
        assert_eq!(map.grid.cell(0, 0).unwrap().face(), None);
        assert_eq!(map.grid.cell(2, 0), None);
        assert_eq!(map.grid.cell_centre(1, 2), (256, 128, 512));
        // The grid is centred on 0: x runs from -512 to 512, z from -768 to 768.
        assert_eq!(
            map.grid.cell_at(256, 512).map(|(c, x, z)| (*c, x, z)),
            Some((*start, 256, 256))
        );
        assert!(map.grid.cell_at(512, 0).is_none());
        assert!(map.grid.cell_at(0, -769).is_none());
        assert!(map.grid.cell_at(i32::MAX, i32::MIN).is_none());
        assert!(map.grid.floor_at(i32::MIN, i32::MAX).is_none());
        assert_eq!(map.grid.floor_at(300, 600), Some(128));
        // A ceiling left at 0 is 1536 above the floor.
        let mut low = *start;
        low.0[13] = 0;
        assert_eq!(low.ceiling(), 128 + 1536);
    }

    #[test]
    fn raises_half_steps_and_ramps() {
        let mut data = build::map(&[[0, 0, 0]], &[], 1, 1);
        let cell = 36 + 8 + 20;
        data[cell + 11] = 2; // floor 64
        let mut floor = |kind: u8, x: i32, z: i32| {
            data[cell + 10] = kind;
            let map = parse_map(&data).unwrap();
            // Cell (0, 0) of a 1×1 grid spans -256 to 256: local 0 is world -256.
            map.grid.floor_at(x - 256, z - 256).unwrap()
        };
        assert_eq!(floor(0, 100, 400), 64);
        assert_eq!((floor(45, 0, 300), floor(45, 0, 200)), (192, 64));
        assert_eq!((floor(46, 200, 0), floor(46, 300, 0)), (192, 64));
        assert_eq!((floor(49, 0, 0), floor(49, 0, 400)), (64, 164));
        assert_eq!((floor(51, 0, 0), floor(51, 400, 0)), (64, 164));
        assert_eq!((floor(50, 0, 0), floor(50, 400, 0)), (64, -36));
        assert_eq!((floor(52, 0, 0), floor(52, 0, 400)), (64, -36));
        // The centre of a half step stands on its raised half.
        data[cell + 10] = 46;
        assert_eq!(
            parse_map(&data).unwrap().grid.cell_centre(0, 0),
            (0, 192, 0)
        );
    }

    #[test]
    fn reads_doors_and_their_models() {
        let mut data = build::map(&[[0, 0, 0]], &[], 6, 6);
        // Cell (2, 3), open at the start, along z, model 1; then one along x.
        build::doors(
            &mut data,
            &[[2, 3, 64, 15, 1, 0, 2, 1], [1, 1, 0, 0, 0, 0, 4, 0]],
        );
        let floor = cells_at(&data) + (3 * 6 + 2) * 16 + 11;
        data[floor] = 4;
        let map = parse_map(&data).unwrap();
        let doors = map.doors().unwrap();
        assert_eq!(doors.len(), 2);
        let door = doors[0];
        assert!(door.starts_open() && door.along_z());
        assert_eq!(
            (door.cell, door.hold, door.lock, door.model),
            ((2, 3), 15, 1, 1)
        );
        assert_eq!(door.cells(&map.grid), [(2, 2), (2, 3), (2, 4), (2, 5)]);
        // Cell (2, 3) of a 6×6 grid is centred on (-256, 256); the door's middle is 256 further along z.
        assert_eq!(door.centre(&map.grid), (-256, 512));
        let other = doors[1];
        assert!(!other.starts_open() && !other.along_z());
        assert_eq!(other.cells(&map.grid), [(0, 1), (1, 1), (2, 1), (3, 1)]);
        assert_eq!(other.centre(&map.grid), (-512, -768));

        let model = build::model(
            &[[1, 2, 3], [4, 5, 6], [7, 8, 9]],
            &[([0, 1, 2, -1], 7, 130)],
        );
        let read = parse_model(&model).unwrap();
        assert_eq!(read.vertices[2], Vertex { x: 7, y: 8, z: 9 });
        assert_eq!(
            (
                read.faces[0].vertices,
                read.faces[0].texture,
                read.faces[0].flags
            ),
            ([0, 1, 2, -1], 7, 2)
        );
        assert!(parse_model(&model[..model.len() - 1]).is_err());
        assert!(parse_model(b"OBJ2").is_err());

        // A table that runs past the end.
        let mut short = build::map(&[[0, 0, 0]], &[], 1, 1);
        build::doors(&mut short, &[[0; 8]]);
        short.truncate(short.len() - 1);
        assert!(parse_map(&short).unwrap().doors().is_err());
    }

    #[test]
    fn reads_lights_and_animations() {
        let mut data = build::map(&[[0, 0, 0]], &[], 1, 1);
        let mut light = [0u8; 28];
        light[..3].copy_from_slice(&[10, 20, 30]);
        light[4..7].copy_from_slice(&[128, 128, 128]);
        light[16..18].copy_from_slice(&5u16.to_le_bytes());
        light[20..22].copy_from_slice(&15u16.to_le_bytes());
        light[24] = 3;
        light[25] = 1;
        // Slots: script 1, script 0 waiting on one switch press, none.
        let slots = [[1, 0, 0, 0], [0, 0, 0, 1], [0xff, 0xff, 0, 0]];
        // Script 0: frame 7, 4 ticks, restart; script 1 (numbered 9 in the file): random ticks, frame 3, stop.
        let steps = [
            [0, 0, 7, 0],
            [0, 0, 5, 0x80],
            [0, 0, 1, 0x80],
            [9, 0, 7, 0x80],
            [9, 0, 3, 0],
            [9, 0, 11, 0x80],
        ];
        // A lift of 2×3 cells from (1, 0), rising 40 steps, up at the start, model 2.
        let lift = [1, 0, 2, 3, 0, 40, 1, 17, 0, 90, 2, 0, 2, 0, 0, 0];
        build::tables(&mut data, &[[0; 8]], &[lift], &[light], &slots, &steps);
        let map = parse_map(&data).unwrap();
        assert_eq!(map.doors().unwrap().len(), 1);
        let lifts = map.lifts().unwrap();
        assert_eq!(
            lifts,
            [Lift {
                cell: (1, 0),
                size: (2, 3),
                rise: 40,
                flags: 17,
                returns: 0,
                hold: 90,
                switches: 2,
                pressed: 0,
                model: 2,
            }]
        );
        assert!(lifts[0].starts_up() && lifts[0].fast());
        // The map is one cell: the rectangle does not fit.
        assert_eq!(lifts[0].cells(&map.grid), None);
        assert_eq!(lifts[0].floors(&map.grid), None);
        let grid = Grid {
            width: 3,
            depth: 3,
            cells: vec![Cell([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 250, 0, 0, 0, 0]); 9],
        };
        let cells = lifts[0].cells(&grid).unwrap();
        assert_eq!(cells, [(1, 0), (2, 0), (1, 1), (2, 1), (1, 2), (2, 2)]);
        assert_eq!(lifts[0].floors(&grid), Some((250, 34)));
        // Its first cell inside the grid, the rest past the edge.
        let across = Lift {
            cell: (2, 1),
            size: (2, 1),
            ..lifts[0]
        };
        assert_eq!((across.cells(&grid), across.floors(&grid)), (None, None));
        let lights = map.lights().unwrap();
        let light = lights[0];
        assert_eq!(
            (light.colour(0), light.colour(1)),
            ([10, 20, 30], [128, 128, 128])
        );
        assert_eq!(
            (light.mode(), light.on(), light.timer(), light.on_ticks()),
            (3, true, 5, 15)
        );
        assert!(!light.waiting());
        let animations = map.animations().unwrap();
        assert_eq!(
            animations.slots[1],
            AnimationSlot {
                script: Some(0),
                progress: 0,
                required: 1
            }
        );
        assert_eq!(animations.slots[2].script, None);
        assert_eq!(
            animations.scripts,
            [
                vec![Step::Frame(7), Step::Ticks(4), Step::Restart],
                vec![Step::RandomTicks(4), Step::Frame(3), Step::Stop],
            ]
        );
        assert_eq!(animations.frames(1).collect::<Vec<_>>(), [7]);
        assert_eq!(animations.frames(2).count(), 0);
        assert_eq!(animations.frames(99).count(), 0);
        assert_eq!(Step::from_value(0x8000 | 12), Step::Unknown(12));
        // The steps cut short.
        data.truncate(data.len() - 1);
        let map = parse_map(&data).unwrap();
        assert!(map.lights().is_ok());
        assert!(map.animations().is_err());
    }

    fn cells_at(map: &[u8]) -> usize {
        let word = |at: usize| usize::from(u16::from_le_bytes([map[at], map[at + 1]]));
        36 + word(0) * 8 + word(2) * 20
    }

    #[test]
    fn rejects_damaged_maps() {
        let good = build::map(&[[0, 0, 0]], &[], 1, 1);
        assert!(parse_map(&good).is_ok());
        assert!(parse_map(&good[..good.len() - 1]).is_err());
        assert!(parse_map(&good[..20]).is_err());
        let mut no_end = good.clone();
        no_end[36 + 8] = 0; // the terminator's first corner
        assert!(parse_map(&no_end).is_err());
        let mut outside = good.clone();
        outside[8] = 1; // start x = width
        assert!(parse_map(&outside).is_err());
        let mut huge = good;
        huge[0..8].copy_from_slice(&[0xff; 8]);
        assert!(parse_map(&huge).is_err());
    }

    #[test]
    fn object_vent_and_cell_block_accessors_match_record_bytes() {
        let mut bytes = [0u8; 16];
        bytes[0] = 3;
        bytes[1] = 4;
        bytes[2] = 21;
        bytes[3] = 2;
        bytes[4] = 50;
        bytes[6] = 12;
        bytes[7] = 255;
        bytes[8] = 2;
        bytes[9] = 4;
        bytes[10..12].copy_from_slice(&40u16.to_le_bytes());
        bytes[12..14].copy_from_slice(&9u16.to_le_bytes());
        let obj = MapObject {
            cell: (3, 4),
            kind: 21,
            rotation: 0,
            bytes,
        };
        assert_eq!(obj.flags(), 2);
        assert!(obj.spawns_enemy());
        assert_eq!(obj.health_base(), 50);
        assert_eq!(obj.drop1(), Some(12));
        assert_eq!(obj.drop2(), None);
        assert_eq!(obj.footprint(), (2, 4));
        assert_eq!(obj.faces(), 40..49);
        assert!(obj.destructible() && obj.barrier() && !obj.decorative());

        let mut vent_bytes = [0u8; 20];
        vent_bytes[0] = 18;
        vent_bytes[4] = 3;
        vent_bytes[6] = (-4i8) as u8;
        let vent = Enemy {
            kind: 18,
            bytes: vent_bytes,
        };
        assert!(vent.is_vent());
        assert_eq!(vent.drop_pickup(), None);
        assert_eq!(vent.vent_offset(), -4);
        assert_eq!(vent.vent_facing(), 3);

        let mut alien_bytes = [0u8; 20];
        alien_bytes[0] = 11;
        alien_bytes[6] = 15;
        let guard = Enemy {
            kind: 11,
            bytes: alien_bytes,
        };
        assert_eq!(guard.drop_pickup(), Some(15));
        let egg = Enemy {
            kind: 1,
            bytes: alien_bytes,
        };
        assert_eq!(egg.drop_pickup(), None);
        let queen = Enemy {
            kind: 7,
            bytes: alien_bytes,
        };
        assert_eq!(queen.drop_pickup(), None);

        let mut grid = Grid {
            width: 2,
            depth: 1,
            cells: vec![Cell([0; 16]); 2],
        };
        grid.cell_mut(0, 0).unwrap().set_object(3, 20);
        assert!(grid.cell(0, 0).unwrap().blocked_by_object());
        assert_eq!(grid.cell(0, 0).unwrap().object(), Some(3));
        grid.cell_mut(0, 0).unwrap().clear_object();
        assert!(!grid.cell(0, 0).unwrap().blocked_by_object());
        // The file can leave occupancy marks behind (255, where the player starts): the grid clears them all.
        grid.cell_mut(1, 0).unwrap().0[12] = 255;
        grid.clear_object_blocks();
        assert!(!grid.cell(0, 0).unwrap().blocked_by_object());
        assert!(!grid.cell(1, 0).unwrap().blocked_by_object());
    }
}
