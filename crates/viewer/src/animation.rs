//! Animated textures: each slot runs a script of frames (texture numbers) and timings, at the game's 30 ticks a
//! second. A slot whose switches are not all pressed shows its first frame and waits.

use trilogy_formats::level::{self, Step};

/// One game tick, in seconds.
const TICK: f32 = 1.0 / 30.0;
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
    running: bool,
    frame: Option<u16>,
}

#[derive(Debug, Clone, Default)]
pub struct Animations {
    slots: Vec<Slot>,
    scripts: Vec<Vec<Step>>,
    random: u32,
    carry: f32,
}

impl Animations {
    pub fn new(level: &level::Animations) -> Self {
        let mut animations = Self {
            slots: Vec::new(),
            scripts: level.scripts.clone(),
            random: 0x9e37_79b9,
            carry: 0.0,
        };
        for slot in &level.slots {
            animations.slots.push(Slot {
                script: slot
                    .script
                    .map(usize::from)
                    .filter(|&s| s < level.scripts.len()),
                at: 0,
                left: 1,
                ticks: 1,
                running: slot.progress >= slot.required,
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

    /// The frame slot `slot` shows, if it has one.
    pub fn frame(&self, slot: usize) -> Option<u16> {
        self.slots.get(slot)?.frame
    }

    /// Every frame a script can show.
    pub fn frames(&self) -> impl Iterator<Item = u16> + '_ {
        self.scripts.iter().flatten().filter_map(|step| match step {
            Step::Frame(frame) => Some(*frame),
            _ => None,
        })
    }

    /// Runs the slots on by `seconds`, a tick at a time. Returns the slots whose frame changed.
    pub fn update(&mut self, seconds: f32) -> Vec<usize> {
        self.carry += seconds.clamp(0.0, 1.0);
        let mut changed = Vec::new();
        while self.carry >= TICK {
            self.carry -= TICK;
            for i in 0..self.slots.len() {
                let slot = &mut self.slots[i];
                if slot.script.is_none() || !slot.running {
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
                if self.slots[i].frame != was && !changed.contains(&i) {
                    changed.push(i);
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
        let mut animations = Animations::new(&level);
        assert_eq!(animations.frame(0), Some(7));
        let mut seen = Vec::new();
        for _ in 0..10 {
            animations.update(TICK);
            seen.push(animations.frame(0).unwrap());
        }
        assert_eq!(seen, [8, 8, 8, 8, 7, 7, 7, 7, 8, 8]);
        assert_eq!(animations.frames().collect::<Vec<_>>(), [7, 8]);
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
        let mut animations = Animations::new(&level);
        assert_eq!(animations.frame(0), Some(3));
        assert_eq!(animations.frame(1), Some(5));
        assert_eq!((animations.frame(2), animations.frame(3)), (None, None));
        assert!(animations.update(3.0).is_empty());
        assert_eq!(animations.frame(0), Some(3));
        assert_eq!(animations.frame(1), Some(5));
    }

    #[test]
    fn a_script_of_commands_alone_does_not_hang() {
        let level = level::Animations {
            slots: vec![slot(0, 0)],
            scripts: vec![vec![Step::Ticks(1), Step::Restart]],
        };
        let mut animations = Animations::new(&level);
        assert_eq!(animations.frame(0), None);
        animations.update(1.0);
    }
}
