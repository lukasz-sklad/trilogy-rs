//! Lifts: a rectangle of cells whose floor goes between two heights, its model (if it has one) riding on it. In
//! the game switches send a lift; here the player sends one from on it or beside it ([`Lift::try_send`]), as doors
//! open for anyone until switches come with the game's logic.

use std::ops::Range;

use trilogy_formats::level::{self, Grid};

use crate::scene::Vertex;
use crate::walk::MODEL_FLOOR;

/// The game's ticks a second.
const TICKS: f32 = 30.0;
/// How fast a lift goes, world units a second: 32 a tick, a fast one 64.
const SPEED: f32 = 32.0 * TICKS;
/// How far from its rectangle the player can send a lift.
const REACH: f32 = 512.0;
/// The floor and ceiling heights the cells keep are in steps of this.
const STEP: f32 = 32.0;

#[derive(Debug, Clone)]
pub struct Lift {
    cells: Vec<(u16, u16)>,
    /// Their ceilings, as bytes, from when the level was loaded (a 0 there means 48 steps above the floor, and
    /// the floor moves).
    ceilings: Vec<u8>,
    /// The rectangle in the world: x from and to, z from and to.
    area: [f32; 4],
    bottom: f32,
    top: f32,
    /// The floor's height now.
    y: f32,
    /// Where it is, or where it is going.
    up: bool,
    moving: bool,
    started_up: bool,
    /// Whether it goes back from its start too (else only when it is away from it).
    returns: bool,
    /// Seconds it waits at an end before it goes back; `None`: it stays.
    hold: Option<f32>,
    /// Seconds left before it goes back.
    left: f32,
    speed: f32,
    /// The model's vertices in the scene, and their heights above the lift's floor.
    pub vertices: Range<usize>,
    heights: Vec<f32>,
}

impl Lift {
    /// A lift from its record, its model's vertices in the scene and their heights above its floor. `None` when
    /// its rectangle is not inside the grid.
    pub fn new(
        record: &level::Lift,
        grid: &Grid,
        vertices: Range<usize>,
        heights: Vec<f32>,
    ) -> Option<Self> {
        let cells = record.cells(grid)?;
        let (bottom, top) = record.floors(grid)?;
        let ceilings = cells
            .iter()
            .filter_map(|&(x, z)| grid.cell(x, z))
            .map(|cell| match cell.0[13] {
                0 => cell.0[11].wrapping_add(48),
                ceiling => ceiling,
            })
            .collect();
        let (x, _, z) = grid.cell_centre(u16::from(record.cell.0), u16::from(record.cell.1));
        let half = level::CELL_SIZE as f32 / 2.0;
        let (x, z) = (x as f32 - half, z as f32 - half);
        let size = level::CELL_SIZE as f32;
        let (bottom, top) = (f32::from(bottom) * STEP, f32::from(top) * STEP);
        let up = record.starts_up();
        Some(Self {
            cells,
            ceilings,
            area: [
                x,
                x + f32::from(record.size.0) * size,
                z,
                z + f32::from(record.size.1) * size,
            ],
            bottom,
            top,
            y: if up { top } else { bottom },
            up,
            moving: false,
            started_up: up,
            returns: record.returns != 0,
            hold: (record.hold != 0).then(|| f32::from(record.hold) / TICKS),
            left: 0.0,
            speed: if record.fast() { SPEED * 2.0 } else { SPEED },
            vertices,
            heights,
        })
    }

    /// Whether `at` (x, z) is on the lift or less than `REACH` from it.
    fn within(&self, at: [f32; 2]) -> bool {
        let [x0, x1, z0, z1] = self.area;
        (x0 - REACH..=x1 + REACH).contains(&at[0]) && (z0 - REACH..=z1 + REACH).contains(&at[1])
    }

    /// Sends the lift to its other end if the player, at `at` (x, z), can reach it and it is standing still.
    /// Returns whether it set off.
    pub fn try_send(&mut self, at: [f32; 2]) -> bool {
        if self.moving || self.left > 0.0 || !self.within(at) {
            return false;
        }
        self.up = !self.up;
        self.moving = true;
        true
    }

