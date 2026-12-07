//! First-person weapon sprites (`GFX/MM9.B16`, `SHOTGUN.B16`, `PULSE.B16`, `FLAME.B16`, `SMART.B16`) and their
//! animation, firing, reloading and switching state.
//!
//! Because `.B16` files store headerless LZSS pixel streams without embedded dimensions, anchor coordinates, or
//! frame durations, the layout and timing descriptors below document only the container layout and playback rules
//! needed to interpret the user's game files; no game artwork, pixels, or palettes live in this repository.

use anyhow::{Context, Result, anyhow, bail};
use trilogy_formats::{bank, sprite};

use crate::clock::Clock;
use crate::inventory::{Inventory, WEAPONS};

/// The `.B16` sprite banks for the five weapons, in [`Inventory::weapons`] order.
pub const FILES: [&str; WEAPONS] = [
    "GFX/MM9.B16",
    "GFX/SHOTGUN.B16",
    "GFX/PULSE.B16",
    "GFX/FLAME.B16",
    "GFX/SMART.B16",
];

/// Per-weapon screen draw anchors relative to `(160, 240)` on the 320×240 canvas (format layout metadata).
const WEAPON_OFFSET: [[i32; 2]; WEAPONS] = [[4, 0], [2, 0], [0, 0], [-6, 0], [10, 0]];

/// Damage dealt by a single shot from `weapon` (`MM9`, `SHOTGUN`, `PULSE`, `FLAME`, `SMART`).
pub fn damage(weapon: usize) -> i32 {
    const DAMAGE: [i32; WEAPONS] = [16, 80, 96, 16, 160];
    DAMAGE.get(weapon).copied().unwrap_or(16)
}

/// How far a weapon lowers when switching out and raises when switching in (`128` pixels at `16` per tick).
const SWITCH_DROP: i32 = 128;
const SWITCH_STEP: i32 = 16;

/// Which animation a weapon is playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Idle,
    Fire,
    Reload,
}

/// One decoded weapon sprite frame in RGBA pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sprite {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
}

/// What `Hud::draw` uses to place a weapon sprite and detect changes.
pub type WeaponKey = (usize, Mode, usize, i32, i32);

/// A weapon frame to draw on the HUD and its screen offset from `(width / 2, height)`.
#[derive(Debug, Clone, Copy)]
pub struct DrawnWeapon<'a> {
    pub sprite: &'a Sprite,
    pub offset: [i32; 2],
    pub key: WeaponKey,
}

/// Headerless `.B16` stream geometry descriptor: stream index within chunk `Fnnn`, anchor offset, and pixel size.
#[derive(Clone, Copy)]
struct FrameDesc {
    stream: usize,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy)]
struct AnimDesc {
    chunk: usize,
    ticks: u8,
    frames: &'static [FrameDesc],
}

const fn f(stream: usize, left: i32, top: i32, width: u32, height: u32) -> FrameDesc {
    FrameDesc {
        stream,
        left,
        top,
        width,
        height,
    }
}

const PISTOL_IDLE: AnimDesc = AnimDesc {
    chunk: 0,
    ticks: 4,
    frames: &[f(0, -7, -64, 40, 68)],
};
const PISTOL_FIRE: AnimDesc = AnimDesc {
    chunk: 1,
    ticks: 2,
    frames: &[
        f(0, -10, -86, 40, 88),
        f(1, -7, -67, 40, 72),
        f(2, -6, -64, 40, 68),
    ],
};
const PISTOL_RELOAD: AnimDesc = AnimDesc {
    chunk: 2,
    ticks: 3,
    frames: &[
        f(0, -39, -82, 76, 84),
        f(1, -38, -105, 104, 108),
        f(2, -50, -74, 84, 76),
    ],
};

const SHOTGUN_IDLE: AnimDesc = AnimDesc {
    chunk: 0,
    ticks: 4,
    frames: &[f(0, -37, -76, 84, 80)],
};
const SHOTGUN_FIRE: AnimDesc = AnimDesc {
    chunk: 1,
    ticks: 2,
    frames: &[
        f(0, -26, -100, 72, 104),
        f(1, -29, -90, 76, 92),
        f(2, -24, -81, 72, 84),
        f(3, -21, -82, 64, 84),
        f(4, -37, -87, 76, 92),
        f(3, -21, -82, 64, 84),
        f(2, -24, -81, 72, 84),
    ],
};

