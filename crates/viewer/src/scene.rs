//! A level as the GPU draws it: one vertex per face corner (texture coordinates differ from face to face), the
//! texture pages as layers of RGBA pixels, the lights and animated textures that change them, and where the player
//! starts. Nothing here touches the GPU.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use trilogy_formats::level::{self, Face, Grid, Map, Model};

use crate::animation::Animations;
use crate::audio::Cue;
use crate::campaign;
use crate::clock::Clock;
use crate::doors::Door;
use crate::effects::{self, EffectKind, Effects};
use crate::enemies::{Enemies, EnemyArt, EnemyAtlas};
use crate::inventory::{Inventory, Lit, kind};
use crate::lifts::Lift;
use crate::lighting::Lights;
pub use crate::logic::Said;
use crate::logic::{Logic, World};
use crate::objects::{self, Props};
use crate::panels::{self, Panel, Panels};
use crate::pickups::{Item, Pickups};
use crate::vents::Vents;
use trilogy_formats::psxt::{self, Depth, PAGE_SIZE, TextureFile};

/// Eye height above the floor, in world units (a cell is 512).
pub const EYE_HEIGHT: f32 = 640.0;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub layer: u32,
    /// Which light colour shades it: the face's light times four, plus the corner.
    pub light: u32,
}

#[derive(Debug, Default)]
pub struct Scene {
    pub vertices: Vec<Vertex>,
    /// Triangles: `opaque` first, then `see_through` (drawn blended, after everything else).
    pub indices: Vec<u32>,
    pub opaque: Range<u32>,
    pub see_through: Range<u32>,
    /// `PAGE_SIZE` × `PAGE_SIZE` RGBA pixels each: a texture page through one of its palette banks.
    pub layers: Vec<Vec<u8>>,
    /// The cell the player starts in ([`Scene::start`]).
    start_cell: (u16, u16),
    /// Which way to look at the start, in radians (0 looks along +z): along the longest run of open cells.
    pub start_yaw: f32,
    /// The cells, for walking; doors change them as they open and close.
    pub grid: Grid,
    /// The doors and lifts, their models among `vertices`.
    pub doors: Vec<Door>,
    pub lifts: Vec<Lift>,
    /// The switches on walls, their looks among `vertices`.
    pub panels: Panels,
    /// The things to pick up, their models among `vertices`, and what the player carries.
    pub pickups: Pickups,
    /// Level enemies (`1..=14`), their billboard quads among `vertices`, and kill tallies.
    pub enemies: Enemies,
    /// Steam and flame vents (`16..=19`), their placeholder quads among `vertices`, their puffs and shut tallies.
    pub vents: Vents,
    /// Transient effects (blasts, smoke, glass) and the player's thrown grenades.
    pub effects: Effects,
    /// The sounds the scene asked for since the app last drained them.
    pub cues: Vec<Cue>,
    /// The player's rounds in flight.
    pub projectiles: Vec<Projectile>,
    /// The rounds' own 30 Hz clock: however many frames pass, the flight ticks with the game.
    projectile_clock: Clock,
    /// What the shots said while they flew through action cells (drained with [`Changes`]).
    pub projectile_said: Vec<Said>,
    /// The destructible map objects (crates, barrels, barriers and the rest), their models or faces among
    /// `vertices`, and destruction tallies.
    pub props: Props,
    pub inventory: Inventory,
    /// Clock running the player's timers and floor damage at 30 ticks a second.
    player_clock: Clock,
    /// The secret areas the player has been in (byte 5 of a cell names the one it is part of, 0 none).
    pub secrets: HashSet<u8>,
    /// What the level's actions do.
    pub logic: Logic,
    pub lights: Lights,
    pub animations: Animations,
    /// The faces with animated textures, their vertices together in `animated_vertices`.
    animated: Vec<AnimatedFace>,
    pub animated_vertices: Range<usize>,
    /// Where each frame an animation can show is.
    frames: HashMap<u16, Placed>,
    /// Faces left out: damaged, or naming a texture the file does not have.
    pub skipped: usize,
    /// Tables of the level that could not be read: the scene does without them.
    pub problems: Vec<String>,
    /// Room for sorting the see-through triangles, kept from frame to frame.
    sorting: Vec<(f32, [u32; 3])>,
}

/// A face whose texture is an animation's frame. Until its slot shows a frame the texture file has, its corners
/// are drawn together at one point (nothing is drawn); `positions` is where they go.
#[derive(Debug, Clone)]
struct AnimatedFace {
    vertices: Range<usize>,
    slot: usize,
    face: Face,
    corners: usize,
    positions: Vec<[f32; 3]>,
}

/// What changed as the scene ran on: the lights, the vertices of faces that show a new frame, those of switches
/// that changed their look, those of the pickups, those of destructibles, vents and drops that appeared or
/// went out, and the sounds the player is to hear.
#[derive(Debug, Default)]
pub struct Changes {
    pub lights: bool,
    pub vertices: Option<Range<usize>>,
    pub panels: Vec<Range<usize>>,
    pub pickups: Option<Range<usize>>,
    pub objects: Vec<Range<usize>>,
    pub cues: Vec<Cue>,
    /// What shots said while they flew through action cells (the exit ends the mission).
    pub said: Vec<Said>,
}

/// A round in flight, by the game's own recovered rules (speeds, lifetimes, damages and the late-flight half
/// damage).
#[derive(Debug, Clone, Copy)]
pub struct Projectile {
    /// The game's projectile kind: 0 pistol, 1 shotgun, 2 pulse, 3 flame, 4 smartgun.
    pub kind: u8,
    /// The weapon that fired it (for the objects' damage rules).
    pub weapon: usize,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub life: u8,
    pub max_life: u8,
    pub damage: i32,
    /// The cell whose BY_SHOT action this round last ran (once per cell, whatever its substeps).
    pub last_action: Option<(u16, u16)>,
}

impl Scene {
    /// Puts the see-through triangles in the order they are drawn in, seen from `eye`: the farthest first, so that
    /// each is blended over the ones behind it (by the middle of each triangle; ties keep their order). Returns
    /// whether the order changed, for the GPU's copy to follow.
    pub fn sort_see_through(&mut self, eye: [f32; 3]) -> bool {
        let range = self.see_through.start as usize..self.see_through.end as usize;
        let eye = Vec3::from(eye);
        let vertices = &self.vertices;
        let corner = |i: u32| {
            vertices
                .get(i as usize)
                .map_or(eye, |v| Vec3::from(v.position))
        };
        self.sorting.clear();
        let (triangles, _) = self.indices[range.clone()].as_chunks::<3>();
        self.sorting.extend(triangles.iter().map(|&t| {
            let middle = (corner(t[0]) + corner(t[1]) + corner(t[2])) / 3.0;
            (middle.distance_squared(eye), t)
        }));
        self.sorting.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut changed = false;
        let (slots, _) = self.indices[range].as_chunks_mut::<3>();
        for (slot, (_, triangle)) in slots.iter_mut().zip(&self.sorting) {
            if slot != triangle {
                *slot = *triangle;
                changed = true;
            }
        }
        changed
    }

    /// Eye position at the start cell, on its floor as it is now (a lift there may have moved it).
    pub fn start(&self) -> [f32; 3] {
        let (x, y, z) = self.grid.cell_centre(self.start_cell.0, self.start_cell.1);
        [x as f32, y as f32 + EYE_HEIGHT, z as f32]
    }

    /// The player, at `at` (x, z), is in the cell they are in: its action runs as they walk in. Returns what they
    /// are told.
    pub fn walk_into(&mut self, at: [f32; 2]) -> Vec<Said> {
        let cell = self.grid.cell_at(at[0] as i32, at[1] as i32);
        let action = cell.map_or(0, |(cell, _, _)| cell.action());
        // As the game (0x4ec3d): being in a cell finds the secret area it is part of.
        if let Some(secret) = cell.map(|(cell, _, _)| cell.secret())
            && secret != 0
        {
            self.secrets.insert(secret);
        }
        let (logic, mut world) = self.world();
        let said = logic.walk_into(action, &mut world);
        if said.contains(&Said::VentClosed) {
            self.cues.push(Cue::Play("1202-nit"));
        }
        said
    }

    /// Fires a shot of weapon `weapon` from `origin` along `direction` with damage `damage`: flashes the level
    /// lights, traverses every grid cell via 2D DDA triggering any `BY_SHOT` cell actions up to the first enemy,
    /// vent, destructible object, wall, diagonal wall, floor or ceiling. A killed enemy drops its pickup; a shot
    /// into an object's cell damages it (a barrel in a wall takes the hit where the wall stops the shot).
    pub fn shoot(
        &mut self,
        origin: [f32; 3],
        direction: [f32; 3],
        _damage: i32,
        weapon: usize,
    ) -> Vec<Said> {
        // The weapon's own sound: a new fire cuts the same sound's tail; the flamethrower's is a looping stream.
        if let Some(name) = ["0101sele", "0201ripl", "0301puls", "0501flam", "0601hand"].get(weapon)
        {
            self.cues.push(Cue::Weapon {
                name,
                looping: weapon == 3,
            });
        }
        self.lights.flash();
        let dir = Vec3::from(direction).normalize_or_zero();
        if dir.length_squared() == 0.0 {
            return Vec::new();
        }
        // The game's own constructors: kinds, damages, lifetimes and staggered speeds per weapon.
        let (kind, damage, life, speeds): (u8, i32, u8, &[f32]) = match weapon {
            0 => (0, 16, 20, &[256.0]),
            1 => (1, 80, 16, &[256.0]),
            2 => (2, 96, 28, &[256.0, 384.0, 512.0]),
            3 => (3, 80, 15, &[160.0, 192.0]),
            _ => (4, 160, 28, &[256.0, 384.0, 512.0]),
        };
        for (index, &speed) in speeds.iter().enumerate() {
            let velocity = [dir.x * speed, dir.y * speed, dir.z * speed];
            let position = [
                origin[0] + dir.x * (index as f32 * 32.0),
                origin[1] + dir.y * (index as f32 * 32.0),
                origin[2] + dir.z * (index as f32 * 32.0),
            ];
            let max_life = life.saturating_sub(index as u8);
            self.projectiles.push(Projectile {
                kind,
                weapon,
                position,
                velocity,
                life: max_life,
                max_life,
                damage,
                last_action: None,
            });
            self.effects.spawn(EffectKind::Bullet, position, [0.0; 3]);
        }
        Vec::new()
    }

    /// Steps the player's rounds on at 30 Hz: they fly, trigger the action cells they pass, stop at walls and
    /// damage the objects and enemies they reach. A round past half its life hurts enemies for half its damage,
    /// as the game has it (its objects take the full damage).
    pub fn step_projectiles(&mut self) {
        let mut next = Vec::with_capacity(self.projectiles.len());
        for mut projectile in std::mem::take(&mut self.projectiles) {
            projectile.life = projectile.life.saturating_sub(1);
            if projectile.life == 0 {
                continue;
            }
            let steps = projectile
                .velocity
                .iter()
                .map(|v| v.abs())
                .fold(0.0f32, f32::max)
                .div_euclid(32.0)
                .max(1.0) as usize;
            let dir = Vec3::from(projectile.velocity).normalize_or_zero();
            let step_len = (projectile.velocity[0].powi(2)
                + projectile.velocity[1].powi(2)
                + projectile.velocity[2].powi(2))
            .sqrt()
                / steps as f32;
            let mut hit = false;
            for _ in 0..steps {
                let [dx, dy, dz] = projectile.velocity;
                let before = projectile.position;
                projectile.position = [
                    before[0] + dx / steps as f32,
                    before[1] + dy / steps as f32,
                    before[2] + dz / steps as f32,
                ];
                let (x, z) = (
                    projectile.position[0].round() as i32,
                    projectile.position[2].round() as i32,
                );
                // Outside the level the round just keeps flying until it comes in.
                let Some((cell, _, _)) = self.grid.cell_at(x, z) else {
                    continue;
                };
                let Some((cx, cz)) = self.grid.locate(x, z) else {
                    continue;
                };
                let action = cell.action();
                let solid = cell.solid();
                let occupant = cell.0[12];
                let ceiling = cell.ceiling();
                let _ = cell;
                // The floor and ceiling at this exact spot (half-steps and ramps raise them along the cell).
                let floor = crate::walk::floor(&self.grid, [x as f32, z as f32]).unwrap_or(0);
                // An object in the cell stops the round at its own height (barriers, windows and grates at any);
                // this comes before the wall stop, so a barrel standing in a wall cell still takes the shot.
                if occupant != 0 && occupant < 255 {
                    let limit = match occupant {
                        21 | 28 | 29 => i32::MAX,
                        25 => 1024,
                        _ => 512,
                    };

                    if (projectile.position[1] - floor as f32).abs() <= limit as f32
                        && let Some(index) = self.props.at_cell(&self.grid, cx, cz)
                    {
                        self.props.hit(
                            index,
                            projectile.position[1],
                            floor,
                            projectile.damage,
                            projectile.weapon,
                        );
                        hit = true;
                        break;
                    }
                }
                if solid
                    || ceiling <= floor
                    || projectile.position[1] < floor as f32
                    || projectile.position[1] > ceiling as f32
                {
                    hit = true;
                    break;
                }
                // A cell's BY_SHOT action runs once, when the round enters it.
                if action != 0 && projectile.last_action != Some((cx, cz)) {
                    projectile.last_action = Some((cx, cz));
                    let (logic, mut world) = self.world();
                    let step_said = logic.shot_into(action, &mut world);
                    let exited = step_said.contains(&Said::Exit);
                    self.projectile_said.extend(step_said);
                    if exited {
                        hit = true;
                        break;
                    }
                }
                // The nearest of what stands in the way takes the round: a vent pipe (the game's own way is an
                // area blast; shots breaking intact pipes is this viewer's rule since stage 4.4) or a living
                // enemy, which stops it and takes the game's damage (half past half the life).
                let vent_hit = self.vents.find_hit(before, dir, step_len + 1.0);
                let enemy_hit = self
                    .enemies
                    .find_hit(before, dir, step_len + 1.0, &self.grid);
                match (enemy_hit, vent_hit) {
                    (Some((_, enemy_t)), Some((vent, vent_t))) if vent_t <= enemy_t => {
                        self.vents.damage(vent, projectile.damage);
                        hit = true;
                        break;
                    }
                    (Some((enemy, _)), _) => {
                        let damage = if projectile.life >= projectile.max_life / 2 {
                            projectile.damage
                        } else {
                            projectile.damage / 2
                        };
                        let enemy_at = self.enemies.position(enemy);
                        let died = self.enemies.damage_enemy(enemy, damage, &self.grid);
                        if died.is_some()
                            && matches!(self.enemies.kind(enemy), Some(2 | 3))
                            && let Some([ex, ez]) = enemy_at
                        {
                            self.cues.push(Cue::PlayAt {
                                name: "1605dies",
                                x: ex,
                                z: ez,
                            });
                        }
                        if let Some(Some((pickup, at))) = died {
                            self.pickups
                                .drop_at(pickup, at, &self.grid, &mut self.vertices);
                        }
                        hit = true;
                        break;
                    }
                    (None, Some((vent, _))) => {
                        self.vents.damage(vent, projectile.damage);
                        hit = true;
                        break;
                    }
                    (None, None) => {}
                }
            }
            if !hit && projectile.kind != 3 {
                self.effects
                    .spawn(EffectKind::Bullet, projectile.position, [0.0; 3]);
            }
            if !hit {
                next.push(projectile);
            }
        }
        self.projectiles = next;
    }

