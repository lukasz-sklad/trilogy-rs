//! The level's lights: their colours for the shader, four a light (one for each corner of a face), and their
//! blinking, run at the game's 30 ticks a second.

use trilogy_formats::level::Light;

use crate::clock::Clock;

/// The lights a face can name: its light byte's low 7 bits.
pub const LIGHTS: usize = 128;

/// Light colour multiplier tables from `TRILOGY.EXE` (0xbf9c, 0x515ae, 0x76560): normal light scales by 0xf00 /
/// 0xc00 = 1.25 (so byte 128 becomes 160, our neutral 1.0).
const NORMAL_MULT: [i32; 3] = [0x0f00; 3];
const FLASH_MULT: [i32; 3] = [0x2000; 3];
const MULT_DIVISOR: f32 = 0x0c00 as f32;
const NEUTRAL_SCALED: f32 = 160.0;
const RAMP_FULL: i32 = 0x1000;
const RAMP_UP: i32 = 0x80;
const RAMP_DOWN: i32 = 0x40;

/// Lamp, night-vision goggles, and muzzle flash brightness ramp (`TRILOGY.EXE` at 0x10bf9 and 0x1a6a5a).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Boost {
    lamp: bool,
    goggles: bool,
    rising: bool,
    falling: bool,
    flash: u8,
    ramp: i32,
}

impl Boost {
    fn multiplier(&self) -> [i32; 3] {
        let active_goggles = self.goggles && (self.rising || self.falling || self.ramp > 0);
        if self.lamp {
            [self.ramp + 0x1400, self.ramp + 0x1400, 0x1000]
        } else if active_goggles {
            [0x1000, self.ramp + 0x1200, (3 * self.ramp) / 2 + 0x1400]
        } else if self.flash > 0 {
            FLASH_MULT
        } else if self.goggles {
            [0x1000, 0x1200, 0x1400]
        } else {
            NORMAL_MULT
        }
    }

    fn tick(&mut self, hold_flash: bool) {
        if !hold_flash {
            self.flash = self.flash.saturating_sub(1);
        }
        if !(self.lamp || self.goggles) {
            return;
        }
        if self.rising {
            self.ramp = (self.ramp + RAMP_UP).min(RAMP_FULL);
            if self.ramp >= RAMP_FULL {
                self.ramp = RAMP_FULL;
                self.rising = false;
            }
        } else if self.falling {
            self.ramp = (self.ramp - RAMP_DOWN).max(0);
            if self.ramp <= 0 {
                self.ramp = 0;
                // Matches TRILOGY.EXE at 0x515b9 (`and ah, 0xee`) and 0x5174f: lamp and fade-out bits clear, while
                // the goggles bit stays set so a faint cool tint remains until the level ends.
                self.lamp = false;
                self.falling = false;
            }
        }
    }
}

/// What changes as a light blinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    on: bool,
    timer: u16,
    repeats: u16,
}

