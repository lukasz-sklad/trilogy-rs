//! Level enemies (`1..=14`): `NME/*.B16` sprite decoding, 256×256 atlas packing, billboard rendering,
//! delayed spawning (`Command::ENEMY`), line-of-sight AI, movement, attacks, pain/death and kill counting.
//!
//! Because `.B16` sprite banks on disc store headerless LZSS pixel streams without embedded frame dimensions or
//! playback durations, [`LAYOUTS`] and [`WORLD_SCALES`] document container geometry, tick timings, and Q8 world
//! scales observed from `TRILOGY.EXE` descriptors and format behavior (much like `campaign.rs` and `weapons.rs`),
//! not data copied or exported from the disc image; no game artwork, pixels, or palettes live in this repository.

use std::collections::HashMap;
use std::ops::Range;

use anyhow::{Context, Result, anyhow, bail};
use glam::Vec3;
use trilogy_formats::level::{self, Grid};
use trilogy_formats::psxt::PAGE_SIZE;
use trilogy_formats::{bank, sprite};

use crate::clock::Clock;
use crate::hud::Blip;
use crate::inventory::Inventory;
use crate::scene::Vertex;
use crate::walk;

/// Enemy kinds are numbered `1..=14` (`16..=19` are steam/flame vents).
pub const KINDS: usize = 14;

/// Maximum detection range of the HUD motion tracker in world units (`0x3000 = 24` cells, `TRILOGY.EXE` at 0x61b41).
pub const TRACKER_RANGE: f32 = 12_288.0;

/// Maximum input size accepted for a single enemy `.B16` bank before indexing FORM chunks.
const MAX_ENEMY_BANK: usize = 2 * 1024 * 1024;

/// Sprite bank paths under `CD/` indexed by `kind - 1`.
pub const FILES: [&str; KINDS] = [
    "NME/EGGS.B16",
    "NME/HUGGER.B16",
    "NME/BURSTER.B16",
    "NME/BAMBI.B16",
    "NME/DOG.B16",
    "NME/WAR.B16",
    "NME/QUEEN.B16",
    "NME/WARCEIL.B16",
    "NME/DOGCEIL.B16",
    "NME/COLONIST.B16",
    "NME/GUARD.B16",
    "NME/SOLDIER.B16",
    "NME/SYNTH.B16",
    "NME/HANDLER.B16",
];

/// Path of enemy kind `kind`'s sprite bank, or `None` outside `1..=14`.
pub fn file_path(kind: u8) -> Option<&'static str> {
    kind.checked_sub(1)
        .and_then(|i| FILES.get(usize::from(i)).copied())
}

/// World units per sprite texel (`Q8` scale factor / 256) by `kind - 1`, from `TRILOGY.EXE` enemy descriptors.
const WORLD_SCALES: [f32; KINDS] = [
    0xa00 as f32 / 256.0,
    0x600 as f32 / 256.0,
    0x600 as f32 / 256.0,
    0x800 as f32 / 256.0,
    0xa00 as f32 / 256.0,
    0xa00 as f32 / 256.0,
    0xb00 as f32 / 256.0,
    0xa00 as f32 / 256.0,
    0xa00 as f32 / 256.0,
    0x834 as f32 / 256.0,
    0x800 as f32 / 256.0,
    0x880 as f32 / 256.0,
    0x900 as f32 / 256.0,
    0x900 as f32 / 256.0,
];

#[derive(Clone, Copy)]
struct AnimLayout {
    chunk: usize,
    ticks: u8,
    tail: sprite::TailFrame,
    frames: &'static [(u32, u32)],
}

#[derive(Clone, Copy)]
struct KindLayout {
    walk: AnimLayout,
    attack: AnimLayout,
    pain: AnimLayout,
    death: AnimLayout,
}

const fn anim(chunk: usize, ticks: u8, frames: &'static [(u32, u32)]) -> AnimLayout {
    AnimLayout {
        chunk,
        ticks,
        tail: sprite::TailFrame::Lzss,
        frames,
    }
}

const fn anim_raw_tail(chunk: usize, ticks: u8, frames: &'static [(u32, u32)]) -> AnimLayout {
    AnimLayout {
        chunk,
        ticks,
        tail: sprite::TailFrame::Raw,
        frames,
    }
}

