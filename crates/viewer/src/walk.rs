//! Walking on the grid of cells, as the game does it. The player is a circle of [`RADIUS`]: a cell the game counts
//! as solid stops them, as do the solid half of a diagonal wall, a ceiling too low to pass under and a step up
//! higher than [`STEP`], both measured from the floor they stand on. Half steps and ramps (kinds 45 and above) are
//! not measured: the game lets the player over them whatever their height. Any drop is taken. Moves along x and
//! along z are tried apart, so that the player slides along walls; each is checked, as in the game, at points of
//! the leading edge and the centre, not along the whole circle, which can graze a corner. [`stands`] checks the
//! whole circle, for landing. A cell with no floor face is outside the level, unless a model is its floor
//! ([`MODEL_FLOOR`]).

use glam::Vec3;
use trilogy_formats::level::{CELL_SIZE, Cell, Grid};

/// The face number a cell is given when its floor is a model's, a lift's: no map has that many faces. Lifts have no
/// floor faces of their own in the map; with this the player can walk on them.
pub const MODEL_FLOOR: i32 = i32::MAX;

/// From the player's centre to their edge, in world units (a cell is 512).
pub const RADIUS: i32 = 200;
/// The room a cell must have above the floor the player stands on, for them to walk into it.
pub const HEADROOM: i32 = 768;
/// The highest step up the player takes.
pub const STEP: i32 = 256;
/// The longest move checked at once: well under a cell, so that no wall is stepped over.
const LONGEST: f32 = 64.0;

/// Whether local coordinates `(lx, lz)` inside a diagonal-wall cell of kind `kind` fall inside the solid half.
pub(crate) fn in_diagonal_wall(kind: u8, lx: i32, lz: i32) -> bool {
    match kind {
        25 => lx + lz <= 511,
        26 => lx >= lz,
        27 => lx <= lz,
        28 => lx + lz >= 511,
        _ => false,
    }
}

fn diagonal_wall_t(
    kind: u8,
    origin: [f32; 3],
    dir: Vec3,
    cell_x0: f32,
    cell_z0: f32,
    t_enter: f32,
    t_exit: f32,
) -> f32 {
    let fx = origin[0] - cell_x0;
    let fz = origin[2] - cell_z0;
    let (num, den) = match kind {
        25 | 28 => (511.0 - (fx + fz), dir.x + dir.z),
        26 | 27 => (fz - fx, dir.x - dir.z),
        _ => return t_enter,
    };
    if den.abs() > 1e-6 {
        (num / den).clamp(t_enter, t_exit)
    } else {
        t_enter
    }
}

