//! Doors: a model that slides up when it opens, and the four cells it closes, solid until the door is most of the
//! way open. A door is locked until switches have given it the presses it needs ([`Door::unlock`]); one with no
//! lock, or unlocked by a switch for good, opens when the player uses it ([`Door::powered`]).

use std::ops::Range;

use trilogy_formats::level::{self, Grid};

use crate::scene::Vertex;

/// How far a door slides up, in world units.
pub const TRAVEL: i32 = 1376;
/// The game's ticks a second.
const TICKS: f32 = 30.0;
/// How much of the way a door moves in a second: 0.075 a tick.
const SPEED: f32 = 0.075 * TICKS;
/// Open enough to walk through.
const PASSABLE: f32 = 0.85;
/// Where the player keeps a door from closing: across its line, and along it.
const NEAR_ACROSS: f32 = 400.0;
const NEAR_ALONG: f32 = 1150.0;
/// How far from its middle the player can use a door: anywhere this near, or ahead of them `REACH_AHEAD` near.
const REACH_NEAR: f32 = 400.0;
const REACH_AHEAD: f32 = 1400.0;
/// How nearly ahead of the player it has to be: the cosine of the angle.
const AHEAD: f32 = 0.55;

/// Record flags: open when the level starts.
const STARTS_OPEN: u8 = 64;
/// Record flags that keep switches from unlocking it.
const SEALED: u8 = 8 | 16;

/// What switch presses did to a door.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlock {
    /// It did not take them.
    Refused,
    /// It needs more.
    Pressed,
    /// It has all it needs, and opens.
    Opened,
}

#[derive(Debug, Clone)]
pub struct Door {
    /// Its number in the level's table of doors: commands name it so.
    pub number: usize,
    /// The door's middle, (x, z).
    centre: [f32; 2],
    along_z: bool,
    /// The floor under the door, in steps of 32 as the cells keep it.
    floor: u8,
    cells: Vec<(u16, u16)>,
    /// Seconds the door stays open; `None`: for good, once opened.
    hold: Option<f32>,
    /// 0 shut, 1 open.
    open: f32,
    opening: bool,
    /// Seconds left before it may close.
    left: f32,
    /// Switch presses it needs before it opens, and those it has.
    lock: u8,
    pressed: u8,
    /// Whether using it opens it: it has no lock, or a switch unlocked it for good.
    powered: bool,
    /// Whether it counts as unlocked for the mission: open or with no lock from the start, or its lock had all it
    /// needs once.
    counted: bool,
    flags: u8,
    /// The model's vertices in the scene.
    pub vertices: Range<usize>,
    /// Their heights when the door is shut.
    shut: Vec<f32>,
}

impl Door {
    /// Door `number` of the level from its record, its model's vertices in the scene and their heights when shut.
    /// `None` when its cell is outside the grid.
    pub fn new(
        number: usize,
        record: &level::Door,
        grid: &Grid,
        vertices: Range<usize>,
        shut: Vec<f32>,
    ) -> Option<Self> {
        let floor = grid
            .cell(u16::from(record.cell.0), u16::from(record.cell.1))?
            .0[11];
        let (x, z) = record.centre(grid);
        let hold = (record.hold != 0).then(|| (f32::from(record.hold) * 4.0).max(90.0) / TICKS);
        // One with no lock opens as the level starts.
        let open = record.starts_open() || record.lock == 0;
        Some(Self {
            number,
            centre: [x as f32, z as f32],
            along_z: record.along_z(),
            floor,
            cells: record.cells(grid),
            hold,
            open: if open { 1.0 } else { 0.0 },
            opening: open,
            left: hold.unwrap_or(0.0),
            lock: record.lock,
            pressed: 0,
            powered: record.lock == 0,
            counted: open,
            flags: record.flags,
            vertices,
            shut,
        })
    }

    /// How far the player, at `at` (x, z) looking along `ahead` (a unit vector), is from the door, if they can use
    /// it from there.
    pub fn reach(&self, at: [f32; 2], ahead: [f32; 2]) -> Option<f32> {
        let (dx, dz) = (self.centre[0] - at[0], self.centre[1] - at[1]);
        let distance = dx.hypot(dz);
        let facing = (dx * ahead[0] + dz * ahead[1]) / distance.max(1.0);
        (distance < REACH_AHEAD && (distance < REACH_NEAR || facing > AHEAD)).then_some(distance)
    }

    pub fn powered(&self) -> bool {
        self.powered
    }

    /// Whether it counts as unlocked for the mission ([`crate::campaign`]).
    pub fn counted(&self) -> bool {
        self.counted
    }

    /// Whether it has all the presses it needs (and switches may unlock it).
    pub fn unlocked(&self) -> bool {
        self.flags & SEALED == 0 && self.pressed >= self.lock
    }

    /// Whether the door is sealed so switches cannot unlock it.
    pub fn sealed(&self) -> bool {
        self.flags & SEALED != 0
    }

    /// Opens the door (it closes again after its hold).
    pub fn open(&mut self) {
        self.opening = true;
        self.left = self.hold.unwrap_or(0.0);
    }

