//! Doors: a model that slides up when the player uses it ([`Door::try_open`]), and the four cells it closes, solid
//! until the door is most of the way open. Here every door opens so: switches and locks come with the game's
//! logic.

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
/// How far across its line the player can open a door from: a little more than walking up to it leaves.
const REACH_ACROSS: f32 = 900.0;

#[derive(Debug, Clone)]
pub struct Door {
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
    /// The model's vertices in the scene.
    pub vertices: Range<usize>,
    /// Their heights when the door is shut.
    shut: Vec<f32>,
}

impl Door {
    /// A door from its record, its model's vertices in the scene and their heights when shut. `None` when its cell
    /// is outside the grid.
    pub fn new(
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
        let open = record.starts_open();
        Some(Self {
            centre: [x as f32, z as f32],
            along_z: record.along_z(),
            floor,
            cells: record.cells(grid),
            hold,
            open: if open { 1.0 } else { 0.0 },
            opening: open,
            left: hold.unwrap_or(0.0),
            vertices,
            shut,
        })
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

    /// Opens the door if the player, at `at` (x, z), can reach it. Returns whether it began to open.
    pub fn try_open(&mut self, at: [f32; 2]) -> bool {
        if self.opening || !self.within(at, REACH_ACROSS) {
            return false;
        }
        self.opening = true;
        self.left = self.hold.unwrap_or(0.0);
        true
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

    /// A 6×6 grid of open cells, floor 64, and a door at cell (2, 3) along z (its cells run from z 2 to 5).
    fn setting(flags: u8, hold: u8) -> (Grid, Door) {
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
            lock: 1,
            rotation: 2,
            model: 0,
        };
        let door = Door::new(&record, &grid, 0..1, vec![80.0]).unwrap();
        door.set_cells(&mut grid);
        (grid, door)
    }

    /// The door's middle is at (-256, 512), its cells span x from -512 to 0. Walking up to it ends 200 short of
    /// them; near is where it does not close; far is out of reach.
    const WALKED_UP: [f32; 2] = [-712.0, 512.0];
    const NEAR: [f32; 2] = [-600.0, 512.0];
    const FAR: [f32; 2] = [-2000.0, 512.0];

    #[test]
    fn opens_when_used_from_where_walking_stops() {
        let (mut grid, mut door) = setting(0, 0);
        assert_eq!(grid.cell(2, 3).unwrap().kind(), 20);
        assert_eq!(grid.cell(2, 5).unwrap().kind(), 20);
        assert_eq!(grid.cell(3, 3).unwrap().kind(), 0);
        // Standing in it does not open it.
        assert!(!door.update(0.1, NEAR, &mut grid));
        assert!(!door.try_open(FAR));
        assert!(door.try_open(WALKED_UP));
        assert!(!door.try_open(WALKED_UP));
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
            shade: 1.0,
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