/// Traverses every grid cell along `origin + dir * t` (`t <= max_t`) via 2D DDA, calling `on_cell` as each cell
/// is entered, and stops at the first missing floor, solid cell, diagonal wall, half-step riser, ramp floor or
/// ceiling. Returns `(stop_t, blocked)`.
pub(crate) fn trace_ray(
    grid: &Grid,
    origin: [f32; 3],
    dir: Vec3,
    max_t: f32,
    mut on_cell: impl FnMut(u16, u16, &Cell, f32),
) -> (f32, bool) {
    if dir.length_squared() == 0.0 || max_t <= 0.0 {
        return (0.0, false);
    }
    let cell_size = CELL_SIZE as f32;
    let half_w = f32::from(grid.width) * (cell_size * 0.5);
    let half_d = f32::from(grid.depth) * (cell_size * 0.5);
    let ox = origin[0] + half_w;
    let oz = origin[2] + half_d;

    let mut col = (ox / cell_size).floor() as i32;
    let mut row = (oz / cell_size).floor() as i32;

    let (step_x, t_delta_x, mut t_max_x) = if dir.x > 0.0 {
        (
            1i32,
            cell_size / dir.x,
            ((col as f32 + 1.0) * cell_size - ox) / dir.x,
        )
    } else if dir.x < 0.0 {
        (
            -1i32,
            -cell_size / dir.x,
            (col as f32 * cell_size - ox) / dir.x,
        )
    } else {
        (0, f32::INFINITY, f32::INFINITY)
    };
    let (step_z, t_delta_z, mut t_max_z) = if dir.z > 0.0 {
        (
            1i32,
            cell_size / dir.z,
            ((row as f32 + 1.0) * cell_size - oz) / dir.z,
        )
    } else if dir.z < 0.0 {
        (
            -1i32,
            -cell_size / dir.z,
            (row as f32 * cell_size - oz) / dir.z,
        )
    } else {
        (0, f32::INFINITY, f32::INFINITY)
    };

    let mut t_enter = 0.0f32;
    while t_enter <= max_t {
        let (Ok(ux), Ok(uz)) = (u16::try_from(col), u16::try_from(row)) else {
            return (t_enter, true);
        };
        let Some(&cell) = grid.cell(ux, uz) else {
            return (t_enter, true);
        };
        let t_exit = t_max_x.min(t_max_z).min(max_t);
        on_cell(ux, uz, &cell, t_enter);
        if cell.face().is_none() || cell.solid() {
            return (t_enter, true);
        }
        let cell_x0 = f32::from(ux) * cell_size - half_w;
        let cell_z0 = f32::from(uz) * cell_size - half_d;
        let local = |t: f32| {
            (
                ((origin[0] + dir.x * t) - cell_x0)
                    .round()
                    .clamp(0.0, 511.0) as i32,
                ((origin[2] + dir.z * t) - cell_z0)
                    .round()
                    .clamp(0.0, 511.0) as i32,
            )
        };
        let (lx0, lz0) = local(t_enter);
        let (lx1, lz1) = local(t_exit);
        if in_diagonal_wall(cell.kind(), lx0, lz0) {
            return (t_enter, true);
        }
        let mut hit_t: Option<f32> = None;
        let mut limit = t_exit;
        if in_diagonal_wall(cell.kind(), lx1, lz1) {
            let t = diagonal_wall_t(cell.kind(), origin, dir, cell_x0, cell_z0, t_enter, limit);
            hit_t = Some(t);
            limit = t;
        }
        let ceil = cell.ceiling() as f32;
        if origin[1] + dir.y * t_enter >= ceil {
            return (t_enter, true);
        }
        if origin[1] + dir.y * limit >= ceil {
            let t = if dir.y > 1e-6 {
                ((ceil - origin[1]) / dir.y).clamp(t_enter, limit)
            } else {
                t_enter
            };
            hit_t = Some(t);
            limit = t;
        }
        let x_min = cell_x0.round() as i32;
        let z_min = cell_z0.round() as i32;
        let half_seam = match cell.kind() {
            45 | 48 if dir.z.abs() > 1e-6 => Some((cell_z0 + 256.5 - origin[2]) / dir.z),
            46 | 47 if dir.x.abs() > 1e-6 => Some((cell_x0 + 256.5 - origin[0]) / dir.x),
            _ => None,
        }
        .filter(|&t| t > t_enter && t < limit);
        if let Some(t_seam) = half_seam
            && (origin[1] + dir.y * t_seam) <= (cell.floor() + 128) as f32
        {
            hit_t = Some(t_seam);
            limit = t_seam;
        }
        if cell.kind() < 45 {
            let floor = cell.floor() as f32;
            if origin[1] + dir.y * t_enter <= floor {
                return (t_enter, true);
            }
            if origin[1] + dir.y * limit <= floor {
                let t = if dir.y < -1e-6 {
                    ((floor - origin[1]) / dir.y).clamp(t_enter, limit)
                } else {
                    t_enter
                };
                hit_t = Some(t);
            }
        } else {
            for t in [t_enter, (t_enter + limit) * 0.5, limit] {
                let px = ((origin[0] + dir.x * t).round() as i32).clamp(x_min, x_min + 511);
                let pz = ((origin[2] + dir.z * t).round() as i32).clamp(z_min, z_min + 511);
                let Some(floor) = grid.floor_at(px, pz) else {
                    hit_t = Some(t);
                    break;
                };
                if (origin[1] + dir.y * t) <= floor as f32 {
                    hit_t = Some(t);
                    break;
                }
            }
        }
        if let Some(t) = hit_t {
            return (t, true);
        }
        if t_exit >= max_t {
            return (max_t, false);
        }
        if t_max_x <= t_max_z {
            t_enter = t_max_x;
            t_max_x += t_delta_x;
            col += step_x;
        } else {
            t_enter = t_max_z;
            t_max_z += t_delta_z;
            row += step_z;
        }
    }
    (max_t, false)
}

/// Whether the point (x, z) can be inside a player standing at height `floor`.
pub fn open(grid: &Grid, x: i32, z: i32, floor: i32) -> bool {
    let Some((cell, lx, lz)) = grid.cell_at(x, z) else {
        return false;
    };
    if cell.face().is_none() || cell.solid() || cell.blocked_by_object() {
        return false;
    }
    let kind = cell.kind();
    // A diagonal wall fills one triangle of its cell.
    if in_diagonal_wall(kind, lx, lz) {
        return false;
    }
    // Half steps and ramps (45 and above) are made to be walked over: their heights are not checked.
    if kind < 45 {
        let Some(target) = grid.floor_at(x, z) else {
            return false;
        };
        if cell.ceiling() < floor + HEADROOM || target - floor > STEP {
            return false;
        }
    }
    true
}