    /// What the mission assessment shows when the level's exit is reached, in percent (`TRILOGY.EXE` at 0x3c430):
    /// the aliens killed (of kinds 1 to 14), the secret areas found, and what the mission asks done (`kinds`,
    /// [`Scene::objectives`]). A level without secret areas has them all found; secret areas are numbered from 1:
    /// as many as the highest number (0x4fa50).
    pub fn assessment(&self, kinds: &[u8]) -> [u8; 3] {
        let killed = self.enemies.killed_aliens();
        let aliens = self.enemies.total_aliens();
        let aliens = match killed {
            0 => 0,
            killed => campaign::percent(killed.min(aliens), aliens),
        };
        let secrets = self.grid.cells.iter().map(|cell| cell.secret()).max();
        let found = self.secrets.iter().filter(|&&id| id != 0).count();
        let secrets = campaign::percent(found, usize::from(secrets.unwrap_or(0)));
        [aliens, secrets, self.objectives(kinds)]
    }

    /// The player, at `at` (x, z) with their feet at `feet` looking along `ahead` (x, z), uses the switch or the
    /// door in front of them. Returns what they are told.
    pub fn use_ahead(&mut self, at: [f32; 2], feet: f32, ahead: [f32; 2]) -> Vec<Said> {
        let (logic, mut world) = self.world();
        let said = logic.use_ahead(at, feet, ahead, &mut world);
        if said.contains(&Said::VentClosed) {
            self.cues.push(Cue::Play("1202-nit"));
        }
        said
    }

    /// How much of what a mission asks (`kinds`, [`campaign::objectives`]) the player has done here, in percent.
    /// Aliens killed (`1..=14`), vents shut (`16..=19`), objects destroyed and identity tags picked up count as
    /// they happen; tags a crate or an enemy can still drop count as attainable.
    pub fn objectives(&self, kinds: &[u8]) -> u8 {
        let (mut done, mut total) = (0, 0);
        for &kind in kinds {
            let (d, t) = match kind {
                kind if campaign::SWITCHES.contains(&kind) => {
                    let panels = self.panels.panels.iter().filter(|p| p.kind == kind);
                    let counted = panels.clone().filter(|p| p.counted).count();
                    (counted, panels.count())
                }
                campaign::DOORS => (
                    self.doors.iter().filter(|door| door.counted()).count(),
                    self.doors.len(),
                ),
                campaign::LIFTS => (
                    self.lifts.iter().filter(|lift| lift.used).count(),
                    self.lifts.len(),
                ),
                campaign::TAGS => (usize::from(self.inventory.tags), self.pickups.total_tags()),
                kind if (1..=14).contains(&kind) => {
                    let total = self.enemies.total(kind);
                    (self.enemies.killed(kind).min(total), total)
                }
                kind if (16..=19).contains(&kind) => {
                    let total = self.vents.total(kind);
                    (self.vents.shut(kind).min(total), total)
                }
                kind if campaign::OBJECTS.contains(&kind) => {
                    let total = self.props.total(kind);
                    // The game does not count a window's (28) shattering towards its tally.
                    let done = if kind == 28 {
                        0
                    } else {
                        self.props.destroyed(kind)
                    };
                    (done.min(total), total)
                }
                _ => (0, 0),
            };
            done += d;
            total += t;
        }
        campaign::percent(done, total)
    }

    /// The player, at `origin` looking along `direction`, throws one secondary weapon: the pulse rifle's
    /// grenade, or a seismic charge with anything else in hand. Returns whether one was thrown (one is spent).
    pub fn throw_grenade(&mut self, origin: [f32; 3], direction: [f32; 3]) -> bool {
        // A full projectile pool would swallow the spent charge: refuse before spending it.
        if !self.effects.can_throw() {
            return false;
        }
        let weapon = self.inventory.weapon;
        if !self.inventory.use_secondary(weapon) {
            return false;
        }
        let dir = Vec3::from(direction).normalize_or_zero();
        if dir.length_squared() == 0.0 {
            return true;
        }
        let speed = effects::THROW_SPEED;
        let velocity = [dir.x * speed, dir.y * speed + speed, dir.z * speed];
        self.effects.throw(origin, velocity)
    }

    /// The player, their feet at `feet`, picks up what lies near them and they want. Returns what they are told.
    pub fn pick_up(&mut self, feet: [f32; 3]) -> Vec<Said> {
        let said: Vec<Said> = self
            .pickups
            .pick_up(feet, &self.grid, &mut self.inventory, &mut self.vertices)
            .into_iter()
            .map(Said::PickedUp)
            .collect();
        if !said.is_empty() {
            self.cues.push(Cue::Play("pickup"));
        }
        said
    }

    fn world(&mut self) -> (&mut Logic, World<'_>) {
        let Scene {
            logic,
            grid,
            doors,
            lifts,
            lights,
            animations,
            panels,
            pickups,
            enemies,
            vents,
            inventory,
            ..
        } = self;
        (
            logic,
            World {
                grid,
                doors,
                lifts,
                lights,
                animations,
                panels,
                pickups,
                enemies,
                vents,
                inventory,
            },
        )
    }

    /// Orients all enemy billboards immediately towards `camera_right`.
    pub fn place_enemies(&mut self, camera_right: [f32; 3]) -> Option<Range<usize>> {
        self.enemies
            .place(&self.grid, &mut self.vertices, camera_right)
    }

    /// Advances enemies (AI, movement, attacks, pain/death animations) by `seconds` and refreshes billboards.
    pub fn update_enemies(
        &mut self,
        seconds: f32,
        player: [f32; 3],
        camera_right: [f32; 3],
    ) -> Option<Range<usize>> {
        self.enemies.update(
            seconds,
            player,
            &self.grid,
            &mut self.inventory,
            &mut self.vertices,
            camera_right,
        )
    }

    /// Switches on a shoulder lamp, or night-vision goggles when carrying no lamp, updating the lights.
    pub fn use_light(&mut self) -> Option<Lit> {
        let lit = self.inventory.use_light()?;
        match lit {
            Lit::Lamp => self.lights.start_lamp(),
            Lit::Goggles => self.lights.start_goggles(),
        }
        Some(lit)
    }

    /// Runs the player's timers and standing-floor damage on by `seconds` (30 ticks a second).
    pub fn update_player(&mut self, seconds: f32, standing_floor: Option<u8>) {
        for _ in 0..self.player_clock.run(seconds) {
            if self.inventory.tick() {
                self.lights.fade_light();
            }
            if let Some(kind) = standing_floor {
                self.inventory.floor_damage(kind);
            }
        }
    }

    /// Runs the lights, animated textures, switches, pickups, destructible objects, vents, effects and grenades on
    /// by `seconds`. `player` is where the player stands: a barrel's blast and the vent hazards hurt them there.
    pub fn update(&mut self, seconds: f32, player: [f32; 3]) -> Changes {
        let lights = self.lights.update(seconds);
        let panels = self.panels.update(seconds, &mut self.vertices);
        let pickups = self.pickups.update(seconds, &self.grid, &mut self.vertices);
        let slots = self.animations.update(seconds);
        let mut objects = Vec::new();
        // Objects whose destruction delay ran out: their cells freed, their vertices hidden, their contents
        // dropped (or their blast applied), their going out shown.
        let mut drops: Vec<(usize, [f32; 2])> = Vec::new();
        for finish in self.props.update(seconds) {
            let objects::Finish {
                kind,
                at,
                cells,
                vertices,
                drop1,
                drop2,
                spawns_enemy,
                exploded,
            } = finish;
            for &(cx, cz) in &cells {
                if let Some(cell) = self.grid.cell_mut(cx, cz) {
                    cell.clear_object();
                }
            }
            for range in vertices {
                objects::hide(&mut self.vertices, range.clone());
                // An animated barrier face remembers where to draw itself; it must stay hidden too.
                for face in &mut self.animated {
                    if range.start <= face.vertices.start
                        && face.vertices.end <= range.end
                        && let Some(&position) = face.positions.first()
                    {
                        face.positions.fill(position);
                    }
                }
                objects.push(range);
            }
            let floor = self.grid.floor_at(at[0] as i32, at[1] as i32).unwrap_or(0) as f32;
            if exploded {
                self.effects
                    .spawn(EffectKind::Flame, [at[0], floor, at[1]], [0.0; 3]);
                self.cues.push(Cue::PlayAt {
                    name: "5001barr",
                    x: at[0],
                    z: at[1],
                });
                if let Some(&(cx, cz)) = cells.first()
                    && self
                        .grid
                        .locate(player[0].round() as i32, player[2].round() as i32)
                        == Some((cx, cz))
                {
                    self.inventory.hurt(50);
                }
                self.blast(&cells, player, &mut drops);
                continue;
            }
            self.cues.push(Cue::PlayAt {
                name: if kind == 28 { "5003watr" } else { "5003brik" },
                x: at[0],
                z: at[1],
            });
            self.effects
                .spawn(EffectKind::Smoke, [at[0], floor, at[1]], [0.0; 3]);
            // A broken window throws its shards.
            if kind == 28 {
                self.effects.spawn(
                    EffectKind::Glass,
                    [at[0], floor + 384.0, at[1]],
                    [96.0, 128.0, 0.0],
                );
                self.effects.spawn(
                    EffectKind::Glass,
                    [at[0], floor + 384.0, at[1]],
                    [-96.0, 128.0, 0.0],
                );
            }
            if spawns_enemy {
                if let Some(enemy) = drop1
                    && let Some(range) =
                        self.enemies
                            .spawn_at(enemy, at, &self.grid, &mut self.vertices)
                {
                    objects.push(range);
                }
            } else if let Some(pickup) = drop1 {
                drops.push((pickup, at));
            }
            // The second drop comes out however the first was released.
            if let Some(pickup) = drop2 {
                drops.push((pickup, at));
            }
        }
        // Grenades fly; the ones that went off blast where they landed.
        let (effect_ranges, explosions) =
            self.effects.update(seconds, &self.grid, &mut self.vertices);
        objects.extend(effect_ranges);
        for explosion in explosions {
            let floor = self
                .grid
                .floor_at(explosion.at[0] as i32, explosion.at[2] as i32)
                .unwrap_or(0) as f32;
            self.effects.spawn(
                EffectKind::Flame,
                [explosion.at[0], floor, explosion.at[2]],
                [0.0; 3],
            );
            self.effects.spawn(
                EffectKind::Smoke,
                [explosion.at[0], floor, explosion.at[2]],
                [0.0; 3],
            );
            // Outside the grid the game recycles the projectile quietly: no blast, no direct hits.
            let Some((cx, cz)) = explosion.cell else {
                continue;
            };
            self.cues.push(Cue::PlayAt {
                name: "5002seis",
                x: explosion.at[0],
                z: explosion.at[2],
            });
            // What stands in the cell takes the direct hit (the blast itself reaches only the cells around): the
            // object by its owner (the cell's byte holds 255 past the 255th, the owners map the full index), and
            // the enemies standing there by their own positions.
            if let Some(index) = self.props.at_cell(&self.grid, cx, cz) {
                self.props
                    .start_destruction(index, objects::DESTRUCTION_TICKS);
            }
            for index in self.enemies.living_in_cell(&self.grid, cx, cz) {
                if self.enemies.is_queen(index) {
                    continue;
                }
                let enemy_at = self.enemies.position(index);
                let died = self.enemies.damage_enemy(index, 16, &self.grid);
                if died.is_some()
                    && matches!(self.enemies.kind(index), Some(2 | 3))
                    && let Some([x, z]) = enemy_at
                {
                    self.cues.push(Cue::PlayAt {
                        name: "1605dies",
                        x,
                        z,
                    });
                }
                if let Some(Some((pickup, at))) = died {
                    drops.push((pickup, at));
                }
            }
            self.blast_at((cx, cz), player, &mut drops);
        }
        // The player's rounds fly, one game tick each however the frames come.
        for _ in 0..self.projectile_clock.run(seconds) {
            self.step_projectiles();
        }
        // Vents blow; their puffs fly and hurt, and the broken pipes hiss and roar.
        objects.extend(self.vents.update(
            seconds,
            player,
            &self.grid,
            &mut self.inventory,
            &mut self.vertices,
            &mut self.cues,
        ));
        if let Some(range) = self.vents.place(&mut self.vertices) {
            objects.push(range);
        }
        // Everything dropped this tick comes out now.
        for (pickup, at) in drops {
            if let Some(range) = self
                .pickups
                .drop_at(pickup, at, &self.grid, &mut self.vertices)
            {
                objects.push(range);
            }
        }
        let mut any = false;
        let mut moved = vec![false; slots.iter().max().map_or(0, |&s| s + 1)];
        for slot in slots {
            moved[slot] = true;
        }
        for face in &self.animated {
            if !moved.get(face.slot).copied().unwrap_or(false) {
                continue;
            }
            let Some(&texture) = self
                .animations
                .frame(face.slot)
                .and_then(|frame| self.frames.get(&frame))
            else {
                continue;
            };
            let uvs = corner_uvs(&face.face, face.corners, texture, false);
            for ((vertex, uv), &position) in self.vertices[face.vertices.clone()]
                .iter_mut()
                .zip(uvs)
                .zip(&face.positions)
            {
                vertex.position = position;
                vertex.uv = uv;
                vertex.layer = texture.layer;
            }
            any = true;
        }
        Changes {
            lights,
            vertices: any.then(|| self.animated_vertices.clone()),
            panels,
            pickups,
            objects,
            cues: std::mem::take(&mut self.cues),
            said: std::mem::take(&mut self.projectile_said),
        }
    }