    /// Makes the cells' floors where the lift is, their ceilings where they were. Those with no floor face of
    /// their own (the lift is their floor) are marked so that they can be walked on.
    pub fn set_cells(&self, grid: &mut Grid) {
        let floor = (self.y / STEP).round() as u8;
        for (&(x, z), &ceiling) in self.cells.iter().zip(&self.ceilings) {
            if let Some(cell) = grid.cell_mut(x, z) {
                if cell.face().is_none() {
                    cell.0[..4].copy_from_slice(&MODEL_FLOOR.to_le_bytes());
                }
                cell.0[11] = floor;
                cell.0[13] = ceiling;
            }
        }
    }

    /// Moves the lift on by `seconds`. Returns whether it moved.
    pub fn update(&mut self, seconds: f32, grid: &mut Grid) -> bool {
        if !self.moving && self.left > 0.0 {
            self.left -= seconds;
            if self.left <= 0.0 {
                self.left = 0.0;
                self.up = !self.up;
                self.moving = true;
            }
        }
        if !self.moving {
            return false;
        }
        let target = if self.up { self.top } else { self.bottom };
        let step = self.speed * seconds;
        let was = self.y;
        self.y = if target > was {
            (was + step).min(target)
        } else {
            (was - step).max(target)
        };
        if self.y == target {
            self.moving = false;
            // At an end: it goes back after a while if it is away from its start, or if it always does.
            if let Some(hold) = self.hold
                && (self.returns || self.up != self.started_up)
            {
                self.left = hold;
            }
        }
        self.set_cells(grid);
        self.y != was
    }