/// The floor under the player's centre.
pub fn floor(grid: &Grid, at: [f32; 2]) -> Option<i32> {
    grid.floor_at(at[0].round() as i32, at[1].round() as i32)
}

/// Whether a player standing at `at` touches nothing they could not walk into: their centre, eight points of their
/// edge, and the point nearest the centre of each cell the edge reaches.
pub fn stands(grid: &Grid, at: [f32; 2]) -> bool {
    let Some(floor) = floor(grid, at) else {
        return false;
    };
    let (x, z) = (at[0].round() as i32, at[1].round() as i32);
    let slant = (RADIUS as f32 * std::f32::consts::FRAC_1_SQRT_2) as i32;
    let edge = [
        (RADIUS, 0),
        (-RADIUS, 0),
        (0, RADIUS),
        (0, -RADIUS),
        (slant, slant),
        (slant, -slant),
        (-slant, slant),
        (-slant, -slant),
    ]
    .map(|(dx, dz)| (x + dx, z + dz));
    let nearest = edge.iter().filter_map(|&(px, pz)| {
        let (column, row) = grid.locate(px, pz)?;
        let left = i32::from(column) * CELL_SIZE - i32::from(grid.width) * CELL_SIZE / 2;
        let top = i32::from(row) * CELL_SIZE - i32::from(grid.depth) * CELL_SIZE / 2;
        Some((
            x.clamp(left, left + CELL_SIZE - 1),
            z.clamp(top, top + CELL_SIZE - 1),
        ))
    });
    open(grid, x, z, floor)
        && edge
            .iter()
            .copied()
            .chain(nearest)
            .all(|(px, pz)| open(grid, px, pz, floor))
}

/// Whether the player can have their centre at `at`, having moved along `axis` (0 is x, 1 is z) towards `sign`,
/// from where they stood at height `floor`: the leading edge, its two ends and the centre must be open.
fn fits(grid: &Grid, at: [f32; 2], axis: usize, sign: f32, floor: i32) -> bool {
    let (x, z) = (at[0].round() as i32, at[1].round() as i32);
    let reach = if sign < 0.0 { -RADIUS } else { RADIUS };
    let across = RADIUS - 1;
    let probes = [(reach, -across), (reach, 0), (reach, across)].map(|(along, side)| {
        if axis == 0 {
            (x + along, z + side)
        } else {
            (x + side, z + along)
        }
    });
    open(grid, x, z, floor) && probes.iter().all(|&(px, pz)| open(grid, px, pz, floor))
}

