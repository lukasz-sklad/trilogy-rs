//! A level as the GPU draws it: one vertex per face corner (texture coordinates differ from face to face), the
//! texture pages as layers of RGBA pixels, the lights and animated textures that change them, and where the player
//! starts. Nothing here touches the GPU.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use trilogy_formats::level::{self, Face, Grid, Map, Model};

use crate::animation::Animations;
use crate::campaign;
use crate::clock::Clock;
use crate::doors::Door;
use crate::enemies::{Enemies, EnemyArt, EnemyAtlas};
use crate::inventory::{Inventory, Lit, kind};
use crate::lifts::Lift;
use crate::lighting::Lights;
pub use crate::logic::Said;
use crate::logic::{Logic, World};
use crate::panels::{self, Panel, Panels};
use crate::pickups::{Item, Pickups};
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
    pub inventory: Inventory,
    /// Clock running the player's timers and floor damage at 30 ticks a second.
    player_clock: Clock,
    /// How many there are of each kind of thing only shooting does for a mission ([`campaign::objectives`]): the
    /// enemies and the vents (kinds 1 to 19, the enemies' table) and the objects to destroy (kinds 20, 21, 23, 25
    /// and 28 to 31, among the map objects).
    pub to_shoot: HashMap<u8, usize>,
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
/// that changed their look and those of the pickups.
#[derive(Debug, Default)]
pub struct Changes {
    pub lights: bool,
    pub vertices: Option<Range<usize>>,
    pub panels: Vec<Range<usize>>,
    pub pickups: Option<Range<usize>>,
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
        logic.walk_into(action, &mut world)
    }

    /// Fires a shot from `origin` along `direction` with weapon damage `damage`: flashes the level lights,
    /// traverses every grid cell via 2D DDA triggering any `BY_SHOT` cell actions up to the first enemy or wall,
    /// diagonal wall, floor or ceiling.
    pub fn shoot(&mut self, origin: [f32; 3], direction: [f32; 3], damage: i32) -> Vec<Said> {
        self.lights.flash();
        let dir = Vec3::from(direction).normalize_or_zero();
        if dir.length_squared() == 0.0 {
            return Vec::new();
        }
        const RANGE: f32 = 12_288.0;
        let mut actions = Vec::new();
        let (max_t, _) = crate::walk::trace_ray(&self.grid, origin, dir, RANGE, |_, _, cell, t| {
            let action = cell.action();
            if action != 0 {
                actions.push((t, action));
            }
        });
        let hit = self.enemies.find_hit(origin, dir, max_t, &self.grid);
        let stop_t = hit.map_or(max_t, |(_, t)| t);
        let mut said = Vec::new();
        let mut exited = false;
        for (t_enter, action) in actions {
            if t_enter > stop_t {
                break;
            }
            let (logic, mut world) = self.world();
            let step_said = logic.shot_into(action, &mut world);
            if step_said.contains(&Said::Exit) {
                exited = true;
            }
            said.extend(step_said);
            if exited {
                break;
            }
        }
        if !exited && let Some((idx, _)) = hit {
            self.enemies.damage_enemy(idx, damage, &self.grid);
        }
        said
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
        logic.use_ahead(at, feet, ahead, &mut world)
    }

    /// How much of what a mission asks (`kinds`, [`campaign::objectives`]) the player has done here, in percent.
    /// Aliens killed (`1..=14`) count directly; vents and destructible objects still pre-credit until interactive.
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
                campaign::TAGS => {
                    let tags = self.pickups.items.iter().flatten();
                    let tags = tags.filter(|item| item.kind == kind::TAG);
                    let shot_only = tags.clone().filter(|item| item.shot_only).count();
                    (usize::from(self.inventory.tags) + shot_only, tags.count())
                }
                kind if (1..=14).contains(&kind) => {
                    let total = self.enemies.total(kind);
                    (self.enemies.killed(kind).min(total), total)
                }
                kind => {
                    let all = self.to_shoot.get(&kind).copied().unwrap_or(0);
                    (all, all)
                }
            };
            done += d;
            total += t;
        }
        campaign::percent(done, total)
    }

    /// The player, their feet at `feet`, picks up what lies near them and they want. Returns what they are told.
    pub fn pick_up(&mut self, feet: [f32; 3]) -> Vec<Said> {
        self.pickups
            .pick_up(feet, &self.grid, &mut self.inventory, &mut self.vertices)
            .into_iter()
            .map(Said::PickedUp)
            .collect()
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

    /// Runs the lights, animated textures, switches and pickups on by `seconds`.
    pub fn update(&mut self, seconds: f32) -> Changes {
        let lights = self.lights.update(seconds);
        let panels = self.panels.update(seconds, &mut self.vertices);
        let pickups = self.pickups.update(seconds, &self.grid, &mut self.vertices);
        let slots = self.animations.update(seconds);
        if slots.is_empty() {
            return Changes {
                lights,
                vertices: None,
                panels,
                pickups,
            };
        }
        let mut moved = vec![false; slots.iter().max().map_or(0, |&s| s + 1)];
        for slot in slots {
            moved[slot] = true;
        }
        let mut any = false;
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
        }
    }
}

