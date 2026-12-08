//! Transient world effects and the player's thrown secondary weapons. A destroyed object leaves a puff of smoke
//! (a barrel, a flame), a broken window throws glass shards, and the player's grenades — the pulse rifle's own,
//! or seismic charges for the other weapons — fly in an arc and explode where they land, applying the same blast
//! the barrels do ([`crate::scene::Scene::blast`]).
//!
//! The game's effect art (`EXPLGFX`) is not here yet: effects and grenades are translucent placeholder quads on a
//! small colour layer (flame, smoke, glass and the grenade's body), drawn blended after the level.

use std::ops::Range;

use trilogy_formats::level::Grid;
use trilogy_formats::psxt::PAGE_SIZE;

use crate::clock::Clock;
use crate::scene::{Placed, Vertex};

/// The most effects and grenades flying at once.
const EFFECTS: usize = 48;
const GRENADES: usize = 8;
/// How many placeholder quads the shared pool holds (effects first, then grenades).
#[cfg(test)]
pub const POOL_QUADS: usize = EFFECTS + GRENADES;
/// How long a blast's flame or smoke shows, and a glass shard flies (the game's own effect ages).
const EFFECT_LIFE: u8 = 18;
const GLASS_LIFE: u8 = 15;
/// How long a grenade flies before its fuse ends.
const GRENADE_LIFE: u8 = 60;
/// A grenade's throw speed and its gravity, per tick.
pub const THROW_SPEED: f32 = 64.0;
const GRAVITY: f32 = 8.0;
/// The placeholder quads' base sizes.
const GRENADE_SIZE: f32 = 64.0;
const GLASS_SIZE: f32 = 48.0;

/// The translucent colours of the effect layer's four bands: flame, smoke, glass, the grenade's body.
const FLAME: [u8; 4] = [255, 168, 40, 168];
const SMOKE: [u8; 4] = [160, 160, 160, 140];
const GLASS: [u8; 4] = [168, 216, 244, 150];
const GRENADE: [u8; 4] = [80, 96, 64, 220];

/// What a transient effect looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    Flame,
    Smoke,
    Glass,
    /// A player's round in flight: a small bright quad (the placeholder's bullet band), lasting three ticks so
    /// the round's trail is a line of dots (two ticks could vanish inside one multi-tick update at 15 FPS,
    /// before the renderer ever saw the quad).
    Bullet,
}

#[derive(Debug, Clone)]
struct Effect {
    kind: EffectKind,
    age: u8,
    position: [f32; 3],
    velocity: [f32; 3],
    vertices: Range<usize>,
}

#[derive(Debug, Clone)]
struct Grenade {
    position: [f32; 3],
    velocity: [f32; 3],
    age: u8,
    vertices: Range<usize>,
}

/// Where a thrown grenade went off, for the scene to apply the blast. The blast itself reaches the cells around;
/// what stands in the explosion's own cell takes the direct hit (the scene resolves it from the cell).
#[derive(Debug, Clone, Copy)]
pub struct Explosion {
    /// The cell there, or `None` outside the grid (no blast, as the game recycles the projectile quietly).
    pub cell: Option<(u16, u16)>,
    pub at: [f32; 3],
}

/// The transient effects and the flying grenades, drawn from a shared pool of placeholder quads.
#[derive(Debug, Clone, Default)]
pub struct Effects {
    /// The EXPLGFX frames: one placed rectangle per frame index (`None` without the file: placeholder colours).
    art: Option<Vec<Option<Placed>>>,
    /// The placeholder colours' layer, used when a frame is missing (or for the glass and the grenade).
    placeholder: u32,
    /// Where the pool's quads begin among the scene's vertices (the level's geometry comes first).
    base: usize,
    effects: Vec<Option<Effect>>,
    grenades: Vec<Option<Grenade>>,
    clock: Clock,
}

