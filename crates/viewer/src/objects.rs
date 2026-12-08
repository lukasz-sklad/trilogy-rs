//! The map's destructible objects (kinds `20..=37` besides the switches): crates, canisters, barrels, reinforced
//! barricades, windows, grates and props. Each stands in its cell (barriers fill their whole footprint rectangle),
//! blocks walking and shots while intact, and breaks after enough damage: it counts down a short destruction delay
//! (still looking whole and blocking) and then is removed, its cells freed and its vertices drawn together at one
//! point. Its contents then appear where it stood: a hidden pickup (or an enemy, for a record whose flags say so),
//! and a second pickup. A barrel instead explodes and kills or wrecks what stands around it.
//!
//! What a shot does to an object is the game's recovered rule: a shot reaches a crate or barrel up to 512 above the
//! cell's floor (a canister, 1024), barriers and windows at any height, and the 9mm pistol bounces off the barrels'
//! protective shells (the briefing tells of it; `TRILOGY.EXE` of the PC version, observed through the remastered
//! engine's self-tests). Bullets never dent the reinforced kind-21 barricades: only a blast — a barrel's, or a
//! seismic charge's — wrecks those.

use std::collections::HashMap;
use std::ops::Range;

use trilogy_formats::level::Grid;

use crate::clock::Clock;
use crate::scene::Vertex;

/// How many 30 Hz ticks a destroyed object still looks whole and blocks before it is removed (the game's own
/// destruction delay, under a tenth of a second at its shortest).
pub const DESTRUCTION_TICKS: u8 = 8;

/// One placed object.
#[derive(Debug, Clone)]
pub struct Prop {
    pub kind: u8,
    pub health: i32,
    /// Its number in the map's objects table: cells' occupancy marks and commands name it by that.
    pub number: usize,
    /// Where its contents appear, (x, z): the middle of its first cell.
    pub at: [f32; 2],
    /// The cells its footprint blocks while it stands.
    pub cells: Vec<(u16, u16)>,
    /// Its vertices among the scene's: the model's range, or each of its map faces' for a barrier (faces whose
    /// vertices do not lie together).
    pub vertices: Vec<Range<usize>>,
    /// Primary drop: a pickup record, or a waiting enemy's when `spawns_enemy`.
    pub drop1: Option<usize>,
    /// Secondary pickup drop.
    pub drop2: Option<usize>,
    pub spawns_enemy: bool,
    /// Destruction delay ticks left; it goes out when this reaches 0.
    delay: u8,
    /// The delay is counting down: the object still looks whole and blocks.
    dying: bool,
    /// Removed: its cells are free and its vertices hidden.
    pub removed: bool,
}

impl Prop {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        number: usize,
        kind: u8,
        health: i32,
        at: [f32; 2],
        cells: Vec<(u16, u16)>,
        vertices: Vec<Range<usize>>,
        drop1: Option<usize>,
        drop2: Option<usize>,
        spawns_enemy: bool,
    ) -> Self {
        Self {
            kind,
            health,
            number,
            at,
            cells,
            vertices,
            drop1,
            drop2,
            spawns_enemy,
            delay: 0,
            dying: false,
            removed: false,
        }
    }
}

/// What an object whose destruction delay ran out leaves the scene to do.
#[derive(Debug, Clone)]
pub struct Finish {
    pub kind: u8,
    pub at: [f32; 2],
    pub cells: Vec<(u16, u16)>,
    pub vertices: Vec<Range<usize>>,
    pub drop1: Option<usize>,
    pub drop2: Option<usize>,
    pub spawns_enemy: bool,
    /// A barrel: it exploded rather than dropped contents.
    pub exploded: bool,
}

/// All destructible objects of a level, by their number in the map's objects table.
#[derive(Debug, Clone, Default)]
pub struct Props {
    pub items: Vec<Option<Prop>>,
    /// Which placed object owns each blocked cell, with the full record number (the cell's byte holds the game's
    /// own 8-bit mark; it does not lose hits when a table grows past 255 records).
    owners: HashMap<(u16, u16), usize>,
    /// Destroyed counts by kind, for kinds 20 to 37 (at `kind - 20`).
    destroyed: [usize; 18],
    clock: Clock,
}

impl Props {
    /// The placed objects; marks their cells occupied on `grid`. An organic wall (a kind-21 barrier of level
    /// `L161`) keeps its look but is walked and shot through, as the game has it.
    pub fn new(items: Vec<Option<Prop>>, grid: &mut Grid, walk_through_organic: bool) -> Self {
        let mut owners = HashMap::new();
        for (number, item) in items.iter().enumerate() {
            let Some(prop) = item else { continue };
            if walk_through_organic && prop.kind == 21 {
                continue;
            }
            for &(cx, cz) in &prop.cells {
                // One owner per cell, as the game's own cell byte keeps one; level data never overlaps barriers.
                owners.insert((cx, cz), number);
                if let Some(cell) = grid.cell_mut(cx, cz) {
                    cell.set_object(u8::try_from(number).unwrap_or(255), prop.kind);
                }
            }
        }
        Self {
            items,
            owners,
            ..Self::default()
        }
    }