/// Where a texture is: its layer and the rectangle on it, in texture coordinates.
#[derive(Debug, Clone, Copy)]
struct Placed {
    layer: u32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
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
    build_with_enemies(map, models, textures, &EnemyArt::default())
}

/// [`build`], also packing decoded enemy sprites onto texture layers and placing enemy billboards in the scene.
pub fn build_with_enemies(
    map: &Map,
    models: &Models,
    textures: &TextureFile,
    enemy_art: &EnemyArt,
) -> Scene {
    let mut files = vec![textures];
    // The switches' textures and the pickups', when there are, after the level's.
    let switch_file = files.len();
    files.extend(models.switches.as_ref().map(|switches| &switches.textures));
    let pickup_file = files.len();
    files.extend(models.pickups.as_ref().map(|pickups| &pickups.textures));
    let mut placed = Textures::new(files);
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
    for (face, added) in map.faces.iter().zip(added) {
        match added {
            Some(added) => add_triangles(&mut scene, &mut see_through, face, added),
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
    // What only shooting does for a mission: vents from the enemy table, destructible objects that are not
    // switches, and (after building `scene.enemies`) only those `1..=14` enemies actually placed on `grid`.
    let non_alien_enemies = enemies
        .iter()
        .map(|e| e.kind)
        .filter(|kind| !(1..=14).contains(kind));
    let objects_to_destroy = objects
        .iter()
        .map(|o| o.kind)
        .filter(|&kind| (20..33).contains(&kind) && !campaign::SWITCHES.contains(&kind));
    for kind in non_alien_enemies.chain(objects_to_destroy) {
        *scene.to_shoot.entry(kind).or_default() += 1;
    }
    // Each pickup's model about its middle, scaled; the pickups place them.
    let first_pickup = scene.vertices.len();
    let items = pickups
        .iter()
        .map(|record| {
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
            let range = add_model(
                &mut scene,
                &mut see_through,
                &mut placed,
                (model, pickup_file),
                point,
            );
            let shape = scene.vertices[range.clone()]
                .iter()
                .map(|v| v.position)
                .collect();
            Some(Item::new(
                (kind, record.amount, record.reserve),
                record.needs,
                [x as f32, z as f32],
                pickup_above(kind),
                range,
                shape,
            ))
        })
        .collect();
    scene.pickups = Pickups::new(
        items,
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
    scene
        .pickups
        .shot_only(&scene.logic.brought_out_by_the_player());
    let enemy_atlas = EnemyAtlas::pack(enemy_art, &enemies, &mut placed.pixels);
    scene.enemies = Enemies::new(
        &enemies,
        &scene.grid,
        enemy_atlas,
        &mut scene.vertices,
        &mut scene.indices,
    );
    let spawn_supply =
        scene
            .logic
            .enemy_spawn_supply(&scene.grid, &scene.panels, &scene.doors, &scene.pickups);
    scene.enemies.mark_attainable(&spawn_supply);
    for enemy in scene
        .enemies
        .items
        .iter()
        .flatten()
        .filter(|e| e.attainable)
    {
        *scene.to_shoot.entry(enemy.original_kind).or_default() += 1;
    }
    let opaque = scene.indices.len() as u32;
    scene.indices.extend(see_through);
    scene.opaque = 0..opaque;
    scene.see_through = opaque..scene.indices.len() as u32;
    scene.layers = placed.pixels;
    scene.start_cell = map.start;
    scene.start_yaw = open_direction(map);
    scene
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
    fn a_mission_counts_what_can_be_done_yet() {
        // Three identity tags in a strip of three cells: one lying there, one an action of the player brings out
        // and one only shooting does.
        // Two valid on-grid enemies of kind 5 plus one off-grid kind-5 record (must be excluded from totals),
        // a crate (kind 20) and a switch (kind 22, counted otherwise).
        let mut data = build::map(&[], &[], 3, 1);
        let tag = |x, needs| [x, 0, kind::TAG, 1, 1, 0, needs, 0];
        let enemy = |x, z, kind| {
            let mut record = [0; 20];
            record[0] = kind;
            record[1] = x;
            record[2] = z;
            record
        };
        let object = |kind| {
            let mut record = [0; 16];
            record[2] = kind;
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
        let mut scene = build(&map, &Models::default(), &texture_file());
        let shot_only: Vec<bool> = scene
            .pickups
            .items
            .iter()
            .flatten()
            .map(|i| i.shot_only)
            .collect();
        assert_eq!(shot_only, [false, false, true]);
        assert_eq!(scene.to_shoot, HashMap::from([(5, 2), (20, 1)]));
        assert_eq!(scene.enemies.total(5), 2);
        assert_eq!(scene.enemies.total_aliens(), 2);
        // One of three tags is lying out, neither enemy has been killed yet (0+1 of 2+3 = 20%), while crates
        // still pre-credit until destructible objects exist.
        assert_eq!(scene.objectives(&[campaign::TAGS]), 33);
        assert_eq!(scene.objectives(&[5, campaign::TAGS]), 20);
        assert_eq!(scene.objectives(&[20, 23]), 100);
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
        assert_eq!(scene.see_through, 6..18);
        let opaque = scene.indices[..6].to_vec();
        // The first see-through face's vertices: its two triangles come first, in the map's order.
        let first: Vec<u32> = scene.indices[6..12].to_vec();
        let order = |scene: &Scene| -> Vec<bool> {
            // For each see-through triangle: whether it is the first see-through face's.
            scene.indices[6..]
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
        assert_eq!(scene.vertices.len(), 4 + 3 + 4 + 4);
        assert_eq!(scene.layers.len(), 1);
        assert_eq!(scene.layers[0].len(), PAGE_SIZE * PAGE_SIZE * 4);
        assert_eq!(scene.opaque, 0..6 + 3 + 6);
        assert_eq!(scene.see_through, 15..21);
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
        let changes = scene.update(1.0 / 30.0);
        assert!(!changes.lights);
        assert_eq!(changes.vertices, Some(4..8));
        assert_eq!(scene.vertices[4].uv, [texel(32.0), texel(15.0)]);
        assert_eq!(scene.update(1.0 / 30.0).vertices, None);
        assert_eq!(scene.update(1.0 / 30.0).vertices, Some(4..8));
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
        assert_eq!(scene.layers.len(), 1);
        assert_eq!(scene.skipped, 1);
        assert_eq!(scene.animated_vertices, 4..8);
        // Blended faces are drawn in the map's order, the animated one first.
        assert_eq!(scene.opaque, 0..0);
        let blended = &scene.indices[scene.see_through.start as usize..];
        assert_eq!(blended, [4, 5, 6, 4, 6, 7, 0, 1, 2, 0, 2, 3]);
        // No frame yet: its corners are together, nothing is drawn.
        assert!(scene.vertices[4..8].iter().all(|v| v.position == [0.0; 3]));
        assert_eq!(scene.update(1.0 / 30.0).vertices, Some(4..8));
        assert_eq!(scene.vertices[6].position, [512.0, 0.0, 512.0]);
        let texel = |p: f32| (p + 0.5) / 256.0;
        assert_eq!(scene.vertices[4].uv, [texel(32.0), texel(15.0)]);
        // Texture 9 again: it keeps showing texture 1.
        assert_eq!(scene.update(1.0 / 30.0).vertices, None);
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
        // The one off the grid adds nothing, not even its model.
        assert_eq!(scene.vertices.len(), 4);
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
            assert!(scene.update(1.0 / 30.0).lights);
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
            assert!(scene.update(1.0 / 30.0).lights);
        }
        assert!(!scene.update(1.0 / 30.0).lights);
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
                .shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16)
                .is_empty()
        );
        assert!(scene.update(1.0 / 30.0).lights);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());

        // Remove the wall: shot reaches cell 2 and triggers pickup 0.
        scene.grid.cell_mut(1, 0).unwrap().0[10] = 0;
        scene.shoot([-768.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16);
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

        // Corner-grazing shot from [-448, 640, -54] along [1, 0, -1] clips (1, 1) and must not reach (1, 0).
        scene.shoot([-448.0, 640.0, -54.0], [1.0, 0.0, -1.0], 16);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());

        // Replace (1, 1) with diagonal wall kind 28 (solid where lx + lz >= 511):
        // shooting from cell (1, 2) through the solid half stops in (1, 1) and never reaches (1, 0).
        scene.grid.cell_mut(1, 1).unwrap().0[10] = 28;
        scene.shoot([100.0, 640.0, 300.0], [0.0, 0.0, -1.0], 16);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());

        // From [-250, 640, -250] inside cell (1, 1) (lx=6, lz=6, open half) along [0, 0, -1] reaches (1, 0).
        scene.shoot([-250.0, 640.0, -250.0], [0.0, 0.0, -1.0], 16);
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
        scene.shoot([-512.0, 640.0, 0.0], [1.0, 0.3, 0.0], 16);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());

        // Ramp kind 51 (rises +lx/4 up to +127): clears entry (704.10 > 704) and exit (831.10 > 831) yet hits midpoint step (767.60 <= 768).
        scene.grid.cell_mut(1, 0).unwrap().0[10] = 51;
        scene.shoot([-512.0, 640.6, 0.0], [1.0, 127.0 / 512.0, 0.0], 16);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());
    }

    #[test]
    fn shot_stops_at_exit_and_released_shot_only_tag_counts_once() {
        // 3×1 strip: cell 0 BY_SHOT pickup 0 (shot_only tag), cell 1 BY_SHOT exit, cell 2 BY_SHOT pickup 2.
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

        assert_eq!(scene.objectives(&[campaign::TAGS]), 50);
        let said = scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16);
        assert!(said.contains(&Said::Exit));
        // Cell 2's action behind the EXIT cell must not run.
        assert!(!scene.pickups.items[2].as_ref().unwrap().lying());

        // Picking up the released tag counts it once (50%, not double-counted to 100%).
        scene.pick_up([-512.0, 0.0, 0.0]);
        assert_eq!(scene.inventory.tags, 1);
        assert_eq!(scene.objectives(&[campaign::TAGS]), 50);
        assert!(!scene.pickups.items[0].as_ref().unwrap().shot_only);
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
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16);
        assert_eq!(scene.enemies.items[0].as_ref().unwrap().health, 16);
        assert!(!scene.pickups.items[0].as_ref().unwrap().lying());
        assert_eq!(scene.assessment(&[6]), [0, 100, 0]);

        // Lethal 16 dmg kills the alien, updating assessment and objectives to 100%.
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16);
        assert_eq!(scene.enemies.killed(6), 1);
        assert_eq!(scene.assessment(&[6]), [100, 100, 100]);

        // Once dying/dead, shots pass through to cell 2 behind it.
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 16);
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

        let said = scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32);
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
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32);
        scene.shoot([-512.0, 512.0, 0.0], [1.0, 0.0, 0.0], 32);
        assert_eq!(scene.enemies.killed(6), 2);
        assert_eq!(scene.objectives(&[6]), 100);
        assert_eq!(scene.assessment(&[6])[0], 100);
    }
}