/// Headerless `.B16` chunk indices, frame durations (at 30 Hz), and `(width, height)` frame geometry for all 14
/// enemy kinds (`walk`, `attack`, `pain`, `death`), from `TRILOGY.EXE` animation descriptors and `.B16` container inspection.
const LAYOUTS: [KindLayout; KINDS] = [
    // 1: EGGS
    KindLayout {
        walk: anim(0, 4, &[(48, 60), (48, 56), (48, 60)]),
        attack: anim(2, 4, &[(48, 64), (52, 64), (52, 60), (52, 44), (52, 32)]),
        pain: anim(1, 4, &[(48, 60), (48, 60), (48, 60)]),
        death: anim(2, 4, &[(48, 64), (52, 64), (52, 60), (52, 44), (52, 32)]),
    },
    // 2: HUGGER
    KindLayout {
        walk: anim(0, 4, &[(44, 40), (48, 40), (48, 36), (48, 36)]),
        attack: anim(
            5,
            2,
            &[
                (64, 32),
                (112, 48),
                (112, 52),
                (84, 40),
                (48, 64),
                (52, 64),
                (48, 52),
            ],
        ),
        pain: anim(4, 4, &[(48, 40), (48, 36), (48, 44), (48, 40)]),
        death: anim(
            6,
            4,
            &[
                (76, 40),
                (88, 56),
                (112, 56),
                (124, 64),
                (120, 56),
                (108, 32),
            ],
        ),
    },
    // 3: BURSTER
    KindLayout {
        walk: anim(0, 4, &[(40, 48), (36, 32), (32, 28), (44, 40)]),
        attack: anim(2, 4, &[(52, 64), (72, 56), (72, 56), (84, 52)]),
        pain: anim(3, 4, &[(36, 36), (72, 44), (100, 44), (112, 44)]),
        death: anim_raw_tail(
            4,
            4,
            &[
                (84, 64),
                (108, 64),
                (128, 48),
                (108, 48),
                (120, 48),
                (120, 36),
            ],
        ),
    },
    // 4: BAMBI
    KindLayout {
        walk: anim(
            4,
            4,
            &[
                (32, 72),
                (40, 76),
                (36, 84),
                (32, 76),
                (32, 72),
                (40, 80),
                (36, 84),
                (28, 80),
            ],
        ),
        attack: anim(
            1,
            4,
            &[(40, 68), (52, 68), (72, 72), (64, 84), (64, 84), (80, 76)],
        ),
        pain: anim(
            0,
            4,
            &[
                (32, 60),
                (32, 60),
                (36, 68),
                (32, 76),
                (52, 80),
                (36, 80),
                (32, 68),
                (32, 72),
            ],
        ),
        death: anim(
            8,
            4,
            &[(44, 68), (72, 84), (84, 88), (76, 76), (92, 56), (116, 36)],
        ),
    },
    // 5: DOG
    KindLayout {
        walk: anim(
            4,
            4,
            &[
                (56, 80),
                (56, 84),
                (56, 88),
                (68, 88),
                (72, 84),
                (68, 84),
                (72, 84),
                (72, 96),
            ],
        ),
        attack: anim(1, 4, &[(44, 104), (48, 104), (56, 104), (68, 100)]),
        pain: anim(0, 4, &[(88, 104), (68, 96), (68, 92), (80, 96)]),
        death: anim(
            2,
            4,
            &[
                (84, 100),
                (80, 120),
                (80, 92),
                (84, 72),
                (100, 60),
                (108, 32),
            ],
        ),
    },
    // 6: WAR
    KindLayout {
        walk: anim(
            3,
            2,
            &[
                (56, 84),
                (56, 84),
                (44, 88),
                (40, 84),
                (40, 84),
                (44, 88),
                (52, 88),
                (56, 84),
            ],
        ),
        attack: anim(1, 2, &[(48, 100), (60, 104), (80, 100)]),
        pain: anim(0, 4, &[(76, 92), (72, 92), (92, 96)]),
        death: anim(
            2,
            4,
            &[
                (60, 96),
                (80, 100),
                (108, 96),
                (68, 88),
                (92, 72),
                (116, 32),
            ],
        ),
    },
    // 7: QUEEN
    KindLayout {
        walk: anim(0, 4, &[(148, 168), (144, 172), (140, 176), (144, 180)]),
        attack: anim(
            3,
            4,
            &[
                (148, 204),
                (168, 212),
                (212, 240),
                (252, 232),
                (256, 200),
                (184, 212),
            ],
        ),
        pain: anim(9, 4, &[(152, 184), (164, 184), (172, 188)]),
        death: anim(
            7,
            4,
            &[
                (148, 148),
                (148, 128),
                (160, 120),
                (236, 100),
                (248, 80),
                (256, 76),
            ],
        ),
    },
    // 8: WARCEIL
    KindLayout {
        walk: anim(
            2,
            4,
            &[
                (64, 76),
                (64, 80),
                (64, 84),
                (64, 64),
                (64, 64),
                (68, 68),
                (64, 84),
                (64, 92),
            ],
        ),
        attack: anim(1, 2, &[(64, 96), (72, 64), (64, 68)]),
        pain: anim(1, 2, &[(64, 96), (72, 64), (64, 68)]),
        death: anim(
            0,
            2,
            &[(112, 84), (88, 120), (80, 88), (116, 68), (120, 40)],
        ),
    },
    // 9: DOGCEIL
    KindLayout {
        walk: anim(
            0,
            2,
            &[
                (60, 60),
                (64, 56),
                (64, 64),
                (60, 60),
                (60, 60),
                (60, 56),
                (60, 60),
                (60, 84),
            ],
        ),
        attack: anim(2, 2, &[(80, 116), (72, 96), (64, 88)]),
        pain: anim(2, 2, &[(80, 116), (72, 96), (64, 88)]),
        death: anim(
            4,
            2,
            &[(92, 80), (84, 124), (64, 92), (80, 52), (92, 60), (108, 32)],
        ),
    },
    // 10: COLONIST
    KindLayout {
        walk: anim(15, 6, &[(40, 60), (40, 60), (40, 60)]),
        attack: anim(15, 6, &[(40, 60), (40, 60), (40, 60)]),
        pain: anim(16, 2, &[(36, 60), (40, 64), (36, 64), (36, 44)]),
        death: anim(16, 2, &[(36, 60), (40, 64), (36, 64), (36, 44)]),
    },
    // 11: GUARD
    KindLayout {
        walk: anim(
            3,
            4,
            &[
                (56, 120),
                (60, 120),
                (60, 120),
                (60, 116),
                (60, 120),
                (56, 120),
                (52, 116),
                (52, 116),
            ],
        ),
        attack: anim(2, 4, &[(32, 116), (36, 120), (36, 116)]),
        pain: anim(0, 4, &[(56, 120), (64, 120), (64, 120), (72, 112)]),
        death: anim(
            1,
            4,
            &[
                (44, 116),
                (72, 120),
                (64, 100),
                (84, 76),
                (88, 60),
                (92, 32),
            ],
        ),
    },
    // 12: SOLDIER
    KindLayout {
        walk: anim(
            3,
            4,
            &[
                (60, 116),
                (60, 112),
                (52, 112),
                (44, 116),
                (40, 116),
                (40, 112),
                (48, 112),
                (52, 116),
            ],
        ),
        attack: anim(1, 4, &[(44, 108), (44, 116), (40, 116)]),
        pain: anim(0, 2, &[(48, 112), (96, 112), (96, 112), (100, 108)]),
        death: anim(
            2,
            4,
            &[
                (48, 108),
                (60, 108),
                (56, 108),
                (80, 92),
                (80, 68),
                (96, 32),
            ],
        ),
    },
    // 13: SYNTH
    KindLayout {
        walk: anim(
            5,
            3,
            &[
                (72, 120),
                (72, 124),
                (72, 124),
                (72, 120),
                (68, 124),
                (68, 124),
                (68, 124),
                (72, 124),
            ],
        ),
        attack: anim(4, 1, &[(40, 112), (64, 112), (44, 112)]),
        pain: anim(0, 2, &[(84, 104), (68, 96), (80, 104), (100, 112)]),
        death: anim(
            2,
            4,
            &[(72, 120), (88, 100), (108, 108), (128, 84), (120, 28)],
        ),
    },
    // 14: HANDLER
    KindLayout {
        walk: anim(
            0,
            4,
            &[
                (64, 104),
                (52, 104),
                (56, 104),
                (68, 104),
                (56, 108),
                (48, 108),
                (68, 104),
                (64, 104),
            ],
        ),
        attack: anim(8, 2, &[(44, 100), (44, 104), (44, 104)]),
        pain: anim(5, 4, &[(56, 108), (108, 108), (76, 100), (92, 112)]),
        death: anim(
            6,
            4,
            &[
                (68, 104),
                (88, 124),
                (88, 120),
                (108, 116),
                (108, 88),
                (112, 32),
            ],
        ),
    },
];

/// One decoded RGBA enemy frame.
#[derive(Debug, Clone)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
}

/// Decoded animations (`walk`, `attack`, `pain`, `death`) for one enemy kind.
#[derive(Debug, Clone)]
pub struct EnemySpriteSet {
    pub walk: Vec<DecodedFrame>,
    pub attack: Vec<DecodedFrame>,
    pub pain: Vec<DecodedFrame>,
    pub death: Vec<DecodedFrame>,
}

/// Decoded sprite sets for each enemy kind present in a level (`kind - 1`).
#[derive(Debug, Clone, Default)]
pub struct EnemyArt {
    pub kinds: [Option<EnemySpriteSet>; KINDS],
}

impl EnemyArt {
    /// Decodes one enemy `.B16` sprite bank (`kind` in `1..=14`).
    pub fn decode_kind(kind: u8, data: &[u8]) -> Result<EnemySpriteSet> {
        let idx = usize::from(
            kind.checked_sub(1)
                .filter(|&k| usize::from(k) < KINDS)
                .ok_or_else(|| anyhow!("unknown enemy kind {kind}"))?,
        );
        if data.len() > MAX_ENEMY_BANK {
            bail!(
                "enemy bundle is {} bytes, exceeds {MAX_ENEMY_BANK} byte limit",
                data.len()
            );
        }
        let layout = LAYOUTS[idx];
        let bank = bank::parse(data)?;
        let palette = bank
            .colour_tables
            .first()
            .context("enemy bundle has no C000 palette")
            .and_then(|c| sprite::parse_palette_16(c.data).map_err(anyhow::Error::from))?;

        let mut cache: HashMap<(usize, bool), Vec<DecodedFrame>> = HashMap::new();
        let mut load = |anim: AnimLayout| -> Result<Vec<DecodedFrame>> {
            let raw_tail = anim.tail == sprite::TailFrame::Raw;
            if let Some(cached) = cache.get(&(anim.chunk, raw_tail)) {
                return Ok(cached.clone());
            }
            let want = [
                b'F',
                b'0' + ((anim.chunk / 100) % 10) as u8,
                b'0' + ((anim.chunk / 10) % 10) as u8,
                b'0' + (anim.chunk % 10) as u8,
            ];
            let entry = bank
                .entries
                .iter()
                .find(|entry| entry.id == want)
                .ok_or_else(|| anyhow!("missing enemy chunk F{:03}", anim.chunk))?;
            let expected: Vec<usize> = anim.frames.iter().map(|&(w, h)| (w * h) as usize).collect();
            let raw_frames = sprite::decode_chunk_frames(entry.data, &expected, anim.tail)?;
            let decoded: Vec<DecodedFrame> = anim
                .frames
                .iter()
                .zip(raw_frames)
                .map(|(&(width, height), raw)| DecodedFrame {
                    width,
                    height,
                    pixels: raw.into_iter().map(|i| palette[usize::from(i)]).collect(),
                })
                .collect();
            cache.insert((anim.chunk, raw_tail), decoded.clone());
            Ok(decoded)
        };

        Ok(EnemySpriteSet {
            walk: load(layout.walk)?,
            attack: load(layout.attack)?,
            pain: load(layout.pain)?,
            death: load(layout.death)?,
        })
    }
}

