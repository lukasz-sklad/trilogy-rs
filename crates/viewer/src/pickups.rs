//! Things to pick up, lying in the middle of their cells and turning slowly where they lie. The player picks one up
//! by walking near it, if they want it ([`Inventory::take`]). Some lie there from the start; others come out once
//! commands have counted enough for them ([`Pickups::count`]). One not out, or picked up, has its corners drawn
//! together at one point.

use std::ops::Range;

use trilogy_formats::level::Grid;

use crate::clock::Clock;
use crate::inventory::Inventory;
use crate::scene::Vertex;

/// How near the player picks something up: across (x and z) and in height, from their feet.
const NEAR: f32 = 768.0;
const NEAR_HEIGHT: f32 = 1024.0;
/// How far a pickup turns each tick, of a whole turn.
const TURN: f32 = 16.0 / 4096.0;

#[derive(Debug, Clone)]
pub struct Item {
    /// What it is, and how much of it ([`Inventory::take`]).
    pub kind: u8,
    amount: u8,
    reserve: u8,
    /// How many counts bring it out, and how many it has had.
    needs: u8,
    counted: u8,
    /// Where it lies, (x, z), and how far above the floor there it turns.
    pub at: [f32; 2],
    above: f32,
    /// Out in the level, since this tick.
    out: Option<u32>,
    taken: bool,
    /// Whether only shooting brings it out ([`Pickups::shot_only`]).
    pub shot_only: bool,
    /// Its vertices, and where they are from its middle as it stands unturned.
    pub vertices: Range<usize>,
    shape: Vec<[f32; 3]>,
}

impl Item {
    /// Pickup `kind` lying at `at` (x, z), `above` the floor, out from the start unless it `needs` counts; its
    /// vertices are `vertices`, where they are from `[at.x, its floor + above, at.z]`.
    pub fn new(
        (kind, amount, reserve): (u8, u8, u8),
        needs: u8,
        at: [f32; 2],
        above: f32,
        vertices: Range<usize>,
        shape: Vec<[f32; 3]>,
    ) -> Self {
        Self {
            kind,
            amount,
            reserve,
            needs,
            counted: 0,
            at,
            above,
            out: (needs == 0).then_some(0),
            taken: false,
            shot_only: false,
            vertices,
            shape,
        }
    }

    /// Whether it lies in the level now.
    pub fn lying(&self) -> bool {
        self.out.is_some() && !self.taken
    }

    /// Where it turns about at this time: on the floor under it (a lift may move it), `above` it.
    fn middle(&self, grid: &Grid) -> [f32; 3] {
        let floor = grid
            .floor_at(self.at[0] as i32, self.at[1] as i32)
            .unwrap_or(0);
        [self.at[0], floor as f32 + self.above, self.at[1]]
    }

    /// Puts its vertices where they are at tick `tick`: turned, or together at its middle when it does not lie there.
    fn place(&self, tick: u32, grid: &Grid, vertices: &mut [Vertex]) {
        let middle = self.middle(grid);
        let Some(since) = self.out.filter(|_| !self.taken) else {
            for vertex in &mut vertices[self.vertices.clone()] {
                vertex.position = middle;
            }
            return;
        };
        let turns = (tick.wrapping_sub(since) as f32 * TURN).fract();
        let (sin, cos) = (turns * std::f32::consts::TAU).sin_cos();
        for (vertex, [x, y, z]) in vertices[self.vertices.clone()].iter_mut().zip(&self.shape) {
            vertex.position = [
                middle[0] + x * cos + z * sin,
                middle[1] + y,
                middle[2] - x * sin + z * cos,
            ];
        }
    }
}

/// The level's pickups, by their number in its table, and the game's clock that turns them.
#[derive(Debug, Clone, Default)]
pub struct Pickups {
    pub items: Vec<Option<Item>>,
    /// The vertices of them all.
    vertices: Range<usize>,
    clock: Clock,
    tick: u32,
}