    /// A blast (a barrel's, or a grenade's): it kills what stands in the cells around it (a Queen shrugs it
    /// off), starts the destruction of the objects there, and hurts the player when they are in reach. The blast
    /// does not go through walls, closed doors or far away in height, and a second ring of cells only where the
    /// first is open.
    fn blast(
        &mut self,
        cells: &[(u16, u16)],
        player: [f32; 3],
        drops: &mut Vec<(usize, [f32; 2])>,
    ) {
        let Some(&(cx, cz)) = cells.first() else {
            return;
        };
        self.blast_at((cx, cz), player, drops);
    }

    /// [`Scene::blast`] about one cell.
    fn blast_at(
        &mut self,
        (cx, cz): (u16, u16),
        player: [f32; 3],
        drops: &mut Vec<(usize, [f32; 2])>,
    ) {
        let Some(source) = self.grid.cell(cx, cz) else {
            return;
        };
        let floor = source.floor();
        let cell_at = |dx: i32, dz: i32| {
            let (x, z) = (i32::from(cx) + dx, i32::from(cz) + dz);
            (x >= 0 && z >= 0).then_some((x as u16, z as u16))
        };
        // The first ring: the eight cells around the barrel. The second reaches two cells out, but only past a
        // first-ring cell the blast went through.
        let ring = [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ];
        let mut open_ring = [false; 8];
        for (i, &(dx, dz)) in ring.iter().enumerate() {
            open_ring[i] = cell_at(dx, dz).is_some_and(|(x, z)| {
                self.grid
                    .cell(x, z)
                    .is_some_and(|cell| blast_cell_open(cell, floor))
            });
        }
        for at in ring.into_iter().filter_map(|(dx, dz)| cell_at(dx, dz)) {
            self.blast_cell(at, floor, false, player, drops);
        }
        for dx in -2..=2i32 {
            for dz in -2..=2i32 {
                if dx.abs().max(dz.abs()) != 2 {
                    continue;
                }
                let Some(path) = ring
                    .iter()
                    .position(|&(px, pz)| (px, pz) == (dx.clamp(-1, 1), dz.clamp(-1, 1)))
                else {
                    continue;
                };
                if !open_ring[path] {
                    continue;
                }
                if let Some(at) = cell_at(dx, dz) {
                    self.blast_cell(at, floor, true, player, drops);
                }
            }
        }
    }

    /// What a barrel's blast does to one cell around it, when the blast reaches there at all.
    fn blast_cell(
        &mut self,
        at: (u16, u16),
        floor: i32,
        far: bool,
        player: [f32; 3],
        drops: &mut Vec<(usize, [f32; 2])>,
    ) {
        if !self
            .grid
            .cell(at.0, at.1)
            .is_some_and(|cell| blast_cell_open(cell, floor))
        {
            return;
        }
        if let Some(index) = self.props.at_cell(&self.grid, at.0, at.1) {
            self.props
                .start_destruction(index, if far { 15 } else { 7 });
        }
        for enemy in self.enemies.living_in_cell(&self.grid, at.0, at.1) {
            if self.enemies.is_queen(enemy) {
                continue;
            }
            if let Some(Some((pickup, at))) = self.enemies.damage_enemy(enemy, i32::MAX, &self.grid)
            {
                drops.push((pickup, at));
            }
        }
        if self
            .grid
            .locate(player[0].round() as i32, player[2].round() as i32)
            == Some(at)
        {
            self.inventory.hurt(if far { 25 } else { 50 });
        }
    }
}

/// Whether a barrel's blast goes through `cell` (as the game's recovered blast does): not a wall, not a shut
/// door, and near the barrel's own floor.
fn blast_cell_open(cell: &trilogy_formats::level::Cell, floor: i32) -> bool {
    cell.kind() < 20
        && (cell.kind() != 6 || cell.ceiling() - cell.floor() >= 8 * 32)
        && (cell.floor() - floor).abs() <= 12 * 32
}

/// Where a texture is: its layer and the rectangle on it, in texture coordinates.
#[derive(Debug, Clone, Copy)]
pub struct Placed {
    pub layer: u32,
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Turns texture numbers into layers, making each layer the first time a page and bank are used. The level's
/// texture file is the first; others (the switches') may follow.
struct Textures<'a> {
    files: Vec<&'a TextureFile>,
    /// Every rectangle of each file, in page order: (page, rectangle). A face's texture number indexes this.
    rects: Vec<Vec<(usize, psxt::Rect)>>,
    /// (file, page, bank) to layer.
    layers: HashMap<(usize, usize, usize), u32>,
    pixels: Vec<Vec<u8>>,
}

impl<'a> Textures<'a> {
    fn new(files: Vec<&'a TextureFile>) -> Self {
        let rects = files
            .iter()
            .map(|file| {
                file.pages
                    .iter()
                    .enumerate()
                    .flat_map(|(i, page)| page.rects.iter().map(move |r| (i, *r)))
                    .collect()
            })
            .collect();
        Self {
            files,
            rects,
            layers: HashMap::new(),
            pixels: Vec::new(),
        }
    }

    /// Where texture `texture` of the level's file is.
    fn place(&mut self, texture: u16) -> Option<Placed> {
        self.place_in(0, texture)
    }

    /// Where texture `texture` of file `file` is.
    fn place_in(&mut self, file: usize, texture: u16) -> Option<Placed> {
        let &(page_number, rect) = self.rects.get(file)?.get(usize::from(texture))?;
        let page = &self.files[file].pages[page_number];
        // On a 4-bit page the rectangle picks a palette bank; 8-bit pages have one.
        let bank = match page.depth {
            Depth::Bits4 => usize::from(rect.palette).min(page.banks.len() - 1),
            Depth::Bits8 => 0,
        };
        let layer = *self
            .layers
            .entry((file, page_number, bank))
            .or_insert_with(|| {
                self.pixels.push(page.to_rgba(bank));
                self.pixels.len() as u32 - 1
            });
        // Texel centres, so that nearest sampling stays inside the rectangle.
        let size = PAGE_SIZE as f32;
        let (x, y) = (f32::from(rect.x), f32::from(rect.y));
        Some(Placed {
            layer,
            left: (x + 0.5) / size,
            top: (y + 0.5) / size,
            right: (x + f32::from(rect.width) - 0.5) / size,
            bottom: (y + f32::from(rect.height) - 0.5) / size,
        })
    }
}

/// Texture coordinates of a face's corners, in the order the corners are stored. A map's triangle takes the same
/// corners whatever its flags (flag 2 mirrors only quads); a model's face (`model`) has its own two cases, flag 2
/// and flag 11 (mirrored).
fn corner_uvs(face: &Face, corners: usize, t: Placed, model: bool) -> [[f32; 2]; 4] {
    let (l, r, top, b) = (t.left, t.right, t.top, t.bottom);
    let mirrored = [[r, b], [l, b], [l, top], [r, top]];
    match (model, face.flags) {
        (true, 2) => [[l, b], [r, top], [l, top], [l, top]],
        (true, 11) => mirrored,
        _ if corners == 3 => [[l, top], [r, top], [l, b], [l, b]],
        (false, 2) => mirrored,
        _ => [[l, b], [r, b], [r, top], [l, top]],
    }
}

/// Where a face's vertices are among the scene's: the first, and how many (its corners).
type Added = (u32, usize);

/// Adds the vertices of a face whose corners are where `point` puts the vertices it names, its texture from
/// `texture` (asked only once the corners are known to be there). `None`, adding nothing, for a damaged face or no
/// texture. Its triangles are added apart ([`add_triangles`]).
fn add_face(
    scene: &mut Scene,
    texture: impl FnOnce() -> Option<Placed>,
    face: &Face,
    vertices: &[level::Vertex],
    point: impl Fn(level::Vertex) -> [f32; 3],
    model: bool,
) -> Option<Added> {
    let (corners, count) = face.corners(vertices.len())?;
    let texture = texture()?;
    let uvs = corner_uvs(face, count, texture, model);
    let light = u32::from(face.light & 127) * 4;
    let first = scene.vertices.len() as u32;
    scene.vertices.extend(
        corners[..count]
            .iter()
            .zip(uvs)
            .zip(0..)
            .map(|((&i, uv), corner)| Vertex {
                position: point(vertices[i]),
                uv,
                layer: texture.layer,
                light: light + corner,
            }),
    );
    Some((first, count))
}

/// Adds the triangles of a face whose vertices were added: to the scene's, or to `see_through` for a face drawn
/// blended (blended faces are drawn in the order they come).
fn add_triangles(
    scene: &mut Scene,
    see_through: &mut Vec<u32>,
    face: &Face,
    (first, count): Added,
) {
    let triangles: &[u32] = if count == 3 {
        &[0, 1, 2]
    } else {
        &[0, 1, 2, 0, 2, 3]
    };
    let target = if face.see_through() {
        see_through
    } else {
        &mut scene.indices
    };
    target.extend(triangles.iter().map(|i| first + i));
}

/// The texture of an animated face before its slot shows a frame there is: none, the face is not drawn.
const HIDDEN: Placed = Placed {
    layer: 0,
    left: 0.0,
    top: 0.0,
    right: 0.0,
    bottom: 0.0,
};

/// How far above the floor a door's or a lift's model stands.
const MODEL_RAISED: f32 = 16.0;

/// The models of a level's doors and lifts, by number ([`level::Door::model`], [`level::Lift::model`]), and those
/// of the switches on its walls and of the pickups, with their textures.
#[derive(Debug, Default)]
pub struct Models {
    pub doors: HashMap<u8, Model>,
    pub lifts: HashMap<u8, Model>,
    pub switches: Option<Switches>,
    pub pickups: Option<PickupModels>,
}

/// The pickups' models (`GFX/PICKMOD.BND`, by kind) and textures (`GFX/PICKGFX.BND`).
#[derive(Debug)]
pub struct PickupModels {
    pub models: HashMap<u8, Model>,
    pub textures: TextureFile,
}

/// How large each kind of pickup is drawn, of its model's size; kinds past these, as most. These are the game's own
/// sizes, from the table its program keeps for them (`TRILOGY.EXE` of the PC version, at 0xBB268: fixed-point scales,
/// 4096 for 1): numbers of how the game behaves, as the limits and distances elsewhere here are. The program is not
/// on the disc, so they cannot be read from the player's copy as the models are.
const PICKUP_SCALES: [f32; 26] = [
    1.0, 1.0, 1.0, 1.0, 1.25, 0.25, 1.75, 1.75, 1.75, 1.75, 1.75, 1.75, 1.75, 1.75, 1.75, 1.75,
    1.75, 0.75, 2.75, 2.75, 2.5, 2.0, 1.75, 1.75, 1.75, 1.75,
];
const PICKUP_SCALE: f32 = 1.75;

/// How far above the floor a pickup turns: a medikit higher (the game's own heights, from the table after the
/// scales).
fn pickup_above(kind: u8) -> f32 {
    if kind == kind::MEDIKIT { 96.0 } else { 64.0 }
}

/// The switches' models (`GFX/OBJ3D.BND`, by number) and textures (`LANGUAGE/PNL0GFX?.BND`, or `PNL1` for the
/// alien ones).
#[derive(Debug)]
pub struct Switches {
    pub models: HashMap<u8, Model>,
    pub textures: TextureFile,
    /// The alien ones: their models come 16 after the others'.
    pub alien: bool,
}

/// How large a switch is drawn, of its model's size.
const SWITCH_SCALE: f32 = 0.875;

/// The first of the four models of a switch of kind `kind` (see [`panels::LOOKS`]), if it is drawn so.
fn switch_model(kind: u8, alien: bool) -> Option<u8> {
    let model = match kind {
        22 => 11,
        24 => 3,
        26 => 15,
        27 => 7,
        _ => return None,
    };
    Some(if alien { model + 16 } else { model })
}

/// Adds a model's faces, its vertices where `point` puts them, its textures from file `file`. Returns the vertices
/// added.
fn add_model(
    scene: &mut Scene,
    see_through: &mut Vec<u32>,
    placed: &mut Textures,
    (model, file): (Option<&Model>, usize),
    point: impl Fn(level::Vertex) -> [f32; 3],
) -> Range<usize> {
    let first = scene.vertices.len();
    let Some(model) = model else {
        return first..first;
    };
    for face in &model.faces {
        let texture = || placed.place_in(file, face.texture);
        match add_face(scene, texture, face, &model.vertices, &point, true) {
            Some(added) => add_triangles(scene, see_through, face, added),
            None => scene.skipped += 1,
        }
    }
    first..scene.vertices.len()
}

/// Reads one of the map's tables; a table that cannot be read is noted and left empty.
fn table<T: Default>(
    problems: &mut Vec<String>,
    name: &str,
    read: trilogy_formats::Result<T>,
) -> T {
    read.unwrap_or_else(|error| {
        problems.push(format!("{name} not read: {error}"));
        T::default()
    })
}

/// The scene of a level: its map (faces, doors, lifts, lights, animated textures), the models of its doors and
/// lifts (a door without one still closes its cells, a lift without one still carries them) and its textures.
pub fn build(map: &Map, models: &Models, textures: &TextureFile) -> Scene {
    build_with_enemies(map, models, textures, &EnemyArt::default(), false, None)
}