/// UV placement of one packed sprite frame in the shared 256×256 texture layer array.
#[derive(Debug, Clone, Copy)]
struct AtlasFrame {
    layer: u32,
    uv: [f32; 4],
    width: f32,
    height: f32,
}

#[derive(Debug, Clone, Default)]
struct AtlasKind {
    walk: Vec<AtlasFrame>,
    attack: Vec<AtlasFrame>,
    pain: Vec<AtlasFrame>,
    death: Vec<AtlasFrame>,
}

/// Packed atlas of enemy frames appended onto the level's 256×256 RGBA texture layers.
#[derive(Debug, Clone, Default)]
pub struct EnemyAtlas {
    kinds: [Option<AtlasKind>; KINDS],
    placeholder: Option<AtlasFrame>,
}

impl EnemyAtlas {
    /// Packs every decoded frame in `art` into `256×256` RGBA layers appended to `layers`, adding a visible
    /// placeholder sprite only when `records` references a supported enemy kind whose sprite bank is missing.
    pub fn pack(art: &EnemyArt, records: &[level::Enemy], layers: &mut Vec<Vec<u8>>) -> Self {
        let mut packer = LayerPacker::new(layers);
        let mut kinds: [Option<AtlasKind>; KINDS] = std::array::from_fn(|_| None);
        for (i, slot) in art.kinds.iter().enumerate() {
            let Some(set) = slot else { continue };
            let scale = WORLD_SCALES[i];
            let mut pack_list = |frames: &[DecodedFrame]| -> Vec<AtlasFrame> {
                frames.iter().map(|f| packer.insert(f, scale)).collect()
            };
            kinds[i] = Some(AtlasKind {
                walk: pack_list(&set.walk),
                attack: pack_list(&set.attack),
                pain: pack_list(&set.pain),
                death: pack_list(&set.death),
            });
        }
        let needs_placeholder = records.iter().any(|record| {
            let Some(slot) = usize::from(record.kind)
                .checked_sub(1)
                .filter(|&i| i < KINDS)
            else {
                return false;
            };
            let missing_primary = art.kinds[slot].is_none();
            let missing_unfolded = match record.kind {
                8 => art.kinds[5].is_none(),
                9 => art.kinds[4].is_none(),
                _ => false,
            };
            missing_primary || missing_unfolded
        });
        let placeholder =
            needs_placeholder.then(|| packer.insert(&missing_placeholder_frame(), 1.0));
        Self { kinds, placeholder }
    }
}

fn missing_placeholder_frame() -> DecodedFrame {
    const SIDE: u32 = 16;
    let mut pixels = Vec::with_capacity((SIDE * SIDE) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let border = x == 0 || y == 0 || x + 1 == SIDE || y + 1 == SIDE;
            let checker = ((x / 4) + (y / 4)).is_multiple_of(2);
            pixels.push(if border || checker {
                [255, 192, 0, 255]
            } else {
                [32, 16, 0, 255]
            });
        }
    }
    DecodedFrame {
        width: SIDE,
        height: SIDE,
        pixels,
    }
}

struct LayerPacker<'a> {
    layers: &'a mut Vec<Vec<u8>>,
    layer: Option<u32>,
    x: u32,
    y: u32,
    row_h: u32,
}

impl<'a> LayerPacker<'a> {
    fn new(layers: &'a mut Vec<Vec<u8>>) -> Self {
        Self {
            layers,
            layer: None,
            x: 0,
            y: 0,
            row_h: 0,
        }
    }

    fn new_layer(&mut self) -> u32 {
        let idx = self.layers.len() as u32;
        self.layers.push(vec![0u8; PAGE_SIZE * PAGE_SIZE * 4]);
        self.layer = Some(idx);
        self.x = 0;
        self.y = 0;
        self.row_h = 0;
        idx
    }

    fn insert(&mut self, frame: &DecodedFrame, scale: f32) -> AtlasFrame {
        let page = PAGE_SIZE as u32;
        let w = frame.width.min(page);
        let h = frame.height.min(page);
        let pad_x = u32::from(w < page);
        let pad_y = u32::from(h < page);
        let mut layer = self.layer.unwrap_or_else(|| self.new_layer());
        if self.x + w > page {
            self.x = 0;
            self.y += self.row_h;
            self.row_h = 0;
        }
        if self.y + h > page {
            layer = self.new_layer();
        }
        let dst = &mut self.layers[layer as usize];
        for row in 0..h {
            let src_start = (row * frame.width) as usize;
            let dst_start = (((self.y + row) * page + self.x) * 4) as usize;
            for col in 0..w as usize {
                let px = frame.pixels[src_start + col];
                let d = dst_start + col * 4;
                dst[d..d + 4].copy_from_slice(&px);
            }
        }
        let inv = 1.0 / page as f32;
        let u0 = (self.x as f32 + 0.25) * inv;
        let v0 = (self.y as f32 + 0.25) * inv;
        let u1 = ((self.x + w) as f32 - 0.25) * inv;
        let v1 = ((self.y + h) as f32 - 0.25) * inv;
        self.x += w + pad_x;
        self.row_h = self.row_h.max(h + pad_y);
        AtlasFrame {
            layer,
            uv: [u0, v0, u1, v1],
            width: w as f32 * scale,
            height: h as f32 * scale,
        }
    }
}

/// Lifecycle / AI state of an enemy in the level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Waiting,
    Idle,
    Chase,
    Attack,
    Pain,
    Dying,
    Dead,
}

#[derive(Debug, Clone)]
pub struct Enemy {
    pub original_kind: u8,
    kind: u8,
    pub state: State,
    pub position: [f32; 3],
    pub health: i32,
    radius: f32,
    hitbox_h: f32,
    detect_range: f32,
    attack_range: f32,
    speed: f32,
    counted: u8,
    needs: u8,
    pub attainable: bool,
    pub drop_pickup: Option<usize>,
    on_ceiling: bool,
    light: u32,
    frame: usize,
    ticks: u8,
    pain_ticks: u8,
    cooldown: u8,
    struck: bool,
    /// A facehugger or chestburster released from a crate leaps out: ticks left and how many the leap takes.
    pub leap: Option<(u8, u8)>,
    vertices: Range<usize>,
}

impl Enemy {
    fn from_record(record: &level::Enemy, grid: &Grid, vertices: Range<usize>) -> Option<Self> {
        let kind = record.kind;
        if !(1..=KINDS as u8).contains(&kind) {
            return None;
        }
        let cx = u16::from(record.cell().0);
        let cz = u16::from(record.cell().1);
        let cell = grid.cell(cx, cz)?;
        let (wx, _, wz) = grid.cell_centre(cx, cz);
        let on_ceiling = matches!(kind, 8 | 9);
        let floor = grid.floor_at(wx, wz).unwrap_or(cell.floor());
        let y = if on_ceiling {
            cell.ceiling() as f32
        } else {
            floor as f32
        };
        let health = (i32::from(record.health_base()) + 1) * if kind == 7 { 64 } else { 16 };
        let radius = if kind == 7 { 384.0 } else { 256.0 };
        let hitbox_h = match kind {
            7 => 1536.0,
            8 | 9 => 256.0,
            1..=4 | 10 => 512.0,
            _ => 768.0,
        };
        let detect_range = (i32::from(record.detect_range())).max(1536) as f32;
        let attack_range = (i32::from(record.attack_range())).clamp(512, 4096) as f32;
        let speed =
            f32::from(record.speed().clamp(32, 160)) * if kind == 14 { 0.125 } else { 0.25 };
        let counted = record.counted().min(record.needs());
        let state = if counted >= record.needs() {
            State::Idle
        } else {
            State::Waiting
        };
        let layout = LAYOUTS[usize::from(kind - 1)];
        Some(Self {
            original_kind: kind,
            kind,
            state,
            position: [wx as f32, y, wz as f32],
            health,
            radius,
            hitbox_h,
            detect_range,
            attack_range,
            speed,
            counted,
            needs: record.needs(),
            attainable: true,
            drop_pickup: record.drop_pickup(),
            on_ceiling,
            light: u32::from(cell.0[6] & 127) * 4,
            frame: 0,
            ticks: layout.walk.ticks,
            pain_ticks: 0,
            cooldown: 0,
            struck: false,
            leap: None,
            vertices,
        })
    }