impl Pickups {
    /// The pickups, by number (`None`: one not drawn or used), their vertices together `vertices`, placed in them.
    pub fn new(
        items: Vec<Option<Item>>,
        vertices: Range<usize>,
        grid: &Grid,
        all: &mut [Vertex],
    ) -> Self {
        let pickups = Self {
            items,
            vertices,
            ..Self::default()
        };
        for item in pickups.items.iter().flatten() {
            item.place(0, grid, all);
        }
        pickups
    }

    /// Marks those that only shooting brings out (from crates and enemies): not out from the start, and none of
    /// `by_player`, those the player's actions count towards.
    pub fn shot_only(&mut self, by_player: &[usize]) {
        for (number, item) in self.items.iter_mut().enumerate() {
            if let Some(item) = item {
                item.shot_only = item.needs > 0 && !by_player.contains(&number);
            }
        }
    }

    /// Counts `delta` towards pickup `number` coming out; once it has all it needs, it does. Returns whether there
    /// is such a pickup. One that is out, or picked up, stays so.
    pub fn count(&mut self, number: usize, delta: u8) -> bool {
        let Some(slot) = self.items.get_mut(number) else {
            return false;
        };
        let Some(item) = slot else {
            return true;
        };
        item.counted = item.counted.wrapping_add(delta).min(item.needs);
        if item.counted == item.needs && item.out.is_none() {
            item.out = Some(self.tick);
            item.shot_only = false;
        }
        true
    }

    /// The player, their feet at `feet`, picks up what lies near them and they want: it is drawn no more from now.
    /// Returns the kinds picked up.
    pub fn pick_up(
        &mut self,
        feet: [f32; 3],
        grid: &Grid,
        inventory: &mut Inventory,
        vertices: &mut [Vertex],
    ) -> Vec<u8> {
        let mut taken = Vec::new();
        for item in self.items.iter_mut().flatten() {
            if !item.lying() {
                continue;
            }
            let [x, y, z] = item.middle(grid);
            let near = (x - feet[0]).abs() < NEAR
                && (z - feet[2]).abs() < NEAR
                && (y - feet[1]).abs() < NEAR_HEIGHT;
            if near && inventory.take(item.kind, item.amount, item.reserve) {
                item.taken = true;
                item.shot_only = false;
                item.place(self.tick, grid, vertices);
                taken.push(item.kind);
            }
        }
        taken
    }