impl Effects {
    /// Allocates the placeholder quads (effects first, then grenades) and draws them at points until used.
    pub fn new(
        layer: u32,
        art: Option<Vec<Option<Placed>>>,
        vertices: &mut Vec<Vertex>,
        see_through: &mut Vec<u32>,
    ) -> Self {
        let base = vertices.len();
        let mut effects = Vec::with_capacity(EFFECTS);
        for _ in 0..EFFECTS + GRENADES {
            let first = vertices.len() as u32;
            vertices.extend(
                [Vertex {
                    position: [0.0; 3],
                    uv: [0.0, 0.0],
                    layer,
                    light: 128 * 4,
                }; 4],
            );
            see_through.extend([first, first + 1, first + 2, first, first + 2, first + 3]);
            if effects.len() < EFFECTS {
                effects.push(None);
            }
        }
        let grenades = vec![None; GRENADES];
        Self {
            art,
            placeholder: layer,
            base,
            effects,
            grenades,
            ..Self::default()
        }
    }

    /// The translucent 256×256 placeholder layer: four bands of 64 pixels, flame, smoke, glass and the grenade.
    pub fn layer() -> Vec<u8> {
        let page = PAGE_SIZE;
        let mut pixels = vec![0u8; page * page * 4];
        let colours = [FLAME, SMOKE, GLASS, GRENADE];
        for y in 0..page {
            for x in 0..page {
                let at = (y * page + x) * 4;
                pixels[at..at + 4].copy_from_slice(&colours[x / (page / 4)]);
            }
        }
        pixels
    }

    /// One more effect at `position`, moving by `velocity` (glass shards); `false` when the pool is full.
    pub fn spawn(&mut self, kind: EffectKind, position: [f32; 3], velocity: [f32; 3]) -> bool {
        let Some(slot) = self.effects.iter().position(Option::is_none) else {
            return false;
        };
        let start = self.base + slot * 4;
        let vertices = start..start + 4;
        let effect = Effect {
            kind,
            age: 0,
            position,
            velocity,
            vertices,
        };
        self.effects[slot] = Some(effect);
        true
    }

    /// Where the pool's quads begin among the scene's vertices.
    pub fn base(&self) -> usize {
        self.base
    }

    /// Whether the grenade pool has a free slot for the next throw (checked before spending ammunition).
    pub fn can_throw(&self) -> bool {
        self.grenades.iter().any(Option::is_none)
    }

    /// Throws a grenade from `position` with `velocity`; `false` when the pool is full.
    pub fn throw(&mut self, position: [f32; 3], velocity: [f32; 3]) -> bool {
        let Some(slot) = self.grenades.iter().position(Option::is_none) else {
            return false;
        };
        let start = self.base + (EFFECTS + slot) * 4;
        let vertices = start..start + 4;
        let grenade = Grenade {
            position,
            velocity,
            age: 0,
            vertices,
        };
        self.grenades[slot] = Some(grenade);
        true
    }