    /// Adds `presses` switch presses to its lock (with `last_only`, only when it needs just one more); once it has
    /// all it needs it opens. Unlocked so by a switch (not by the last press, and not a door open at the start), it
    /// opens whenever the player uses it from then on; else it locks again with one press missing when it shuts.
    pub fn unlock(&mut self, presses: u8, last_only: bool) -> Unlock {
        if self.flags & SEALED != 0
            || self.pressed >= self.lock
            || (last_only && i32::from(self.pressed) < i32::from(self.lock) - 1)
        {
            return Unlock::Refused;
        }
        self.pressed = self.pressed.wrapping_add(presses);
        if self.pressed < self.lock {
            return Unlock::Pressed;
        }
        self.open();
        self.counted = true;
        if !last_only && self.flags & STARTS_OPEN == 0 {
            self.powered = true;
        }
        Unlock::Opened
    }

    /// Whether `at` (x, z) is less than `across` from the door's line and `NEAR_ALONG` from its middle along it.
    fn within(&self, at: [f32; 2], across: f32) -> bool {
        let (dx, dz) = (
            (at[0] - self.centre[0]).abs(),
            (at[1] - self.centre[1]).abs(),
        );
        if self.along_z {
            dx < across && dz < NEAR_ALONG
        } else {
            dz < across && dx < NEAR_ALONG
        }
    }

    pub fn passable(&self) -> bool {
        self.open > PASSABLE
    }

    /// Makes the door's cells match it: open, with room up to where the door has slid; or solid.
    pub fn set_cells(&self, grid: &mut Grid) {
        let passable = self.passable();
        for &(x, z) in &self.cells {
            if let Some(cell) = grid.cell_mut(x, z) {
                cell.0[10] = if passable { 0 } else { 20 };
                cell.0[11] = self.floor;
                // In a byte, as the game keeps it.
                cell.0[13] = if passable {
                    self.floor.wrapping_add((TRAVEL / 32) as u8)
                } else {
                    self.floor
                };
            }
        }
    }

    /// Moves the door on by `seconds`, the player at `at` (x, z). Returns whether the model moved.
    pub fn update(&mut self, seconds: f32, at: [f32; 2], grid: &mut Grid) -> bool {
        let near = self.within(at, NEAR_ACROSS);
        // Open: it closes once its time is up and the player has gone.
        if self.opening && self.open >= 1.0 && self.hold.is_some() {
            if self.left > 0.0 {
                self.left -= seconds;
            } else if !near {
                self.opening = false;
            }
        }
        let (was, passable) = (self.open, self.passable());
        let step = SPEED * seconds;
        self.open = if self.opening {
            (was + step).min(1.0)
        } else if near {
            // Someone stands in it: it stops closing, as in the game.
            was
        } else {
            (was - step).max(0.0)
        };
        if self.passable() != passable {
            self.set_cells(grid);
        }
        // Shut, a door opened by its last press locks again, one press short (one open at the start, all of them).
        if self.open == 0.0
            && !self.opening
            && !self.powered
            && self.lock > 0
            && self.pressed >= self.lock
        {
            self.pressed = if self.flags & STARTS_OPEN != 0 {
                0
            } else {
                self.lock - 1
            };
        }
        self.open != was
    }

