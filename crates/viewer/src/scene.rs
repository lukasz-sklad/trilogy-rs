//! A level as the GPU draws it: one vertex per face corner (texture coordinates differ from face to face), the
//! texture pages as layers of RGBA pixels, and where the player starts. Nothing here touches the GPU.

use std::collections::HashMap;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use trilogy_formats::level::{Face, Grid, Map};
use trilogy_formats::psxt::{self, Depth, PAGE_SIZE, TextureFile};

/// Eye height above the floor, in world units (a cell is 512).
pub const EYE_HEIGHT: f32 = 640.0;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub layer: u32,
    /// Brightness from the face's slope, so that walls and floors stand apart until lighting is decoded.
    pub shade: f32,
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
    /// The cells, for walking.
    pub grid: Grid,
    /// Faces left out: damaged, or naming a texture the file does not have.
    pub skipped: usize,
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

/// Texture coordinates of a face's corners, in the order the corners are stored.
fn corner_uvs(face: &Face, corners: usize, t: Placed) -> [[f32; 2]; 4] {
    let (l, r, top, b) = (t.left, t.right, t.top, t.bottom);
    if corners == 3 {
        [[l, top], [r, top], [l, b], [l, b]]
    } else if face.flags == 2 {
        [[r, b], [l, b], [l, top], [r, top]]
    } else {
        [[l, b], [r, b], [r, top], [l, top]]
    }
}

/// Lighter for faces looking up, darker for those looking down, walls between.
fn slope_shade(points: &[[f32; 3]]) -> f32 {
    let [a, b, c] = [points[0], points[1], points[2]];
    let (u, v) = (
        [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
        [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
    );
    let normal = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let length = normal.iter().map(|n| n * n).sum::<f32>().sqrt();
    if length == 0.0 {
        return 1.0;
    }
    0.8 + 0.2 * (normal[1] / length).abs()
}

pub fn build(map: &Map, textures: &TextureFile) -> Scene {
    let mut placed = Textures::new(textures);
    let mut scene = Scene::default();
    let mut see_through = Vec::new();
    for face in &map.faces {
        let Some((corners, count)) = face.corners(map.vertices.len()) else {
            scene.skipped += 1;
            continue;
        };
        let Some(texture) = placed.place(face.texture) else {
            scene.skipped += 1;
            continue;
        };
        let points: Vec<[f32; 3]> = corners[..count]
            .iter()
            .map(|&i| {
                let v = map.vertices[usize::from(i)];
                [f32::from(v.x), f32::from(v.y), f32::from(v.z)]
            })
            .collect();
        let shade = slope_shade(&points);
        let uvs = corner_uvs(face, count, texture);
        let first = scene.vertices.len() as u32;
        scene
            .vertices
            .extend(points.iter().zip(uvs).map(|(&position, uv)| Vertex {
                position,
                uv,
                layer: texture.layer,
                shade,
            }));
        let triangles: &[u32] = if count == 3 {
            &[0, 1, 2]
        } else {
            &[0, 1, 2, 0, 2, 3]
        };
        let target = if face.see_through() {
            &mut see_through
        } else {
            &mut scene.indices
        };
        target.extend(triangles.iter().map(|i| first + i));
    }
    let opaque = scene.indices.len() as u32;
    scene.indices.extend(see_through);
    scene.opaque = 0..opaque;
    scene.see_through = opaque..scene.indices.len() as u32;
    scene.layers = placed.pixels;
    let (x, y, z) = map.grid.cell_centre(map.start.0, map.start.1);
    scene.start = [x as f32, y as f32 + EYE_HEIGHT, z as f32];
    scene.start_yaw = open_direction(map);
    scene.grid = map.grid.clone();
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
        let scene = build(&map, &texture_file());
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
        // Floors are lit fully, walls less.
        assert_eq!(scene.vertices[0].shade, 1.0);
        assert!(scene.vertices[4].shade < 1.0);
        assert_eq!(scene.start, [0.0, EYE_HEIGHT, 0.0]);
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