    /// Runs the effects and grenades on at 30 Hz. Returns the vertex ranges that changed and the grenades that
    /// went off (their blast the scene applies).
    pub fn update(
        &mut self,
        seconds: f32,
        grid: &Grid,
        vertices: &mut [Vertex],
    ) -> (Vec<Range<usize>>, Vec<Explosion>) {
        let ticks = self.clock.run(seconds);
        let mut changed = Vec::new();
        let mut explosions = Vec::new();
        for _ in 0..ticks {
            for slot in self.effects.iter_mut() {
                let Some(effect) = slot else { continue };
                effect.age += 1;
                let out = effect.age
                    >= match effect.kind {
                        EffectKind::Glass => GLASS_LIFE,
                        EffectKind::Bullet => 3,
                        _ => EFFECT_LIFE,
                    };
                if !out {
                    effect.position = [
                        effect.position[0] + effect.velocity[0],
                        effect.position[1] + effect.velocity[1],
                        effect.position[2] + effect.velocity[2],
                    ];
                    if effect.kind == EffectKind::Glass {
                        effect.velocity[1] -= GRAVITY;
                    }
                }
                let range = effect.vertices.clone();
                effect.place(&self.art, self.placeholder, vertices, !out);
                changed.push(range);
                if out {
                    *slot = None;
                }
            }
            for slot in self.grenades.iter_mut() {
                let Some(grenade) = slot else { continue };
                grenade.age += 1;
                grenade.velocity[1] -= GRAVITY;
                let mut exploded: Option<Explosion> = None;
                if grenade.age >= GRENADE_LIFE {
                    exploded = Some(grenade.explosion(grid));
                } else {
                    // Fly in short steps so that no wall is stepped over.
                    let steps = (grenade
                        .velocity
                        .iter()
                        .map(|v| v.abs())
                        .fold(0.0f32, f32::max)
                        / 32.0)
                        .ceil()
                        .max(1.0) as usize;
                    for _ in 0..steps {
                        grenade.position = [
                            grenade.position[0] + grenade.velocity[0] / steps as f32,
                            grenade.position[1] + grenade.velocity[1] / steps as f32,
                            grenade.position[2] + grenade.velocity[2] / steps as f32,
                        ];
                        if grenade.hit(grid) {
                            exploded = Some(grenade.explosion(grid));
                            break;
                        }
                    }
                }
                let range = grenade.vertices.clone();
                grenade.place(vertices, exploded.is_none());
                changed.push(range);
                if exploded.is_some() {
                    *slot = None;
                }
                if let Some(explosion) = exploded {
                    explosions.push(explosion);
                }
            }
        }
        (changed, explosions)
    }
}

impl Effect {
    /// The EXPLGFX frame the game's own effect dispatch shows for this effect's age; the glass keeps the
    /// placeholder (the original's shards are projectiles of their own, for stage 5.3).
    fn frame(&self) -> Option<usize> {
        match self.kind {
            EffectKind::Flame => Some(11 + usize::from(self.age).min(6 * 2) / 2),
            EffectKind::Smoke => Some(32 + usize::from(self.age).min(2 * 6) / 6),
            EffectKind::Glass | EffectKind::Bullet => None,
        }
    }

    /// Puts the effect's quad where it is: flames and smoke grow as they age (the game's own frames and sizes),
    /// glass flies; out, it is a point.
    fn place(
        &self,
        art: &Option<Vec<Option<Placed>>>,
        placeholder: u32,
        vertices: &mut [Vertex],
        visible: bool,
    ) {
        let [x, y, z] = self.position;
        if !visible {
            for vertex in &mut vertices[self.vertices.clone()] {
                vertex.position = [x, y, z];
            }
            return;
        }
        let half = match self.kind {
            EffectKind::Flame => 128.0 + f32::from(self.age) * 32.0,
            EffectKind::Smoke => 128.0 + f32::from(self.age) * 16.0,
            EffectKind::Glass => GLASS_SIZE * 0.5,
            EffectKind::Bullet => 16.0,
        };
        let rise = match self.kind {
            EffectKind::Smoke => f32::from(self.age) * 8.0,
            _ => 0.0,
        };
        let bottom = y + rise;
        let corners = [
            [x - half, bottom, z],
            [x + half, bottom, z],
            [x + half, bottom + half * 2.0, z],
            [x - half, bottom + half * 2.0, z],
        ];
        let frame = self.frame().and_then(|frame| {
            art.as_ref()
                .and_then(|frames| frames.get(frame).copied().flatten())
        });
        let uvs = match frame {
            Some(frame) => [
                [frame.left, frame.bottom],
                [frame.right, frame.bottom],
                [frame.right, frame.top],
                [frame.left, frame.top],
            ],
            None => {
                let (u0, u1) = match self.kind {
                    EffectKind::Flame => (0.0, 0.25),
                    EffectKind::Smoke => (0.25, 0.5),
                    EffectKind::Glass => (0.5, 0.75),
                    EffectKind::Bullet => (0.75, 1.0),
                };
                [[u0, 1.0], [u1, 1.0], [u1, 0.0], [u0, 0.0]]
            }
        };
        for (vertex, (position, uv)) in vertices[self.vertices.clone()]
            .iter_mut()
            .zip(corners.into_iter().zip(uvs))
        {
            vertex.position = position;
            vertex.uv = uv;
            vertex.layer = frame.map_or(placeholder, |frame| frame.layer);
        }
    }
}

