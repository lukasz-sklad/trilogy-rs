//! Steam and flame vents (enemy records `16..=19`): hazards the mission asks shut. A valve's action closes one
//! (a negative [`Command::ENEMY`] count brings its count below what it needs, as the game's trigger does), which
//! counts once towards the mission; a shot can also destroy one, which stops it but does not count (the original
//! breaks the pipe and keeps it spewing instead — the hazard itself is a later stage, so here it just goes out).
//!
//! Vents have no art of their own in the map: the original draws the emitted steam or flames, which are not here
//! yet. Until they are, each open vent is a translucent placeholder quad in its hazard's colours at the nozzle,
//! where the game places it from the record: floor vents rise `byte 6 × 32` above the floor (plus 32), the others
//! hang from the ceiling or stand on the floor by the signed value there.

use std::ops::Range;

use glam::Vec3;
use trilogy_formats::level::{self, Grid};
use trilogy_formats::psxt::PAGE_SIZE;

use crate::enemies::intersect_cylinder;
use crate::scene::Vertex;

/// How near the middle of its cell a vent stands, and how tall its hazard body is (the game's own hitbox).
const RADIUS: f32 = 256.0;
const HEIGHT: f32 = 768.0;
/// The placeholder quad's size.
const WIDTH: f32 = 256.0;

/// The translucent colours the placeholder layer draws open vents in: steam grey-white, flames orange.
const STEAM: [u8; 4] = [224, 236, 244, 168];
const FLAME: [u8; 4] = [255, 168, 40, 168];

/// One placed vent.
#[derive(Debug, Clone)]
pub struct Vent {
    pub kind: u8,
    /// The nozzle's world position.
    pub position: [f32; 3],
    pub health: i32,
    /// Counts towards what the record needs (`counted >= needs` keeps it open).
    counted: u8,
    needs: u8,
    /// A valve has closed it (`counted < needs`); counted once towards the mission.
    pub shut: bool,
    /// Shot to pieces: no longer a hazard or a target.
    pub destroyed: bool,
    /// The octant its hazard blows towards (byte 4, turned round as the game turns it).
    facing: u8,
    vertices: Range<usize>,
}

/// All vents of a level, by their number in the enemies table, and their placeholder quads.
#[derive(Debug, Clone, Default)]
pub struct Vents {
    pub items: Vec<Option<Vent>>,
    pub vertices: Range<usize>,
    /// Closed vents by `kind - 16`.
    shut: [usize; 4],
    /// Quad states changed since they were last placed.
    dirty: bool,
}

impl Vents {
    /// Allocates one translucent placeholder quad per vent record of kind `16..=19` whose cell lies on the grid,
    /// preserving record-index alignment for [`Vents::count`]. The quads are drawn blended, after the level.
    pub fn new(
        records: &[level::Enemy],
        grid: &Grid,
        layer: u32,
        vertices: &mut Vec<Vertex>,
        see_through: &mut Vec<u32>,
    ) -> Self {
        let first = vertices.len();
        let mut items = Vec::with_capacity(records.len());
        for record in records {
            let start = first + vertices.len();
            let Some(vent) = Vent::from_record(record, grid, start..start + 4) else {
                items.push(None);
                continue;
            };
            let base = vertices.len() as u32;
            vertices.extend(
                [Vertex {
                    position: vent.position,
                    uv: [0.0, 0.0],
                    layer,
                    light: 128 * 4,
                }; 4],
            );
            see_through.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
            items.push(Some(vent));
        }
        let range = first..vertices.len();
        let mut vents = Self {
            items,
            vertices: range,
            shut: [0; 4],
            dirty: false,
        };
        // A vent whose count is below what it needs is shut from the start (its valve never opened).
        for vent in vents.items.iter().flatten() {
            if vent.shut
                && let Some(counter) = vent
                    .kind
                    .checked_sub(16)
                    .and_then(|i| vents.shut.get_mut(usize::from(i)))
            {
                *counter += 1;
            }
        }
        // The quads go in placed already: open vents drawn, shut ones together at a point.
        for vent in vents.items.iter().flatten() {
            vent.place_quad(vertices);
        }
        vents
    }