/// Moves a player from `from` by `by` (x, z), stopping short of what blocks them. Returns where they end up.
pub fn walk(grid: &Grid, from: [f32; 2], by: [f32; 2]) -> [f32; 2] {
    if !by.iter().all(|v| v.is_finite()) {
        return from;
    }
    let steps = (by[0].abs().max(by[1].abs()) / LONGEST).ceil().max(1.0) as usize;
    let step = by.map(|v| v / steps as f32);
    let mut at = from;
    for _ in 0..steps {
        for axis in 0..2 {
            if step[axis] == 0.0 {
                continue;
            }
            let Some(floor) = floor(grid, at) else {
                return at;
            };
            let mut next = at;
            next[axis] += step[axis];
            if fits(grid, next, axis, step[axis], floor) {
                at = next;
            }
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::level::Cell;

    /// A cell with a floor and ceiling (in world units) and a kind.
    fn cell(kind: u8, floor: i32, ceiling: i32) -> Cell {
        let mut bytes = [0u8; 16];
        bytes[10] = kind;
        bytes[11] = (floor / 32) as u8;
        bytes[13] = (ceiling / 32) as u8;
        Cell(bytes)
    }

    /// A grid from rows of cells; `width` cells to a row.
    fn grid(width: u16, cells: Vec<Cell>) -> Grid {
        Grid {
            width,
            depth: (cells.len() / usize::from(width)) as u16,
            cells,
        }
    }

    const ROOM: i32 = 2048;

    #[test]
    fn stops_at_a_wall() {
        // Four cells along x, the last solid: x runs from -1024 to 1024, the wall from 512.
        let open = cell(0, 0, ROOM);
        let g = grid(4, vec![open, open, open, cell(20, 0, ROOM)]);
        let [x, z] = walk(&g, [-768.0, 0.0], [3000.0, 0.0]);
        assert!(
            x <= 512.0 - RADIUS as f32 && x > 512.0 - RADIUS as f32 - LONGEST,
            "{x}"
        );
        assert_eq!(z, 0.0);
        // And at the grid's end.
        let [x, _] = walk(&g, [-768.0, 0.0], [-3000.0, 0.0]);
        assert!(x >= -1024.0 + RADIUS as f32, "{x}");
    }

    #[test]
    fn slides_along_a_wall() {
        // 3×3 with the far row (z from 256 to 768) solid.
        let (open, wall) = (cell(0, 0, ROOM), cell(20, 0, ROOM));
        let g = grid(
            3,
            vec![open, open, open, open, open, open, wall, wall, wall],
        );
        let [x, z] = walk(&g, [-512.0, 0.0], [400.0, 400.0]);
        assert!((x + 112.0).abs() < 0.01, "{x}");
        assert!(z <= 256.0 - RADIUS as f32, "{z}");
    }

    #[test]
    fn climbs_low_steps_and_drops_from_any() {
        let start = cell(0, 0, ROOM);
        let step = |height| grid(2, vec![start, cell(0, height, ROOM + height)]);
        // Two cells along x: -512 to 0 and 0 to 512.
        let across = |g: &Grid| walk(g, [-256.0, 0.0], [512.0, 0.0])[0];
        assert_eq!(across(&step(256)), 256.0);
        assert!(across(&step(288)) < 0.0);
        let high = grid(2, vec![cell(0, 1024, ROOM + 1024), cell(0, 0, ROOM)]);
        assert_eq!(walk(&high, [-256.0, 0.0], [512.0, 0.0])[0], 256.0);
    }

    #[test]
    fn needs_room_under_the_ceiling() {
        let start = cell(0, 0, ROOM);
        let g = grid(2, vec![start, cell(0, 0, HEADROOM - 32)]);
        assert!(walk(&g, [-256.0, 0.0], [512.0, 0.0])[0] < 0.0);
        let g = grid(2, vec![start, cell(0, 0, HEADROOM)]);
        assert_eq!(walk(&g, [-256.0, 0.0], [512.0, 0.0])[0], 256.0);
    }

    #[test]
    fn diagonal_walls_fill_half_their_cell() {
        // One cell, -256 to 256: kind 25 fills the corner nearest (-256, -256).
        let g = grid(1, vec![cell(25, 0, ROOM)]);
        assert!(!open(&g, -200, -200, 0));
        assert!(open(&g, 200, 200, 0));
        let g = grid(1, vec![cell(26, 0, ROOM)]);
        assert!(!open(&g, 200, -200, 0) && open(&g, -200, 200, 0));
    }

    #[test]
    fn stands_only_where_there_is_room() {
        let g = grid(3, vec![cell(0, 0, ROOM); 9]);
        assert!(stands(&g, [0.0, 0.0]));
        assert!(!stands(&g, [700.0, 0.0]));
        // A solid cell's corner, (256, 256), is 192 from (120, 120): inside the circle.
        let mut cells = vec![cell(0, 0, ROOM); 9];
        cells[8] = cell(20, 0, ROOM);
        let g = grid(3, cells);
        assert!(!stands(&g, [120.0, 120.0]));
        assert!(stands(&g, [40.0, 40.0]));
        assert!(!walk(&g, [0.0, 0.0], [f32::NAN, 0.0])[0].is_nan());
    }

    #[test]
    fn trace_ray_stops_precisely_at_diagonal_wall_and_ceiling() {
        // Diagonal wall kind 28 (solid where lx + lz >= 511) on a 1×1 grid spanning [-256..256, -256..256].
        let g = grid(1, vec![cell(28, 0, ROOM)]);
        let (t_high, blocked_high) = trace_ray(
            &g,
            [-256.0, 640.0, -256.0 + 450.0],
            Vec3::X,
            1000.0,
            |_, _, _, _| {},
        );
        assert!(blocked_high);
        assert!((t_high - 61.0).abs() < 1.0, "{t_high}");

        let (t_low, blocked_low) = trace_ray(
            &g,
            [-256.0, 640.0, -256.0 + 150.0],
            Vec3::X,
            1000.0,
            |_, _, _, _| {},
        );
        assert!(blocked_low);
        assert!((t_low - 361.0).abs() < 1.0, "{t_low}");

        // Open cell with ceiling at 704: ray from [-240, 640, 0] along [0.8, 0.6, 0.0] hits ceiling at t=(704-640)/0.6.
        let open_low_ceil = grid(1, vec![cell(0, 0, 704)]);
        let (t_ceil, blocked_ceil) = trace_ray(
            &open_low_ceil,
            [-240.0, 640.0, 0.0],
            Vec3::new(0.8, 0.6, 0.0),
            1000.0,
            |_, _, _, _| {},
        );
        assert!(blocked_ceil);
        assert!((t_ceil - (704.0 - 640.0) / 0.6).abs() < 0.1, "{t_ceil}");
    }
}
