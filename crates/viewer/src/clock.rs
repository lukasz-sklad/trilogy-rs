//! The game's clock: 30 ticks a second. Lights and animated textures run a whole tick at a time.

/// The game's ticks a second.
pub const TICKS: f32 = 30.0;
/// Within this of a whole tick counts as one: in `f32` a second given in 30 or 60 parts adds up to a hair under 30
/// ticks.
const SLACK: f32 = 1e-3;

/// Counts the whole ticks in the time it is given, keeping the part of a tick left over for the next time.
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    /// Ticks begun and not yet run.
    carry: f32,
}

impl Clock {
    /// The ticks that `seconds` completes. No more than a second's worth at once: after a long pause nothing need
    /// catch up.
    pub fn run(&mut self, seconds: f32) -> u32 {
        if seconds.is_nan() {
            return 0;
        }
        self.carry += seconds.clamp(0.0, 1.0) * TICKS;
        let whole = (self.carry + SLACK).floor();
        self.carry = (self.carry - whole).max(0.0);
        whole as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(parts: usize, seconds: f32) -> u32 {
        let mut clock = Clock::default();
        (0..parts).map(|_| clock.run(seconds)).sum()
    }

    #[test]
    fn a_second_is_thirty_ticks_however_it_is_given() {
        assert_eq!(total(1, 1.0), 30);
        assert_eq!(total(30, 1.0 / 30.0), 30);
        assert_eq!(total(60, 1.0 / 60.0), 30);
        assert_eq!(total(144, 1.0 / 144.0), 30);
        // Ten seconds in frames of a 60th.
        assert_eq!(total(600, 1.0 / 60.0), 300);
    }

    #[test]
    fn keeps_parts_of_a_tick_and_no_more_than_a_second() {
        let mut clock = Clock::default();
        assert_eq!(clock.run(0.6 / TICKS), 0);
        assert_eq!(clock.run(0.6 / TICKS), 1);
        assert_eq!(Clock::default().run(5.0), 30);
        assert_eq!(Clock::default().run(-1.0), 0);
        assert_eq!(Clock::default().run(f32::NAN), 0);
    }
}