const PULSE_IDLE: AnimDesc = AnimDesc {
    chunk: 0,
    ticks: 4,
    frames: &[f(0, -18, -64, 84, 68)],
};
const PULSE_FIRE: AnimDesc = AnimDesc {
    chunk: 2,
    ticks: 2,
    frames: &[
        f(0, -18, -84, 84, 88),
        f(1, -20, -88, 84, 92),
        f(2, -21, -87, 88, 92),
    ],
};
const PULSE_RELOAD: AnimDesc = AnimDesc {
    chunk: 3,
    ticks: 2,
    frames: &[
        f(0, -29, -73, 92, 76),
        f(1, -36, -73, 128, 76),
        f(2, -35, -73, 124, 76),
        f(0, -29, -73, 92, 76),
    ],
};

const FLAME_IDLE: AnimDesc = AnimDesc {
    chunk: 0,
    ticks: 4,
    frames: &[f(0, -17, -69, 68, 72)],
};
const FLAME_FIRE: AnimDesc = AnimDesc {
    chunk: 1,
    ticks: 1,
    frames: &[f(0, -15, -68, 64, 72)],
};
const FLAME_RELOAD: AnimDesc = AnimDesc {
    chunk: 2,
    ticks: 4,
    frames: &[
        f(0, -15, -68, 64, 72),
        f(1, -22, -83, 72, 88),
        f(2, -42, -98, 92, 100),
        f(1, -22, -83, 72, 88),
        f(0, -15, -68, 64, 72),
    ],
};

const SMART_IDLE: AnimDesc = AnimDesc {
    chunk: 0,
    ticks: 1,
    frames: &[f(0, -52, -51, 120, 56)],
};
const SMART_FIRE: AnimDesc = AnimDesc {
    chunk: 1,
    ticks: 2,
    frames: &[
        f(0, -60, -107, 124, 112),
        f(1, -59, -103, 128, 108),
        f(0, -60, -107, 124, 112),
        f(1, -59, -103, 128, 108),
    ],
};
const SMART_RELOAD: AnimDesc = AnimDesc {
    chunk: 2,
    ticks: 2,
    frames: &[
        f(0, -56, -49, 128, 52),
        f(1, -67, -79, 124, 84),
        f(2, -62, -111, 116, 116),
        f(0, -56, -49, 128, 52),
    ],
};

fn anim_desc(weapon: usize, mode: Mode) -> Option<AnimDesc> {
    match (weapon, mode) {
        (0, Mode::Idle) => Some(PISTOL_IDLE),
        (0, Mode::Fire) => Some(PISTOL_FIRE),
        (0, Mode::Reload) => Some(PISTOL_RELOAD),
        (1, Mode::Idle) => Some(SHOTGUN_IDLE),
        (1, Mode::Fire) => Some(SHOTGUN_FIRE),
        (1, Mode::Reload) => None,
        (2, Mode::Idle) => Some(PULSE_IDLE),
        (2, Mode::Fire) => Some(PULSE_FIRE),
        (2, Mode::Reload) => Some(PULSE_RELOAD),
        (3, Mode::Idle) => Some(FLAME_IDLE),
        (3, Mode::Fire) => Some(FLAME_FIRE),
        (3, Mode::Reload) => Some(FLAME_RELOAD),
        (4, Mode::Idle) => Some(SMART_IDLE),
        (4, Mode::Fire) => Some(SMART_FIRE),
        (4, Mode::Reload) => Some(SMART_RELOAD),
        _ => None,
    }
}

/// Decoded sprite frames for one weapon across its modes.
#[derive(Debug, Clone, Default)]
pub struct WeaponSprites {
    pub idle: Vec<Sprite>,
    pub fire: Vec<Sprite>,
    pub reload: Vec<Sprite>,
}