    /// How many placed objects of `kind` there are.
    pub fn total(&self, kind: u8) -> usize {
        self.items
            .iter()
            .flatten()
            .filter(|prop| prop.kind == kind)
            .count()
    }

    /// How many of `kind` have been destroyed.
    pub fn destroyed(&self, kind: u8) -> usize {
        usize::from(kind)
            .checked_sub(20)
            .and_then(|i| self.destroyed.get(i).copied())
            .unwrap_or(0)
    }

    /// The intact object occupying cell `(cx, cz)`, by the mark its placement left there.
    pub fn at_cell(&self, grid: &Grid, cx: u16, cz: u16) -> Option<usize> {
        let cell = grid.cell(cx, cz)?;
        if !cell.blocked_by_object() {
            return None;
        }
        let index = *self.owners.get(&(cx, cz))?;
        let prop = self.items.get(index)?.as_ref()?;
        (!prop.removed && prop.cells.contains(&(cx, cz))).then_some(index)
    }

    /// Whether a shot at height `y` reaches a `kind` standing on a cell whose floor is at `floor`: barriers and
    /// windows at any height, the rest up to 512 above the floor (a canister, 1024), as the game's collision does.
    pub fn reaches(kind: u8, y: f32, floor: i32) -> bool {
        if matches!(kind, 21 | 28 | 29) {
            return true;
        }
        let limit = if kind == 25 { 1024.0 } else { 512.0 };
        y >= floor as f32 && y <= floor as f32 + limit
    }

    /// A shot of weapon `weapon` dealing `damage` hits object `index` at height `y` (the cell's floor is at
    /// `floor`). Returns whether it did any damage. A dying object is already destroyed: more shots change nothing.
    pub fn hit(&mut self, index: usize, y: f32, floor: i32, damage: i32, weapon: usize) -> bool {
        let Some(prop) = self.items.get_mut(index).and_then(Option::as_mut) else {
            return false;
        };
        if prop.dying || prop.removed || !Self::reaches(prop.kind, y, floor) {
            return false;
        }
        // The pistol bounces off the barrels' protective shells; bullets never dent the reinforced barricades —
        // only a blast (a barrel's, or a seismic charge's) wrecks those, as the game has it.
        if prop.kind == 21 || (weapon == 0 && prop.kind == 23) {
            return false;
        }
        prop.health -= damage;
        if prop.health <= 0 {
            prop.health = 0;
            prop.dying = true;
            prop.delay = DESTRUCTION_TICKS;
        }
        true
    }

    /// Starts object `index`'s destruction countdown with `delay` ticks: how a barrel's blast wrecks the objects
    /// around it.
    pub fn start_destruction(&mut self, index: usize, delay: u8) {
        let Some(prop) = self.items.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        if prop.removed {
            return;
        }
        prop.health = 0;
        prop.dying = true;
        prop.delay = delay.max(1);
    }

    /// Runs the destruction countdowns on at 30 Hz; returns the objects that finished, for the scene to remove.
    pub fn update(&mut self, seconds: f32) -> Vec<Finish> {
        let ticks = self.clock.run(seconds);
        let mut finished = Vec::new();
        for _ in 0..ticks {
            for slot in self.items.iter_mut() {
                let Some(prop) = slot else { continue };
                if !prop.dying || prop.removed {
                    continue;
                }
                prop.delay -= 1;
                if prop.delay > 0 {
                    continue;
                }
                prop.removed = true;
                if let Some(counter) = prop
                    .kind
                    .checked_sub(20)
                    .and_then(|i| self.destroyed.get_mut(usize::from(i)))
                {
                    *counter += 1;
                }
                finished.push(Finish {
                    kind: prop.kind,
                    at: prop.at,
                    cells: std::mem::take(&mut prop.cells),
                    vertices: std::mem::take(&mut prop.vertices),
                    drop1: prop.drop1,
                    drop2: prop.drop2,
                    spawns_enemy: prop.spawns_enemy,
                    exploded: prop.kind == 23,
                });
            }
        }
        finished
    }
}