    /// Puts the model where the door is.
    pub fn place(&self, vertices: &mut [Vertex]) {
        let lift = self.open * TRAVEL as f32;
        for (vertex, shut) in vertices[self.vertices.clone()].iter_mut().zip(&self.shut) {
            vertex.position[1] = shut + lift;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::level::Cell;

    /// A 6×6 grid of open cells, floor 64, and a door at cell (2, 3) along z (its cells run from z 2 to 5), with no
    /// lock.
    fn setting(flags: u8, hold: u8) -> (Grid, Door) {
        locked(flags, hold, 0)
    }

    fn locked(flags: u8, hold: u8, lock: u8) -> (Grid, Door) {
        let mut open = [0u8; 16];
        open[11] = 2;
        open[13] = 80;
        let mut grid = Grid {
            width: 6,
            depth: 6,
            cells: vec![Cell(open); 36],
        };
        let record = level::Door {
            cell: (2, 3),
            flags,
            hold,
            lock,
            rotation: 2,
            model: 0,
        };
        let door = Door::new(0, &record, &grid, 0..1, vec![80.0]).unwrap();
        door.set_cells(&mut grid);
        (grid, door)
    }

    /// The door's middle is at (-256, 512), its cells span x from -512 to 0. Walking up to it ends 200 short of
    /// them; near is where it does not close; far is out of reach.
    const WALKED_UP: [f32; 2] = [-712.0, 512.0];
    const NEAR: [f32; 2] = [-600.0, 512.0];
    const FAR: [f32; 2] = [-2000.0, 512.0];
    /// Looking along +x (at the door from where walking stops) and along -x.
    const TOWARDS: [f32; 2] = [1.0, 0.0];
    const AWAY: [f32; 2] = [-1.0, 0.0];

    #[test]
    fn is_reached_from_where_walking_stops_looking_at_it() {
        let (_, door) = locked(0, 0, 1);
        assert_eq!(door.reach(WALKED_UP, TOWARDS), Some(456.0));
        assert_eq!(door.reach(WALKED_UP, AWAY), None);
        assert!(door.reach([-500.0, 512.0], AWAY).is_some());
        assert_eq!(door.reach(FAR, TOWARDS), None);
    }

    #[test]
    fn a_locked_door_opens_once_switches_give_it_all_it_needs() {
        let (mut grid, mut door) = locked(0, 0, 2);
        assert!(!door.passable() && !door.powered() && !door.unlocked());
        assert!(!door.counted());
        // The last press only when it needs just one more.
        assert_eq!(door.unlock(1, true), Unlock::Refused);
        assert_eq!(door.unlock(1, false), Unlock::Pressed);
        assert_eq!(door.unlock(1, true), Unlock::Opened);
        assert_eq!(door.unlock(1, true), Unlock::Refused);
        assert!(door.unlocked() && !door.powered());
        // Unlocked for the mission, even by its last press.
        assert!(door.counted());
        for _ in 0..10 {
            door.update(0.1, FAR, &mut grid);
        }
        assert!(door.passable());
        // Opened by its last press, it locks again one press short once it has shut.
        let (mut grid, mut door) = locked(0, 30, 2);
        door.unlock(1, false);
        door.unlock(1, true);
        for _ in 0..100 {
            door.update(0.1, FAR, &mut grid);
        }
        assert!(!door.passable() && !door.unlocked());
        assert_eq!(door.unlock(1, true), Unlock::Opened);
        // Unlocked by a switch's press, it opens when used from then on.
        let (_, mut door) = locked(0, 30, 1);
        assert_eq!(door.unlock(1, false), Unlock::Opened);
        assert!(door.powered());
        // Sealed ones take no presses.
        let (_, mut door) = locked(8, 0, 1);
        assert_eq!(door.unlock(1, false), Unlock::Refused);
    }

    #[test]
    fn one_with_no_lock_opens_as_the_level_starts_and_when_used() {
        let (mut grid, mut door) = setting(0, 0);
        assert!(door.powered() && door.unlocked() && door.counted());
        assert!(door.opening);
        let (mut grid2, mut shut) = locked(0, 0, 1);
        assert_eq!(grid2.cell(2, 3).unwrap().kind(), 20);
        assert_eq!(grid2.cell(2, 5).unwrap().kind(), 20);
        assert_eq!(grid2.cell(3, 3).unwrap().kind(), 0);
        // Standing in it does not open it.
        assert!(!shut.update(0.1, NEAR, &mut grid2));
        door.opening = false;
        door.open = 0.0;
        door.set_cells(&mut grid);
        door.open();
        // Most of the way open after 0.4 s, not before.
        for _ in 0..3 {
            door.update(0.1, NEAR, &mut grid);
        }
        assert!(!door.passable());
        door.update(0.1, NEAR, &mut grid);
        assert!(door.passable());
        let cell = grid.cell(2, 3).unwrap();
        assert_eq!(
            (cell.kind(), cell.floor(), cell.ceiling()),
            (0, 64, 64 + 1376)
        );
        let mut model = vec![Vertex {
            position: [0.0; 3],
            uv: [0.0; 2],
            layer: 0,
            light: 0,
        }];
        door.place(&mut model);
        assert!(model[0].position[1] > 80.0 + 0.85 * TRAVEL as f32);
        // Hold 0: it stays open.
        for _ in 0..100 {
            door.update(0.1, FAR, &mut grid);
        }
        assert!(door.passable());
    }

    #[test]
    fn closes_when_its_time_is_up_and_the_player_has_gone() {
        // Hold 30: 120 ticks, 4 s. Open at the start.
        let (mut grid, mut door) = setting(64, 30);
        assert!(door.passable());
        assert_eq!(grid.cell(2, 4).unwrap().kind(), 0);
        for _ in 0..39 {
            door.update(0.1, FAR, &mut grid);
        }
        assert!(door.passable());
        // Not while the player stands in it.
        for _ in 0..20 {
            door.update(0.1, NEAR, &mut grid);
        }
        assert!(door.passable());
        for _ in 0..10 {
            door.update(0.1, FAR, &mut grid);
        }
        assert!(!door.passable());
        assert_eq!(grid.cell(2, 4).unwrap().kind(), 20);
    }

    #[test]
    fn stops_closing_while_someone_stands_in_it() {
        let (mut grid, mut door) = setting(64, 30);
        for _ in 0..40 {
            door.update(0.1, FAR, &mut grid);
        }
        for _ in 0..10 {
            if door.open < 1.0 {
                break;
            }
            door.update(0.02, FAR, &mut grid);
        }
        // Begun closing, still passable.
        assert!(door.open < 1.0 && door.passable());
        for _ in 0..20 {
            assert!(!door.update(0.1, NEAR, &mut grid));
        }
        assert!(door.passable());
        assert_eq!(grid.cell(2, 4).unwrap().kind(), 0);
    }
}