impl WeaponSprites {
    fn mode(&self, mode: Mode) -> &[Sprite] {
        match mode {
            Mode::Idle => &self.idle,
            Mode::Fire => &self.fire,
            Mode::Reload => &self.reload,
        }
    }
}

/// Decoded sprite art for all five weapons (a missing bundle leaves that weapon `None`, not drawn).
#[derive(Debug, Clone, Default)]
pub struct WeaponArt {
    pub weapons: [Option<WeaponSprites>; WEAPONS],
}

impl WeaponArt {
    /// Decodes one weapon's `.B16` sprite bank (`weapon` in `0..WEAPONS`).
    pub fn decode_weapon(weapon: usize, data: &[u8]) -> Result<WeaponSprites> {
        const MAX_WEAPON_BANK: usize = 2 * 1024 * 1024;
        if data.len() > MAX_WEAPON_BANK {
            bail!(
                "weapon bundle is {} bytes, exceeds {MAX_WEAPON_BANK} byte limit",
                data.len()
            );
        }
        let bank = bank::parse(data)?;
        let palette = bank
            .colour_tables
            .first()
            .context("weapon bundle has no C000 palette")
            .and_then(|c| sprite::parse_palette_16(c.data).map_err(anyhow::Error::from))?;
        let mut decoded_chunks: Vec<Option<Vec<Vec<u8>>>> = vec![None; bank.entries.len()];
        let mut load_anim = |desc: AnimDesc| -> Result<Vec<Sprite>> {
            let entry = bank
                .entries
                .get(desc.chunk)
                .ok_or_else(|| anyhow!("missing weapon chunk F{:03}", desc.chunk))?;
            if decoded_chunks[desc.chunk].is_none() {
                decoded_chunks[desc.chunk] = Some(sprite::decode_streams(entry.data)?);
            }
            let streams = decoded_chunks[desc.chunk]
                .as_ref()
                .expect("decoded just above");
            let mut sprites = Vec::with_capacity(desc.frames.len());
            for frame in desc.frames {
                let raw = streams.get(frame.stream).ok_or_else(|| {
                    anyhow!(
                        "missing stream {} in weapon chunk F{:03}",
                        frame.stream,
                        desc.chunk
                    )
                })?;
                let expected = (frame.width * frame.height) as usize;
                if raw.len() != expected {
                    bail!("weapon frame is {} bytes, expected {expected}", raw.len());
                }
                let pixels = raw.iter().map(|&idx| palette[usize::from(idx)]).collect();
                sprites.push(Sprite {
                    left: frame.left,
                    top: frame.top,
                    width: frame.width,
                    height: frame.height,
                    pixels,
                });
            }
            Ok(sprites)
        };
        let idle = match anim_desc(weapon, Mode::Idle) {
            Some(d) => load_anim(d)?,
            None => Vec::new(),
        };
        let fire = match anim_desc(weapon, Mode::Fire) {
            Some(d) => load_anim(d)?,
            None => Vec::new(),
        };
        let reload = match anim_desc(weapon, Mode::Reload) {
            Some(d) => load_anim(d)?,
            None => Vec::new(),
        };
        Ok(WeaponSprites { idle, fire, reload })
    }
}

/// First-person weapon animation, switching, firing and reload state.
#[derive(Debug, Clone)]
pub struct WeaponState {
    mode: Mode,
    step: usize,
    ticks: u8,
    switch_stage: u8,
    switch_offset: i32,
    pending_weapon: Option<usize>,
    fire_queued: bool,
    sway: f32,
    clock: Clock,
}

impl Default for WeaponState {
    fn default() -> Self {
        Self {
            mode: Mode::Idle,
            step: 0,
            ticks: anim_desc(0, Mode::Idle).map_or(1, |a| a.ticks),
            switch_stage: 0,
            switch_offset: 0,
            pending_weapon: None,
            fire_queued: false,
            sway: 0.0,
            clock: Clock::default(),
        }
    }
}