/// Collapses the vertices of a destroyed object (its model's, or its barrier faces') together at one point, so that
/// nothing of it is drawn.
pub fn hide(vertices: &mut [Vertex], range: Range<usize>) {
    let Some(first) = vertices.get(range.start).map(|v| v.position) else {
        return;
    };
    for vertex in &mut vertices[range] {
        vertex.position = first;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Vertex;
    use trilogy_formats::level::{self, build};

    fn vertex() -> Vertex {
        Vertex {
            position: [0.0; 3],
            uv: [0.0; 2],
            layer: 0,
            light: 0,
        }
    }

    fn grid(w: u16, d: u16) -> Grid {
        let mut data = build::map(&[], &[], w, d);
        build::all(&mut data, &build::Tables::default());
        level::parse_map(&data).unwrap().grid
    }

    #[allow(clippy::single_range_in_vec_init)]
    fn prop(kind: u8, health: i32, cells: Vec<(u16, u16)>) -> Prop {
        Prop::new(
            0,
            kind,
            health,
            [0.0, 0.0],
            cells,
            vec![0..4],
            None,
            None,
            false,
        )
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn objects_mark_their_cells_and_shots_respect_height_and_pistol_armour() {
        let mut grid = grid(3, 3);
        let mut props = Props::new(
            vec![
                Some(prop(20, 80, vec![(0, 0)])), // crate at cell (0, 0), floor 0
                Some(prop(23, 16, vec![(1, 1)])), // barrel at (1, 1)
                Some(prop(21, 80, vec![(2, 2)])), // barrier at (2, 2)
            ],
            &mut grid,
            false,
        );
        assert_eq!(grid.cell(0, 0).unwrap().object(), Some(0));
        assert!(grid.cell(0, 0).unwrap().blocked_by_object());
        assert_eq!(props.at_cell(&grid, 0, 0), Some(0));
        assert_eq!(props.at_cell(&grid, 1, 0), None);

        // The pistol bounces off barrels; no bullet dents the reinforced barricade (only a blast does).
        assert!(!props.hit(1, 100.0, 0, 16, 0));
        assert!(!props.hit(2, 100.0, 0, 16, 0));
        assert!(!props.hit(2, 100.0, 0, 16, 1));
        assert!(!props.hit(2, 2000.0, 0, 16, 1));
        assert!(props.hit(1, 100.0, 0, 16, 1));
        // A crate takes damage up to 512 above the floor; above that the shot passes over it.
        assert!(props.hit(0, 511.0, 0, 16, 1));
        assert!(!props.hit(0, 513.0, 0, 16, 1));
        // A blast starts a barrier's destruction regardless of its height or the weapon.
        props.start_destruction(2, DESTRUCTION_TICKS);
        assert!(props.items[2].as_ref().unwrap().health <= 0);
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)]
    fn destroyed_objects_count_down_and_finish_with_their_contents() {
        let mut grid = grid(2, 2);
        let mut props = Props::new(
            vec![Some(Prop::new(
                0,
                20,
                1,
                [256.0, 0.0],
                vec![(0, 0)],
                vec![0..4],
                Some(5),
                Some(6),
                false,
            ))],
            &mut grid,
            false,
        );
        // One point of damage starts the countdown; the cell stays blocked until it runs out.
        assert!(props.hit(0, 0.0, 0, 1, 1));
        assert!(grid.cell(0, 0).unwrap().blocked_by_object());
        assert!(props.update(1.0 / 30.0).is_empty());
        assert!(grid.cell(0, 0).unwrap().blocked_by_object());
        // After DESTRUCTION_TICKS more, it finishes: freed, counted, its drops reported.
        let mut finished = Vec::new();
        for _ in 0..DESTRUCTION_TICKS {
            finished.extend(props.update(1.0 / 30.0));
        }
        assert_eq!(finished.len(), 1);
        assert_eq!(
            (finished[0].kind, finished[0].drop1, finished[0].drop2),
            (20, Some(5), Some(6))
        );
        // The scene frees the cells with the finish's footprint; the tally counts the destruction.
        assert_eq!(finished[0].cells, [(0, 0)]);
        assert_eq!(props.destroyed(20), 1);
        // More hits on a removed object do nothing.
        assert!(!props.hit(0, 0.0, 0, 1, 1));
        assert!(props.update(1.0 / 30.0).is_empty());
    }

    #[test]
    fn hide_puts_an_objects_vertices_together_at_one_point() {
        let mut vertices = vec![vertex(); 6];
        for (i, vertex) in vertices.iter_mut().enumerate() {
            vertex.position = [i as f32, i as f32, i as f32];
        }
        hide(&mut vertices, 2..5);
        assert_eq!(vertices[2].position, [2.0, 2.0, 2.0]);
        assert_eq!(vertices[3].position, [2.0, 2.0, 2.0]);
        assert_eq!(vertices[4].position, [2.0, 2.0, 2.0]);
        assert_eq!(vertices[0].position, [0.0, 0.0, 0.0]);
        assert_eq!(vertices[5].position, [5.0, 5.0, 5.0]);
    }
}