    /// The translucent 256×256 placeholder layer: steam colours on the left half, flames on the right.
    pub fn placeholder_layer() -> Vec<u8> {
        let page = PAGE_SIZE;
        let mut pixels = vec![0u8; page * page * 4];
        for y in 0..page {
            for x in 0..page {
                let at = (y * page + x) * 4;
                let colour = if x < page / 2 { STEAM } else { FLAME };
                pixels[at..at + 4].copy_from_slice(&colour);
            }
        }
        pixels
    }

    /// Accumulates `delta` towards vent `index` (`Command::ENEMY`): a negative count closes it, a positive one
    /// opens a closed valve. Returns `None` when no vent record has that number (the enemies handle it), else its
    /// kind and whether this count just closed it.
    pub fn count(&mut self, index: usize, delta: i8) -> Option<(u8, bool)> {
        let vent = self.items.get_mut(index)?.as_mut()?;
        let open_before = vent.counted >= vent.needs;
        if delta > 0 {
            vent.counted = vent.counted.saturating_add(delta as u8).min(vent.needs);
        } else if delta < 0 {
            vent.counted = vent.counted.saturating_sub((-delta) as u8);
        }
        let closed_now = vent.counted < vent.needs;
        if closed_now && !vent.shut {
            vent.shut = true;
            if let Some(counter) = vent
                .kind
                .checked_sub(16)
                .and_then(|i| self.shut.get_mut(usize::from(i)))
            {
                *counter += 1;
            }
        }
        if open_before != (vent.counted >= vent.needs) {
            self.dirty = true;
        }
        Some((vent.kind, open_before && closed_now))
    }

    /// How many placed vents of `kind` there are.
    pub fn total(&self, kind: u8) -> usize {
        self.items
            .iter()
            .flatten()
            .filter(|vent| vent.kind == kind)
            .count()
    }

    /// How many of `kind` are closed (their valves shut, or shut from the start).
    pub fn shut(&self, kind: u8) -> usize {
        usize::from(kind)
            .checked_sub(16)
            .and_then(|i| self.shut.get(i).copied())
            .unwrap_or(0)
    }

    /// Finds the closest open vent intersected by `(origin, dir)` up to distance `max_t`.
    pub fn find_hit(&self, origin: [f32; 3], dir: Vec3, max_t: f32) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (idx, slot) in self.items.iter().enumerate() {
            let Some(vent) = slot else { continue };
            if !vent.open() {
                continue;
            }
            let (y_min, y_max) = vent.bounds();
            let limit = best.map_or(max_t, |(_, t)| t);
            if let Some(t) =
                intersect_cylinder(origin, dir, limit, vent.position, RADIUS, y_min, y_max)
            {
                best = Some((idx, t));
            }
        }
        best
    }

    /// A shot deals `damage` to vent `index`; enough of it destroys the vent. Returns whether it hit.
    pub fn damage(&mut self, index: usize, damage: i32) -> bool {
        let Some(vent) = self.items.get_mut(index).and_then(Option::as_mut) else {
            return false;
        };
        if vent.destroyed || !vent.open() {
            return false;
        }
        vent.health -= damage;
        if vent.health <= 0 {
            vent.health = 0;
            vent.destroyed = true;
            self.dirty = true;
        }
        true
    }

    /// Writes the placeholder quads into the scene's vertices when their states changed: closed or destroyed vents
    /// are drawn together at one point. Returns the range to copy to the GPU.
    pub fn place(&mut self, vertices: &mut [Vertex]) -> Option<Range<usize>> {
        if !self.dirty || self.vertices.is_empty() {
            return None;
        }
        for vent in self.items.iter().flatten() {
            vent.place_quad(vertices);
        }
        self.dirty = false;
        Some(self.vertices.clone())
    }
}

