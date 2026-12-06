//! The level's lights: their colours for the shader, four a light (one for each corner of a face), and their
//! blinking, run at the game's 30 ticks a second.

use trilogy_formats::level::Light;

use crate::clock::Clock;

/// The lights a face can name: its light byte's low 7 bits.
pub const LIGHTS: usize = 128;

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
        }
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

    /// One game tick. Returns whether a light went on or off.
    fn tick(&mut self) -> bool {
        let random = self.random();
        // A few ticks more or less, so that lights of one kind do not blink together. One draw a tick for every
        // light, as the game does: lights that switch in the same tick stay together.
        let short = (random & 3) as u16 + 1;
        let long = ((random >> 8) & 7) as u16 + 1;
        let mut changed = false;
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

    /// Runs the lights on by `seconds`, a tick at a time. Returns whether a light went on or off.
    pub fn update(&mut self, seconds: f32) -> bool {
        let mut changed = false;
        for _ in 0..self.clock.run(seconds) {
            changed |= self.tick();
        }
        changed
    }

    /// Four colours a light, for all `LIGHTS` (those the level does not have leave textures as they are): RGB
    /// where 1.0 leaves a texture as it is.
    pub fn colours(&self) -> Vec<[f32; 4]> {
        let mut out = vec![[1.0, 1.0, 1.0, 0.0]; LIGHTS * 4];
        for (i, (light, state)) in self.lights.iter().enumerate() {
            for corner in 0..4 {
                // Mode 4 gives the corners colours 1, 0, 2 and 3; any other light one colour, by its state.
                let n = if light.mode() == 4 {
                    [1, 0, 2, 3][corner]
                } else {
                    usize::from(state.on)
                };
                let [r, g, b] = light.colour(n).map(|c| f32::from(c) / 128.0);
                out[i * 4 + corner] = [r, g, b, 0.0];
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
}