/// [`build`], also packing decoded enemy sprites onto texture layers and placing enemy billboards in the scene.
/// `walk_through_organic`: level `L161`'s organic kind-21 walls keep their look but are walked and shot through,
/// as the game has it.
pub fn build_with_enemies(
    map: &Map,
    models: &Models,
    textures: &TextureFile,
    enemy_art: &EnemyArt,
    walk_through_organic: bool,
    effects: Option<&TextureFile>,
) -> Scene {
    let mut files = vec![textures];
    // The switches' textures and the pickups', when there are, after the level's.
    let switch_file = files.len();
    files.extend(models.switches.as_ref().map(|switches| &switches.textures));
    let pickup_file = files.len();
    files.extend(models.pickups.as_ref().map(|pickups| &pickups.textures));
    // The effects' art (GFX/EXPLGFX.BND), when there is: one frame per rectangle, in the file's page order.
    let effect_file = files.len();
    files.extend(effects);
    let mut placed = Textures::new(files);
    let effect_art = effects.map(|file| {
        (0..file.pages.iter().map(|page| page.rects.len()).sum())
            .map(|texture| placed.place_in(effect_file, texture as u16))
            .collect::<Vec<_>>()
    });

    let mut problems = Vec::new();
    let enemies = table(&mut problems, "enemies", map.enemies());
    let pickups = table(&mut problems, "pickups", map.pickups());
    let objects = table(&mut problems, "objects", map.objects());
    let actions = table(&mut problems, "actions", map.actions());
    let commands = table(&mut problems, "commands", map.commands());
    let doors = table(&mut problems, "doors", map.doors());
    let lifts = table(&mut problems, "lifts", map.lifts());
    let lights = table(&mut problems, "lights", map.lights());
    let level_animations = table(&mut problems, "animations", map.animations());
    // The slots that faces show (a face's texture number is its slot): only they run, and only their frames are
    // placed, each frame the script can show as the face does not know which it starts on.
    let mut used = vec![false; level_animations.slots.len()];
    for face in map.faces.iter().filter(|f| f.animated()) {
        if let Some(used) = used.get_mut(usize::from(face.texture)) {
            *used = true;
        }
    }
    let animations = Animations::new(&level_animations, |slot| used[slot]);
    let mut frames = HashMap::new();
    for slot in (0..used.len()).filter(|&slot| used[slot]) {
        for frame in level_animations.frames(slot) {
            if let std::collections::hash_map::Entry::Vacant(entry) = frames.entry(frame)
                && let Some(texture) = placed.place(frame)
            {
                entry.insert(texture);
            }
        }
    }
    let mut scene = Scene {
        grid: map.grid.clone(),
        lights: Lights::new(&lights),
        problems,
        ..Scene::default()
    };
    let mut see_through = Vec::new();
    let point = |v: level::Vertex| [f32::from(v.x), f32::from(v.y), f32::from(v.z)];
    // The vertices of faces with fixed textures first, then those of the animated ones, so that these come
    // together; the triangles after, in the map's order.
    let mut added = vec![None; map.faces.len()];
    for (i, face) in map.faces.iter().enumerate() {
        if !face.animated() {
            let texture = || placed.place(face.texture);
            added[i] = add_face(&mut scene, texture, face, &map.vertices, point, false);
        }
    }
    let first_animated = scene.vertices.len();
    for (i, face) in map.faces.iter().enumerate() {
        if !face.animated() {
            continue;
        }
        let slot = usize::from(face.texture);
        let texture = animations
            .frame(slot)
            .and_then(|frame| frames.get(&frame).copied());
        // Without a frame yet it is added all the same, hidden: its slot may show one later.
        let shown = || Some(texture.unwrap_or(HIDDEN));
        let Some((first, corners)) = add_face(&mut scene, shown, face, &map.vertices, point, false)
        else {
            continue;
        };
        added[i] = Some((first, corners));
        let vertices = first as usize..scene.vertices.len();
        let positions = scene.vertices[vertices.clone()]
            .iter()
            .map(|v| v.position)
            .collect();
        if texture.is_none() {
            let at = scene.vertices[vertices.start].position;
            for vertex in &mut scene.vertices[vertices.clone()] {
                vertex.position = at;
            }
        }
        scene.animated.push(AnimatedFace {
            vertices,
            slot,
            face: *face,
            corners,
            positions,
        });
    }
    scene.animated_vertices = first_animated..scene.vertices.len();
    scene.animations = animations;
    scene.frames = frames;
    for (face, added) in map.faces.iter().zip(&added) {
        match added {
            Some(added) => add_triangles(&mut scene, &mut see_through, face, *added),
            None => scene.skipped += 1,
        }
    }
    for (number, record) in doors.iter().enumerate() {
        let Some(floor) = scene
            .grid
            .cell(u16::from(record.cell.0), u16::from(record.cell.1))
            .map(|c| c.floor())
        else {
            continue;
        };
        let (x, z) = record.centre(&scene.grid);
        // The model turns by eighths of a turn; at 4 it is as stored.
        let angle = std::f32::consts::PI - f32::from(record.rotation) * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = angle.sin_cos();
        let point = |v: level::Vertex| {
            let (vx, vz) = (f32::from(v.x), f32::from(v.z));
            [
                x as f32 + vx * cos + vz * sin,
                floor as f32 + MODEL_RAISED + f32::from(v.y),
                z as f32 - vx * sin + vz * cos,
            ]
        };
        let model = models.doors.get(&record.model);
        let range = add_model(&mut scene, &mut see_through, &mut placed, (model, 0), point);
        let shut = scene.vertices[range.clone()]
            .iter()
            .map(|v| v.position[1])
            .collect();
        if let Some(door) = Door::new(number, record, &scene.grid, range, shut) {
            door.set_cells(&mut scene.grid);
            door.place(&mut scene.vertices);
            scene.doors.push(door);
        }
    }
    // A door or a lift left out keeps the others' numbers: commands name them by their place in the level's table.
    for (number, record) in lifts.iter().enumerate() {
        // A lift whose rectangle is not all inside the grid is left out, its model too.
        if record.floors(&scene.grid).is_none() {
            continue;
        }
        let (x, z) = (u16::from(record.cell.0), u16::from(record.cell.1));
        // The model, as stored, from the middle of the lift's first cell; its heights from the lift's floor.
        let (x, _, z) = scene.grid.cell_centre(x, z);
        let point = |v: level::Vertex| {
            [
                x as f32 + f32::from(v.x),
                MODEL_RAISED + f32::from(v.y),
                z as f32 + f32::from(v.z),
            ]
        };
        let model = models.lifts.get(&record.model);
        let range = add_model(&mut scene, &mut see_through, &mut placed, (model, 0), point);
        let heights = scene.vertices[range.clone()]
            .iter()
            .map(|v| v.position[1])
            .collect();
        if let Some(lift) = Lift::new(number, record, &scene.grid, range, heights) {
            lift.set_cells(&mut scene.grid);
            lift.place(&mut scene.vertices);
            scene.lifts.push(lift);
        }
    }
    let mut switches = Vec::new();
    for (object, record) in objects.iter().enumerate().filter(|(_, o)| o.switch()) {
        let (x, z) = (u16::from(record.cell.0), u16::from(record.cell.1));
        let Some(floor) = scene.grid.cell(x, z).map(|cell| cell.floor()) else {
            continue;
        };
        let (x, _, z) = scene.grid.cell_centre(x, z);
        let (x, floor, z) = (x as f32, floor as f32, z as f32);
        // As a door turns; its front faces the other way.
        let turn = f32::from(record.rotation) * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = (std::f32::consts::PI - turn).sin_cos();
        let point = |v: level::Vertex| {
            let (vx, vz) = (f32::from(v.x) * SWITCH_SCALE, f32::from(v.z) * SWITCH_SCALE);
            [
                x + vx * cos + vz * sin,
                floor + f32::from(v.y) * SWITCH_SCALE,
                z - vx * sin + vz * cos,
            ]
        };
        let first = switch_model(
            record.kind,
            models.switches.as_ref().is_some_and(|s| s.alien),
        );
        let looks: [Range<usize>; panels::LOOKS] = std::array::from_fn(|look| {
            let model = models
                .switches
                .as_ref()
                .zip(first)
                .and_then(|(switches, first)| switches.models.get(&(first + look as u8)));
            add_model(
                &mut scene,
                &mut see_through,
                &mut placed,
                (model, switch_file),
                point,
            )
        });
        // A pod is used from any side.
        let front = (record.kind != 32).then(|| [turn.sin(), -turn.cos()]);
        switches.push(Panel::new(
            object,
            record.kind,
            [x, floor, z],
            front,
            looks,
            &scene.vertices,
        ));
    }
    scene.panels = Panels::new(switches, &mut scene.vertices);
    // The file leaves occupancy marks in some cells (255 where the player starts, on the difficulty copies of a
    // level); only the objects placed here may block.
    scene.grid.clear_object_blocks();
    // The destructible objects: their models (the switches' bundle has them all, its textures theirs too), or the
    // map faces a barrier is built from.
    let alien = models
        .switches
        .as_ref()
        .is_some_and(|switches| switches.alien);
    let mut prop_items = Vec::with_capacity(objects.len());
    for (number, record) in objects.iter().enumerate() {
        let kind = record.kind;
        if record.switch() || !(20..=37).contains(&kind) {
            prop_items.push(None);
            continue;
        }
        let (cx, cz) = (u16::from(record.cell.0), u16::from(record.cell.1));
        let Some(cell) = scene.grid.cell(cx, cz) else {
            prop_items.push(None);
            continue;
        };
        let floor = cell.floor();
        let (x, _, z) = scene.grid.cell_centre(cx, cz);
        let (x, z) = (x as f32, z as f32);
        let cells = if record.barrier() {
            let (width, depth) = record.footprint();
            (0..depth)
                .flat_map(|dz| (0..width).map(move |dx| (cx + u16::from(dx), cz + u16::from(dz))))
                .collect()
        } else {
            vec![(cx, cz)]
        };
        let vertices = if record.barrier() {
            // A barrier is its map faces: each face's own vertices, which may not lie together (an animated
            // face comes after every static one).
            record
                .faces()
                .filter_map(|face| added.get(face).copied().flatten())
                .map(|(first, corners)| first as usize..first as usize + corners)
                .collect()
        } else {
            let model_number = match kind {
                23 => 0,
                25 => 2,
                33 => 35,
                20 if alien => 41,
                _ => 1,
            };
            let scale = match kind {
                23 | 33 => 1.0,
                25 => 0.875,
                20 if alien => 3.0,
                _ => 2.0,
            };
            // As a door turns.
            let angle =
                std::f32::consts::PI - f32::from(record.rotation) * std::f32::consts::FRAC_PI_4;
            let (sin, cos) = angle.sin_cos();
            let point = |v: level::Vertex| {
                let (vx, vz) = (f32::from(v.x) * scale, f32::from(v.z) * scale);
                [
                    x + vx * cos + vz * sin,
                    floor as f32 + f32::from(v.y) * scale,
                    z - vx * sin + vz * cos,
                ]
            };
            let model = models
                .switches
                .as_ref()
                .and_then(|switches| switches.models.get(&model_number));
            vec![add_model(
                &mut scene,
                &mut see_through,
                &mut placed,
                (model, switch_file),
                point,
            )]
        };
        prop_items.push(Some(objects::Prop::new(
            number,
            kind,
            i32::from(record.health_base()) * 16,
            [x, z],
            cells,
            vertices,
            record.drop1(),
            record.drop2(),
            record.spawns_enemy(),
        )));
    }
    scene.props = Props::new(prop_items, &mut scene.grid, walk_through_organic);
    // Each pickup's model about its middle, scaled; the pickups place them.
    let first_pickup = scene.vertices.len();
    let mut items: Vec<Option<Item>> = pickups
        .iter()
        .map(|record| {
            add_pickup(
                &mut scene,
                &mut see_through,
                &mut placed,
                models,
                pickup_file,
                record,
                None,
            )
        })
        .collect();
    scene.pickups = Pickups::new(
        std::mem::take(&mut items),
        first_pickup..scene.vertices.len(),
        &scene.grid,
        &mut scene.vertices,
    );
    // Only one the level has room for counts: a battery off the grid cannot be picked up.
    let batteries = scene
        .pickups
        .items
        .iter()
        .flatten()
        .any(|item| item.kind == kind::BATTERY);
    scene.logic = Logic::new(actions, commands, batteries);
    let spawn_supply =
        scene
            .logic
            .enemy_spawn_supply(&scene.grid, &scene.panels, &scene.doors, &scene.pickups);
    // A crate also releases its waiting enemy: its count adds to what the level's triggers can give.
    let mut enemy_supply = spawn_supply;
    for prop in scene.props.items.iter().flatten() {
        if prop.spawns_enemy
            && prop.kind != 23
            && let Some(enemy) = prop.drop1
        {
            enemy_supply
                .entry(enemy)
                .and_modify(|count| *count = count.saturating_add(1))
                .or_insert(1);
        }
    }
    // A hidden pickup can come out through a player-reachable action, through a destructible object that drops
    // it, or through an enemy that can be killed (spawned by the level or released by a crate) and drops it.
    let mut drop_refs: HashMap<usize, usize> = HashMap::new();
    for prop in scene.props.items.iter().flatten() {
        // Barrels only explode: they never drop their contents.
        if prop.kind == 23 {
            continue;
        }
        if !prop.spawns_enemy
            && let Some(drop) = prop.drop1
        {
            *drop_refs.entry(drop).or_default() += 1;
        }
        if let Some(drop) = prop.drop2 {
            *drop_refs.entry(drop).or_default() += 1;
        }
    }
    for (index, record) in enemies.iter().enumerate() {
        let Some(drop) = record.drop_pickup() else {
            continue;
        };
        let (cx, cz) = (u16::from(record.cell().0), u16::from(record.cell().1));
        if scene.grid.cell(cx, cz).is_none() {
            continue;
        }
        let needed = record.needs().saturating_sub(record.counted());
        if record.counted() >= record.needs()
            || enemy_supply.get(&index).copied().unwrap_or(0) >= needed
        {
            *drop_refs.entry(drop).or_default() += 1;
        }
    }
    // Every drop beyond a record's own first one brings a fresh copy: make them now, with their models. The
    // record itself serves the first drop only when no action of the player can already have brought it out.
    let action_supply =
        scene
            .logic
            .pickup_spawn_supply(&scene.grid, &scene.panels, &scene.doors, &scene.pickups);
    for number in 0..scene.pickups.items.len() {
        let Some(record) = pickups.get(number) else {
            continue;
        };
        let refs = drop_refs.get(&number).copied().unwrap_or(0);
        let copies = if scene.pickups.items[number].as_ref().is_some_and(|item| {
            item.needs() > 0 && action_supply.get(&number).copied().unwrap_or(0) == 0
        }) {
            refs.saturating_sub(1)
        } else {
            refs
        };
        for _ in 0..copies {
            items.push(add_pickup(
                &mut scene,
                &mut see_through,
                &mut placed,
                models,
                pickup_file,
                record,
                Some(number),
            ));
        }
    }
    scene.pickups.extend(
        std::mem::take(&mut items),
        scene.vertices.len(),
        &scene.grid,
        &mut scene.vertices,
    );
    let mut supply = action_supply;
    for (pickup, refs) in drop_refs {
        supply
            .entry(pickup)
            .and_modify(|count| {
                *count = count.saturating_add(u8::try_from(refs).unwrap_or(u8::MAX))
            })
            .or_insert(u8::try_from(refs).unwrap_or(u8::MAX));
    }
    scene.pickups.mark_attainable(&supply);
    let enemy_atlas = EnemyAtlas::pack(enemy_art, &enemies, &mut placed.pixels);
    scene.enemies = Enemies::new(
        &enemies,
        &scene.grid,
        enemy_atlas,
        &mut scene.vertices,
        &mut scene.indices,
    );
    scene.enemies.mark_attainable(&enemy_supply);
    // The vents' placeholder layer, after the level's and the enemies' layers (only when a vent is placed).
    if enemies.iter().any(|record| {
        record.is_vent()
            && scene
                .grid
                .cell(u16::from(record.cell().0), u16::from(record.cell().1))
                .is_some()
    }) {
        let vent_layer = placed.pixels.len() as u32;
        placed.pixels.push(Vents::placeholder_layer());
        scene.vents = Vents::new(
            &enemies,
            &scene.grid,
            vent_layer,
            effect_art.clone(),
            &mut scene.vertices,
            &mut see_through,
        );
    }
    // The effects' placeholder layer and their quad pool (blasts, smoke, glass and the thrown grenades).
    let effect_layer = placed.pixels.len() as u32;
    placed.pixels.push(Effects::layer());
    scene.projectile_clock = Clock::default();
    scene.effects = Effects::new(
        effect_layer,
        effect_art,
        &mut scene.vertices,
        &mut see_through,
    );
    let opaque = scene.indices.len() as u32;
    scene.indices.extend(see_through);
    scene.opaque = 0..opaque;
    scene.see_through = opaque..scene.indices.len() as u32;
    scene.layers = placed.pixels;
    scene.start_cell = map.start;
    scene.start_yaw = open_direction(map);
    scene
}

