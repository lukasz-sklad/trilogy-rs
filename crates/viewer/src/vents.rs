//! Steam and flame vents (enemy records `16..=19`): hazards the mission asks shut. A valve's action closes one
//! (a negative [`Command::ENEMY`] count brings its count below what it needs, as the game's trigger does), which
//! counts once towards the mission and stops its blowing; a shot can break a pipe, which makes the hazard worse
//! (as in the original) but does not count.
//!
//! A vent whose health is 0 blows from the start: floor vents (16, 17) puff horizontally along their facing,
//! ceiling vents (18, 19) vertically, the floor steam vent every 3 ticks and the rest every 2 while the record's
//! phase cycle is active (its speed word is the burst, its attack-range word the period). Puffs fly until a
//! kind-20 wall or a cell closed between floor and ceiling (the game's own cell rule, not the puff's height),
//! their 32-tick life, or the player: steam takes 5 health, flames 10, with the game's own hurt cooldown. Vents
//! have no art of their own in the map: until the real effect art exists, the nozzle and each puff are
//! translucent placeholder
//! quads in the hazard's colours.

use std::ops::Range;

use glam::Vec3;
use trilogy_formats::level::{self, Grid};
use trilogy_formats::psxt::PAGE_SIZE;

use crate::audio::Cue;
use crate::clock::Clock;
use crate::enemies::intersect_cylinder;
use crate::inventory::Inventory;
use crate::scene::{EYE_HEIGHT, Placed, Vertex};

/// How near the middle of its cell a vent stands, and how tall its hazard body is (the game's own hitbox).
const RADIUS: f32 = 256.0;
const HEIGHT: f32 = 768.0;
/// The placeholder nozzle quad's size.
const WIDTH: f32 = 256.0;
/// The most puffs flying at once, and how long each lives (the game's own projectile life).
const PUFFS: usize = 96;
const PUFF_LIFE: u8 = 32;
/// How near a player a vent keeps blowing (the game's own 7680).
const EMIT_REACH: f32 = 7680.0;
/// A puff touches the player this near, and this high above their feet.
const HIT_RADIUS: f32 = 256.0;
const HIT_HEIGHT: f32 = 1024.0;

/// The translucent colours the placeholder layer draws open vents in: steam grey-white, flames orange.
const STEAM: [u8; 4] = [224, 236, 244, 168];
const FLAME: [u8; 4] = [255, 168, 40, 168];

/// One placed vent.
#[derive(Debug, Clone)]
pub struct Vent {
    pub kind: u8,
    /// The nozzle's world position.
    pub position: [f32; 3],
    /// The game's own spawn health: `(base + 1) × 16` on the middle difficulty, but a base of 0 stays 0 — such a
    /// pipe is broken from the start and blows.
    pub health: i32,
    /// Counts towards what the record needs (`counted >= needs` keeps it open).
    counted: u8,
    needs: u8,
    /// A valve has closed it (`counted < needs`); counted once towards the mission.
    pub shut: bool,
    /// The octant its hazard blows towards (byte 4, turned round as the game turns it).
    facing: u8,
    /// Where a puff goes from the nozzle (a unit vector) and how fast, by the record's kind and placement.
    direction: [f32; 3],
    speed: f32,
    /// Whether its ambient hiss or roar is sounding (so the scene hears only the changes).
    sounding: bool,
    /// The emission phase cycle: active when `phase < start || phase > burst`, then a puff every few ticks.
    phase: u16,
    period: u16,
    start: u16,
    burst: u16,
    counter: u8,
    vertices: Range<usize>,
}

impl Vent {
    fn open(&self) -> bool {
        self.counted >= self.needs
    }

    /// A broken pipe: its hazard blows (the intact ones wait until shot).
    fn broken(&self) -> bool {
        self.health <= 0
    }