    fn alive(&self) -> bool {
        matches!(
            self.state,
            State::Idle | State::Chase | State::Attack | State::Pain
        )
    }

    fn stationary(&self) -> bool {
        matches!(self.kind, 1 | 10)
    }

    fn passive(&self) -> bool {
        matches!(self.kind, 1 | 10)
    }

    fn ranged(&self) -> bool {
        matches!(self.kind, 11..=14)
    }

    fn attack_damage(&self) -> u16 {
        match self.kind {
            2 | 3 => 5,
            4 | 5 => 10,
            6 | 8 | 9 => 15,
            7 => 25,
            11..=14 => 10,
            _ => 0,
        }
    }

    fn unfold(&mut self, grid: &Grid, atlas: &EnemyAtlas) {
        if !matches!(self.kind, 8 | 9) {
            return;
        }
        let target_kind = if self.kind == 8 { 6 } else { 5 };
        if atlas.kinds[usize::from(target_kind - 1)].is_some() {
            self.kind = target_kind;
        }
        self.on_ceiling = false;
        self.hitbox_h = 768.0;
        let floor = grid
            .floor_at(
                self.position[0].round() as i32,
                self.position[2].round() as i32,
            )
            .unwrap_or(0);
        self.position[1] = floor as f32;
    }

    fn current_atlas_frame(&self, atlas: &EnemyAtlas) -> Option<AtlasFrame> {
        if self.state == State::Waiting {
            return None;
        }
        let Some(set) = atlas.kinds[usize::from(self.kind - 1)].as_ref() else {
            return atlas.placeholder.map(|mut frame| {
                frame.width = self.radius * 1.6;
                frame.height = if self.state == State::Dead {
                    self.hitbox_h * 0.35
                } else {
                    self.hitbox_h
                };
                frame
            });
        };
        let frames = match self.state {
            State::Waiting => return None,
            State::Idle | State::Chase => &set.walk,
            State::Attack => &set.attack,
            State::Pain => &set.pain,
            State::Dying | State::Dead => &set.death,
        };
        frames
            .get(self.frame)
            .copied()
            .or_else(|| frames.last().copied())
            .or_else(|| set.walk.first().copied())
    }

    fn current_ticks(&self) -> u8 {
        let layout = LAYOUTS[usize::from(self.kind - 1)];
        match self.state {
            State::Waiting | State::Idle | State::Chase => layout.walk.ticks,
            State::Attack => layout.attack.ticks,
            State::Pain => layout.pain.ticks,
            State::Dying | State::Dead => layout.death.ticks,
        }
        .max(1)
    }

    fn frame_count(&self, atlas: &EnemyAtlas) -> usize {
        if let Some(set) = atlas.kinds[usize::from(self.kind - 1)].as_ref() {
            return match self.state {
                State::Waiting => 0,
                State::Idle | State::Chase => set.walk.len(),
                State::Attack => set.attack.len(),
                State::Pain => set.pain.len(),
                State::Dying | State::Dead => set.death.len(),
            };
        }
        let layout = LAYOUTS[usize::from(self.kind - 1)];
        match self.state {
            State::Waiting => 0,
            State::Idle | State::Chase => layout.walk.frames.len(),
            State::Attack => layout.attack.frames.len(),
            State::Pain => layout.pain.frames.len(),
            State::Dying | State::Dead => layout.death.frames.len(),
        }
    }

    fn world_bounds(&self, atlas: &EnemyAtlas) -> (f32, f32) {
        let sprite_h = self
            .current_atlas_frame(atlas)
            .map_or(self.hitbox_h, |f| f.height);
        if self.on_ceiling {
            let y_top = self.position[1];
            (y_top - sprite_h.max(self.hitbox_h), y_top)
        } else {
            let y_bot = self.position[1];
            (y_bot, y_bot + sprite_h.max(self.hitbox_h))
        }
    }

    fn set_state(&mut self, state: State) {
        self.state = state;
        self.frame = 0;
        self.ticks = self.current_ticks();
        if state == State::Attack {
            self.struck = false;
        }
    }

    fn place_quad(&self, atlas: &EnemyAtlas, vertices: &mut [Vertex], right: [f32; 3]) {
        let Some(frame) = self.current_atlas_frame(atlas) else {
            let pos = self.position;
            for v in &mut vertices[self.vertices.clone()] {
                v.position = pos;
            }
            return;
        };
        let half_w = frame.width * 0.5;
        let [rx, _, rz] = right;
        let (y_bot, y_top) = if self.on_ceiling {
            (self.position[1] - frame.height, self.position[1])
        } else {
            (self.position[1], self.position[1] + frame.height)
        };
        let [ex, _, ez] = self.position;
        let [u0, v0, u1, v1] = frame.uv;
        let corners = [
            ([ex - rx * half_w, y_bot, ez - rz * half_w], [u0, v1]),
            ([ex + rx * half_w, y_bot, ez + rz * half_w], [u1, v1]),
            ([ex + rx * half_w, y_top, ez + rz * half_w], [u1, v0]),
            ([ex - rx * half_w, y_top, ez - rz * half_w], [u0, v0]),
        ];
        for (v, (position, uv)) in vertices[self.vertices.clone()].iter_mut().zip(corners) {
            v.position = position;
            v.uv = uv;
            v.layer = frame.layer;
            v.light = self.light;
        }
    }
}

/// All enemies of a level, their sprite atlas, AI clock, and vertex range inside [`Scene`].
#[derive(Debug, Clone, Default)]
pub struct Enemies {
    pub items: Vec<Option<Enemy>>,
    atlas: EnemyAtlas,
    pub vertices: Range<usize>,
    killed: [usize; KINDS],
    clock: Clock,
    last_right: [f32; 3],
    dirty: bool,
}

impl Enemies {
    /// Allocates one billboard quad in `vertices`/`indices` for every enemy record of kind `1..=14`
    /// that lies on `grid`, preserving record-index alignment for `Command::ENEMY`.
    pub fn new(
        records: &[level::Enemy],
        grid: &Grid,
        atlas: EnemyAtlas,
        vertices: &mut Vec<Vertex>,
        indices: &mut Vec<u32>,
    ) -> Self {
        let first = vertices.len();
        let mut items = Vec::with_capacity(records.len());
        for record in records {
            let start = vertices.len();
            let base = start as u32;
            let enemy = Enemy::from_record(record, grid, start..start + 4);
            if let Some(enemy) = enemy {
                vertices.extend(
                    [Vertex {
                        position: enemy.position,
                        uv: [0.0, 0.0],
                        layer: 0,
                        light: enemy.light,
                    }; 4],
                );
                indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
                items.push(Some(enemy));
            } else {
                items.push(None);
            }
        }
        let range = first..vertices.len();
        let has_any = !range.is_empty();
        Self {
            items,
            atlas,
            vertices: range,
            killed: [0; KINDS],
            clock: Clock::default(),
            last_right: [1.0, 0.0, 0.0],
            dirty: has_any,
        }
    }

    /// Accumulates `delta` spawn counts towards enemy `index` (`Command::ENEMY`), activating it when `counted == needs`.
    pub fn count(&mut self, index: usize, delta: u8, grid: &Grid) -> bool {
        let Some(slot) = self.items.get_mut(index) else {
            return false;
        };
        let Some(enemy) = slot else {
            return true;
        };
        // Negative deltas belong to vents (16..=19); ignore if aimed at an alien.
        if (delta as i8) <= 0 {
            return true;
        }
        enemy.counted = enemy.counted.saturating_add(delta).min(enemy.needs);
        if enemy.state == State::Waiting && enemy.counted >= enemy.needs && enemy.health > 0 {
            let floor = grid
                .floor_at(
                    enemy.position[0].round() as i32,
                    enemy.position[2].round() as i32,
                )
                .unwrap_or(0);
            if !enemy.on_ceiling {
                enemy.position[1] = floor as f32;
            }
            enemy.attainable = true;
            enemy.set_state(State::Idle);
            self.dirty = true;
        }
        true
    }