/// Adds a pickup record's model to the scene and makes its item: the map's own, or (`extra`) a drop copy of the
/// record it names.
#[allow(clippy::too_many_arguments)]
fn add_pickup(
    scene: &mut Scene,
    see_through: &mut Vec<u32>,
    placed: &mut Textures,
    models: &Models,
    pickup_file: usize,
    record: &level::Pickup,
    extra: Option<usize>,
) -> Option<Item> {
    let (x, z) = (u16::from(record.cell.0), u16::from(record.cell.1));
    scene.grid.cell(x, z)?;
    let (x, _, z) = scene.grid.cell_centre(x, z);
    // The game lays this one out as another.
    let kind = if record.kind == kind::PATCH_TOO {
        kind::PATCH
    } else {
        record.kind
    };
    let scale = PICKUP_SCALES
        .get(usize::from(kind))
        .copied()
        .unwrap_or(PICKUP_SCALE);
    let point = |v: level::Vertex| {
        [
            f32::from(v.x) * scale,
            f32::from(v.y) * scale,
            f32::from(v.z) * scale,
        ]
    };
    let model = models
        .pickups
        .as_ref()
        .and_then(|pickups| pickups.models.get(&kind));
    let range = add_model(scene, see_through, placed, (model, pickup_file), point);
    let shape = scene.vertices[range.clone()]
        .iter()
        .map(|v| v.position)
        .collect();
    let at = [x as f32, z as f32];
    let above = pickup_above(kind);
    Some(match extra {
        None => Item::new(
            (kind, record.amount, record.reserve),
            record.needs,
            at,
            above,
            range,
            shape,
        ),
        Some(source) => Item::new_extra_drop(
            source,
            (kind, record.amount, record.reserve),
            at,
            above,
            range,
            shape,
        ),
    })
}

