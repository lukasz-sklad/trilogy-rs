//! Things to pick up, lying in the middle of their cells and turning slowly where they lie. The player picks one up
//! by walking near it, if they want it ([`Inventory::take`]). Some lie there from the start; others come out once
//! commands have counted enough for them ([`Pickups::count`]), or when a crate breaks or an enemy dies and drops
//! them ([`Pickups::drop_at`]): the map's own hidden record the first time, a pre-placed copy for every further
//! drop. One not out, or picked up, has its corners drawn together at one point.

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
    /// Whether this item comes from the map's pickups table (vs. cloned as a repeatable crate/enemy drop).
    pub mission_record: bool,
    /// The table record a cloned drop copy stands for; meaningless on a map record.
    pub record: usize,
    /// Whether a player-reachable action, destructible prop, or attainable enemy can release this pickup.
    pub attainable: bool,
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
        Self::with_origin(
            usize::MAX,
            (kind, amount, reserve),
            needs,
            at,
            above,
            vertices,
            shape,
            true,
        )
    }

    /// A drop copy of the table record `record`, made at build time for a crate's or an enemy's repeatable drop
    /// (excluded from the level's mission pickup totals).
    pub fn new_extra_drop(
        record: usize,
        (kind, amount, reserve): (u8, u8, u8),
        at: [f32; 2],
        above: f32,
        vertices: Range<usize>,
        shape: Vec<[f32; 3]>,
    ) -> Self {
        Self::with_origin(
            record,
            (kind, amount, reserve),
            1,
            at,
            above,
            vertices,
            shape,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_origin(
        record: usize,
        (kind, amount, reserve): (u8, u8, u8),
        needs: u8,
        at: [f32; 2],
        above: f32,
        vertices: Range<usize>,
        shape: Vec<[f32; 3]>,
        mission_record: bool,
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
            mission_record,
            record,
            attainable: true,
            vertices,
            shape,
        }
    }

    /// Whether it lies in the level now.
    pub fn lying(&self) -> bool {
        self.out.is_some() && !self.taken
    }

    /// How many counts bring it out.
    pub fn needs(&self) -> u8 {
        self.needs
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
    /// How many of `items` are the map's own records; the rest are drop copies.
    table: usize,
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
            table: items.len(),
            items,
            vertices,
            ..Self::default()
        };
        for item in pickups.items.iter().flatten() {
            item.place(0, grid, all);
        }
        pickups
    }

    /// Appends pre-built drop copies after the map's own records and widens the vertex range to their end.
    pub fn extend(
        &mut self,
        items: Vec<Option<Item>>,
        vertices_end: usize,
        grid: &Grid,
        all: &mut [Vertex],
    ) {
        for item in items.iter().flatten() {
            item.place(0, grid, all);
        }
        self.items.extend(items);
        self.vertices.end = vertices_end;
    }

    /// Marks which of the map's hidden pickups (`needs > 0`) have enough reachable supply from actions, crates, or
    /// attainable enemies to come out during play.
    pub fn mark_attainable(&mut self, supply: &std::collections::HashMap<usize, u8>) {
        for (number, item) in self.items.iter_mut().enumerate().take(self.table) {
            if let Some(item) = item {
                item.attainable =
                    item.needs == 0 || supply.get(&number).copied().unwrap_or(0) >= item.needs;
            }
        }
    }

    /// Total attainable identity tags belonging to the level's pickup table.
    pub fn total_tags(&self) -> usize {
        self.items
            .iter()
            .flatten()
            .filter(|item| {
                item.kind == crate::inventory::kind::TAG && item.mission_record && item.attainable
            })
            .count()
    }

    /// Releases pickup `number` at world `(x, z)` when dropped by a crate or a dying enemy: the map's own hidden
    /// record the first time (counting towards what it needs), a pre-placed copy for every further drop. Returns
    /// the updated vertex range when the pickup just appeared.
    pub fn drop_at(
        &mut self,
        number: usize,
        at: [f32; 2],
        grid: &Grid,
        vertices: &mut [Vertex],
    ) -> Option<Range<usize>> {
        let mut release = |item: &mut Item| {
            item.at = at;
            item.out = Some(self.tick);
            item.place(self.tick, grid, vertices);
            Some(item.vertices.clone())
        };
        if let Some(item) = self.items.get_mut(number).and_then(Option::as_mut)
            && item.needs > 0
            && item.out.is_none()
        {
            item.counted = item.counted.saturating_add(1).min(item.needs);
            // Not all its counts yet: this drop added one, nothing shows.
            return (item.counted >= item.needs)
                .then(|| release(item))
                .flatten();
        }
        // The record already lies out (or is picked up, or has no needs): the drop brings a fresh copy.
        self.items[self.table..]
            .iter_mut()
            .flatten()
            .find(|item| item.record == number && item.out.is_none() && !item.taken)
            .and_then(release)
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
    fn drop_at_moves_and_releases_pickup_once_and_mark_attainable_filters_unreachable_tags() {
        let (mut pickups, mut vertices, grid) = setting();
        // Add an attainable hidden tag (index 3, needs=1) and an unattainable hidden tag (index 4, needs=1).
        let tag = |needs, vertex: usize| {
            Some(Item::new(
                (kind::TAG, 1, 0),
                needs,
                [0.0, 0.0],
                64.0,
                vertex..vertex + 1,
                vec![[100.0, 0.0, 0.0]],
            ))
        };
        vertices.extend([vertex(), vertex()]);
        pickups.items.push(tag(1, 2));
        pickups.items.push(tag(1, 3));
        pickups.table = pickups.items.len();
        pickups.mark_attainable(&std::collections::HashMap::from([(3, 1)]));
        assert_eq!(pickups.total_tags(), 1);
        let range = pickups.drop_at(3, [256.0, 0.0], &grid, &mut vertices);
        assert_eq!(range, Some(2..3));
        let dropped = pickups.items[3].as_ref().unwrap();
        assert!(dropped.lying());
        assert_eq!(dropped.at, [256.0, 0.0]);
        // Second drop on an already released item returns None and preserves position.
        assert_eq!(
            pickups.drop_at(3, [-256.0, 0.0], &grid, &mut vertices),
            None
        );
        assert_eq!(pickups.items[3].as_ref().unwrap().at, [256.0, 0.0]);
    }

    #[test]
    fn drop_at_releases_the_record_then_preplaced_copies() {
        let (mut pickups, mut vertices, grid) = setting();
        // Record 0: a battery lying from the start (needs 0), referenced by two crates: two copies.
        // Record 2: the hidden medikit (needs 2), referenced by three crates: one extra copy.
        vertices.extend([vertex(), vertex(), vertex()]);
        pickups.items.push(Some(Item::new_extra_drop(
            0,
            (kind::BATTERY, 25, 1),
            [0.0, 0.0],
            64.0,
            2..3,
            vec![[100.0, 0.0, 0.0]],
        )));
        pickups.items.push(Some(Item::new_extra_drop(
            0,
            (kind::BATTERY, 25, 1),
            [0.0, 0.0],
            64.0,
            3..4,
            vec![[100.0, 0.0, 0.0]],
        )));
        pickups.items.push(Some(Item::new_extra_drop(
            2,
            (kind::MEDIKIT, 25, 1),
            [0.0, 0.0],
            64.0,
            4..5,
            vec![[100.0, 0.0, 0.0]],
        )));
        pickups.vertices = 0..5;
        // The static battery stays where it lies; each drop brings a copy.
        assert_eq!(
            pickups.drop_at(0, [256.0, 0.0], &grid, &mut vertices),
            Some(2..3)
        );
        assert_eq!(
            pickups.drop_at(0, [-256.0, 0.0], &grid, &mut vertices),
            Some(3..4)
        );
        assert_eq!(pickups.items[0].as_ref().unwrap().at, [-768.0, 0.0]);
        assert_eq!(pickups.items[3].as_ref().unwrap().at, [256.0, 0.0]);
        assert_eq!(pickups.items[4].as_ref().unwrap().at, [-256.0, 0.0]);
        // No copies left: nothing more comes out.
        assert_eq!(pickups.drop_at(0, [512.0, 0.0], &grid, &mut vertices), None);
        // The hidden medikit: two counts release the record itself, the third crate would use its copy.
        assert_eq!(pickups.drop_at(2, [256.0, 0.0], &grid, &mut vertices), None);
        assert_eq!(
            pickups.drop_at(2, [256.0, 0.0], &grid, &mut vertices),
            Some(1..2)
        );
        assert_eq!(pickups.items[2].as_ref().unwrap().at, [256.0, 0.0]);
        assert_eq!(
            pickups.drop_at(2, [512.0, 0.0], &grid, &mut vertices),
            Some(4..5)
        );
        assert_eq!(pickups.items[5].as_ref().unwrap().at, [512.0, 0.0]);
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