impl WeaponState {
    /// Resets animation and switching when a level opens.
    pub fn sync(&mut self, inventory: &Inventory) {
        self.switch_stage = 0;
        self.switch_offset = 0;
        self.pending_weapon = None;
        self.fire_queued = false;
        self.sway = 0.0;
        self.set_mode(inventory.weapon, Mode::Idle);
    }

    /// Remembers a brief fire press so it still fires on the next 30 Hz weapon tick.
    pub fn queue_fire(&mut self) {
        self.fire_queued = true;
    }

    /// Drops any pending short fire press (e.g. when flying or dead).
    pub fn clear_queued_fire(&mut self) {
        self.fire_queued = false;
    }

    /// Starts switching to `weapon` if carried and not already selected (or pending).
    pub fn select(&mut self, inventory: &Inventory, weapon: usize) {
        if !inventory.weapons.get(weapon).copied().unwrap_or(false) {
            return;
        }
        let target_now = if self.switch_stage == 1 {
            self.pending_weapon
        } else {
            Some(inventory.weapon)
        };
        if target_now == Some(weapon) {
            return;
        }
        self.pending_weapon = Some(weapon);
        if self.switch_stage != 1 {
            self.switch_stage = 1;
            if self.mode != Mode::Idle {
                self.set_mode(inventory.weapon, Mode::Idle);
            }
        }
    }

    /// Switches to the next carried weapon after the one currently shown or pending.
    pub fn next(&mut self, inventory: &Inventory) {
        let from = self
            .pending_weapon
            .filter(|_| self.switch_stage == 1)
            .unwrap_or(inventory.weapon);
        for step in 1..=WEAPONS {
            let candidate = (from + step) % WEAPONS;
            if inventory.weapons[candidate] {
                self.select(inventory, candidate);
                return;
            }
        }
    }

    fn set_mode(&mut self, weapon: usize, mode: Mode) {
        self.mode = mode;
        self.step = 0;
        self.ticks = anim_desc(weapon, mode).map_or(1, |a| a.ticks);
    }

    /// Advances the weapon clock by `seconds` and returns how many 30 Hz ticks to run.
    pub fn run_ticks(&mut self, seconds: f32) -> u32 {
        self.clock.run(seconds)
    }

    /// Runs the weapon state on by `seconds` at 30 ticks/s, consuming ammo when `firing` and advancing walking bob
    /// when `moving`. Returns how many shots were fired in this step.
    pub fn update(
        &mut self,
        seconds: f32,
        inventory: &mut Inventory,
        firing: bool,
        moving: bool,
    ) -> u32 {
        let mut shots = 0;
        for _ in 0..self.run_ticks(seconds) {
            shots += u32::from(self.step(inventory, firing, moving));
        }
        shots
    }

    /// Runs one 30 Hz tick of the weapon state machine, returning whether a shot was fired.
    pub fn step(&mut self, inventory: &mut Inventory, firing: bool, moving: bool) -> bool {
        let want_fire = std::mem::take(&mut self.fire_queued) || firing;
        match self.switch_stage {
            1 => {
                self.switch_offset = (self.switch_offset + SWITCH_STEP).min(SWITCH_DROP);
                if self.switch_offset == SWITCH_DROP {
                    if let Some(target) = self.pending_weapon.take() {
                        inventory.select(target);
                        self.set_mode(target, Mode::Idle);
                    }
                    self.switch_stage = 2;
                }
            }
            2 => {
                self.switch_offset = (self.switch_offset - SWITCH_STEP).max(0);
                if self.switch_offset == 0 {
                    self.switch_stage = 0;
                }
            }
            _ => {}
        }

        if moving && self.switch_stage == 0 {
            self.sway = (self.sway + 0.28) % std::f32::consts::TAU;
        } else {
            self.sway = 0.0;
        }

        // Advance current animation.
        if let Some(desc) = anim_desc(inventory.weapon, self.mode) {
            self.ticks = self.ticks.saturating_sub(1);
            if self.ticks == 0 {
                self.step += 1;
                if self.step >= desc.frames.len() {
                    if self.mode != Mode::Idle {
                        self.set_mode(inventory.weapon, Mode::Idle);
                    } else {
                        self.step = 0;
                    }
                }
                if let Some(now) = anim_desc(inventory.weapon, self.mode) {
                    self.ticks = now.ticks;
                }
            }
        }

        // Cannot fire or start a reload while switching weapons or playing an animation.
        if self.switch_stage != 0 || self.mode != Mode::Idle {
            return false;
        }

        // Auto-reload or switch to another loaded weapon when the current magazine is empty.
        let weapon = inventory.weapon;
        if inventory.rounds[weapon] == 0 {
            if inventory.reload() {
                if anim_desc(weapon, Mode::Reload).is_some() {
                    self.set_mode(weapon, Mode::Reload);
                }
                return false;
            }
            if let Some(other) = inventory.weapon_with_ammo() {
                self.select(inventory, other);
                return false;
            }
        }

        if want_fire && self.mode == Mode::Idle && inventory.fire_round() > 0 {
            self.set_mode(weapon, Mode::Fire);
            return true;
        }
        false
    }

