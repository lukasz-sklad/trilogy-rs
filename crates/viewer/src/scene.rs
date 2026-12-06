//! A level as the GPU draws it: one vertex per face corner (texture coordinates differ from face to face), the
//! texture pages as layers of RGBA pixels, the lights and animated textures that change them, and where the player
//! starts. Nothing here touches the GPU.

use std::collections::HashMap;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use trilogy_formats::level::{self, Face, Grid, Map, Model};

use crate::animation::Animations;
use crate::doors::Door;
use crate::lifts::Lift;
use crate::lighting::Lights;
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
    /// Eye position at the start cell.
    pub start: [f32; 3],
    /// Which way to look at the start, in radians (0 looks along +z): along the longest run of open cells.
    pub start_yaw: f32,
    /// The cells, for walking; doors change them as they open and close.
    pub grid: Grid,
    /// The doors and lifts, their models among `vertices`.
    pub doors: Vec<Door>,
    pub lifts: Vec<Lift>,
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
}

/// A face whose texture is an animation's frame.
#[derive(Debug, Clone)]
struct AnimatedFace {
    vertices: Range<usize>,
    slot: usize,
    face: Face,
    corners: usize,
}

/// What changed as the scene ran on: the lights, and the vertices of faces that show a new frame.
#[derive(Debug, Default)]
pub struct Changes {
    pub lights: bool,
    pub vertices: Option<Range<usize>>,
}