    /// Spawns waiting enemy `index` at world `(x, z)` when released from a destroyed crate.
    pub fn spawn_at(
        &mut self,
        index: usize,
        at: [f32; 2],
        grid: &Grid,
        vertices: &mut [Vertex],
    ) -> Option<Range<usize>> {
        let enemy = self.items.get_mut(index)?.as_mut()?;
        enemy.counted = enemy.counted.saturating_add(1).min(enemy.needs);
        if enemy.state == State::Waiting && enemy.counted >= enemy.needs && enemy.health > 0 {
            enemy.position[0] = at[0];
            enemy.position[2] = at[1];
            // Grounded enemies land on the crate cell's floor, ceiling crawlers hang from its ceiling.
            if enemy.on_ceiling {
                enemy.position[1] = grid
                    .cell_at(at[0].round() as i32, at[1].round() as i32)
                    .map_or(enemy.position[1], |(cell, _, _)| cell.ceiling() as f32);
            } else {
                let floor = grid
                    .floor_at(at[0].round() as i32, at[1].round() as i32)
                    .unwrap_or(0);
                enemy.position[1] = floor as f32;
            }
            enemy.attainable = true;
            enemy.set_state(State::Idle);
            // As the PlayStation: a facehugger or chestburster leaps out of its crate.
            if matches!(enemy.kind, 2 | 3) {
                enemy.leap = Some((16, 16));
            }
            enemy.place_quad(&self.atlas, vertices, self.last_right);
            self.dirty = true;
            return Some(enemy.vertices.clone());
        }
        None
    }