    /// The current weapon sprite to draw over the HUD, if loaded for `weapon`.
    pub fn drawn<'a>(&self, art: &'a WeaponArt, weapon: usize) -> Option<DrawnWeapon<'a>> {
        let sprites = art.weapons.get(weapon)?.as_ref()?;
        let frames = sprites.mode(self.mode);
        let frame = frames.get(self.step).or_else(|| sprites.idle.first())?;
        let base = WEAPON_OFFSET.get(weapon).copied().unwrap_or([0, 0]);
        let (bob_x, bob_y) = if self.sway != 0.0 && self.mode == Mode::Idle {
            (
                (self.sway.sin() * 4.0).round() as i32,
                ((self.sway * 2.0).sin().abs() * 4.0).round() as i32,
            )
        } else {
            (0, 0)
        };
        let offset = [base[0] + bob_x, base[1] + self.switch_offset + bob_y];
        Some(DrawnWeapon {
            sprite: frame,
            offset,
            key: (weapon, self.mode, self.step, offset[0], offset[1]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trilogy_formats::iff;

    fn make_lzss_zeros(len: usize) -> Vec<u8> {
        let mut out = vec![0u8; 1]; // 1 literal byte 0
        // Next, repeat distance 1 using extended matches (kind 5: code 0x50 | 0, dist=1, extra=len-1-8)
        let mut remaining = len - 1;
        let mut ops = vec![(false, vec![0u8])];
        while remaining > 0 {
            if remaining >= 8 {
                let take = remaining.min(263);
                ops.push((true, vec![0x50, 1, (take - 8) as u8]));
                remaining -= take;
            } else if remaining >= 3 {
                let take = remaining.min(18);
                let kind = (take - 3) as u8;
                ops.push((true, vec![kind << 4, 1]));
                remaining -= take;
            } else {
                ops.push((false, vec![0u8]));
                remaining -= 1;
            }
        }
        ops.push((true, vec![0x00, 0x00])); // end marker
        out.clear();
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

    #[test]
    fn decodes_pistol_bundle_frames_through_palette() {
        let mut f0 = make_lzss_zeros(40 * 68);
        let mut f1 = Vec::new();
        f1.extend(make_lzss_zeros(40 * 88));
        f1.extend(make_lzss_zeros(40 * 72));
        f1.extend(make_lzss_zeros(40 * 68));
        let mut f2 = Vec::new();
        f2.extend(make_lzss_zeros(76 * 84));
        f2.extend(make_lzss_zeros(104 * 108));
        f2.extend(make_lzss_zeros(84 * 76));
        let pal = vec![0u8; 512];
        let bnd = iff::build(
            b"0003",
            &[
                (b"F000", &f0),
                (b"F001", &f1),
                (b"F002", &f2),
                (b"C000", &pal),
            ],
        );
        let sprites = WeaponArt::decode_weapon(0, &bnd).unwrap();
        assert_eq!(sprites.idle.len(), 1);
        assert_eq!(sprites.fire.len(), 3);
        assert_eq!(sprites.reload.len(), 3);
        assert_eq!((sprites.idle[0].width, sprites.idle[0].height), (40, 68));
        let _ = &mut f0;
    }

    #[test]
    fn firing_reloads_switches_and_returns_to_idle() {
        let mut inventory = Inventory {
            rounds: [1, 0, 0, 0, 0],
            clips: [1, 0, 0, 0, 0],
            ..Inventory::default()
        };
        let mut state = WeaponState::default();

        // One tick fires 1 round and enters Fire mode.
        assert_eq!(state.update(1.0 / 30.0, &mut inventory, true, false), 1);
        assert_eq!(state.mode, Mode::Fire);
        assert_eq!(inventory.rounds[0], 0);

        // Fire animation finishes after 3 frames * 2 ticks = 6 ticks and immediately enters Reload.
        for _ in 0..5 {
            assert_eq!(state.update(1.0 / 30.0, &mut inventory, false, false), 0);
            assert_eq!(state.mode, Mode::Fire);
        }
        assert_eq!(state.update(1.0 / 30.0, &mut inventory, false, false), 0);
        assert_eq!(state.mode, Mode::Reload);
        assert_eq!((inventory.rounds[0], inventory.clips[0]), (15, 0));

        // After 3 reload frames * 3 ticks = 9 ticks, weapon returns to Idle and can fire again.
        for _ in 0..9 {
            state.update(1.0 / 30.0, &mut inventory, false, false);
        }
        assert_eq!(state.mode, Mode::Idle);
        assert_eq!(state.update(1.0 / 30.0, &mut inventory, true, false), 1);
        assert_eq!(inventory.rounds[0], 14);
    }

    #[test]
    fn selecting_weapon_lowers_and_raises_smoothly() {
        let mut inventory = Inventory::default();
        inventory.take(crate::inventory::kind::SHOTGUN, 10, 0);
        let mut state = WeaponState::default();
        state.select(&inventory, 1);

        // 8 ticks to drop 128 px (16 px/tick) -> swaps weapon at bottom.
        for _ in 0..8 {
            state.update(1.0 / 30.0, &mut inventory, false, false);
        }
        assert_eq!(inventory.weapon, 1);
        assert_eq!(state.switch_offset, SWITCH_DROP);
        // 8 more ticks to raise back to 0.
        for _ in 0..8 {
            state.update(1.0 / 30.0, &mut inventory, false, false);
        }
        assert_eq!(state.switch_offset, 0);
        assert_eq!(state.switch_stage, 0);
    }

    #[test]
    fn short_fire_press_waits_for_next_weapon_tick() {
        let mut inventory = Inventory {
            rounds: [10, 0, 0, 0, 0],
            ..Inventory::default()
        };
        let mut state = WeaponState::default();

        // First 60 FPS frame queues the press, but its clock accumulates only half a 30 Hz tick.
        state.queue_fire();
        assert_eq!(state.update(1.0 / 60.0, &mut inventory, false, false), 0);
        assert_eq!(inventory.rounds[0], 10);

        // Next 60 FPS frame runs the 30 Hz tick even after the button was released, firing once.
        assert_eq!(state.update(1.0 / 60.0, &mut inventory, false, false), 1);
        assert_eq!(inventory.rounds[0], 9);
        assert_eq!(state.mode, Mode::Fire);
    }

    #[test]
    fn held_fire_consumes_queued_press_without_extra_shot() {
        let mut inventory = Inventory {
            rounds: [10, 0, 0, 0, 0],
            ..Inventory::default()
        };
        let mut state = WeaponState::default();

        // Queued press plus held button consumes the queued flag on the firing tick.
        state.queue_fire();
        assert!(state.step(&mut inventory, true, false));
        assert_eq!(inventory.rounds[0], 9);

        // Holding fire during the 6-tick pistol fire animation and releasing does not fire a spare second shot.
        for _ in 0..5 {
            assert!(!state.step(&mut inventory, true, false));
        }
        assert!(!state.step(&mut inventory, false, false));
        assert_eq!(state.mode, Mode::Idle);
        assert_eq!(inventory.rounds[0], 9);
    }
}
