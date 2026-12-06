//! Animated textures: each slot runs a script of frames (texture numbers) and timings, at the game's 30 ticks a
//! second. A slot whose switches are not all pressed shows its first frame and waits.

use trilogy_formats::level::{self, Step};

use crate::clock::Clock;

/// Steps run at most to reach the next frame: a script of commands without a frame must not run for ever.
const MOST_STEPS: usize = 1024;

#[derive(Debug, Clone)]
struct Slot {
    /// The script, until it stops.
    script: Option<usize>,
    /// The step reached.
    at: usize,
    /// Ticks left on this frame, and ticks each frame is shown.
    left: u16,
    ticks: u16,
    /// Switch presses it has, and those it needs to run.
    pressed: u8,
    needs: u8,
    frame: Option<u16>,
}

#[derive(Debug, Clone, Default)]
pub struct Animations {
    slots: Vec<Slot>,
    scripts: Vec<Vec<Step>>,
    random: u32,
    clock: Clock,
}

impl Animations {
    /// The level's animations, of which only the slots `used` (that a face shows) run.
    pub fn new(level: &level::Animations, used: impl Fn(usize) -> bool) -> Self {
        let mut animations = Self {
            slots: Vec::new(),
            scripts: level.scripts.clone(),
            random: 0x9e37_79b9,
            clock: Clock::default(),
        };
        for (i, slot) in level.slots.iter().enumerate() {
            animations.slots.push(Slot {
                script: slot
                    .script
                    .map(usize::from)
                    .filter(|&s| s < level.scripts.len() && used(i)),
                at: 0,
                left: 1,
                ticks: 1,
                pressed: slot.progress,
                needs: slot.required,
                frame: None,
            });
            animations.enter(animations.slots.len() - 1);
        }
        animations
    }

    fn random(&mut self) -> u32 {
        // xorshift32, as for the lights.
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.random = x;
        x
    }

    /// Runs slot `i`'s script from the step it is at to the next frame, taking commands on the way.
    fn enter(&mut self, i: usize) {
        for _ in 0..MOST_STEPS {
            let Some(script) = self.slots[i].script else {
                return;
            };
            let Some(&step) = self.scripts[script].get(self.slots[i].at) else {
                self.slots[i].script = None;
                return;
            };
            let ticks = match step {
                Step::Frame(frame) => {
                    self.slots[i].frame = Some(frame);
                    return;
                }
                Step::Restart => {
                    self.slots[i].at = 0;
                    continue;
                }
                Step::Ticks(n) => u16::from(n),
                Step::RandomTicks(most) => (self.random() % u32::from(most.max(1))) as u16 + 1,
                Step::Stop | Step::Unknown(_) => {
                    self.slots[i].script = None;
                    return;
                }
            };
            let slot = &mut self.slots[i];
            slot.ticks = ticks.max(1);
            slot.left = slot.ticks;
            slot.at += 1;
        }
        self.slots[i].script = None;
    }

    /// Adds `presses` to slot `slot`'s switch presses (no more than it needs): it runs once it has them all.
    pub fn switch(&mut self, slot: usize, presses: u8) {
        if let Some(slot) = self.slots.get_mut(slot) {
            slot.pressed = slot.needs.min(slot.pressed.wrapping_add(presses));
        }
    }

    /// The frame slot `slot` shows, if it has one.
    pub fn frame(&self, slot: usize) -> Option<u16> {
        self.slots.get(slot)?.frame
    }