    fn emitting(&self) -> bool {
        self.open() && self.broken()
    }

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
        // The game's spawn health: a zero base stays zero (a broken pipe), the rest gain one and scale by 16.
        let base = i32::from(record.health_base());
        let health = if base == 0 { 0 } else { (base + 1) * 16 };
        // Puffs: floor vents blow horizontally along the record's own facing; ceiling vents vertically, down when
        // the signed offset hangs them from the ceiling.
        let yaw = f32::from(record.vent_facing()) * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = yaw.sin_cos();
        let (direction, speed) = match kind {
            16 => ([sin, 0.0, cos], 60.0),
            17 => ([sin, 0.0, cos], 120.0),
            18 => (
                [0.0, if record.vent_offset() < 0 { -1.0 } else { 1.0 }, 0.0],
                65.0,
            ),
            _ => (
                [0.0, if record.vent_offset() < 0 { -1.0 } else { 1.0 }, 0.0],
                90.0,
            ),
        };
        // The record's phase cycle: the word at 16 is the period (the game's entity bytes `0x48`), the word at 18
        // where the quiet spell starts, the speed word at 14 where it ends.
        let period = u16::from_le_bytes([record.bytes[16], record.bytes[17]]);
        let burst = record.speed();
        let start = record.attack_range();
        Some(Self {
            kind,
            position: [x as f32, y as f32, z as f32],
            health,
            counted,
            needs,
            shut,
            facing,
            direction,
            speed,
            sounding: false,
            phase: 0,
            period,
            start,
            burst,
            counter: 0,
            vertices,
        })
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

    /// The placeholder nozzle quad, facing the way its hazard blows; a closed valve is a point.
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

/// One flying puff of steam or flame, drawn as a small placeholder quad.
#[derive(Debug, Clone)]
struct Puff {
    position: [f32; 3],
    velocity: [f32; 3],
    steam: bool,
    age: u8,
    facing: u8,
    vertices: Range<usize>,
}

impl Puff {
    /// The EXPLGFX frame the game's own effect dispatch shows for this puff's age (steam 24..29, flames 11..16).
    fn frame(&self) -> usize {
        (if self.steam { 24 } else { 11 }) + usize::from(self.age / 5).min(5)
    }