    /// Living enemies currently standing inside grid cell `(cx, cz)`.
    pub fn living_in_cell(&self, grid: &Grid, cx: u16, cz: u16) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| {
                let enemy = slot.as_ref()?;
                if !enemy.alive() {
                    return None;
                }
                let cell = grid.locate(
                    enemy.position[0].round() as i32,
                    enemy.position[2].round() as i32,
                )?;
                (cell == (cx, cz)).then_some(idx)
            })
            .collect()
    }

    /// Whether enemy `idx` is an Alien Queen (`kind == 7`), which is immune to barrel explosions.
    pub fn is_queen(&self, idx: usize) -> bool {
        self.items
            .get(idx)
            .and_then(Option::as_ref)
            .is_some_and(|e| e.kind == 7)
    }

    /// Where the enemy stands (before it dies, for the sound of its death).
    pub fn position(&self, idx: usize) -> Option<[f32; 2]> {
        self.items
            .get(idx)
            .and_then(Option::as_ref)
            .map(|e| [e.position[0], e.position[2]])
    }

    /// The enemy's kind, for the sound of its death.
    pub fn kind(&self, idx: usize) -> Option<u8> {
        self.items.get(idx).and_then(Option::as_ref).map(|e| e.kind)
    }

    /// Marks which waiting enemies can reach `needs` using the reachable `Command::ENEMY` supply on the level.
    pub fn mark_attainable(&mut self, supply: &HashMap<usize, u8>) {
        for (idx, slot) in self.items.iter_mut().enumerate() {
            let Some(enemy) = slot else { continue };
            enemy.attainable = if enemy.state != State::Waiting {
                true
            } else {
                let needed = enemy.needs.saturating_sub(enemy.counted);
                supply.get(&idx).copied().unwrap_or(0) >= needed
            };
        }
    }

    /// Number of aliens killed for `kind` (`1..=14`).
    pub fn killed(&self, kind: u8) -> usize {
        kind.checked_sub(1)
            .and_then(|i| self.killed.get(usize::from(i)).copied())
            .unwrap_or(0)
    }

    /// Total aliens killed across all `1..=14` enemy kinds.
    pub fn killed_aliens(&self) -> usize {
        self.killed.iter().sum()
    }

    /// Total attainable enemies recorded for `kind` (`1..=14`).
    pub fn total(&self, kind: u8) -> usize {
        self.items
            .iter()
            .flatten()
            .filter(|enemy| enemy.attainable && enemy.original_kind == kind)
            .count()
    }

    /// Total attainable enemies across all `1..=14` enemy kinds.
    pub fn total_aliens(&self) -> usize {
        self.items
            .iter()
            .flatten()
            .filter(|enemy| enemy.attainable)
            .count()
    }

    /// Projects nearby living enemies onto the HUD motion tracker relative to `player` and camera axes
    /// `ahead` (horizontal forward) and `right` (horizontal right). Dormant alien eggs (`kind == 1` in
    /// `State::Idle`) are omitted as on the original engine (`TRILOGY.EXE` at 0x61ae8..0x61be0).
    pub fn tracker_blips(&self, player: [f32; 3], ahead: [f32; 3], right: [f32; 3]) -> Vec<Blip> {
        let mut blips: Vec<Blip> = Vec::new();
        for enemy in self.items.iter().flatten() {
            if !enemy.alive() || (enemy.kind == 1 && enemy.state == State::Idle) {
                continue;
            }
            let dx = enemy.position[0] - player[0];
            let dz = enemy.position[2] - player[2];
            if dx.abs() > TRACKER_RANGE || dz.abs() > TRACKER_RANGE {
                continue;
            }
            let fwd = dx * ahead[0] + dz * ahead[2];
            let side = dx * right[0] + dz * right[2];
            let nx = side / TRACKER_RANGE;
            let ny = -fwd / TRACKER_RANGE;
            if nx * nx + ny * ny > 1.0 {
                continue;
            }
            let x = (nx * 36.0).round().clamp(-36.0, 36.0) as i8;
            let y = (ny * 29.0).round().clamp(-29.0, 29.0) as i8;
            let active = enemy.kind == 10
                || matches!(enemy.state, State::Chase | State::Attack | State::Pain);
            blips.push(Blip { x, y, active });
        }
        blips.sort_by_key(|b| (b.x, b.y, !b.active));
        blips.dedup_by(|a, b| a.x == b.x && a.y == b.y);
        blips
    }

    /// Synchronizes grounded non-waiting enemies with the current floor height (such as active lifts).
    fn sync_floors(&mut self, grid: &Grid) -> bool {
        let mut changed = false;
        for enemy in self.items.iter_mut().flatten() {
            if enemy.state == State::Waiting || enemy.on_ceiling || enemy.leap.is_some() {
                continue;
            }
            if let Some(floor) = grid.floor_at(
                enemy.position[0].round() as i32,
                enemy.position[2].round() as i32,
            ) {
                let y = floor as f32;
                if (enemy.position[1] - y).abs() > 1e-3 {
                    enemy.position[1] = y;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Finds the closest living enemy intersected by `(origin, dir)` up to distance `max_t` without mutating it.
    pub fn find_hit(
        &mut self,
        origin: [f32; 3],
        dir: Vec3,
        max_t: f32,
        grid: &Grid,
    ) -> Option<(usize, f32)> {
        if self.sync_floors(grid) {
            self.dirty = true;
        }
        let mut best: Option<(usize, f32)> = None;
        for (idx, slot) in self.items.iter().enumerate() {
            let Some(enemy) = slot else { continue };
            if !enemy.alive() {
                continue;
            }
            let (y_min, y_max) = enemy.world_bounds(&self.atlas);
            let limit = best.map_or(max_t, |(_, t)| t);
            if let Some(t) = intersect_cylinder(
                origin,
                dir,
                limit,
                enemy.position,
                enemy.radius,
                y_min,
                y_max,
            ) {
                best = Some((idx, t));
            }
        }
        best
    }

    /// Applies `damage` to enemy `idx`, transitioning it into pain or dying and incrementing kill counters.
    /// Returns `Some(Some((pickup, [x, z])))` when killed with a dropped pickup, `Some(None)` when hit/killed
    /// without a drop, or `None` when not alive/out of range.
    pub fn damage_enemy(
        &mut self,
        idx: usize,
        damage: i32,
        grid: &Grid,
    ) -> Option<Option<(usize, [f32; 2])>> {
        let enemy = self.items.get_mut(idx)?.as_mut()?;
        if !enemy.alive() {
            return None;
        }
        enemy.health -= damage;
        let drop = if enemy.health <= 0 {
            enemy.health = 0;
            enemy.unfold(grid, &self.atlas);
            enemy.set_state(State::Dying);
            if let Some(k) = enemy.original_kind.checked_sub(1)
                && let Some(counter) = self.killed.get_mut(usize::from(k))
            {
                *counter += 1;
            }
            enemy
                .drop_pickup
                .map(|pickup| (pickup, [enemy.position[0], enemy.position[2]]))
        } else {
            enemy.unfold(grid, &self.atlas);
            if matches!(enemy.state, State::Idle | State::Chase | State::Attack) {
                enemy.set_state(State::Pain);
                enemy.pain_ticks = if enemy.kind == 7 { 18 } else { 16 };
            }
            None
        };
        self.dirty = true;
        Some(drop)
    }

    /// Tests a shot ray `(origin, dir)` up to distance `max_t` against all living enemies, applying `damage` to
    /// the closest hit enemy and returning `Some(hit_t)`.
    pub fn hit_ray(
        &mut self,
        origin: [f32; 3],
        dir: Vec3,
        max_t: f32,
        damage: i32,
        grid: &Grid,
    ) -> Option<f32> {
        let (idx, t_hit) = self.find_hit(origin, dir, max_t, grid)?;
        self.damage_enemy(idx, damage, grid);
        Some(t_hit)
    }

    /// Orients all enemy billboards to `camera_right` right away (used on level load and CLI screenshots).
    pub fn place(
        &mut self,
        grid: &Grid,
        vertices: &mut [Vertex],
        camera_right: [f32; 3],
    ) -> Option<Range<usize>> {
        if self.vertices.is_empty() {
            return None;
        }
        self.sync_floors(grid);
        for enemy in self.items.iter().flatten() {
            enemy.place_quad(&self.atlas, vertices, camera_right);
        }
        self.last_right = camera_right;
        self.dirty = false;
        Some(self.vertices.clone())
    }

    /// Steps enemy AI, movement, attacks and animations at 30 Hz and updates billboard vertices when needed.
    pub fn update(
        &mut self,
        seconds: f32,
        player: [f32; 3],
        grid: &Grid,
        inventory: &mut Inventory,
        vertices: &mut [Vertex],
        camera_right: [f32; 3],
    ) -> Option<Range<usize>> {
        if self.vertices.is_empty() {
            return None;
        }
        if self.sync_floors(grid) {
            self.dirty = true;
        }
        let ticks = self.clock.run(seconds);
        for _ in 0..ticks {
            self.step_all(player, grid, inventory);
            self.dirty = true;
        }
        let turned = (camera_right[0] - self.last_right[0]).abs() > 1e-4
            || (camera_right[2] - self.last_right[2]).abs() > 1e-4;
        if !self.dirty && !turned {
            return None;
        }
        self.place(grid, vertices, camera_right)
    }

    fn step_all(&mut self, player: [f32; 3], grid: &Grid, inventory: &mut Inventory) {
        let mut occupied: Vec<(usize, [f32; 2])> = Vec::with_capacity(self.items.len());
        for (i, enemy) in self.items.iter().enumerate() {
            if let Some(enemy) = enemy
                && enemy.alive()
            {
                occupied.push((i, [enemy.position[0], enemy.position[2]]));
            }
        }
        for (idx, slot) in self.items.iter_mut().enumerate() {
            let Some(enemy) = slot else { continue };
            if enemy.state == State::Waiting {
                continue;
            }
            // A released crate hatchling arcs out of its crate before it moves on its own.
            if let Some((left, total)) = &mut enemy.leap {
                let progress = f32::from(total.saturating_sub(*left));
                let height = 160.0 * (std::f32::consts::PI * progress / f32::from(*total)).sin();
                if let Some(floor) = grid.floor_at(
                    enemy.position[0].round() as i32,
                    enemy.position[2].round() as i32,
                ) {
                    enemy.position[1] = floor as f32 + height;
                }
                *left = left.saturating_sub(1);
                if *left == 0 {
                    enemy.leap = None;
                }
                continue;
            }
            if enemy.cooldown > 0 {
                enemy.cooldown -= 1;
            }
            // Advance frame timer.
            enemy.ticks = enemy.ticks.saturating_sub(1);
            if enemy.ticks == 0 {
                let count = enemy.frame_count(&self.atlas).max(1);
                match enemy.state {
                    State::Dead => {}
                    State::Dying => {
                        if enemy.frame + 1 < count {
                            enemy.frame += 1;
                        } else {
                            enemy.state = State::Dead;
                        }
                    }
                    State::Attack => {
                        enemy.frame += 1;
                        if !enemy.struck && enemy.frame >= count / 2 {
                            enemy.struck = true;
                            let dmg = enemy.attack_damage();
                            if dmg > 0 && !inventory.dead && in_attack_reach(enemy, player, grid) {
                                inventory.hurt(dmg);
                            }
                        }
                        if enemy.frame >= count {
                            enemy.cooldown = if enemy.ranged() { 60 } else { 45 };
                            enemy.set_state(if inventory.dead || enemy.passive() {
                                State::Idle
                            } else {
                                State::Chase
                            });
                        }
                    }
                    State::Pain | State::Idle | State::Chase => {
                        enemy.frame = (enemy.frame + 1) % count;
                    }
                    State::Waiting => {}
                }
                enemy.ticks = enemy.current_ticks();
            }

            let dx = player[0] - enemy.position[0];
            let dz = player[2] - enemy.position[2];
            let dist = (dx * dx + dz * dz).sqrt();
            match enemy.state {
                State::Pain => {
                    enemy.pain_ticks = enemy.pain_ticks.saturating_sub(1);
                    if enemy.pain_ticks == 0 {
                        enemy.set_state(if inventory.dead || enemy.passive() {
                            State::Idle
                        } else {
                            State::Chase
                        });
                    }
                }
                State::Idle
                    if !inventory.dead && !enemy.passive() && dist <= enemy.detect_range =>
                {
                    if has_line_of_sight(grid, enemy_eye(enemy), player) {
                        enemy.unfold(grid, &self.atlas);
                        enemy.set_state(State::Chase);
                    }
                }
                State::Chase => {
                    if inventory.dead || enemy.passive() {
                        enemy.set_state(State::Idle);
                        continue;
                    }
                    let reach = if enemy.ranged() {
                        enemy.attack_range
                    } else {
                        768.0
                    };
                    if dist <= reach && has_line_of_sight(grid, enemy_eye(enemy), player) {
                        if enemy.cooldown == 0 {
                            enemy.set_state(State::Attack);
                        }
                        continue;
                    }
                    if enemy.stationary() || dist <= 320.0 {
                        continue;
                    }
                    let dir_x = dx / dist;
                    let dir_z = dz / dist;
                    let step_x = dir_x * enemy.speed;
                    let step_z = dir_z * enemy.speed;
                    let mut nx = enemy.position[0];
                    let mut nz = enemy.position[2];
                    let cur_floor = grid
                        .floor_at(nx.round() as i32, nz.round() as i32)
                        .unwrap_or(enemy.position[1].round() as i32);
                    let can_step = |tx: f32, tz: f32| {
                        walk::open(grid, tx.round() as i32, tz.round() as i32, cur_floor)
                            && ((player[0] - tx).powi(2) + (player[2] - tz).powi(2)).sqrt() >= 256.0
                            && occupied.iter().all(|&(other, [ox, oz])| {
                                other == idx
                                    || (ox - tx).powi(2) + (oz - tz).powi(2) >= 200.0 * 200.0
                            })
                    };
                    if step_x.abs() > 0.01 && can_step(nx + step_x, nz) {
                        nx += step_x;
                    }
                    if step_z.abs() > 0.01 && can_step(nx, nz + step_z) {
                        nz += step_z;
                    }
                    if nx != enemy.position[0] || nz != enemy.position[2] {
                        enemy.position[0] = nx;
                        enemy.position[2] = nz;
                        if let Some(cell) = grid
                            .locate(nx.round() as i32, nz.round() as i32)
                            .and_then(|(cx, cz)| grid.cell(cx, cz))
                        {
                            enemy.light = u32::from(cell.0[6] & 127) * 4;
                        }
                        if !enemy.on_ceiling
                            && let Some(floor) = grid.floor_at(nx.round() as i32, nz.round() as i32)
                        {
                            enemy.position[1] = floor as f32;
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn enemy_eye(enemy: &Enemy) -> [f32; 3] {
    let offset = if enemy.on_ceiling {
        -enemy.hitbox_h * 0.5
    } else {
        enemy.hitbox_h * 0.65
    };
    [
        enemy.position[0],
        enemy.position[1] + offset,
        enemy.position[2],
    ]
}

fn in_attack_reach(enemy: &Enemy, player: [f32; 3], grid: &Grid) -> bool {
    let dx = player[0] - enemy.position[0];
    let dz = player[2] - enemy.position[2];
    let dist = (dx * dx + dz * dz).sqrt();
    let max_dist = if enemy.ranged() {
        enemy.attack_range + 256.0
    } else {
        896.0
    };
    dist <= max_dist && has_line_of_sight(grid, enemy_eye(enemy), player)
}

fn has_line_of_sight(grid: &Grid, from: [f32; 3], to: [f32; 3]) -> bool {
    let delta = Vec3::from(to) - Vec3::from(from);
    let dist = delta.length();
    if dist < 1.0 {
        return true;
    }
    let (_, blocked) = walk::trace_ray(grid, from, delta / dist, dist, |_, _, _, _| {});
    !blocked
}

pub(crate) fn intersect_cylinder(
    origin: [f32; 3],
    dir: Vec3,
    max_t: f32,
    center: [f32; 3],
    radius: f32,
    y_min: f32,
    y_max: f32,
) -> Option<f32> {
    let dx = origin[0] - center[0];
    let dz = origin[2] - center[2];
    let a = dir.x * dir.x + dir.z * dir.z;
    let (t_lo, t_hi) = if a > 1e-8 {
        let b = 2.0 * (dx * dir.x + dz * dir.z);
        let c = dx * dx + dz * dz - radius * radius;
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            return None;
        }
        let s = disc.sqrt();
        let lo = ((-b - s) / (2.0 * a)).max(0.0);
        let hi = ((-b + s) / (2.0 * a)).min(max_t);
        if lo > hi {
            return None;
        }
        (lo, hi)
    } else if dx * dx + dz * dz <= radius * radius {
        (0.0, max_t)
    } else {
        return None;
    };

    if dir.y.abs() > 1e-8 {
        let ty0 = (y_min - origin[1]) / dir.y;
        let ty1 = (y_max - origin[1]) / dir.y;
        let enter = t_lo.max(ty0.min(ty1));
        let exit = t_hi.min(ty0.max(ty1));
        (enter <= exit).then_some(enter)
    } else if origin[1] >= y_min && origin[1] <= y_max {
        Some(t_lo)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::iff;
    use trilogy_formats::level::build;

    fn lzss_zeros(len: usize) -> Vec<u8> {
        let mut ops = vec![(false, vec![0u8])];
        let mut rem = len - 1;
        while rem > 0 {
            if rem >= 8 {
                let take = rem.min(263);
                ops.push((true, vec![0x50, 1, (take - 8) as u8]));
                rem -= take;
            } else if rem >= 3 {
                let take = rem.min(18);
                ops.push((true, vec![((take - 3) as u8) << 4, 1]));
                rem -= take;
            } else {
                ops.push((false, vec![0u8]));
                rem -= 1;
            }
        }
        ops.push((true, vec![0, 0]));
        let mut out = Vec::new();
        for group in ops.chunks(8) {
            let mut mask = 0u8;
            for (bit, (is_match, _)) in group.iter().enumerate() {
                if *is_match {
                    mask |= 1 << bit;
                }
            }
            out.push(mask);
            for (_, bytes) in group {
                out.extend_from_slice(bytes);
            }
        }
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        out
    }

    fn make_egg_bundle() -> Vec<u8> {
        let chunk = |frames: &[(u32, u32)]| -> Vec<u8> {
            let mut out = Vec::new();
            for &(w, h) in frames {
                out.extend(lzss_zeros((w * h) as usize));
            }
            out
        };
        let mut pal = vec![0u8; 512];
        pal[2..4].copy_from_slice(&0x001fu16.to_le_bytes());
        let l = &LAYOUTS[0];
        iff::build(
            b"0003",
            &[
                (b"F000", &chunk(l.walk.frames)),
                (b"F001", &chunk(l.pain.frames)),
                (b"F002", &chunk(l.death.frames)),
                (b"C000", &pal),
            ],
        )
    }

    fn open_grid(w: u16, d: u16) -> Grid {
        let mut data = build::map(&[[0, 0, 0]], &[], w, d);
        build::all(&mut data, &build::Tables::default());
        let mut map = level::parse_map(&data).unwrap();
        for z in 0..d {
            for x in 0..w {
                map.grid.cell_mut(x, z).unwrap().0[..4].copy_from_slice(&0i32.to_le_bytes());
            }
        }
        map.grid
    }

    fn enemy_record(kind: u8, cx: u8, cz: u8, hp_base: u8, needs: u8) -> level::Enemy {
        let mut bytes = [0u8; 20];
        bytes[0] = kind;
        bytes[1] = cx;
        bytes[2] = cz;
        bytes[5] = hp_base;
        bytes[8] = needs;
        bytes[12..14].copy_from_slice(&4096u16.to_le_bytes());
        bytes[14..16].copy_from_slice(&96u16.to_le_bytes());
        level::Enemy { kind, bytes }
    }

    #[test]
    fn decodes_enemy_bundle_and_packs_atlas_layers() {
        let bnd = make_egg_bundle();
        let set = EnemyArt::decode_kind(1, &bnd).unwrap();
        assert_eq!(set.walk.len(), 3);
        assert_eq!((set.walk[0].width, set.walk[0].height), (48, 60));

        let mut art = EnemyArt::default();
        art.kinds[0] = Some(set);
        let mut layers = Vec::new();
        let atlas = EnemyAtlas::pack(&art, &[], &mut layers);
        assert!(!layers.is_empty());
        assert!(atlas.kinds[0].is_some());
    }

    #[test]
    fn spawns_takes_damage_dies_and_attacks_with_los() {
        let mut grid = open_grid(5, 1);
        // Wall between cell 1 and cell 3 at (2, 0).
        grid.cell_mut(2, 0).unwrap().0[10] = 20;

        let art = EnemyArt {
            kinds: std::array::from_fn(|i| {
                (i == 0).then(|| EnemyArt::decode_kind(1, &make_egg_bundle()).unwrap())
            }),
        };
        let records = [
            enemy_record(6, 4, 0, 1, 0), // warrior at cell 4 (x=+1024..), immediate
            enemy_record(1, 0, 0, 0, 1), // egg at cell 0, needs 1 count
        ];
        let mut layers = Vec::new();
        let atlas = EnemyAtlas::pack(&art, &records, &mut layers);
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut enemies = Enemies::new(&records, &grid, atlas, &mut vertices, &mut indices);
        assert_eq!(vertices.len(), 8);
        assert_eq!(indices.len(), 12);

        // Waiting enemy spawns on count(1, 1).
        assert_eq!(enemies.items[1].as_ref().unwrap().state, State::Waiting);
        assert!(enemies.count(1, 1, &grid));
        assert_eq!(enemies.items[1].as_ref().unwrap().state, State::Idle);

        // Shooting from cell 4 misses cell 0 because wall is at cell 2, and hits enemy 0 (hp 32).
        let mut inv = Inventory::default();
        let pos0 = enemies.items[0].as_ref().unwrap().position;
        let t = enemies.hit_ray(
            [pos0[0] - 300.0, 512.0, pos0[2]],
            Vec3::X,
            2000.0,
            16,
            &grid,
        );
        assert!(t.is_some());
        assert_eq!(enemies.items[0].as_ref().unwrap().state, State::Pain);
        // Finish pain ticks while player is in open view at x = pos0[0] + 400 (same side of wall).
        enemies.items[0].as_mut().unwrap().pain_ticks = 1;
        enemies.update(
            1.0 / 30.0,
            [pos0[0] + 400.0, 640.0, pos0[2]],
            &grid,
            &mut inv,
            &mut vertices,
            [0.0, 0.0, 1.0],
        );
        assert_eq!(enemies.items[0].as_ref().unwrap().state, State::Chase);

        // Lethal hit increments kill count and transitions Dying -> Dead.
        enemies.hit_ray(
            [pos0[0] - 300.0, 512.0, pos0[2]],
            Vec3::X,
            2000.0,
            64,
            &grid,
        );
        assert_eq!(enemies.killed(6), 1);
        assert_eq!(enemies.killed_aliens(), 1);
        assert_eq!(enemies.items[0].as_ref().unwrap().state, State::Dying);
    }

    #[test]
    fn melee_attack_hurts_player_only_with_clear_los() {
        let mut grid = open_grid(3, 1);
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let rec = [enemy_record(6, 0, 0, 1, 0)];
        let mut enemies = Enemies::new(
            &rec,
            &grid,
            EnemyAtlas::default(),
            &mut vertices,
            &mut indices,
        );
        let pos = enemies.items[0].as_ref().unwrap().position;

        // Put solid wall in cell 1 between enemy (cell 0) and player (cell 2): no LOS, stays Idle.
        grid.cell_mut(1, 0).unwrap().0[10] = 20;
        let mut inv = Inventory::default();
        enemies.update(
            1.0 / 30.0,
            [pos[0] + 600.0, 640.0, pos[2]],
            &grid,
            &mut inv,
            &mut vertices,
            [0.0, 0.0, 1.0],
        );
        assert_eq!(enemies.items[0].as_ref().unwrap().state, State::Idle);

        // Clear wall: wakes into Chase, moves near, enters Attack and hurts player.
        grid.cell_mut(1, 0).unwrap().0[10] = 0;
        for _ in 0..40 {
            enemies.update(
                1.0 / 30.0,
                [pos[0] + 600.0, 640.0, pos[2]],
                &grid,
                &mut inv,
                &mut vertices,
                [0.0, 0.0, 1.0],
            );
        }
        assert!(inv.health < 100);
    }

    #[test]
    fn decodes_chunks_by_id_regardless_of_file_order() {
        let chunk = |frames: &[(u32, u32)]| -> Vec<u8> {
            let mut out = Vec::new();
            for &(w, h) in frames {
                out.extend(lzss_zeros((w * h) as usize));
            }
            out
        };
        let mut pal = vec![0u8; 512];
        pal[2..4].copy_from_slice(&0x001fu16.to_le_bytes());
        let l = &LAYOUTS[0];
        let reordered = iff::build(
            b"0003",
            &[
                (b"F002", &chunk(l.death.frames)),
                (b"F001", &chunk(l.pain.frames)),
                (b"F000", &chunk(l.walk.frames)),
                (b"C000", &pal),
            ],
        );
        let set = EnemyArt::decode_kind(1, &reordered).unwrap();
        assert_eq!((set.walk[0].width, set.walk[0].height), (48, 60));
        assert_eq!(set.death.len(), 5);
    }

    #[test]
    fn draws_visible_placeholder_when_enemy_art_is_missing() {
        let grid = open_grid(2, 1);
        let records = [
            enemy_record(6, 0, 0, 1, 0), // active warrior with missing WAR.B16
            enemy_record(1, 1, 0, 0, 1), // waiting egg with missing EGGS.B16
        ];
        let mut layers = Vec::new();
        let atlas = EnemyAtlas::pack(&EnemyArt::default(), &records, &mut layers);
        assert!(atlas.placeholder.is_some());
        assert_eq!(layers.len(), 1);

        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut enemies = Enemies::new(&records, &grid, atlas, &mut vertices, &mut indices);
        enemies.place(&grid, &mut vertices, [1.0, 0.0, 0.0]);
        // Active placeholder spans width and height instead of collapsing to a point.
        assert!(
            (vertices[1].position[0] - vertices[0].position[0]).abs() > 100.0
                && (vertices[2].position[1] - vertices[0].position[1]).abs() > 100.0
        );
        // Waiting enemy stays collapsed until activated.
        assert_eq!(vertices[4].position, vertices[6].position);
    }

    #[test]
    fn grounded_stationary_enemy_follows_moving_lift_floor() {
        let mut grid = open_grid(2, 1);
        let records = [enemy_record(1, 0, 0, 1, 0)]; // stationary egg on cell (0, 0)
        let mut layers = Vec::new();
        let atlas = EnemyAtlas::pack(&EnemyArt::default(), &records, &mut layers);
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut enemies = Enemies::new(&records, &grid, atlas, &mut vertices, &mut indices);
        assert_eq!(enemies.items[0].as_ref().unwrap().position[1], 0.0);

        // Raise cell (0, 0) floor to 128 (4 steps of 32 in byte 11) as a lift moves upward.
        grid.cell_mut(0, 0).unwrap().0[11] = 4;
        let mut inv = Inventory::default();
        let changed = enemies.update(
            0.0,
            [512.0, 640.0, 0.0],
            &grid,
            &mut inv,
            &mut vertices,
            [1.0, 0.0, 0.0],
        );
        assert!(changed.is_some());
        assert_eq!(enemies.items[0].as_ref().unwrap().position[1], 128.0);
        assert_eq!(vertices[0].position[1], 128.0);
        assert_eq!(vertices[2].position[1], 128.0 + 512.0);
    }

    #[test]
    fn tracker_blips_projects_relative_contacts_and_filters_inactive_eggs() {
        let grid = open_grid(64, 1);
        let mut records = [
            enemy_record(6, 32, 0, 1, 0),  // 0: active warrior
            enemy_record(6, 32, 0, 1, 0),  // 1: active warrior to the right
            enemy_record(1, 32, 0, 1, 0),  // 2: dormant egg (hidden in Idle)
            enemy_record(10, 32, 0, 1, 0), // 3: colonist (always active on tracker)
            enemy_record(6, 32, 0, 1, 1),  // 4: waiting enemy (hidden)
            enemy_record(6, 32, 0, 1, 0),  // 5: dead enemy (hidden)
            enemy_record(6, 63, 0, 1, 0),  // 6: beyond TRACKER_RANGE (hidden)
        ];
        records[6].bytes[1] = 63;
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let mut enemies = Enemies::new(
            &records,
            &grid,
            EnemyAtlas::default(),
            &mut vertices,
            &mut indices,
        );
        // Position each test subject explicitly relative to origin player looking along +z (`ahead=[0,0,1], right=[-1,0,0]`).
        enemies.items[0].as_mut().unwrap().position = [0.0, 0.0, 4096.0];
        enemies.items[0].as_mut().unwrap().state = State::Chase;
        enemies.items[1].as_mut().unwrap().position = [-4096.0, 0.0, 0.0];
        enemies.items[2].as_mut().unwrap().position = [0.0, 0.0, 1024.0];
        enemies.items[3].as_mut().unwrap().position = [0.0, 0.0, -4096.0];
        enemies.items[5].as_mut().unwrap().position = [0.0, 0.0, 1024.0];
        enemies.items[5].as_mut().unwrap().state = State::Dead;
        enemies.items[6].as_mut().unwrap().position = [0.0, 0.0, TRACKER_RANGE + 512.0];

        let blips = enemies.tracker_blips([0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [-1.0, 0.0, 0.0]);
        assert_eq!(
            blips,
            vec![
                Blip {
                    x: 0,
                    y: -10,
                    active: true
                },
                Blip {
                    x: 0,
                    y: 10,
                    active: true
                },
                Blip {
                    x: 12,
                    y: 0,
                    active: false
                },
            ]
        );
    }
}