impl Vent {
    /// A vent from its record, at the nozzle the game puts it at; `None` outside the grid or not a vent.
    fn from_record(record: &level::Enemy, grid: &Grid, vertices: Range<usize>) -> Option<Self> {
        if !record.is_vent() {
            return None;
        }
        let kind = record.kind;
        let (cx, cz) = (u16::from(record.cell().0), u16::from(record.cell().1));
        let cell = grid.cell(cx, cz)?;
        let (x, _, z) = grid.cell_centre(cx, cz);
        let (floor, ceiling) = (cell.floor(), cell.ceiling());
        // The game's own placement: floor vents rise 32 + byte 6 × 32 above the floor (the byte unsigned); the
        // others stand `byte 6 × 32` above the floor, or hang from the ceiling when the byte is negative.
        let y = match kind {
            16 | 17 => floor + 32 + i32::from(record.vent_offset() as u8) * 32,
            _ => {
                let offset = i32::from(record.vent_offset());
                if offset < 0 {
                    ceiling - (10 - offset) * 32
                } else {
                    floor + offset * 32
                }
            }
        };
        let counted = record.counted();
        let needs = record.needs();
        let shut = counted < needs;
        let facing = (record.vent_facing() + 4) & 7;
        let health = (i32::from(record.health_base()) + 1) * 16;
        Some(Self {
            kind,
            position: [x as f32, y as f32, z as f32],
            health,
            counted,
            needs,
            shut,
            destroyed: false,
            facing,
            vertices,
        })
    }

    fn open(&self) -> bool {
        !self.destroyed && self.counted >= self.needs
    }

    /// The hazard body's vertical span: up from the nozzle on the floor, down from it under a ceiling.
    fn bounds(&self) -> (f32, f32) {
        let y = self.position[1];
        if matches!(self.kind, 18 | 19) {
            (y - HEIGHT, y)
        } else {
            (y, y + HEIGHT)
        }
    }