    /// Puts the model where the lift is.
    pub fn place(&self, vertices: &mut [Vertex]) {
        for (vertex, height) in vertices[self.vertices.clone()]
            .iter_mut()
            .zip(&self.heights)
        {
            vertex.position[1] = self.y + height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::level::Cell;

    /// A 6×6 grid of cells with floor 64 and no ceiling byte (48 steps above the floor), and a lift of 2×3 cells
    /// from (1, 2) rising 40 steps (to 1344).
    fn setting(flags: u8, returns: u8, hold: u8) -> (Grid, Lift) {
        let mut open = [0u8; 16];
        open[11] = 2;
        let grid = Grid {
            width: 6,
            depth: 6,
            cells: vec![Cell(open); 36],
        };
        let record = level::Lift {
            cell: (1, 2),
            size: (2, 3),
            rise: 40,
            flags,
            returns,
            hold,
            switches: 1,
            model: 0,
        };
        let lift = Lift::new(&record, &grid, 0..1, vec![16.0]).unwrap();
        let mut grid = grid;
        lift.set_cells(&mut grid);
        (grid, lift)
    }

    /// The grid spans -1536 to 1536 both ways: the lift x -1024 to 0, z -512 to 1024.
    const ON: [f32; 2] = [-512.0, 0.0];
    const BESIDE: [f32; 2] = [-1300.0, 0.0];
    const FAR: [f32; 2] = [1400.0, 0.0];

    fn run(lift: &mut Lift, grid: &mut Grid, seconds: f32) {
        for _ in 0..(seconds * 100.0).round() as usize {
            lift.update(0.01, grid);
        }
    }

    #[test]
    fn goes_up_when_sent_and_carries_its_cells() {
        let (mut grid, mut lift) = setting(0, 0, 0);
        assert_eq!(grid.cell(1, 2).unwrap().floor(), 64);
        assert!(!lift.try_send(FAR));
        assert!(lift.try_send(BESIDE));
        assert!(!lift.try_send(ON));
        // 1280 units at 960 a second.
        run(&mut lift, &mut grid, 0.5);
        assert!(lift.moving);
        let floor = grid.cell(2, 4).unwrap().floor();
        assert!(floor > 64 && floor < 1344);
        // The ceiling stays where it was, though the floor moved.
        assert_eq!(grid.cell(2, 4).unwrap().ceiling(), 64 + 48 * 32);
        run(&mut lift, &mut grid, 1.0);
        assert!(!lift.moving);
        assert_eq!(grid.cell(2, 4).unwrap().floor(), 1344);
        // Cells beside it stay.
        assert_eq!(grid.cell(3, 4).unwrap().floor(), 64);
        let mut model = vec![Vertex {
            position: [0.0; 3],
            uv: [0.0; 2],
            layer: 0,
            light: 0,
        }];
        lift.place(&mut model);
        assert_eq!(model[0].position[1], 1344.0 + 16.0);
        // No hold: it stays up until sent down.
        run(&mut lift, &mut grid, 5.0);
        assert_eq!(grid.cell(2, 4).unwrap().floor(), 1344);
        assert!(lift.try_send(ON));
        run(&mut lift, &mut grid, 2.0);
        assert_eq!(grid.cell(2, 4).unwrap().floor(), 64);
    }

    #[test]
    fn comes_back_after_its_hold_when_away_from_its_start() {
        // Up at the start, fast (1920 a second), back after 60 ticks (2 s).
        let (mut grid, mut lift) = setting(17, 0, 60);
        assert_eq!(grid.cell(1, 2).unwrap().floor(), 1344);
        assert!(lift.try_send(ON));
        run(&mut lift, &mut grid, 1.0);
        assert_eq!(grid.cell(1, 2).unwrap().floor(), 64);
        // It cannot be sent while it waits.
        assert!(!lift.try_send(ON));
        run(&mut lift, &mut grid, 1.5);
        assert_eq!(grid.cell(1, 2).unwrap().floor(), 64);
        run(&mut lift, &mut grid, 1.0);
        assert_eq!(grid.cell(1, 2).unwrap().floor(), 1344);
        // Back at its start, it stays.
        run(&mut lift, &mut grid, 5.0);
        assert_eq!(grid.cell(1, 2).unwrap().floor(), 1344);
    }

    #[test]
    fn one_that_returns_goes_back_and_forth() {
        let (mut grid, mut lift) = setting(0, 60, 60);
        assert!(lift.try_send(ON));
        let mut ends = Vec::new();
        for _ in 0..1000 {
            lift.update(0.01, &mut grid);
            let floor = grid.cell(1, 2).unwrap().floor();
            if !lift.moving && ends.last() != Some(&floor) {
                ends.push(floor);
            }
        }
        assert_eq!(ends, [1344, 64, 1344]);
    }

    #[test]
    fn can_be_walked_on_where_the_map_has_no_floor() {
        let (mut grid, _) = setting(0, 0, 0);
        // Cell (1, 3) has no floor face: outside the level, until the lift is its floor.
        grid.cell_mut(1, 3).unwrap().0[..4].copy_from_slice(&(-1i32).to_le_bytes());
        let (x, _, z) = grid.cell_centre(1, 3);
        assert!(!crate::walk::open(&grid, x, z, 64));
        let record = level::Lift {
            cell: (1, 2),
            size: (2, 3),
            rise: 40,
            flags: 0,
            returns: 0,
            hold: 0,
            switches: 1,
            model: 0,
        };
        Lift::new(&record, &grid, 0..0, Vec::new())
            .unwrap()
            .set_cells(&mut grid);
        assert!(crate::walk::open(&grid, x, z, 64));
        // Cells beside it stay as they were.
        assert_eq!(grid.cell(0, 3).unwrap().face(), Some(0));
    }

    #[test]
    fn leaves_out_rectangles_outside_the_grid() {
        let (grid, _) = setting(0, 0, 0);
        let record = level::Lift {
            cell: (5, 5),
            size: (2, 1),
            rise: 1,
            flags: 0,
            returns: 0,
            hold: 0,
            switches: 0,
            model: 0,
        };
        assert!(Lift::new(&record, &grid, 0..0, Vec::new()).is_none());
    }
}