impl Scene {
    /// Runs the lights and animated textures on by `seconds`.
    pub fn update(&mut self, seconds: f32) -> Changes {
        let lights = self.lights.update(seconds);
        let slots = self.animations.update(seconds);
        if slots.is_empty() {
            return Changes {
                lights,
                vertices: None,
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
            for (vertex, uv) in self.vertices[face.vertices.clone()].iter_mut().zip(uvs) {
                vertex.uv = uv;
                vertex.layer = texture.layer;
            }
            any = true;
        }
        Changes {
            lights,
            vertices: any.then(|| self.animated_vertices.clone()),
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

/// Turns texture numbers into layers, making each layer the first time a page and bank are used.
struct Textures<'a> {
    file: &'a TextureFile,
    /// Every rectangle, in page order: (page, rectangle). A face's texture number indexes this.
    rects: Vec<(usize, psxt::Rect)>,
    layers: HashMap<(usize, usize), u32>,
    pixels: Vec<Vec<u8>>,
}

impl<'a> Textures<'a> {
    fn new(file: &'a TextureFile) -> Self {
        let rects = file
            .pages
            .iter()
            .enumerate()
            .flat_map(|(i, page)| page.rects.iter().map(move |r| (i, *r)))
            .collect();
        Self {
            file,
            rects,
            layers: HashMap::new(),
            pixels: Vec::new(),
        }
    }

    fn place(&mut self, texture: u16) -> Option<Placed> {
        let &(page_number, rect) = self.rects.get(usize::from(texture))?;
        let page = &self.file.pages[page_number];
        // On a 4-bit page the rectangle picks a palette bank; 8-bit pages have one.
        let bank = match page.depth {
            Depth::Bits4 => usize::from(rect.palette).min(page.banks.len() - 1),
            Depth::Bits8 => 0,
        };
        let layer = *self.layers.entry((page_number, bank)).or_insert_with(|| {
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

/// Adds a face with `texture` whose corners are where `point` puts the vertices it names. Returns the number of
/// corners, or `None`, adding nothing, for a damaged face or no texture.
fn add_face(
    scene: &mut Scene,
    see_through: &mut Vec<u32>,
    texture: Option<Placed>,
    face: &Face,
    vertices: &[level::Vertex],
    point: impl Fn(level::Vertex) -> [f32; 3],
    model: bool,
) -> Option<usize> {
    let (corners, count) = face.corners(vertices.len())?;
    let texture = texture?;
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
    Some(count)
}

/// How far above the floor a door's or a lift's model stands.
const MODEL_RAISED: f32 = 16.0;

/// The models of a level's doors and lifts, by number ([`level::Door::model`], [`level::Lift::model`]).
#[derive(Debug, Default)]
pub struct Models {
    pub doors: HashMap<u8, Model>,
    pub lifts: HashMap<u8, Model>,
}

/// Adds a model's faces, its vertices where `point` puts them. Returns the vertices added.
fn add_model(
    scene: &mut Scene,
    see_through: &mut Vec<u32>,
    placed: &mut Textures,
    model: Option<&Model>,
    point: impl Fn(level::Vertex) -> [f32; 3],
) -> Range<usize> {
    let first = scene.vertices.len();
    let Some(model) = model else {
        return first..first;
    };
    for face in &model.faces {
        let texture = placed.place(face.texture);
        if add_face(
            scene,
            see_through,
            texture,
            face,
            &model.vertices,
            &point,
            true,
        )
        .is_none()
        {
            scene.skipped += 1;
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
    let mut placed = Textures::new(textures);
    let mut problems = Vec::new();
    let doors = table(&mut problems, "doors", map.doors());
    let lifts = table(&mut problems, "lifts", map.lifts());
    let lights = table(&mut problems, "lights", map.lights());
    let animations = Animations::new(&table(&mut problems, "animations", map.animations()));
    let frames: HashMap<u16, Placed> = animations
        .frames()
        .filter_map(|frame| Some((frame, placed.place(frame)?)))
        .collect();
    let mut scene = Scene {
        grid: map.grid.clone(),
        lights: Lights::new(&lights),
        problems,
        ..Scene::default()
    };
    let mut see_through = Vec::new();
    let point = |v: level::Vertex| [f32::from(v.x), f32::from(v.y), f32::from(v.z)];
    // Faces with fixed textures first, then the animated ones, so that their vertices come together.
    for face in map.faces.iter().filter(|f| !f.animated()) {
        let texture = placed.place(face.texture);
        if add_face(
            &mut scene,
            &mut see_through,
            texture,
            face,
            &map.vertices,
            point,
            false,
        )
        .is_none()
        {
            scene.skipped += 1;
        }
    }
    let first_animated = scene.vertices.len();
    for face in map.faces.iter().filter(|f| f.animated()) {
        let slot = usize::from(face.texture);
        let texture = animations
            .frame(slot)
            .and_then(|frame| frames.get(&frame).copied());
        let first = scene.vertices.len();
        match add_face(
            &mut scene,
            &mut see_through,
            texture,
            face,
            &map.vertices,
            point,
            false,
        ) {
            Some(corners) => scene.animated.push(AnimatedFace {
                vertices: first..scene.vertices.len(),
                slot,
                face: *face,
                corners,
            }),
            None => scene.skipped += 1,
        }
    }
    scene.animated_vertices = first_animated..scene.vertices.len();
    scene.animations = animations;
    scene.frames = frames;
    for record in &doors {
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
        let range = add_model(&mut scene, &mut see_through, &mut placed, model, point);
        let shut = scene.vertices[range.clone()]
            .iter()
            .map(|v| v.position[1])
            .collect();
        if let Some(door) = Door::new(record, &scene.grid, range, shut) {
            door.set_cells(&mut scene.grid);
            door.place(&mut scene.vertices);
            scene.doors.push(door);
        }
    }
    for record in &lifts {
        let (x, z) = (u16::from(record.cell.0), u16::from(record.cell.1));
        if scene.grid.cell(x, z).is_none() {
            continue;
        }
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
        let range = add_model(&mut scene, &mut see_through, &mut placed, model, point);
        let heights = scene.vertices[range.clone()]
            .iter()
            .map(|v| v.position[1])
            .collect();
        if let Some(lift) = Lift::new(record, &scene.grid, range, heights) {
            lift.set_cells(&mut scene.grid);
            lift.place(&mut scene.vertices);
            scene.lifts.push(lift);
        }
    }
    let opaque = scene.indices.len() as u32;
    scene.indices.extend(see_through);
    scene.opaque = 0..opaque;
    scene.see_through = opaque..scene.indices.len() as u32;
    scene.layers = placed.pixels;
    let (x, y, z) = map.grid.cell_centre(map.start.0, map.start.1);
    scene.start = [x as f32, y as f32 + EYE_HEIGHT, z as f32];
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
        // Two rectangles on page 0: (0, 0) 32×32 and (32, 0) 64×16.
        let bx = [2, 0, 0, 0, 31, 31, 0, 0, 32, 0, 63, 15, 0, 0];
        psxt::parse(&iff::build(
            b"PSXT",
            &[
                (b"TP00", &vec![1u8; 65536]),
                (b"CL00", &clut),
                (b"BX00", &bx),
            ],
        ))
        .unwrap()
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
        assert_eq!(scene.start, [0.0, EYE_HEIGHT, 0.0]);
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
    fn places_lift_models_on_their_floors() {
        let mut data = build::map(&[[0, 0, 0]], &[], 6, 6);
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
        // Cell (1, 2) is centred on (-768, -256); the lift is up, at 40 steps of 32.
        assert_eq!(
            scene.vertices[0].position,
            [-1024.0, 1280.0 + MODEL_RAISED, -512.0]
        );
        assert_eq!(scene.grid.cell(2, 4).unwrap().floor(), 1280);
        assert_eq!(scene.grid.cell(3, 4).unwrap().floor(), 0);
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
}