    /// Runs the slots on by `seconds`, a tick at a time. Returns the slots whose frame changed, each once.
    pub fn update(&mut self, seconds: f32) -> Vec<usize> {
        let ticks = self.clock.run(seconds);
        let mut changed = Vec::new();
        let mut seen = Vec::new();
        for _ in 0..ticks {
            for i in 0..self.slots.len() {
                let slot = &mut self.slots[i];
                if slot.script.is_none() || slot.pressed < slot.needs {
                    continue;
                }
                slot.left -= 1;
                if slot.left > 0 {
                    continue;
                }
                slot.left = slot.ticks;
                slot.at += 1;
                let was = slot.frame;
                self.enter(i);
                if self.slots[i].frame != was {
                    if seen.is_empty() {
                        seen = vec![false; self.slots.len()];
                    }
                    if !std::mem::replace(&mut seen[i], true) {
                        changed.push(i);
                    }
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use level::AnimationSlot;

    const TICK: f32 = 1.0 / 30.0;

    fn slot(script: u16, required: u8) -> AnimationSlot {
        AnimationSlot {
            script: Some(script),
            progress: 0,
            required,
        }
    }

    #[test]
    fn frames_follow_their_script() {
        // Frame 7, then 4 ticks each: 8, restart.
        let level = level::Animations {
            slots: vec![slot(0, 0)],
            scripts: vec![vec![
                Step::Frame(7),
                Step::Ticks(4),
                Step::Frame(8),
                Step::Ticks(4),
                Step::Restart,
            ]],
        };
        let mut animations = Animations::new(&level, |_| true);
        assert_eq!(animations.frame(0), Some(7));
        let mut seen = Vec::new();
        for _ in 0..10 {
            animations.update(TICK);
            seen.push(animations.frame(0).unwrap());
        }
        assert_eq!(seen, [8, 8, 8, 8, 7, 7, 7, 7, 8, 8]);
    }

    #[test]
    fn waiting_stopped_and_missing_slots_hold_still() {
        let level = level::Animations {
            slots: vec![
                slot(0, 1),
                slot(1, 0),
                slot(5, 0),
                AnimationSlot {
                    script: None,
                    progress: 0,
                    required: 0,
                },
            ],
            scripts: vec![
                vec![Step::Ticks(16), Step::Frame(3), Step::Frame(4)],
                vec![Step::RandomTicks(4), Step::Frame(5), Step::Stop],
            ],
        };
        let mut animations = Animations::new(&level, |_| true);
        assert_eq!(animations.frame(0), Some(3));
        assert_eq!(animations.frame(1), Some(5));
        assert_eq!((animations.frame(2), animations.frame(3)), (None, None));
        assert!(animations.update(3.0).is_empty());
        assert_eq!(animations.frame(0), Some(3));
        assert_eq!(animations.frame(1), Some(5));
        // The waiting one, switched, runs on.
        animations.switch(0, 1);
        animations.switch(9, 1);
        assert_eq!(animations.update(1.0), [0]);
        assert_eq!(animations.frame(0), Some(4));
    }

    #[test]
    fn a_script_of_commands_alone_does_not_hang() {
        let level = level::Animations {
            slots: vec![slot(0, 0)],
            scripts: vec![vec![Step::Ticks(1), Step::Restart]],
        };
        let mut animations = Animations::new(&level, |_| true);
        assert_eq!(animations.frame(0), None);
        animations.update(1.0);
    }

    #[test]
    fn a_second_runs_thirty_ticks_and_reports_each_slot_once() {
        let level = level::Animations {
            slots: vec![slot(0, 0), slot(0, 0), slot(0, 0)],
            scripts: vec![vec![
                Step::Ticks(30),
                Step::Frame(0),
                Step::Ticks(1),
                Step::Frame(1),
                Step::Frame(2),
                Step::Restart,
            ]],
        };
        // Slot 1 is shown by no face: it does not run.
        let used = |slot| slot != 1;
        let mut whole = Animations::new(&level, used);
        assert_eq!(whole.update(1.0), [0, 2]);
        assert_eq!(whole.frame(0), Some(1));
        assert_eq!(whole.frame(1), None);
        let mut sixtieths = Animations::new(&level, used);
        let mut changed = Vec::new();
        for _ in 0..60 {
            changed.extend(sixtieths.update(1.0 / 60.0));
        }
        assert_eq!(changed, [0, 2]);
        assert_eq!(sixtieths.frame(0), Some(1));
        // Frames 2, then 0 within one update: still once each.
        assert_eq!(whole.update(4.0 * TICK), [0, 2]);
    }
}