impl State {
    fn of(light: &Light) -> Self {
        Self {
            on: light.on(),
            timer: light.timer(),
            repeats: light.repeats(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Lights {
    lights: Vec<(Light, State)>,
    random: u32,
    clock: Clock,
    boost: Boost,
    boost_dirty: bool,
    flash_just_fired: bool,
}

impl Lights {
    pub fn new(lights: &[Light]) -> Self {
        Self {
            lights: lights
                .iter()
                .take(LIGHTS)
                .map(|l| (*l, State::of(l)))
                .collect(),
            random: 0x2545_f491,
            clock: Clock::default(),
            boost: Boost::default(),
            boost_dirty: false,
            flash_just_fired: false,
        }
    }

    /// Starts the shoulder lamp light boost (fades up over 32 ticks).
    pub fn start_lamp(&mut self) {
        self.boost.lamp = true;
        self.boost.rising = true;
        self.boost.falling = false;
        self.boost_dirty = true;
    }

    /// Starts the night-vision goggles light boost (fades up over 32 ticks).
    pub fn start_goggles(&mut self) {
        self.boost.lamp = false;
        self.boost.goggles = true;
        self.boost.rising = true;
        self.boost.falling = false;
        self.boost_dirty = true;
    }

    /// Begins fading down the active lamp or goggles boost (over 64 ticks).
    pub fn fade_light(&mut self) {
        self.boost.falling = true;
    }

    /// Triggers a brief muzzle flash (`TRILOGY.EXE` at 0x10bf9 bit 0x04 and 0xba7ac).
    pub fn flash(&mut self) {
        self.boost.flash = 1;
        // Held across every tick of the shot's own frame so slow frames never clear it before drawing.
        self.flash_just_fired = true;
        self.boost_dirty = true;
    }

    fn random(&mut self) -> u32 {
        // xorshift32: the game's own sequence is not known; any will do for blinking.
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.random = x;
        x
    }

    /// One game tick. Returns whether a light went on or off, or the lamp/goggles boost changed.
    #[cfg(test)]
    fn tick(&mut self) -> bool {
        self.tick_with(false)
    }

    fn tick_with(&mut self, hold_flash: bool) -> bool {
        let before = self.boost.multiplier();
        self.boost.tick(hold_flash);
        let random = self.random();
        // A few ticks more or less, so that lights of one kind do not blink together. One draw a tick for every
        // light, as the game does: lights that switch in the same tick stay together.
        let short = (random & 3) as u16 + 1;
        let long = ((random >> 8) & 7) as u16 + 1;
        let mut changed =
            std::mem::take(&mut self.boost_dirty) || before != self.boost.multiplier();
        for (light, state) in &mut self.lights {
            let mode = light.mode();
            if !matches!(mode, 1 | 2 | 3 | 5) {
                continue;
            }
            let was = state.on;
            if light.waiting() {
                *state = State::of(light);
            } else if mode == 3 {
                state.timer = state.timer.saturating_sub(1);
                if state.timer == 0 {
                    state.on = !state.on;
                    state.timer = if state.on {
                        light.on_ticks()
                    } else {
                        light.off_ticks()
                    };
                }
            } else if state.timer > 0 {
                state.timer -= 1;
            } else if mode == 1 {
                // On for a while, then off and on again while repeats last; then it stays on.
                if !state.on {
                    state.on = true;
                    state.timer = short.saturating_add(light.on_ticks());
                } else if state.repeats > 0 {
                    state.on = false;
                    state.repeats -= 1;
                    state.timer = short.saturating_add(light.off_ticks());
                }
            } else {
                state.on = !state.on;
                state.timer = if state.on { short } else { long };
                if mode == 5 {
                    state.timer = (state.timer - 1) / 2;
                }
            }
            changed |= state.on != was;
        }
        changed
    }

    /// Adds `presses` to light `light`'s switch presses (no more than it needs): once it has them all, it blinks as
    /// its mode says.
    /// The presses light `light` has of those it waits for.
    #[cfg(test)]
    pub fn presses(&self, light: usize) -> Option<u8> {
        self.lights.get(light).map(|(light, _)| light.0[26])
    }

    pub fn switch(&mut self, light: usize, presses: u8) {
        if let Some((light, _)) = self.lights.get_mut(light) {
            light.0[26] = light.0[27].min(light.0[26].wrapping_add(presses));
        }
    }

    /// Runs the lights on by `seconds`, a tick at a time. Returns whether a light or the lamp/goggles boost changed.
    pub fn update(&mut self, seconds: f32) -> bool {
        let hold_flash = std::mem::take(&mut self.flash_just_fired);
        let mut changed = std::mem::take(&mut self.boost_dirty);
        for _ in 0..self.clock.run(seconds) {
            changed |= self.tick_with(hold_flash);
        }
        changed
    }

    /// Four colours a light, for all `LIGHTS` (those the level does not have leave textures as they are): RGB
    /// where 1.0 leaves a texture as it is.
    pub fn colours(&self) -> Vec<[f32; 4]> {
        let mut out = vec![[1.0, 1.0, 1.0, 0.0]; LIGHTS * 4];
        let active = self.boost.multiplier();
        for (i, (light, state)) in self.lights.iter().enumerate() {
            // Lights 0 and 1 are unaffected unless mode 4 (`TRILOGY.EXE` at 0x5186c).
            let mult = if light.mode() == 4 || i >= 2 {
                active
            } else {
                NORMAL_MULT
            };
            for corner in 0..4 {
                // Mode 4 gives the corners colours 1, 0, 2 and 3; any other light one colour, by its state.
                let n = if light.mode() == 4 {
                    [1, 0, 2, 3][corner]
                } else {
                    usize::from(state.on)
                };
                let rgb = light.colour(n);
                let scaled: [f32; 3] = std::array::from_fn(|ch| {
                    let c = f32::from(rgb[ch]);
                    if mult[ch] == NORMAL_MULT[ch] {
                        c / 128.0
                    } else {
                        (c * mult[ch] as f32 / MULT_DIVISOR).min(255.0) / NEUTRAL_SCALED
                    }
                });
                out[i * 4 + corner] = [scaled[0], scaled[1], scaled[2], 0.0];
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A light: colour when off, colour when on, mode, on, timer, repeats, ticks on, ticks off.
    fn light(
        off: u8,
        on_colour: u8,
        mode: u8,
        on: bool,
        timer: u16,
        repeats: u16,
        ticks: [u16; 2],
    ) -> Light {
        let mut bytes = [0u8; 28];
        bytes[..3].fill(off);
        bytes[4..7].fill(on_colour);
        bytes[16..18].copy_from_slice(&timer.to_le_bytes());
        bytes[18..20].copy_from_slice(&repeats.to_le_bytes());
        bytes[20..22].copy_from_slice(&ticks[0].to_le_bytes());
        bytes[22..24].copy_from_slice(&ticks[1].to_le_bytes());
        bytes[24] = mode;
        bytes[25] = u8::from(on);
        Light(bytes)
    }

    #[test]
    fn steady_lights_give_their_colour_and_others_none() {
        let lights = Lights::new(&[light(0, 64, 0, true, 0, 0, [0, 0])]);
        let colours = lights.colours();
        assert_eq!(colours.len(), LIGHTS * 4);
        assert_eq!(colours[0], [0.5, 0.5, 0.5, 0.0]);
        assert_eq!(colours[3], [0.5, 0.5, 0.5, 0.0]);
        assert_eq!(colours[4], [1.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn corners_take_their_own_colours_in_mode_4() {
        let mut bytes = [0u8; 28];
        for (n, value) in [10u8, 20, 30, 40].iter().enumerate() {
            bytes[n * 4..n * 4 + 3].fill(*value);
        }
        bytes[24] = 4;
        let colours = Lights::new(&[Light(bytes)]).colours();
        let red: Vec<f32> = colours[..4].iter().map(|c| c[0] * 128.0).collect();
        assert_eq!(red, [20.0, 10.0, 30.0, 40.0]);
    }

    #[test]
    fn mode_3_goes_on_and_off_for_its_times() {
        // On now, for 2 more ticks; then off for 3, on for 5.
        let mut lights = Lights::new(&[light(0, 128, 3, true, 2, 0, [5, 3])]);
        let mut seen = Vec::new();
        for _ in 0..10 {
            lights.tick();
            seen.push(lights.lights[0].1.on);
        }
        let on = [
            true, false, false, false, true, true, true, true, true, false,
        ];
        assert_eq!(seen, on);
        // A second runs 30 ticks.
        let mut lights = Lights::new(&[light(0, 128, 3, true, 30, 0, [5, 3])]);
        assert!(!lights.update(0.99));
        assert!(lights.update(0.02));
    }

    #[test]
    fn mode_1_flickers_its_repeats_then_stays_on() {
        let mut lights = Lights::new(&[light(0, 128, 1, false, 0, 2, [3, 3])]);
        let mut changes = 0;
        let mut last = false;
        for _ in 0..200 {
            lights.tick();
            let on = lights.lights[0].1.on;
            changes += usize::from(on != last);
            last = on;
        }
        // On, off, on, off, on: then it stays.
        assert_eq!(changes, 5);
        assert!(last);
    }

    #[test]
    fn lights_waiting_on_switches_keep_their_start() {
        let mut waiting = light(0, 128, 2, true, 0, 0, [0, 0]);
        waiting.0[27] = 1;
        let mut lights = Lights::new(&[waiting]);
        for _ in 0..50 {
            assert!(!lights.tick());
        }
        // Switched: it blinks from then on (and more presses than it needs change nothing).
        lights.switch(0, 3);
        assert_eq!(lights.lights[0].0.0[26], 1);
        assert!((0..50).any(|_| lights.tick()));
        lights.switch(5, 1);
    }

    #[test]
    fn lamp_ramps_up_warm_on_other_lights_and_fades_back_to_normal() {
        let steady = light(0, 64, 0, true, 0, 0, [0, 0]);
        let mut lights = Lights::new(&[steady, steady, steady]);
        lights.start_lamp();
        // Start itself is reported even on a sub-tick update.
        assert!(lights.update(0.001));
        for _ in 0..32 {
            assert!(lights.tick());
        }
        assert!(!lights.tick());

        let colours = lights.colours();
        // Lights 0 and 1 stay untouched.
        assert_eq!(colours[0], [0.5, 0.5, 0.5, 0.0]);
        assert_eq!(colours[4], [0.5, 0.5, 0.5, 0.0]);
        // Light 2 gets warm yellow: R/G boosted by 0x2400/0xc00 = 3.0x (192 / 160 = 1.2), B by 0x1000/0xc00.
        assert!((colours[8][0] - 192.0 / 160.0).abs() < 1e-5);
        assert!((colours[8][1] - 192.0 / 160.0).abs() < 1e-5);
        assert!(colours[8][2] > 0.5 && colours[8][2] < colours[8][0]);

        lights.fade_light();
        for _ in 0..64 {
            assert!(lights.tick());
        }
        assert!(!lights.tick());
        assert_eq!(lights.colours()[8], [0.5, 0.5, 0.5, 0.0]);
    }

    #[test]
    fn goggles_ramp_cyan_blue_and_leave_faint_cool_tint_after_fading() {
        let steady = light(0, 64, 0, true, 0, 0, [0, 0]);
        let mut lights = Lights::new(&[steady, steady, steady]);
        lights.start_goggles();
        for _ in 0..32 {
            lights.tick();
        }
        let peak = lights.colours()[8];
        // At full boost: R mult 0x1000, G mult 0x2200, B mult 0x2c00.
        assert!(peak[2] > peak[1] && peak[1] > peak[0]);

        lights.fade_light();
        for _ in 0..64 {
            lights.tick();
        }
        assert!(!lights.tick());
        let faded = lights.colours()[8];
        // Residual goggles tint: (0x1000, 0x1200, 0x1400) / 0xc00 on 64, relative to 160.
        let expected = [
            (64.0 * 0x1000 as f32 / MULT_DIVISOR) / NEUTRAL_SCALED,
            (64.0 * 0x1200 as f32 / MULT_DIVISOR) / NEUTRAL_SCALED,
            (64.0 * 0x1400 as f32 / MULT_DIVISOR) / NEUTRAL_SCALED,
        ];
        for ch in 0..3 {
            assert!((faded[ch] - expected[ch]).abs() < 1e-5);
        }
    }

    #[test]
    fn boosted_lights_cap_at_255_and_mode_4_boosts_even_on_light_zero() {
        let mut bytes = [0u8; 28];
        for n in 0..4 {
            bytes[n * 4..n * 4 + 3].fill(200);
        }
        bytes[24] = 4;
        let mut lights = Lights::new(&[Light(bytes)]);
        lights.start_lamp();
        for _ in 0..32 {
            lights.tick();
        }
        let c = lights.colours()[0];
        assert!((c[0] - 255.0 / NEUTRAL_SCALED).abs() < 1e-5);
        assert!((c[1] - 255.0 / NEUTRAL_SCALED).abs() < 1e-5);
        assert!((c[2] - 255.0 / NEUTRAL_SCALED).abs() < 1e-5);
    }

    #[test]
    fn starting_goggles_while_lamp_fades_out_switches_to_goggles_light() {
        let steady = light(0, 64, 0, true, 0, 0, [0, 0]);
        let mut lights = Lights::new(&[steady, steady, steady]);
        lights.start_lamp();
        for _ in 0..32 {
            lights.tick();
        }
        lights.fade_light();
        for _ in 0..10 {
            lights.tick();
        }
        lights.start_goggles();
        for _ in 0..32 {
            lights.tick();
        }
        let c = lights.colours()[8];
        assert!(c[2] > c[1] && c[1] > c[0], "{c:?}");
    }

    #[test]
    fn flash_brightens_briefly_when_no_light_item_is_active() {
        let steady = light(0, 64, 0, true, 0, 0, [0, 0]);
        let mut lights = Lights::new(&[steady, steady, steady]);
        lights.flash();
        assert!(lights.update(1.0 / 30.0));
        let flashed = lights.colours()[8];
        let expected = (64.0 * 0x2000 as f32 / MULT_DIVISOR) / NEUTRAL_SCALED;
        assert!((flashed[0] - expected).abs() < 1e-5);
        assert!(lights.update(1.0 / 30.0));
        assert_eq!(lights.colours()[8], [0.5, 0.5, 0.5, 0.0]);
        assert!(!lights.update(1.0 / 30.0));

        // Lamp takes priority over muzzle flash.
        lights.start_lamp();
        for _ in 0..32 {
            lights.tick();
        }
        let before = lights.colours()[8];
        lights.flash();
        assert_eq!(lights.colours()[8], before);
    }

    #[test]
    fn flash_stays_lit_across_multi_tick_shot_frame_and_after_faded_goggles() {
        let steady = light(0, 64, 0, true, 0, 0, [0, 0]);
        let mut lights = Lights::new(&[steady, steady, steady]);

        // Even if the shot frame advances 3 ticks at once, the flash remains visible until the next frame.
        lights.flash();
        assert!(lights.update(3.0 / 30.0));
        let expected_flash = (64.0 * 0x2000 as f32 / MULT_DIVISOR) / NEUTRAL_SCALED;
        assert!((lights.colours()[8][0] - expected_flash).abs() < 1e-5);
        assert!(lights.update(1.0 / 30.0));
        assert_eq!(lights.colours()[8], [0.5, 0.5, 0.5, 0.0]);

        // After goggles fade out to residual tint, shooting flashes again instead of staying dim.
        lights.start_goggles();
        for _ in 0..32 {
            lights.tick();
        }
        lights.fade_light();
        for _ in 0..64 {
            lights.tick();
        }
        assert!(!lights.tick());
        let faded = lights.colours()[8];

        lights.flash();
        assert!(lights.update(1.0 / 30.0));
        let flashed = lights.colours()[8];
        assert!((flashed[0] - expected_flash).abs() < 1e-5);
        assert!((flashed[2] - expected_flash).abs() < 1e-5);

        assert!(lights.update(1.0 / 30.0));
        assert_eq!(lights.colours()[8], faded);
    }
}