    /// The placeholder quad, facing the way its hazard blows; a closed or destroyed vent is a point.
    fn place_quad(&self, vertices: &mut [Vertex]) {
        let visible = self.open();
        let half = WIDTH * 0.5;
        let (y_bottom, y_top) = if matches!(self.kind, 18 | 19) {
            (self.position[1] - HEIGHT, self.position[1])
        } else {
            (self.position[1], self.position[1] + HEIGHT)
        };
        let yaw = f32::from(self.facing) * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = yaw.sin_cos();
        // The game's yaw 0 looks along +z; across it, the quad's width.
        let across = [cos, 0.0, -sin];
        let [x, y, z] = self.position;
        let corners: [[f32; 3]; 4] = [
            [x - across[0] * half, y_bottom, z - across[2] * half],
            [x + across[0] * half, y_bottom, z + across[2] * half],
            [x + across[0] * half, y_top, z + across[2] * half],
            [x - across[0] * half, y_top, z - across[2] * half],
        ];
        let (u0, u1) = if matches!(self.kind, 16 | 18) {
            (0.0, 0.5)
        } else {
            (0.5, 1.0)
        };
        let (v0, v1) = (0.0, 1.0);
        let uvs = [[u0, v1], [u1, v1], [u1, v0], [u0, v0]];
        for (vertex, (position, uv)) in vertices[self.vertices.clone()]
            .iter_mut()
            .zip(corners.into_iter().zip(uvs))
        {
            vertex.position = if visible { position } else { [x, y, z] };
            vertex.uv = uv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::level::{self, build};

    fn record(
        kind: u8,
        cx: u8,
        cz: u8,
        health: u8,
        offset: u8,
        counted: u8,
        needs: u8,
    ) -> level::Enemy {
        let mut bytes = [0u8; 20];
        bytes[0] = kind;
        bytes[1] = cx;
        bytes[2] = cz;
        bytes[4] = 2;
        bytes[5] = health;
        bytes[6] = offset;
        bytes[7] = counted;
        bytes[8] = needs;
        level::Enemy { kind, bytes }
    }

    fn grid(w: u16, d: u16) -> Grid {
        let mut data = build::map(&[], &[], w, d);
        build::all(&mut data, &build::Tables::default());
        let mut map = level::parse_map(&data).unwrap();
        // A floor face for every cell, floor 64 (2 steps), ceiling 1600 (50 steps).
        for z in 0..d {
            for x in 0..w {
                let cell = map.grid.cell_mut(x, z).unwrap();
                cell.0[..4].copy_from_slice(&0i32.to_le_bytes());
                cell.0[11] = 2;
                cell.0[13] = 50;
            }
        }
        map.grid
    }

    #[test]
    fn vents_place_quads_by_kind_and_their_records() {
        let grid = grid(2, 1);
        let records = [
            record(16, 0, 0, 0, 8, 0, 0), // floor steam, open, 32 + 256 above the floor
            record(18, 1, 0, 0, (-2i8) as u8, 1, 1), // ceiling steam, open, hangs from the ceiling
            record(17, 1, 0, 0, 0, 0, 1), // floor flame, already shut
            record(6, 0, 0, 0, 0, 0, 0),  // an alien, not a vent
        ];
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let vents = Vents::new(&records, &grid, 3, &mut vertices, &mut see_through);
        assert_eq!(vents.items.len(), 4);
        assert!(vents.items[3].is_none());
        assert_eq!(see_through.len(), 18);
        let open = vents.items[0].as_ref().unwrap();
        assert_eq!(open.position, [-256.0, 64.0 + 32.0 + 256.0, 0.0]);
        let ceiling = vents.items[1].as_ref().unwrap();
        assert_eq!(ceiling.position, [256.0, 1600.0 - 12.0 * 32.0, 0.0]);
        assert_eq!(vents.total(16), 1);
        assert_eq!(vents.total(17), 1);
        assert_eq!(vents.total(18), 1);
        // The shut floor vent counts as done from the start.
        assert_eq!(vents.shut(17), 1);
        assert_eq!(vents.shut(16), 0);
    }

    #[test]
    fn counts_close_and_reopen_vents_and_shots_destroy_them() {
        let grid = grid(2, 1);
        let records = [record(16, 0, 0, 0, 0, 1, 1), record(16, 1, 0, 0, 0, 0, 0)];
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let mut vents = Vents::new(&records, &grid, 0, &mut vertices, &mut see_through);
        // A negative count closes the first vent and counts it once.
        assert_eq!(vents.count(0, -1), Some((16, true)));
        assert_eq!(vents.count(0, -1), Some((16, false)));
        assert_eq!(vents.shut(16), 1);
        assert!(!vents.items[0].as_ref().unwrap().open());
        // A positive count opens it again; the closed tally stays (the mission counts it).
        assert_eq!(vents.count(0, 1), Some((16, false)));
        assert!(vents.items[0].as_ref().unwrap().open());
        assert_eq!(vents.shut(16), 1);
        // Not a vent: the enemies handle it.
        assert_eq!(vents.count(2, -1), None);
        // Shots destroy vents but do not count them shut.
        assert!(vents.damage(1, 15));
        assert!(!vents.items[1].as_ref().unwrap().destroyed);
        assert!(vents.damage(1, 1));
        assert!(vents.items[1].as_ref().unwrap().destroyed);
        assert_eq!(vents.shut(16), 1);
        assert!(!vents.damage(1, 1));
        // A closed vent cannot be shot.
        assert_eq!(vents.count(0, -1), Some((16, true)));
        assert!(!vents.damage(0, 100));
        assert!(vents.place(&mut vertices).is_some());
        assert!(vents.place(&mut vertices).is_none());
    }

    #[test]
    fn find_hit_stops_at_open_vents_only() {
        let grid = grid(3, 1);
        let records = [
            record(16, 1, 0, 0, 0, 0, 0), // open at x 0
            record(16, 2, 0, 0, 0, 1, 2), // shut
        ];
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let vents = Vents::new(&records, &grid, 0, &mut vertices, &mut see_through);
        let hit = vents.find_hit([-700.0, 320.0, 0.0], Vec3::X, 2000.0);
        assert_eq!(hit.map(|(i, _)| i), Some(0));
        let miss = vents.find_hit([-700.0, 320.0, 0.0], Vec3::NEG_X, 2000.0);
        assert!(miss.is_none());
    }
}