    /// Puts the puff's quad where it is, or together at a point when it is out.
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
        // The game's own sizes: steam grows wider, flames taller.
        let age = f32::from(self.age);
        let (half_width, half_height) = if self.steam {
            (64.0 + age * 3.0, 40.0 + age * 2.0)
        } else {
            (64.0 + age * 2.0, 96.0 + age * 3.0)
        };
        let yaw = f32::from(self.facing) * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = yaw.sin_cos();
        let across = [cos, 0.0, -sin];
        let corners: [[f32; 3]; 4] = [
            [
                x - across[0] * half_width,
                y - half_height,
                z - across[2] * half_width,
            ],
            [
                x + across[0] * half_width,
                y - half_height,
                z + across[2] * half_width,
            ],
            [
                x + across[0] * half_width,
                y + half_height,
                z + across[2] * half_width,
            ],
            [
                x - across[0] * half_width,
                y + half_height,
                z - across[2] * half_width,
            ],
        ];
        let frame = art
            .as_ref()
            .and_then(|frames| frames.get(self.frame()).copied().flatten());
        let uvs = match frame {
            Some(frame) => [
                [frame.left, frame.bottom],
                [frame.right, frame.bottom],
                [frame.right, frame.top],
                [frame.left, frame.top],
            ],
            None => {
                let (u0, u1) = if self.steam { (0.0, 0.5) } else { (0.5, 1.0) };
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

/// All vents of a level, by their number in the enemies table, their placeholder quads, and the puffs they blow.
#[derive(Debug, Clone, Default)]
pub struct Vents {
    /// The EXPLGFX frames for the puffs (`None` without the file: the placeholder colours).
    art: Option<Vec<Option<Placed>>>,
    /// The placeholder colours' layer, used when a frame is missing.
    placeholder: u32,
    pub items: Vec<Option<Vent>>,
    pub vertices: Range<usize>,
    /// Closed vents by `kind - 16`.
    shut: [usize; 4],
    /// The flying puffs: `None` is a free pool slot with its quad drawn at a point.
    puffs: Vec<Option<Puff>>,
    /// Quad states changed since they were last placed.
    dirty: bool,
    clock: Clock,
}

impl Vents {
    /// Allocates one translucent placeholder quad per vent record of kind `16..=19` whose cell lies on the grid,
    /// preserving record-index alignment for [`Vents::count`], and a pool of puff quads. The quads are drawn
    /// blended, after the level.
    pub fn new(
        records: &[level::Enemy],
        grid: &Grid,
        layer: u32,
        art: Option<Vec<Option<Placed>>>,
        vertices: &mut Vec<Vertex>,
        see_through: &mut Vec<u32>,
    ) -> Self {
        let first = vertices.len();
        let mut items = Vec::with_capacity(records.len());
        for record in records {
            let start = vertices.len();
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
        // The puff pool: one quad per slot, drawn at a point until a puff takes it.
        let mut puffs = Vec::with_capacity(PUFFS);
        for _ in 0..PUFFS {
            let base = vertices.len() as u32;
            vertices.extend(
                [Vertex {
                    position: [0.0; 3],
                    uv: [0.0, 0.0],
                    layer,
                    light: 128 * 4,
                }; 4],
            );
            see_through.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
            puffs.push(None);
        }
        let mut vents = Self {
            art,
            placeholder: layer,
            items,
            vertices: range,
            shut: [0; 4],
            puffs,
            dirty: false,
            clock: Clock::default(),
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
        // The nozzle quads go in placed already: open vents drawn, shut ones together at a point.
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
        let open_before = vent.open();
        let counted = i32::from(vent.counted) + i32::from(delta);
        vent.counted = counted.clamp(0, i32::from(vent.needs)) as u8;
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
        if open_before != vent.open() {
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

    /// Finds the closest open, intact vent intersected by `(origin, dir)` up to distance `max_t`. A broken pipe
    /// no longer takes damage, as in the game.
    pub fn find_hit(&self, origin: [f32; 3], dir: Vec3, max_t: f32) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (idx, slot) in self.items.iter().enumerate() {
            let Some(vent) = slot else { continue };
            if !vent.open() || vent.broken() {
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

    /// A shot deals `damage` to vent `index`; enough of it breaks the pipe, which starts it blowing. Returns
    /// whether it hit.
    pub fn damage(&mut self, index: usize, damage: i32) -> bool {
        let Some(vent) = self.items.get_mut(index).and_then(Option::as_mut) else {
            return false;
        };
        if vent.broken() || !vent.open() {
            return false;
        }
        vent.health -= damage;
        if vent.health <= 0 {
            vent.health = 0;
        }
        true
    }

    /// Writes the placeholder nozzle quads into the scene's vertices when their states changed: closed vents are
    /// drawn together at one point. Returns the range to copy to the GPU.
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

    /// Runs the emission cycles and the puffs on at 30 Hz: broken open pipes blow, puffs fly until a wall, their
    /// life or the player (`player` is the eye), and a hit takes 5 health (steam) or 10 (flames). Returns the
    /// vertex ranges that changed.
    pub fn update(
        &mut self,
        seconds: f32,
        player: [f32; 3],
        grid: &Grid,
        inventory: &mut Inventory,
        vertices: &mut [Vertex],
        cues: &mut Vec<Cue>,
    ) -> Vec<Range<usize>> {
        let ticks = self.clock.run(seconds);
        let mut changed = Vec::new();
        for _ in 0..ticks {
            // What the open broken pipes blow this tick, gathered before the puff pool is touched.
            let mut to_emit: Vec<([f32; 3], [f32; 3], bool, u8)> = Vec::new();
            for (index, slot) in self.items.iter_mut().enumerate() {
                let Some(vent) = slot else { continue };
                vent.phase += 1;
                if vent.phase > vent.period {
                    vent.phase = 0;
                }
                if !vent.emitting() {
                    if vent.sounding {
                        vent.sounding = false;
                        cues.push(Cue::Ambient {
                            id: index as u32,
                            name: if matches!(vent.kind, 16 | 18) {
                                "1203-nit"
                            } else {
                                "0503-fla"
                            },
                            active: false,
                            x: vent.position[0],
                            z: vent.position[2],
                        });
                    }
                    continue;
                }
                let dx = player[0] - vent.position[0];
                let dz = player[2] - vent.position[2];
                if dx * dx + dz * dz > EMIT_REACH * EMIT_REACH {
                    if vent.sounding {
                        vent.sounding = false;
                        cues.push(Cue::Ambient {
                            id: index as u32,
                            name: if matches!(vent.kind, 16 | 18) {
                                "1203-nit"
                            } else {
                                "0503-fla"
                            },
                            active: false,
                            x: vent.position[0],
                            z: vent.position[2],
                        });
                    }
                    continue;
                }
                // The record's phase cycle: quiet while the phase falls between its start and its speed word.
                let steam = matches!(vent.kind, 16 | 18);
                let sounding = vent.phase < vent.start || vent.phase > vent.burst;
                if vent.sounding != sounding {
                    vent.sounding = sounding;
                    cues.push(Cue::Ambient {
                        id: index as u32,
                        name: if steam { "1203-nit" } else { "0503-fla" },
                        active: sounding,
                        x: vent.position[0],
                        z: vent.position[2],
                    });
                }
                if !sounding {
                    continue;
                }
                vent.counter += 1;
                let interval = if vent.kind == 16 { 3 } else { 2 };
                if vent.counter < interval {
                    continue;
                }
                vent.counter = 0;
                to_emit.push((
                    vent.position,
                    [
                        vent.direction[0] * vent.speed,
                        vent.direction[1] * vent.speed,
                        vent.direction[2] * vent.speed,
                    ],
                    steam,
                    vent.facing,
                ));
            }
            for (position, velocity, steam, facing) in to_emit {
                self.emit(position, velocity, steam, facing, vertices, &mut changed);
            }
            for slot in self.puffs.iter_mut() {
                let Some(puff) = slot else { continue };
                let mut out = false;
                puff.age += 1;
                if puff.age >= PUFF_LIFE {
                    out = true;
                }
                if !out {
                    puff.position = [
                        puff.position[0] + puff.velocity[0],
                        puff.position[1] + puff.velocity[1],
                        puff.position[2] + puff.velocity[2],
                    ];
                    let x = puff.position[0].round() as i32;
                    let z = puff.position[2].round() as i32;
                    // The game's own puff rule (the cells along the path, not the puff's height): a wall of kind
                    // 20 or a cell closed between floor and ceiling stops it; everything else it flies through.
                    match grid.cell_at(x, z) {
                        Some((cell, _, _))
                            if cell.kind() != 20 && cell.ceiling() > cell.floor() => {}
                        _ => out = true,
                    }
                    if !out {
                        let feet = player[1] - EYE_HEIGHT;
                        if (puff.position[0] - player[0]).abs() < HIT_RADIUS
                            && (puff.position[2] - player[2]).abs() < HIT_RADIUS
                            && puff.position[1] >= feet
                            && puff.position[1] <= feet + HIT_HEIGHT
                        {
                            inventory.hurt(if puff.steam { 5 } else { 10 });
                            out = true;
                        }
                    }
                }
                let range = puff.vertices.clone();
                puff.place(&self.art, self.placeholder, vertices, !out);
                changed.push(range);
                if out {
                    *slot = None;
                }
            }
        }
        changed
    }

    /// One more puff, in the pool's first free slot.
    #[allow(clippy::too_many_arguments)]
    fn emit(
        &mut self,
        position: [f32; 3],
        velocity: [f32; 3],
        steam: bool,
        facing: u8,
        vertices: &mut [Vertex],
        changed: &mut Vec<Range<usize>>,
    ) {
        let Some(slot) = self.puffs.iter().position(Option::is_none) else {
            return;
        };
        let start = self.vertices.end + slot * 4;
        let range = start..start + 4;
        let puff = Puff {
            position,
            velocity,
            steam,
            age: 0,
            facing,
            vertices: range.clone(),
        };
        self.puffs[slot] = Some(puff.clone());
        puff.place(&self.art, self.placeholder, vertices, true);
        changed.push(range);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::level::{self, build};

    #[allow(clippy::too_many_arguments)]
    fn record(
        kind: u8,
        cx: u8,
        cz: u8,
        health: u8,
        offset: u8,
        counted: u8,
        needs: u8,
        speed: u16,
        period: u16,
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
        bytes[14..16].copy_from_slice(&speed.to_le_bytes());
        bytes[16..18].copy_from_slice(&period.to_le_bytes());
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
            record(16, 0, 0, 0, 8, 0, 0, 60, 360), // floor steam, broken (base 0), 32 + 256 above the floor
            record(18, 1, 0, 1, (-2i8) as u8, 1, 1, 65, 150), // ceiling steam, intact, hangs from the ceiling
            record(17, 1, 0, 0, 0, 0, 1, 120, 150),           // floor flame, already shut
            record(6, 0, 0, 0, 0, 0, 0, 0, 0),                // an alien, not a vent
        ];
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let vents = Vents::new(&records, &grid, 3, None, &mut vertices, &mut see_through);
        assert_eq!(vents.items.len(), 4);
        assert!(vents.items[3].is_none());
        assert_eq!(see_through.len(), (3 + PUFFS) * 6);
        let open = vents.items[0].as_ref().unwrap();
        assert_eq!(open.position, [-256.0, 64.0 + 32.0 + 256.0, 0.0]);
        // The game's spawn health: base 0 stays 0 (broken), the rest gain one and scale by 16.
        assert_eq!(open.health, 0);
        let ceiling = vents.items[1].as_ref().unwrap();
        assert_eq!(ceiling.position, [256.0, 1600.0 - 12.0 * 32.0, 0.0]);
        assert_eq!(ceiling.health, 32);
        assert_eq!(vents.total(16), 1);
        assert_eq!(vents.total(17), 1);
        assert_eq!(vents.total(18), 1);
        // The shut floor vent counts as done from the start.
        assert_eq!(vents.shut(17), 1);
        assert_eq!(vents.shut(16), 0);
    }

    #[test]
    fn counts_close_and_reopen_vents_and_shots_break_intact_pipes() {
        let grid = grid(2, 1);
        let records = [
            record(16, 0, 0, 0, 0, 1, 1, 60, 360),
            record(16, 1, 0, 1, 0, 0, 0, 60, 360),
        ];
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let mut vents = Vents::new(&records, &grid, 0, None, &mut vertices, &mut see_through);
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
        // Shots break an intact pipe (base 1: 32 health); a broken one (base 0) takes no more.
        assert!(vents.damage(1, 31));
        assert!(!vents.damage(0, 100));
        assert!(vents.damage(1, 1));
        assert_eq!(vents.items[1].as_ref().unwrap().health, 0);
        assert!(!vents.damage(1, 1));
        // A closed vent cannot be shot.
        assert_eq!(vents.count(0, -1), Some((16, true)));
        assert!(!vents.damage(0, 100));
        assert!(vents.place(&mut vertices).is_some());
        assert!(vents.place(&mut vertices).is_none());
    }

    #[test]
    fn find_hit_stops_at_open_intact_vents_only() {
        let grid = grid(3, 1);
        let records = [
            record(16, 1, 0, 1, 0, 0, 0, 60, 360), // intact at x 0
            record(16, 2, 0, 0, 0, 1, 2, 60, 360), // shut and broken
        ];
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let vents = Vents::new(&records, &grid, 0, None, &mut vertices, &mut see_through);
        let hit = vents.find_hit([-700.0, 320.0, 0.0], Vec3::X, 2000.0);
        assert_eq!(hit.map(|(i, _)| i), Some(0));
        let miss = vents.find_hit([-700.0, 320.0, 0.0], Vec3::NEG_X, 2000.0);
        assert!(miss.is_none());
    }

    #[test]
    fn broken_vents_blow_puffs_that_hurt_the_player_and_walls_stop_them() {
        // 3×1 strip: a broken steam vent at cell 1 blows along +x (its facing, byte 4 = 2) towards the player
        // at cell 2; a wall in front of the vent stops the puffs.
        let mut grid = grid(3, 1);
        let records = [record(16, 1, 0, 0, 0, 0, 0, 20, 60)];
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let mut vents = Vents::new(&records, &grid, 0, None, &mut vertices, &mut see_through);
        let mut inventory = Inventory::default();
        let vent = vents.items[0].as_ref().unwrap().position;
        let player = [vent[0] + 512.0, vent[1] + EYE_HEIGHT - 64.0, vent[2]];
        // Steam takes 5 health; with the hurt cooldown the hits are spread out.
        for _ in 0..300 {
            vents.update(
                1.0 / 30.0,
                player,
                &grid,
                &mut inventory,
                &mut vertices,
                &mut Vec::new(),
            );
        }
        assert!(inventory.health < 100, "{}", inventory.health);
        assert!(vents.puffs.iter().flatten().count() > 0);

        // A wall between the vent and the player stops every puff.
        grid.cell_mut(1, 0).unwrap().0[10] = 20;
        let mut inventory = Inventory::default();
        for _ in 0..300 {
            vents.update(
                1.0 / 30.0,
                player,
                &grid,
                &mut inventory,
                &mut vertices,
                &mut Vec::new(),
            );
        }
        assert_eq!(inventory.health, 100);
    }

    #[test]
    fn closing_the_valve_stops_the_puffs() {
        let grid = grid(3, 1);
        let records = [record(16, 1, 0, 0, 0, 1, 1, 20, 60)];
        let mut vertices = Vec::new();
        let mut see_through = Vec::new();
        let mut vents = Vents::new(&records, &grid, 0, None, &mut vertices, &mut see_through);
        let mut inventory = Inventory::default();
        let vent = vents.items[0].as_ref().unwrap().position;
        let player = [vent[0] + 512.0, vent[1] + EYE_HEIGHT - 64.0, vent[2]];
        for _ in 0..90 {
            inventory.tick();
            vents.update(
                1.0 / 30.0,
                player,
                &grid,
                &mut inventory,
                &mut vertices,
                &mut Vec::new(),
            );
        }
        assert!(inventory.health < 100);
        // The valve closes it: the already flying puffs and the hurt cooldown run out...
        assert_eq!(vents.count(0, -1), Some((16, true)));
        for _ in 0..40 {
            inventory.tick();
            vents.update(
                1.0 / 30.0,
                player,
                &grid,
                &mut inventory,
                &mut vertices,
                &mut Vec::new(),
            );
        }
        assert!(vents.puffs.iter().all(Option::is_none));
        // ...and with the cooldown fresh nothing else can hurt the player.
        let health = inventory.health;
        for _ in 0..120 {
            inventory.tick();
            vents.update(
                1.0 / 30.0,
                player,
                &grid,
                &mut inventory,
                &mut vertices,
                &mut Vec::new(),
            );
        }
        assert_eq!(inventory.health, health);
    }
}