    /// Runs them on by `seconds`: those lying turn, those that came out or were picked up show so. Returns the
    /// vertices that changed (all of them, when any did).
    pub fn update(
        &mut self,
        seconds: f32,
        grid: &Grid,
        vertices: &mut [Vertex],
    ) -> Option<Range<usize>> {
        let ticks = self.clock.run(seconds);
        if ticks == 0 || self.vertices.is_empty() {
            return None;
        }
        self.tick = self.tick.wrapping_add(ticks);
        for item in self.items.iter().flatten() {
            item.place(self.tick, grid, vertices);
        }
        Some(self.vertices.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::kind;
    use trilogy_formats::level::{self, build};

    /// A 4×1 strip of cells, from x -1024 to 1024 and z -256 to 256: their middles at x -768, -256, 256 and 768.
    fn grid() -> Grid {
        let mut data = build::map(&[], &[], 4, 1);
        build::all(&mut data, &build::Tables::default());
        level::parse_map(&data).unwrap().grid
    }

    fn vertex() -> Vertex {
        Vertex {
            position: [0.0; 3],
            uv: [0.0; 2],
            layer: 0,
            light: 0,
        }
    }

    /// A battery lying from the start in the first cell and a medikit that two counts bring out in the last, each
    /// drawn with one vertex 100 from its middle along x.
    fn setting() -> (Pickups, Vec<Vertex>, Grid) {
        let grid = grid();
        let mut vertices = vec![vertex(); 2];
        let item = |kind, needs, x, vertex: usize| {
            Some(Item::new(
                (kind, 25, 1),
                needs,
                [x, 0.0],
                64.0,
                vertex..vertex + 1,
                vec![[100.0, 0.0, 0.0]],
            ))
        };
        let items = vec![
            item(kind::BATTERY, 0, -768.0, 0),
            None,
            item(kind::MEDIKIT, 2, 768.0, 1),
        ];
        let pickups = Pickups::new(items, 0..2, &grid, &mut vertices);
        (pickups, vertices, grid)
    }

    const TICK: f32 = 1.0 / 30.0;

    #[test]
    fn a_pickup_lies_turning_and_one_not_out_is_not_drawn() {
        let (mut pickups, mut vertices, grid) = setting();
        let floor = grid.floor_at(-768, 0).unwrap() as f32;
        assert_eq!(vertices[0].position, [-668.0, floor + 64.0, 0.0]);
        // Not out: all at its middle.
        assert_eq!(vertices[1].position, [768.0, floor + 64.0, 0.0]);
        // A quarter turn is 64 ticks.
        let mut changed = None;
        for _ in 0..64 {
            changed = pickups.update(TICK, &grid, &mut vertices).or(changed);
        }
        assert_eq!(changed, Some(0..2));
        let [x, _, z] = vertices[0].position;
        assert!(
            (x + 768.0).abs() < 0.01 && (z + 100.0).abs() < 0.01,
            "{x} {z}"
        );
    }

    #[test]
    fn counts_bring_a_pickup_out() {
        let (mut pickups, mut vertices, grid) = setting();
        assert!(pickups.count(2, 1));
        assert!(!pickups.items[2].as_ref().unwrap().lying());
        // One not drawn is there, and one past the table is not.
        assert!(pickups.count(1, 1));
        assert!(!pickups.count(3, 1));
        assert!(pickups.count(2, 1));
        assert!(pickups.items[2].as_ref().unwrap().lying());
        pickups.update(TICK, &grid, &mut vertices);
        assert_ne!(vertices[1].position[0], 768.0);
        // More counts keep it as it is.
        assert!(pickups.count(2, 5));
        assert!(pickups.items[2].as_ref().unwrap().lying());
    }

    #[test]
    fn those_no_action_of_the_player_brings_out_wait_for_shooting() {
        let (mut pickups, _, _) = setting();
        pickups.shot_only(&[]);
        let shot_only = |pickups: &Pickups, n: usize| pickups.items[n].as_ref().unwrap().shot_only;
        // The battery lies there from the start.
        assert!(!shot_only(&pickups, 0));
        assert!(shot_only(&pickups, 2));
        pickups.shot_only(&[2]);
        assert!(!shot_only(&pickups, 2));
    }

    #[test]
    fn the_player_picks_up_what_is_near_and_wanted() {
        let (mut pickups, mut vertices, grid) = setting();
        let floor = grid.floor_at(-768, 0).unwrap() as f32;
        let mut inventory = Inventory::default();
        pickups.count(2, 2);
        // 767 from the battery, 769 from the medikit.
        let feet = [-1.0, floor, 0.0];
        assert_eq!(
            pickups.pick_up(feet, &grid, &mut inventory, &mut vertices),
            [kind::BATTERY]
        );
        assert_eq!(inventory.batteries, 1);
        assert!(
            pickups
                .pick_up(feet, &grid, &mut inventory, &mut vertices)
                .is_empty()
        );
        // At the medikit, healthy: it stays.
        let feet = [768.0, floor, 0.0];
        assert!(
            pickups
                .pick_up(feet, &grid, &mut inventory, &mut vertices)
                .is_empty()
        );
        inventory.health = 50;
        assert_eq!(
            pickups.pick_up(feet, &grid, &mut inventory, &mut vertices),
            [kind::MEDIKIT]
        );
        assert_eq!(inventory.health, 75);
        // Picked up, it is drawn no more, from then on.
        assert_eq!(vertices[0].position, [-768.0, floor + 64.0, 0.0]);
        pickups.update(TICK, &grid, &mut vertices);
        assert_eq!(vertices[0].position, [-768.0, floor + 64.0, 0.0]);
        // Too high above it: no.
        let (mut pickups, mut vertices, grid) = setting();
        let feet = [-768.0, floor + 64.0 + 1024.0, 0.0];
        assert!(
            pickups
                .pick_up(feet, &grid, &mut inventory, &mut vertices)
                .is_empty()
        );
    }
}