impl Grenade {
    /// Whether the grenade at its position has hit a wall, an object, the ceiling or the floor. As the game's
    /// `collideBallisticWithMap`: walls and the ceiling stop it; the reinforced barricades, windows and grates
    /// (cell occupants 21, 28, 29) at any height, the other objects only up to their own height (a canister,
    /// 1024; the rest, 512).
    fn hit(&self, grid: &Grid) -> bool {
        let x = self.position[0].round() as i32;
        let z = self.position[2].round() as i32;
        let Some((cell, _, _)) = grid.cell_at(x, z) else {
            return true;
        };
        if cell.solid() || cell.ceiling() <= cell.floor() {
            return true;
        }
        let occupant = cell.0[12];
        if matches!(occupant, 21 | 28 | 29) {
            return true;
        }
        if cell.blocked_by_object() {
            let limit = if occupant == 25 { 1024.0 } else { 512.0 };
            if self.position[1] <= cell.floor() as f32 + limit {
                return true;
            }
        }
        if self.position[1] >= cell.ceiling() as f32 {
            return true;
        }
        self.position[1] <= grid.floor_at(x, z).unwrap_or(cell.floor()) as f32
    }

    /// The explosion where the grenade came to rest: at its position, in the cell there (`None` outside the grid,
    /// where the game recycles the projectile quietly — no blast). What stands in the cell takes the direct hit
    /// in the scene; the blast itself only reaches the cells around it.
    fn explosion(&self, grid: &Grid) -> Explosion {
        let x = self.position[0].round() as i32;
        let z = self.position[2].round() as i32;
        let cell = grid.locate(x, z);
        Explosion {
            cell,
            at: self.position,
        }
    }