/// The yaw along which the most cells in a row from the start have a floor and are not solid. The game stores no
/// start direction that has been found yet.
fn open_direction(map: &Map) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};
    // (step in x, step in z, yaw): yaw 0 looks along +z, a quarter turn along -x.
    let directions = [
        (0, 1, 0.0),
        (-1, 0, FRAC_PI_2),
        (0, -1, PI),
        (1, 0, -FRAC_PI_2),
    ];
    let run = |dx: i32, dz: i32| {
        let (mut x, mut z) = (i32::from(map.start.0), i32::from(map.start.1));
        let mut cells = 0;
        loop {
            (x, z) = (x + dx, z + dz);
            let (Ok(cx), Ok(cz)) = (u16::try_from(x), u16::try_from(z)) else {
                return cells;
            };
            match map.grid.cell(cx, cz) {
                Some(cell) if cell.face().is_some() && !cell.solid() => cells += 1,
                _ => return cells,
            }
        }
    };
    directions
        .iter()
        .max_by_key(|(dx, dz, _)| run(*dx, *dz))
        .map_or(0.0, |&(_, _, yaw)| yaw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::iff;

    /// Runs the scene on for a while, so the player's rounds fly where they were aimed.
    fn tick(scene: &mut Scene) {
        for _ in 0..12 {
            scene.update(1.0 / 30.0, [0.0; 3]);
        }
    }
    use trilogy_formats::level::{self, build};

    fn texture_file() -> TextureFile {
        let mut clut = 1u32.to_le_bytes().to_vec();
        clut.extend(std::iter::repeat_n([0xff, 0x7f], 256).flatten());
        // Two rectangles on page 0: (0, 0) 32×32 and (32, 0) 64×16; one on page 1 (texture 2).
        let bx = [2, 0, 0, 0, 31, 31, 0, 0, 32, 0, 63, 15, 0, 0];
        let bx1 = [1, 0, 0, 0, 15, 15, 0, 0];
        psxt::parse(&iff::build(
            b"PSXT",
            &[
                (b"TP00", &vec![1u8; 65536]),
                (b"CL00", &clut),
                (b"BX00", &bx),
                (b"TP01", &vec![2u8; 65536]),
                (b"CL01", &clut),
                (b"BX01", &bx1),
            ],
        ))
        .unwrap()
    }

    #[test]
    fn a_mission_counts_what_can_be_done() {
        // Three identity tags in a strip of three cells: one lying there, one an action of the player brings out
        // and one nothing brings out.
        // Two valid on-grid enemies of kind 5 plus one off-grid kind-5 record (must be excluded from totals),
        // a crate (kind 20) and a switch (kind 22, counted otherwise).
        let mut data = build::map(&[], &[], 3, 1);
        let tag = |x, needs| [x, 0, kind::TAG, 1, 1, 0, needs, 0];
        let enemy = |x, z, kind| {
            let mut record = [0; 20];
            record[0] = kind;
            record[1] = x;
            record[2] = z;
            record[6] = 255;
            record
        };
        let object = |kind| {
            let mut record = [0; 16];
            record[2] = kind;
            record[6] = 255;
            record[7] = 255;
            record
        };
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[enemy(0, 0, 5), enemy(1, 0, 5), enemy(5, 5, 5)],
                objects: &[object(20), object(22)],
                pickups: &[tag(0, 0), tag(1, 1), tag(2, 1)],
                actions: &[[0; 4], [level::BY_PLAYER, 0, 1, 0]],
                commands: &[[level::Command::PICKUP, 255, 1, 1]],
                ..build::Tables::default()
            },
        );
        let map = level::parse_map(&data).unwrap();
        let mut map = map;
        // Cell (1, 0) runs the action that brings out tag 1.
        map.grid.cell_mut(1, 0).unwrap().0[15] = 1;
        let mut scene = build(&map, &Models::default(), &texture_file());
        let attainable: Vec<bool> = scene
            .pickups
            .items
            .iter()
            .flatten()
            .map(|i| i.attainable)
            .collect();
        assert_eq!(attainable, [true, true, false]);
        assert_eq!(scene.props.total(20), 1);
        assert_eq!(scene.props.total(23), 0);
        assert_eq!(scene.enemies.total(5), 2);
        assert_eq!(scene.enemies.total_aliens(), 2);
        // One of two attainable tags is lying out but not picked up (0 of 2), no enemy is killed and the crate
        // stands: nothing is done yet, and nothing is pre-credited.
        assert_eq!(scene.objectives(&[campaign::TAGS]), 0);
        assert_eq!(scene.objectives(&[5, campaign::TAGS]), 0);
        assert_eq!(scene.objectives(&[20, 23]), 0);
        scene.inventory.tags = 2;
        assert_eq!(scene.objectives(&[campaign::TAGS]), 100);
        assert_eq!(scene.objectives(&[5]), 0);
        // Nothing asked: all done. No doors or lifts here.
        assert_eq!(scene.objectives(&[]), 100);
        assert_eq!(scene.objectives(&[campaign::DOORS, campaign::LIFTS]), 100);
    }

    #[test]
    fn secret_areas_are_found_by_being_in_them() {
        // Three cells in a row (x -512, 0 and 512): the first in secret area 1, the last in area 2.
        let mut data = build::map(&[], &[], 3, 1);
        let cells = 36 + 20;
        data[cells + 5] = 1;
        data[cells + 2 * 16 + 5] = 2;
        let map = level::parse_map(&data).unwrap();
        let mut scene = build(&map, &Models::default(), &texture_file());
        // None killed is none of them, there being no shooting yet; nothing asked is all done.
        assert_eq!(scene.assessment(&[]), [0, 0, 100]);
        scene.walk_into([0.0, 0.0]);
        assert_eq!(scene.assessment(&[]), [0, 0, 100]);
        scene.walk_into([-512.0, 0.0]);
        scene.walk_into([-512.0, 0.0]);
        assert_eq!(scene.assessment(&[]), [0, 50, 100]);
        scene.walk_into([512.0, 0.0]);
        assert_eq!(scene.assessment(&[]), [0, 100, 100]);
    }

    #[test]
    fn a_level_without_secret_areas_has_them_all_found() {
        let data = build::map(&[], &[], 3, 1);
        let map = level::parse_map(&data).unwrap();
        let scene = build(&map, &Models::default(), &texture_file());
        assert_eq!(scene.assessment(&[campaign::DOORS]), [0, 100, 100]);
    }

    #[test]
    fn see_through_faces_are_drawn_farthest_first() {
        let vertices = [
            [0, 0, 0],
            [512, 0, 0],
            [512, 512, 0],
            [0, 512, 0],
            [0, 0, 1024],
            [512, 0, 1024],
            [512, 512, 1024],
            [0, 512, 1024],
        ];
        let faces = [
            ([0, 1, 2, 3], 0, 0),  // opaque
            ([0, 1, 2, 3], 0, 12), // see-through, near the first corner
            ([4, 5, 6, 7], 0, 12), // see-through, farther along z
        ];
        let data = build::map(&vertices, &faces, 1, 1);
        let map = level::parse_map(&data).unwrap();
        let mut scene = build(&map, &Models::default(), &texture_file());
        assert_eq!(scene.opaque, 0..6);
        assert_eq!(scene.see_through, 6..18 + effects::POOL_QUADS as u32 * 6);
        let opaque = scene.indices[..6].to_vec();
        // The first see-through face's vertices: its two triangles come first, in the map's order.
        let first: Vec<u32> = scene.indices[6..12].to_vec();
        let order = |scene: &Scene| -> Vec<bool> {
            // For each of the two faces' see-through triangles: whether it is the first see-through face's.
            scene.indices[6..18]
                .chunks(3)
                .map(|t| first.contains(&t[0]))
                .collect()
        };
        assert_eq!(order(&scene), [true, true, false, false]);
        // Standing by the first see-through face, the second is farther: it goes first.
        let by_first = scene.vertices[first[0] as usize].position;
        assert!(scene.sort_see_through(by_first));
        assert_eq!(order(&scene), [false, false, true, true]);
        assert_eq!(scene.indices[..6], opaque);
        // Nothing moved: nothing changes.
        assert!(!scene.sort_see_through(by_first));
        // By the second, the first goes first again; the opaque triangles never move.
        let second = scene.indices[6] as usize;
        let by_second = scene.vertices[second].position;
        assert!(scene.sort_see_through(by_second));
        assert_eq!(order(&scene), [true, true, false, false]);
        assert_eq!(scene.indices[..6], opaque);
    }

    #[test]
    fn builds_faces_with_their_textures() {
        let vertices = [
            [0, 0, 0],
            [512, 0, 0],
            [512, 0, 512],
            [0, 0, 512],
            [0, 512, 0],
        ];
        let faces = [
            ([0, 1, 2, 3], 0, 0),  // floor quad, first rectangle
            ([0, 1, 4, -1], 1, 0), // wall triangle, second rectangle
            ([0, 1, 2, 3], 1, 2),  // mirrored
            ([0, 1, 2, 3], 9, 0),  // no such texture
            ([0, 1, 7, 3], 0, 0),  // no such vertex
            ([0, 1, 2, 3], 0, 12), // see-through
        ];
        let data = build::map(&vertices, &faces, 1, 1);
        let map = level::parse_map(&data).unwrap();
        let scene = build(&map, &Models::default(), &texture_file());
        assert_eq!(scene.skipped, 2);
        assert_eq!(
            scene.vertices.len(),
            4 + 3 + 4 + 4 + effects::POOL_QUADS * 4
        );
        // The level's layer, and the effects' placeholder layer after it.
        assert_eq!(scene.layers.len(), 2);
        assert_eq!(scene.layers[0].len(), PAGE_SIZE * PAGE_SIZE * 4);
        assert_eq!(scene.opaque, 0..6 + 3 + 6);
        assert_eq!(scene.see_through, 15..21 + effects::POOL_QUADS as u32 * 6);
        // Default quad: the first corner takes the rectangle's bottom left.
        let texel = |p: f32| (p + 0.5) / 256.0;
        assert_eq!(scene.vertices[0].uv, [texel(0.0), texel(31.0)]);
        assert_eq!(scene.vertices[2].uv, [texel(31.0), texel(0.0)]);
        // Triangle: top left, top right, bottom left of the 64×16 rectangle.
        assert_eq!(scene.vertices[4].uv, [texel(32.0), texel(0.0)]);
        assert_eq!(scene.vertices[6].uv, [texel(32.0), texel(15.0)]);
        // Mirrored quad: the first corner takes the bottom right.
        assert_eq!(scene.vertices[7].uv, [texel(95.0), texel(15.0)]);
        // Light 0, a colour for each corner.
        let lights: Vec<u32> = scene.vertices[..5].iter().map(|v| v.light).collect();
        assert_eq!(lights, [0, 1, 2, 3, 0]);
        assert!(scene.problems.is_empty());
        assert_eq!(scene.start(), [0.0, EYE_HEIGHT, 0.0]);
    }

    #[test]
    fn lights_faces_and_runs_their_animations() {
        let vertices = [[0, 0, 0], [512, 0, 0], [512, 0, 512], [0, 0, 512]];
        // A fixed face, then one animated by slot 0 (its texture number).
        let faces = [([0, 1, 2, 3], 1, 0), ([0, 1, 2, 3], 0, 8)];
        let mut data = build::map(&vertices, &faces, 1, 1);
        // The fixed face takes light 5 (the top bit of the light byte means something else).
        data[36 + 4 * 8 + 19] = 0x80 | 5;
        // Slot 0 shows texture 0, then texture 1 for 2 ticks, and again.
        let steps = [[0, 0, 0, 0], [0, 0, 3, 0x80], [0, 0, 1, 0], [0, 0, 1, 0x80]];
        build::tables(&mut data, &[], &[], &[], &[[0, 0, 0, 0]], &steps);
        let map = level::parse_map(&data).unwrap();
        let mut scene = build(&map, &Models::default(), &texture_file());
        assert!(scene.problems.is_empty());
        assert_eq!(scene.vertices[0].light, 20);
        assert_eq!(scene.vertices[3].light, 23);
        assert_eq!(scene.animated_vertices, 4..8);
        // Texture 0 is the 32×32 rectangle at (0, 0); texture 1 the 64×16 one at (32, 0).
        let texel = |p: f32| (p + 0.5) / 256.0;
        assert_eq!(scene.vertices[4].uv, [texel(0.0), texel(31.0)]);
        let changes = scene.update(1.0 / 30.0, [0.0; 3]);
        assert!(!changes.lights);
        assert_eq!(changes.vertices, Some(4..8));
        assert_eq!(scene.vertices[4].uv, [texel(32.0), texel(15.0)]);
        assert_eq!(scene.update(1.0 / 30.0, [0.0; 3]).vertices, None);
        assert_eq!(scene.update(1.0 / 30.0, [0.0; 3]).vertices, Some(4..8));
        assert_eq!(scene.vertices[4].uv, [texel(0.0), texel(31.0)]);
    }

    #[test]
    fn animated_faces_wait_hidden_for_a_frame_and_keep_the_maps_order() {
        let vertices = [[0, 0, 0], [512, 0, 0], [512, 0, 512], [0, 0, 512]];
        let faces = [
            ([0, 1, 2, 3], 0, 30), // see-through, animated by slot 0
            ([0, 1, 2, 3], 0, 12), // see-through
            ([0, 1, 7, 3], 2, 0),  // no such vertex, a texture on page 1
        ];
        let mut data = build::map(&vertices, &faces, 1, 1);
        // Slot 0 shows texture 9 (there is none), then 1, and again; slot 1, which no face shows, texture 2.
        let slots = [[0, 0, 0, 0], [1, 0, 0, 0]];
        let steps = [[0, 0, 9, 0], [0, 0, 1, 0], [0, 0, 1, 0x80], [1, 0, 2, 0]];
        build::tables(&mut data, &[], &[], &[], &slots, &steps);
        let map = level::parse_map(&data).unwrap();
        let mut scene = build(&map, &Models::default(), &texture_file());
        assert!(scene.problems.is_empty());
        // Neither the damaged face nor the frame of the slot no face shows takes page 1.
        assert_eq!(scene.layers.len(), 2);
        assert_eq!(scene.skipped, 1);
        assert_eq!(scene.animated_vertices, 4..8);
        // Blended faces are drawn in the map's order, the animated one first (the effects' pool follows).
        assert_eq!(scene.opaque, 0..0);
        let blended = &scene.indices[scene.see_through.start as usize..];
        assert_eq!(&blended[..12], [4, 5, 6, 4, 6, 7, 0, 1, 2, 0, 2, 3]);
        assert_eq!(blended.len(), 12 + effects::POOL_QUADS * 6);
        // No frame yet: its corners are together, nothing is drawn.
        assert!(scene.vertices[4..8].iter().all(|v| v.position == [0.0; 3]));
        assert_eq!(scene.update(1.0 / 30.0, [0.0; 3]).vertices, Some(4..8));
        assert_eq!(scene.vertices[6].position, [512.0, 0.0, 512.0]);
        let texel = |p: f32| (p + 0.5) / 256.0;
        assert_eq!(scene.vertices[4].uv, [texel(32.0), texel(15.0)]);
        // Texture 9 again: it keeps showing texture 1.
        assert_eq!(scene.update(1.0 / 30.0, [0.0; 3]).vertices, None);
        assert_eq!(scene.vertices[6].position, [512.0, 0.0, 512.0]);
        assert_eq!(scene.vertices[4].uv, [texel(32.0), texel(15.0)]);
    }

    #[test]
    fn notes_tables_it_cannot_read() {
        let mut data = build::map(&[[0, 0, 0]], &[], 1, 1);
        build::tables(&mut data, &[], &[], &[[0; 28]], &[], &[]);
        data.truncate(data.len() - 1);
        let map = level::parse_map(&data).unwrap();
        let scene = build(&map, &Models::default(), &texture_file());
        assert_eq!(scene.problems.len(), 2);
        assert!(scene.problems[0].starts_with("lights not read"));
    }

    #[test]
    fn places_door_models_and_closes_their_cells() {
        let mut data = build::map(&[[0, 0, 0]], &[], 6, 6);
        // A shut door at cell (2, 3) along x, turned as stored (4), model 1, and one with no model.
        build::doors(
            &mut data,
            &[[2, 3, 0, 0, 1, 0, 4, 1], [0, 0, 64, 0, 0, 0, 0, 7]],
        );
        let map = level::parse_map(&data).unwrap();
        let model = level::parse_model(&build::model(
            &[[-512, 0, 0], [512, 0, 0], [512, 1024, 0], [-512, 1024, 0]],
            &[([0, 1, 2, 3], 0, 0)],
        ))
        .unwrap();
        let models = Models {
            doors: HashMap::from([(1, model)]),
            ..Models::default()
        };
        let scene = build(&map, &models, &texture_file());
        assert_eq!(scene.doors.len(), 2);
        let door = &scene.doors[0];
        assert_eq!(door.vertices, 0..4);
        // Its middle is (0, 256): cell (2, 3) is centred on (-256, 256), the door 256 further along x.
        assert_eq!(scene.vertices[0].position, [-512.0, MODEL_RAISED, 256.0]);
        assert_eq!(
            scene.vertices[2].position,
            [512.0, MODEL_RAISED + 1024.0, 256.0]
        );
        assert_eq!(scene.opaque, 0..6);
        for x in 1..=4 {
            assert!(scene.grid.cell(x, 3).unwrap().solid());
        }
        assert!(!scene.grid.cell(0, 3).unwrap().solid());
        // The second starts open: its cells (along x from -1, the first outside the grid) let the player through.
        assert_eq!(scene.doors[1].vertices, 4..4);
        assert!(!scene.grid.cell(0, 0).unwrap().solid());
    }

    #[test]
    fn places_pickups_in_the_middle_of_their_cells_and_hides_those_not_out() {
        let mut data = build::map(&[[0, 0, 0]], &[], 4, 4);
        // A battery in cell (1, 2); a patch of the other kind that needs a count, in (2, 2); one off the grid.
        build::all(
            &mut data,
            &build::Tables {
                pickups: &[
                    [1, 2, 7, 1, 1, 0, 0, 0],
                    [2, 2, 24, 10, 1, 0, 1, 0],
                    [9, 9, 7, 1, 1, 0, 0, 0],
                ],
                ..build::Tables::default()
            },
        );
        let map = level::parse_map(&data).unwrap();
        let model = level::parse_model(&build::model(
            &[[-10, 0, 0], [10, 0, 0], [10, 20, 0], [-10, 20, 0]],
            &[([0, 1, 2, 3], 0, 0)],
        ))
        .unwrap();
        let models = Models {
            pickups: Some(PickupModels {
                models: HashMap::from([(kind::BATTERY, model.clone()), (kind::PATCH, model)]),
                textures: texture_file(),
            }),
            ..Models::default()
        };
        let scene = build(&map, &models, &texture_file());
        let items = &scene.pickups.items;
        assert_eq!(items.len(), 3);
        assert!(items[2].is_none());
        let battery = items[0].as_ref().unwrap();
        let patch = items[1].as_ref().unwrap();
        assert_eq!(
            (battery.vertices.clone(), patch.vertices.clone()),
            (0..4, 4..8)
        );
        assert!(battery.lying() && !patch.lying());
        assert_eq!(patch.kind, kind::PATCH);
        // The battery 1.75 times its model's size, 64 above the floor; the patch not out, at its middle.
        let (x, floor, z) = scene.grid.cell_centre(1, 2);
        let (x, floor, z) = (x as f32, floor as f32, z as f32);
        assert_eq!(scene.vertices[0].position, [x - 17.5, floor + 64.0, z]);
        assert_eq!(scene.vertices[2].position, [x + 17.5, floor + 99.0, z]);
        let (x, _, z) = scene.grid.cell_centre(2, 2);
        for vertex in &scene.vertices[4..8] {
            assert_eq!(vertex.position, [x as f32, floor + 64.0, z as f32]);
        }
        assert_eq!(scene.opaque, 0..12);
    }

    #[test]
    fn places_lift_models_on_their_floors() {
        let mut data = build::map(&[[0, 0, 0]], &[], 6, 6);
        // The player starts on the lift.
        data[8] = 1;
        data[10] = 2;
        // Lift of 2×3 cells from (1, 2), rising 40 steps, up at the start, model 3; and one off the grid.
        let lift = [1, 2, 2, 3, 0, 40, 1, 1, 0, 0, 1, 0, 3, 0, 0, 0];
        let outside = [5, 5, 2, 1, 0, 40, 1, 1, 0, 0, 1, 0, 3, 0, 0, 0];
        build::tables(&mut data, &[], &[lift, outside], &[], &[], &[]);
        let map = level::parse_map(&data).unwrap();
        let model = level::parse_model(&build::model(
            &[
                [-256, 0, -256],
                [768, 0, -256],
                [768, 0, 1280],
                [-256, 0, 1280],
            ],
            &[([0, 1, 2, 3], 0, 0)],
        ))
        .unwrap();
        let models = Models {
            lifts: HashMap::from([(3, model)]),
            ..Models::default()
        };
        let scene = build(&map, &models, &texture_file());
        assert_eq!(scene.lifts.len(), 1);
        assert_eq!(scene.lifts[0].vertices, 0..4);
        // The one off the grid adds nothing, not even its model (the effects' pool is always there).
        assert_eq!(scene.vertices.len(), 4 + effects::POOL_QUADS * 4);
        // Cell (1, 2) is centred on (-768, -256); the lift is up, at 40 steps of 32.
        assert_eq!(
            scene.vertices[0].position,
            [-1024.0, 1280.0 + MODEL_RAISED, -512.0]
        );
        assert_eq!(scene.grid.cell(2, 4).unwrap().floor(), 1280);
        assert_eq!(scene.grid.cell(3, 4).unwrap().floor(), 0);
        // The eye starts on the lift's floor as it is, not as the map has it.
        assert_eq!(scene.start()[1], 1280.0 + EYE_HEIGHT);
    }

    #[test]
    fn looks_along_the_longest_open_run() {
        // A 5×1 corridor with the start in cell 1: three open cells to +x, one to -x.
        let mut data = build::map(&[[0, 0, 0]], &[], 5, 1);
        let cells = 36 + 8 + 20;
        for x in 0..5 {
            data[cells + x * 16..cells + x * 16 + 4].copy_from_slice(&0i32.to_le_bytes());
        }
        data[8] = 1;
        let map = level::parse_map(&data).unwrap();
        let yaw = open_direction(&map);
        assert_eq!(yaw, -std::f32::consts::FRAC_PI_2);
        // That yaw looks along +x.
        assert!((-yaw.sin() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn player_update_ticks_lights_and_applies_floor_damage_when_standing() {
        let mut data = build::map(&[[0, 0, 0]], &[], 1, 1);
        let mut lit = [0u8; 28];
        lit[4..7].fill(64);
        lit[25] = 1;
        build::tables(&mut data, &[], &[], &[[0; 28], [0; 28], lit], &[], &[]);
        let map = level::parse_map(&data).unwrap();
        let mut scene = build(&map, &Models::default(), &texture_file());

        scene.inventory.take(kind::LAMP, 1, 1);
        assert_eq!(scene.use_light(), Some(Lit::Lamp));
        for _ in 0..32 {
            assert!(scene.update(1.0 / 30.0, [0.0; 3]).lights);
        }
        assert!((scene.lights.colours()[8][0] - 192.0 / 160.0).abs() < 1e-5);

        // Not standing on a floor (falling or flying): no floor damage.
        scene.update_player(1.0 / 30.0, None);
        assert_eq!(scene.inventory.health, 100);
        // Standing on floor kind 8: hurts by 10.
        scene.update_player(1.0 / 30.0, Some(8));
        assert_eq!(scene.inventory.health, 90);

        // Running out the lamp triggers fade-out so light 2 returns to normal after 64 ticks.
        scene.inventory.lamp_ticks = 1;
        scene.update_player(1.0 / 30.0, None);
        assert_eq!(scene.inventory.lamp_ticks, 0);
        for _ in 0..64 {
            assert!(scene.update(1.0 / 30.0, [0.0; 3]).lights);
        }
        assert!(!scene.update(1.0 / 30.0, [0.0; 3]).lights);
        assert_eq!(scene.lights.colours()[8], [0.5, 0.5, 0.5, 0.0]);
    }

    #[test]
    fn shooting_flashes_lights_triggers_by_shot_actions_and_stops_at_walls() {
        // 4×1 strip: cell 0 open, cell 1 solid wall, cell 2 has BY_SHOT action 1 -> pickup 0, cell 3 open.
        let mut data = build::map(&[[0, 0, 0]], &[], 4, 1);
        build::all(
            &mut data,
            &build::Tables {
                pickups: &[[3, 0, kind::BATTERY, 1, 1, 0, 1, 0]],
                actions: &[[0; 4], [level::BY_SHOT, 0, 1, 0]],
                commands: &[[level::Command::PICKUP, 255, 1, 0]],
                lights: &[[0; 28], [0; 28], {
                    let mut l = [0u8; 28];
                    l[4..7].fill(64);
                    l[25] = 1;
                    l
                }],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        // Give every cell a floor face so shots travel through open space, then put wall at cell 1, action 1 at cell 2.
        for x in 0..4 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        map.grid.cell_mut(1, 0).unwrap().0[10] = 20;
        map.grid.cell_mut(2, 0).unwrap().0[15] = 1;
        let mut scene = build(&map, &Models::default(), &texture_file());

        // Shot from cell 0 (-768, 512, 0) along +x hits the wall at cell 1 and does not reach cell 2.
        assert!(
            scene
                .shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16, 0)
                .is_empty()
        );
        assert!(scene.update(1.0 / 30.0, [0.0; 3]).lights);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());

        // Remove the wall: shot reaches cell 2 and triggers pickup 0.
        scene.grid.cell_mut(1, 0).unwrap().0[10] = 0;
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16, 0);
        tick(&mut scene);
        assert!(scene.pickups.items[0].as_ref().unwrap().lying());
    }

    #[test]
    fn dda_raycast_catches_wall_corners_and_diagonal_walls() {
        // 3×3 grid: cell (1, 1) solid, (0, 1) and (1, 0) open, (1, 0) carries BY_SHOT action 1 -> pickup 0.
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 3);
        build::all(
            &mut data,
            &build::Tables {
                pickups: &[[2, 0, kind::BATTERY, 1, 1, 0, 1, 0]],
                actions: &[[0; 4], [level::BY_SHOT, 0, 1, 0]],
                commands: &[[level::Command::PICKUP, 255, 1, 0]],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for z in 0..3 {
            for x in 0..3 {
                map.grid.cell_mut(x, z).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
            }
        }
        map.grid.cell_mut(1, 1).unwrap().0[10] = 20;
        map.grid.cell_mut(1, 0).unwrap().0[15] = 1;
        let mut scene = build(&map, &Models::default(), &texture_file());

        // A shot grazing the corner of the solid cell (1, 1) from [-448, 640, -54] along [1, 0, -1] steps past
        // it, as the game's own per-step collision does, and reaches the action cell (1, 0).
        scene.shoot([-448.0, 640.0, -54.0], [1.0, 0.0, -1.0], 16, 0);
        tick(&mut scene);
        assert!(scene.pickups.items[0].as_ref().unwrap().lying());

        // A diagonal wall kind 28 is a face across its cell, not the cell's whole column: a shot at y = 640
        // flies through its open half (the game's own collision checks only the cell's floor and ceiling) and
        // reaches (1, 0).
        scene.grid.cell_mut(1, 1).unwrap().0[10] = 28;
        scene.shoot([100.0, 640.0, 300.0], [0.0, 0.0, -1.0], 16, 0);
        tick(&mut scene);
        assert!(scene.pickups.items[0].as_ref().unwrap().lying());

        // From [-250, 640, -250] inside cell (1, 1) (lx=6, lz=6, open half) along [0, 0, -1] reaches (1, 0).
        scene.shoot([-250.0, 640.0, -250.0], [0.0, 0.0, -1.0], 16, 0);
        tick(&mut scene);
        assert!(scene.pickups.items[0].as_ref().unwrap().lying());
    }

    #[test]
    fn half_step_riser_stops_angled_shot_before_next_cell() {
        // 3×1 strip: cell 0 open, cell 1 half step kind 47 (floor 704 -> step 832 at lx > 256), cell 2 BY_SHOT.
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        build::all(
            &mut data,
            &build::Tables {
                pickups: &[[2, 0, kind::BATTERY, 1, 1, 0, 1, 0]],
                actions: &[[0; 4], [level::BY_SHOT, 0, 1, 0]],
                commands: &[[level::Command::PICKUP, 255, 1, 0]],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let step_cell = map.grid.cell_mut(1, 0).unwrap();
        step_cell.0[10] = 47;
        step_cell.0[11] = 22; // 22 * 32 = 704
        map.grid.cell_mut(2, 0).unwrap().0[15] = 1;
        let mut scene = build(&map, &Models::default(), &texture_file());

        // Shot clears both entry (716.8 > 704) and exit (870.1 > 832), yet intersects the riser at lx=256 (793.75 <= 832).
        scene.shoot([-512.0, 640.0, 0.0], [1.0, 0.3, 0.0], 16, 0);
        tick(&mut scene);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());

        // Ramp kind 51 (rises +lx/4 up to +127): clears entry (704.10 > 704) and exit (831.10 > 831) yet hits midpoint step (767.60 <= 768).
        scene.grid.cell_mut(1, 0).unwrap().0[10] = 51;
        scene.shoot([-512.0, 640.6, 0.0], [1.0, 127.0 / 512.0, 0.0], 16, 0);
        tick(&mut scene);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());
    }

    #[test]
    fn shot_stops_at_exit_and_released_hidden_tag_counts_once() {
        // 3×1 strip: cell 0 BY_SHOT pickup 0 (hidden tag), cell 1 BY_SHOT exit, cell 2 BY_SHOT pickup 2.
        // Pickup 1 is an uncollected normal tag in cell 2 so 1 of 2 tags reads 50%, never double-counted to 100%.
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        build::all(
            &mut data,
            &build::Tables {
                pickups: &[
                    [0, 0, kind::TAG, 1, 1, 0, 1, 0],
                    [2, 0, kind::TAG, 1, 0, 0, 0, 0],
                    [2, 0, kind::BATTERY, 1, 1, 0, 1, 0],
                ],
                actions: &[
                    [0; 4],
                    [level::BY_SHOT, 0, 1, 0],
                    [level::BY_SHOT, 1, 1, 0],
                    [level::BY_SHOT, 2, 1, 0],
                ],
                commands: &[
                    [level::Command::PICKUP, 255, 1, 0],
                    [level::Command::EXIT, 255, 0, 0],
                    [level::Command::PICKUP, 255, 1, 2],
                ],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        map.grid.cell_mut(0, 0).unwrap().0[15] = 1;
        map.grid.cell_mut(1, 0).unwrap().0[15] = 2;
        map.grid.cell_mut(2, 0).unwrap().0[15] = 3;
        let mut scene = build(&map, &Models::default(), &texture_file());

        // Two tags can come out (one through the action), neither collected yet.
        assert_eq!(scene.objectives(&[campaign::TAGS]), 0);
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16, 0);
        let mut said = Vec::new();
        for _ in 0..12 {
            said.extend(scene.update(1.0 / 30.0, [0.0; 3]).said);
        }
        assert!(said.contains(&Said::Exit));
        // Cell 2's action behind the EXIT cell must not run.
        assert!(!scene.pickups.items[2].as_ref().unwrap().lying());

        // Picking up the released tag counts it once (50%, not double-counted to 100%).
        scene.pick_up([-512.0, 0.0, 0.0]);
        assert_eq!(scene.inventory.tags, 1);
        assert_eq!(scene.objectives(&[campaign::TAGS]), 50);
        assert!(scene.pickups.items[0].as_ref().unwrap().attainable);
    }

    #[test]
    fn shooting_enemy_damages_kills_counts_assessment_and_blocks_behind() {
        // 3×1 strip: cell 1 holds an enemy (kind 6, hp 32), cell 2 holds BY_SHOT pickup 0.
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut alien = [0u8; 20];
        alien[0] = 6;
        alien[1] = 1;
        alien[2] = 0;
        alien[5] = 1;
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[alien],
                pickups: &[[2, 0, kind::BATTERY, 1, 1, 0, 1, 0]],
                actions: &[[0; 4], [level::BY_SHOT, 0, 1, 0]],
                commands: &[[level::Command::PICKUP, 255, 1, 0]],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        map.grid.cell_mut(2, 0).unwrap().0[15] = 1;
        let mut scene = build(&map, &Models::default(), &texture_file());

        // Non-lethal 16 dmg hits the alien and stops the ray before cell 2.
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16, 0);
        tick(&mut scene);
        assert_eq!(scene.enemies.items[0].as_ref().unwrap().health, 16);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());
        assert_eq!(scene.assessment(&[6]), [0, 100, 0]);

        // Lethal 16 dmg kills the alien, updating assessment and objectives to 100%.
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16, 0);
        tick(&mut scene);
        assert_eq!(scene.enemies.killed(6), 1);
        assert_eq!(scene.assessment(&[6]), [100, 100, 100]);

        // Once dying/dead, shots pass through to cell 2 behind it.
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16, 0);
        tick(&mut scene);
        assert!(scene.pickups.items[0].as_ref().unwrap().lying());
    }

    #[test]
    fn exit_shot_stops_before_damaging_enemy_behind_it() {
        // 3×1 strip: cell 1 holds BY_SHOT EXIT action 1; cell 2 holds an enemy (kind 6, hp 16).
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut alien = [0u8; 20];
        alien[0] = 6;
        alien[1] = 2;
        alien[2] = 0;
        alien[5] = 0; // hp = 16
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[alien],
                actions: &[[0; 4], [level::BY_SHOT, 0, 1, 0]],
                commands: &[[level::Command::EXIT, 255, 0, 0]],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        map.grid.cell_mut(1, 0).unwrap().0[15] = 1;
        let mut scene = build(&map, &Models::default(), &texture_file());

        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32, 0);
        let mut said = Vec::new();
        for _ in 0..12 {
            said.extend(scene.update(1.0 / 30.0, [0.0; 3]).said);
        }
        assert_eq!(said, [Said::Exit]);
        assert_eq!(scene.enemies.items[0].as_ref().unwrap().health, 16);
        assert_eq!(scene.enemies.killed_aliens(), 0);
        assert_eq!(scene.assessment(&[6])[0], 0);
    }

    #[test]
    fn unattainable_waiting_enemies_are_excluded_from_mission_totals() {
        // 3×1 strip:
        // - enemy 0: active immediately at cell 2 (kind 6)
        // - enemy 1: waiting (needs = 1) at cell 2, backed by BY_PLAYER action on cell 1
        // - enemy 2: waiting (needs = 2) at cell 2, with NO reachable trigger supply
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let enemy = |needs| {
            let mut r = [0u8; 20];
            r[0] = 6;
            r[1] = 2;
            r[2] = 0;
            r[8] = needs;
            r
        };
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[enemy(0), enemy(1), enemy(2)],
                actions: &[[0; 4], [level::BY_PLAYER, 0, 1, 0]],
                commands: &[[level::Command::ENEMY, 255, 1, 1]],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        map.grid.cell_mut(1, 0).unwrap().0[15] = 1;
        let mut scene = build(&map, &Models::default(), &texture_file());

        // Only enemy 0 and enemy 1 are attainable (enemy 2 stays unreachable).
        assert_eq!(scene.enemies.total(6), 2);
        assert_eq!(scene.enemies.total_aliens(), 2);

        // Trigger spawn of enemy 1 and kill both attainable enemies.
        let (x1, _, z1) = scene.grid.cell_centre(1, 0);
        scene.walk_into([x1 as f32, z1 as f32]);
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32, 0);
        tick(&mut scene);
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32, 0);
        tick(&mut scene);
        assert_eq!(scene.enemies.killed(6), 2);
        assert_eq!(scene.objectives(&[6]), 100);
        assert_eq!(scene.assessment(&[6])[0], 100);
    }

    #[test]
    fn shooting_a_crate_destroys_it_frees_its_cell_and_drops_its_pickup() {
        // 3×1 strip: a crate (kind 20, 80 hp) at cell 1 drops hidden pickup 1 when destroyed.
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut a_crate = [0u8; 16];
        a_crate[0] = 1;
        a_crate[2] = 20;
        a_crate[4] = 5;
        a_crate[6] = 1;
        a_crate[7] = 255;
        build::all(
            &mut data,
            &build::Tables {
                objects: &[a_crate],
                pickups: &[
                    [0, 0, kind::TAG, 1, 1, 0, 0, 0],
                    [2, 0, kind::BATTERY, 1, 1, 0, 1, 0],
                ],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let mut scene = build(&map, &Models::default(), &texture_file());
        assert!(scene.grid.cell(1, 0).unwrap().blocked_by_object());
        assert_eq!(scene.objectives(&[20]), 0);
        assert!(!scene.pickups.items[1].as_ref().unwrap().lying());

        // A shotgun blast starts the countdown; the crate still stands and blocks.
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 80, 1);
        for _ in 0..4 {
            scene.update(1.0 / 30.0, [0.0; 3]);
        }
        assert!(scene.props.items[0].as_ref().unwrap().health <= 0);
        assert!(scene.grid.cell(1, 0).unwrap().blocked_by_object());
        // After the delay it goes out: the cell is free, the hidden battery lies where it stood.
        for _ in 0..=objects::DESTRUCTION_TICKS {
            scene.update(1.0 / 30.0, [0.0; 3]);
        }
        assert!(!scene.grid.cell(1, 0).unwrap().blocked_by_object());
        assert_eq!(scene.objectives(&[20]), 100);
        let battery = scene.pickups.items[1].as_ref().unwrap();
        assert!(battery.lying());
        assert_eq!(battery.at, [0.0, 0.0]);
    }

    #[test]
    fn a_barrel_resists_the_pistol_and_its_blast_kills_and_hurts() {
        // 3×1 strip: a barrel (kind 23, 16 hp) at cell 1, an enemy (kind 6) at cell 2, the player at cell 0.
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut barrel = [0u8; 16];
        barrel[0] = 1;
        barrel[2] = 23;
        barrel[4] = 1;
        barrel[6] = 255;
        barrel[7] = 255;
        let mut enemy = [0u8; 20];
        enemy[0] = 6;
        enemy[1] = 2;
        enemy[2] = 0;
        enemy[6] = 255;
        build::all(
            &mut data,
            &build::Tables {
                objects: &[barrel],
                enemies: &[enemy],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let mut scene = build(&map, &Models::default(), &texture_file());

        // The 9mm bounces off the barrel's shell.
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16, 0);
        tick(&mut scene);
        assert_eq!(scene.props.items[0].as_ref().unwrap().health, 16);
        // The shotgun blows it up; its blast kills the enemy next to it and hurts the player in the next cell.
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 80, 1);
        tick(&mut scene);
        for _ in 0..=objects::DESTRUCTION_TICKS {
            scene.update(1.0 / 30.0, [-768.0, 512.0, 0.0]);
        }
        assert_eq!(scene.props.destroyed(23), 1);
        assert!(!scene.grid.cell(1, 0).unwrap().blocked_by_object());
        assert_eq!(scene.enemies.killed(6), 1);
        assert_eq!(scene.inventory.health, 50);
        // The enemy's cell (2, 0) was not blocked by the barrel and stays so.
        assert!(!scene.grid.cell(2, 0).unwrap().blocked_by_object());
    }

    #[test]
    fn a_barrier_blasted_to_pieces_frees_its_cells_and_hides_its_faces() {
        // 3×1 strip: a barrier (kind 21, 16 hp) at cell 1, built from map faces 0 and 1.
        let vertices = [[0, 0, 0], [512, 0, 0], [512, 512, 0], [0, 512, 0]];
        let faces = [([0, 1, 2, 3], 0, 0), ([0, 1, 2, 3], 1, 0)];
        let mut data = build::map(&vertices, &faces, 3, 1);
        let mut barrier = [0u8; 16];
        barrier[0] = 1;
        barrier[2] = 21;
        barrier[4] = 1;
        barrier[6] = 255;
        barrier[7] = 255;
        barrier[8] = 1;
        barrier[9] = 1;
        barrier[10..12].copy_from_slice(&0u16.to_le_bytes());
        barrier[12..14].copy_from_slice(&2u16.to_le_bytes());
        build::all(
            &mut data,
            &build::Tables {
                objects: &[barrier],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let mut scene = build(&map, &Models::default(), &texture_file());
        assert!(scene.grid.cell(1, 0).unwrap().blocked_by_object());
        // Each face keeps its own vertex range: hiding one never hides another's.
        let ranges = scene.props.items[0].as_ref().unwrap().vertices.clone();
        assert_eq!(ranges, [0..4, 4..8]);

        // Bullets never dent a reinforced barricade; a seismic charge's blast starts its destruction.
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 80, 1);
        tick(&mut scene);
        assert_eq!(scene.props.items[0].as_ref().unwrap().health, 16);
        scene.inventory.charges = 1;
        assert!(scene.throw_grenade([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0]));
        assert_eq!(scene.inventory.charges, 0);
        // The grenade flies into the barrier's cell and its direct hit starts the countdown; the blast reaches
        // the cells around, the countdown runs out.
        for _ in 0..40 {
            scene.update(1.0 / 30.0, [0.0; 3]);
        }
        assert_eq!(scene.objectives(&[21]), 100);
        assert!(!scene.grid.cell(1, 0).unwrap().blocked_by_object());
        // Its faces are drawn together at one point: nothing of the wall shows.
        let first = scene.vertices[0].position;
        assert!(scene.vertices[1..8].iter().all(|v| v.position == first));
    }

    #[test]
    fn a_thrown_grenade_blasts_what_stands_around_where_it_lands() {
        // 3×1 strip: a guard (kind 11, 16 hp) stands at cell 1; a seismic charge from cell 0 arcs into cell 2
        // and its blast kills the guard and singes the player standing at cell 0's centre (ring 1, 25).
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut guard = [0u8; 20];
        guard[0] = 11;
        guard[1] = 1;
        guard[2] = 0;
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[guard],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let mut scene = build(&map, &Models::default(), &texture_file());
        scene.inventory.charges = 1;
        assert!(scene.throw_grenade([-512.0, 512.0, 0.0], [1.0, -0.2, 0.0]));
        assert_eq!(scene.inventory.charges, 0);
        // Nothing left to throw.
        assert!(!scene.throw_grenade([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0]));
        for _ in 0..40 {
            scene.update(1.0 / 30.0, [-512.0, 0.0, 0.0]);
        }
        assert_eq!(scene.objectives(&[11]), 100);
        assert_eq!(scene.inventory.health, 75);
    }

    #[test]
    fn a_released_facehugger_leaps_out_of_its_crate() {
        // 3×1 strip: a crate (kind 20) at cell 1 holds a facehugger (kind 2).
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut a_crate = [0u8; 16];
        a_crate[0] = 1;
        a_crate[2] = 20;
        a_crate[3] = 2;
        a_crate[4] = 5;
        a_crate[6] = 0;
        a_crate[7] = 255;
        let mut hugger = [0u8; 20];
        hugger[0] = 2;
        hugger[1] = 1;
        hugger[2] = 0;
        hugger[8] = 1; // waits in its crate until the release counts it
        build::all(
            &mut data,
            &build::Tables {
                objects: &[a_crate],
                enemies: &[hugger],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let mut scene = build(&map, &Models::default(), &texture_file());
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 80, 1);
        tick(&mut scene);
        for _ in 0..=objects::DESTRUCTION_TICKS {
            scene.update(1.0 / 30.0, [0.0; 3]);
        }
        let enemy = scene.enemies.items[0].as_ref().unwrap();
        assert!(enemy.leap.is_some());
        let floor = scene
            .grid
            .floor_at(enemy.position[0] as i32, enemy.position[2] as i32)
            .unwrap() as f32;
        // Halfway through the leap it is at the top of its arc.
        for _ in 0..8 {
            scene.enemies.update(
                1.0 / 30.0,
                [0.0; 3],
                &scene.grid,
                &mut scene.inventory,
                &mut scene.vertices,
                [0.0; 3],
            );
        }
        let enemy = scene.enemies.items[0].as_ref().unwrap();
        assert!(enemy.position[1] > floor + 128.0, "{}", enemy.position[1]);
        // And it lands back on the floor.
        for _ in 0..8 {
            scene.enemies.update(
                1.0 / 30.0,
                [0.0; 3],
                &scene.grid,
                &mut scene.inventory,
                &mut scene.vertices,
                [0.0; 3],
            );
        }
        let enemy = scene.enemies.items[0].as_ref().unwrap();
        assert!(enemy.leap.is_none());
        assert_eq!(enemy.position[1], floor);
    }

    #[test]
    fn a_valve_closes_a_vent_and_a_shot_breaks_one_without_counting_it() {
        // 3×1 strip: an intact open vent (kind 16, needs 1 of 1, base health 1) at cell 1; cell 0's action
        // closes it.
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut vent = [0u8; 20];
        vent[0] = 16;
        vent[1] = 1;
        vent[2] = 0;
        vent[5] = 1;
        vent[7] = 1;
        vent[8] = 1;
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[vent],
                actions: &[[0; 4], [level::BY_PLAYER, 0, 1, 0]],
                commands: &[[level::Command::ENEMY, 255, 255, 0]],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        map.grid.cell_mut(0, 0).unwrap().0[15] = 1;
        let mut scene = build(&map, &Models::default(), &texture_file());
        assert_eq!(scene.vents.total(16), 1);
        assert_eq!(scene.objectives(&[16]), 0);

        // Two shots break the pipe (32 health); a round stops at it, so it takes one hit each. That does not
        // count as shut, and the pipe now blows.
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32, 0);
        tick(&mut scene);
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32, 0);
        tick(&mut scene);
        assert_eq!(scene.vents.items[0].as_ref().unwrap().health, 0);
        assert_eq!(scene.objectives(&[16]), 0);
        // The valve closes it all the same, and the mission counts it.
        let (x0, _, z0) = scene.grid.cell_centre(0, 0);
        let said = scene.walk_into([x0 as f32, z0 as f32]);
        assert!(said.contains(&Said::VentClosed));
        assert_eq!(scene.objectives(&[16]), 100);
        // The placeholder quad collapses once placed.
        scene.update(1.0 / 30.0, [0.0; 3]);
    }

    #[test]
    fn a_killed_enemy_drops_its_hidden_pickup() {
        // 3×1 strip: a guard (kind 11, 16 hp) at cell 2 drops hidden tag 1 on death.
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut guard = [0u8; 20];
        guard[0] = 11;
        guard[1] = 2;
        guard[2] = 0;
        guard[6] = 1;
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[guard],
                pickups: &[
                    [0, 0, kind::TAG, 1, 1, 0, 0, 0],
                    [2, 0, kind::TAG, 1, 1, 0, 1, 0],
                ],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let mut scene = build(&map, &Models::default(), &texture_file());
        // Both tags are attainable (the hidden one through the guard); none collected.
        assert_eq!(scene.pickups.total_tags(), 2);
        assert_eq!(scene.objectives(&[campaign::TAGS]), 0);

        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32, 0);
        tick(&mut scene);
        assert_eq!(scene.enemies.killed(11), 1);
        let tag = scene.pickups.items[1].as_ref().unwrap();
        assert!(tag.lying());
        let (x2, _, z2) = scene.grid.cell_centre(2, 0);
        assert_eq!(tag.at, [x2 as f32, z2 as f32]);
        // Picking it up completes the tag mission.
        scene.pick_up([x2 as f32, 0.0, z2 as f32]);
        assert_eq!(scene.inventory.tags, 1);
        assert_eq!(scene.objectives(&[campaign::TAGS]), 50);
    }
    #[test]
    fn the_explgfx_frames_draw_the_effects_on_their_own_layers() {
        use trilogy_formats::psxt::{Depth, Page};
        // A synthetic 8-bit effect file: one page, 45 frames of 8x8 pixels.
        let mut art = psxt::TextureFile {
            info: vec![0; 16],
            pages: vec![Page {
                number: 0,
                depth: Depth::Bits8,
                indices: vec![1; PAGE_SIZE * PAGE_SIZE],
                banks: vec![vec![0x7fff; 256]],
                rects: Vec::new(),
            }],
        };
        art.pages[0].rects = (0..45)
            .map(|i| psxt::Rect {
                x: (i as u8 % 16) * 8,
                y: (i as u8 / 16) * 8,
                width: 8,
                height: 8,
                palette: 0,
            })
            .collect();
        let mut data = build::map(&[[0, 0, 0]], &[], 3, 1);
        let mut a_crate = [0u8; 16];
        a_crate[0] = 1;
        a_crate[2] = 20;
        a_crate[4] = 5;
        a_crate[6] = 255;
        a_crate[7] = 255;
        build::all(
            &mut data,
            &build::Tables {
                objects: &[a_crate],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..3 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let mut scene = build_with_enemies(
            &map,
            &Models::default(),
            &texture_file(),
            &EnemyArt::default(),
            false,
            Some(&art),
        );
        // Without map faces there is no level layer: the art's and the placeholder's only.
        assert_eq!(scene.layers.len(), 2);
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 80, 1);
        tick(&mut scene);
        for _ in 0..=objects::DESTRUCTION_TICKS {
            scene.update(1.0 / 30.0, [0.0; 3]);
        }
        // The smoke the crate left uses one of the art's frames on its layer, not the placeholder colours.
        let placeholder = scene.layers.len() as u32 - 1;
        let pool = scene.effects.base()..scene.vertices.len();
        assert!(scene.vertices[pool].iter().any(|v| v.layer != placeholder));
    }
    #[test]
    fn weapons_fire_the_games_own_rounds_and_damage_halves_late_in_flight() {
        // A 4x1 strip with an alien (kind 6, 64 hp) at cell 3.
        let mut data = build::map(&[[0, 0, 0]], &[], 4, 1);
        let mut alien = [0u8; 20];
        alien[0] = 6;
        alien[1] = 3;
        alien[5] = 3; // (3 + 1) * 16 = 64 hp
        build::all(
            &mut data,
            &build::Tables {
                enemies: &[alien],
                ..build::Tables::default()
            },
        );
        let mut map = level::parse_map(&data).unwrap();
        for x in 0..4 {
            map.grid.cell_mut(x, 0).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
        }
        let mut scene = build(&map, &Models::default(), &texture_file());

        // The pistol fires one 256-unit round with 16 damage; the pulse fires its burst of three staggered
        // rounds, the flamethrower its two streams.
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 0, 0);
        assert_eq!(scene.projectiles.len(), 1);
        assert_eq!(scene.projectiles[0].damage, 16);
        assert_eq!(scene.projectiles[0].max_life, 20);
        scene.projectiles.clear();
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 0, 2);
        assert_eq!(
            scene
                .projectiles
                .iter()
                .map(|p| p.velocity[0])
                .collect::<Vec<_>>(),
            [256.0, 384.0, 512.0]
        );
        scene.projectiles.clear();
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 0, 3);
        assert_eq!(scene.projectiles.len(), 2);

        // A round reaching its target late in flight deals half damage, as the game has it: past half its life
        // a pistol round hurts for 8 instead of 16.
        scene.projectiles.clear();
        scene.projectiles.push(Projectile {
            kind: 0,
            weapon: 0,
            position: [300.0, 512.0, 0.0],
            velocity: [256.0, 0.0, 0.0],
            life: 5,
            max_life: 20,
            damage: 16,
            last_action: None,
        });
        for _ in 0..4 {
            scene.update(1.0 / 30.0, [0.0; 3]);
        }
        assert_eq!(scene.enemies.items[0].as_ref().unwrap().health, 56);
    }
}