    /// Puts the grenade's quad where it flies; a spent one is a point.
    fn place(&self, vertices: &mut [Vertex], visible: bool) {
        let [x, y, z] = self.position;
        if !visible {
            for vertex in &mut vertices[self.vertices.clone()] {
                vertex.position = [x, y, z];
            }
            return;
        }
        let half = GRENADE_SIZE * 0.5;
        let corners = [
            [x - half, y - half, z],
            [x + half, y - half, z],
            [x + half, y + half, z],
            [x - half, y + half, z],
        ];
        let (u0, u1) = (0.75, 1.0);
        let uvs = [[u0, 1.0], [u1, 1.0], [u1, 0.0], [u0, 0.0]];
        for (vertex, (position, uv)) in vertices[self.vertices.clone()]
            .iter_mut()
            .zip(corners.into_iter().zip(uvs))
        {
            vertex.position = position;
            vertex.uv = uv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::level::{self, build};

    fn grid(w: u16, d: u16) -> Grid {
        let mut data = build::map(&[], &[], w, d);
        build::all(&mut data, &build::Tables::default());
        let mut map = level::parse_map(&data).unwrap();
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
    fn the_pool_is_allocated_as_hidden_quads_after_the_scenes_geometry() {
        // The level's geometry comes first: the pool's quads begin after it, and an effect never touches it.
        let mut vertices = vec![Vertex {
            position: [1.0, 2.0, 3.0],
            uv: [0.0, 0.0],
            layer: 0,
            light: 0,
        }];
        let mut see_through = Vec::new();
        let mut effects = Effects::new(3, None, &mut vertices, &mut see_through);
        assert_eq!(vertices.len(), 1 + POOL_QUADS * 4);
        assert_eq!(see_through.len(), POOL_QUADS * 6);
        assert_eq!(effects.effects.len(), EFFECTS);
        assert_eq!(effects.grenades.len(), GRENADES);
        assert!(effects.spawn(EffectKind::Flame, [9.0, 9.0, 9.0], [0.0; 3]));
        effects.update(1.0 / 30.0, &grid(1, 1), &mut vertices);
        // The geometry vertex is untouched; the flame went into the pool's first quad.
        assert_eq!(vertices[0].position, [1.0, 2.0, 3.0]);
        assert_ne!(vertices[1].position, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn thrown_grenades_arc_and_explode_on_the_floor_and_a_wall_stops_them() {
        let open = grid(3, 1);
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let mut effects = Effects::new(0, None, &mut vertices, &mut see_through);
        assert!(effects.throw([-512.0, 512.0, 0.0], [62.0, 51.0, 0.0]));
        let mut went_off = Vec::new();
        for _ in 0..60 {
            let (_, explosions) = effects.update(1.0 / 30.0, &open, &mut vertices);
            went_off.extend(explosions);
        }
        assert_eq!(went_off.len(), 1);
        assert_eq!(went_off[0].cell, Some((2, 0)));
        // The slot is free for another grenade.
        assert!(effects.throw([-512.0, 512.0, 0.0], [62.0, 51.0, 0.0]));

        // A wall stops a grenade in its tracks.
        let mut walled = grid(3, 1);
        walled.cell_mut(2, 0).unwrap().0[10] = 20;
        let mut effects = Effects::new(0, None, &mut vertices, &mut see_through);
        assert!(effects.throw([-512.0, 512.0, 0.0], [62.0, 51.0, 0.0]));
        let mut went_off = Vec::new();
        for _ in 0..60 {
            let (_, explosions) = effects.update(1.0 / 30.0, &walled, &mut vertices);
            went_off.extend(explosions);
        }
        assert_eq!(went_off.len(), 1);
        assert_eq!(went_off[0].cell, Some((2, 0)));
    }

    #[test]
    fn the_games_own_explgfx_frames_follow_the_effects_ages() {
        let flame = Effect {
            kind: EffectKind::Flame,
            age: 0,
            position: [0.0; 3],
            velocity: [0.0; 3],
            vertices: 0..4,
        };
        assert_eq!(flame.frame(), Some(11));
        let late = Effect {
            age: 18,
            ..flame.clone()
        };
        assert_eq!(late.frame(), Some(17));
        let smoke = Effect {
            kind: EffectKind::Smoke,
            ..flame.clone()
        };
        assert_eq!(smoke.frame(), Some(32));
        let late_smoke = Effect {
            age: 18,
            ..smoke.clone()
        };
        assert_eq!(late_smoke.frame(), Some(34));
    }

    #[test]
    fn effects_fly_grow_and_expire_back_into_the_pool() {
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let mut effects = Effects::new(0, None, &mut vertices, &mut see_through);
        assert!(effects.spawn(EffectKind::Flame, [0.0, 0.0, 0.0], [0.0; 3]));
        assert!(effects.spawn(EffectKind::Smoke, [0.0, 0.0, 0.0], [0.0; 3]));
        assert!(effects.spawn(EffectKind::Glass, [0.0, 384.0, 0.0], [64.0, 96.0, 0.0]));
        assert_eq!(effects.effects.iter().flatten().count(), 3);
        for _ in 0..EFFECT_LIFE {
            effects.update(1.0 / 30.0, &grid(3, 1), &mut vertices);
        }
        assert!(
            effects
                .effects
                .iter()
                .flatten()
                .all(|e| e.kind != EffectKind::Flame)
        );
        assert_eq!(effects.effects.iter().flatten().count(), 0);
    }
}
