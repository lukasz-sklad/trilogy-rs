//! Gamepads, on the desktop and in the browser: the left stick moves, the right one looks around, and the buttons do
//! what the keys do. Any number of pads may be connected; they all count.
//!
//! A: open a door, send a lift (flying: up); B: down when flying; Y: fly or walk; LB / RB: the level before or the
//! next; left trigger or the left stick pressed: faster; Back / Select: back to the start; Start: full screen. The
//! D-pad works as the arrow keys: up and down move, left and right turn (as a Steam controller's D-pad does where it
//! types arrows, without Steam).

use gilrs::{Axis, Button, EventType, Gilrs};

use crate::app::note;

/// How far a stick may lean and still count as at rest (worn sticks do not come back to the centre).
const DEAD_ZONE: f32 = 0.18;

/// What a button does once, when it is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Open the door, send the lift within reach (walking only).
    Use,
    ToggleFlying,
    NextLevel,
    PreviousLevel,
    /// Back to the level's start.
    Reset,
    Fullscreen,
}

/// What the gamepads ask for in one frame.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PadInput {
    /// Moving: x to the right, y forward; at most 1 long.
    pub moving: [f32; 2],
    /// Turning: x to the right, y up; each from -1 to 1.
    pub looking: [f32; 2],
    /// Moving faster.
    pub fast: bool,
    /// Flying up and down.
    pub up: bool,
    pub down: bool,
    /// The D-pad, as the arrow keys: forward, back, turning left and right.
    pub forward: bool,
    pub back: bool,
    pub turn_left: bool,
    pub turn_right: bool,
    /// The buttons pressed since the last frame, in order.
    pub actions: Vec<Action>,
}

/// The connected gamepads (none where they cannot be read).
pub struct Pads {
    gilrs: Option<Gilrs>,
}

impl Pads {
    pub fn new() -> Self {
        match Gilrs::new() {
            Ok(gilrs) => {
                let mut found = false;
                for (_, pad) in gilrs.gamepads() {
                    note(&format!("gamepad: {}", pad.name()));
                    found = true;
                }
                if !found {
                    // Steam's own controllers are gamepads only through Steam Input (an emulated Xbox pad);
                    // without Steam they are a keyboard and a mouse.
                    note(
                        "no gamepad yet (a Steam Controller is one only when the viewer is started from Steam)",
                    );
                }
                Self { gilrs: Some(gilrs) }
            }
            Err(error) => {
                note(&format!("gamepads cannot be read here: {error}"));
                Self { gilrs: None }
            }
        }
    }

    /// Reads what the gamepads ask for now (and what they were pressed for since the last call).
    pub fn poll(&mut self) -> PadInput {
        let mut input = PadInput::default();
        let Some(gilrs) = &mut self.gilrs else {
            return input;
        };
        while let Some(event) = gilrs.next_event() {
            match event.event {
                EventType::ButtonPressed(button, _) => input.actions.extend(action(button)),
                EventType::Connected => {
                    note(&format!("gamepad: {}", gilrs.gamepad(event.id).name()));
                }
                EventType::Disconnected => note("a gamepad was disconnected"),
                _ => {}
            }
        }
        let mut moving = [0.0; 2];
        let mut looking = [0.0; 2];
        for (_, pad) in gilrs.gamepads() {
            let left = dead_zone([pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY)]);
            let right = finer(dead_zone([
                pad.value(Axis::RightStickX),
                pad.value(Axis::RightStickY),
            ]));
            for i in 0..2 {
                moving[i] += left[i];
                looking[i] += right[i];
            }
            input.fast |= pad.is_pressed(Button::LeftTrigger2) || pad.is_pressed(Button::LeftThumb);
            input.up |= pad.is_pressed(Button::South);
            input.down |= pad.is_pressed(Button::East);
            input.forward |= pad.is_pressed(Button::DPadUp);
            input.back |= pad.is_pressed(Button::DPadDown);
            input.turn_left |= pad.is_pressed(Button::DPadLeft);
            input.turn_right |= pad.is_pressed(Button::DPadRight);
        }
        input.moving = at_most_one(moving);
        input.looking = looking.map(|v| v.clamp(-1.0, 1.0));
        input
    }
}

/// What pressing `button` does, if anything.
pub fn action(button: Button) -> Option<Action> {
    match button {
        Button::South => Some(Action::Use),
        Button::North => Some(Action::ToggleFlying),
        Button::RightTrigger => Some(Action::NextLevel),
        Button::LeftTrigger => Some(Action::PreviousLevel),
        Button::Select => Some(Action::Reset),
        Button::Start => Some(Action::Fullscreen),
        _ => None,
    }
}

/// A stick's lean with the dead zone taken out: nothing inside it, then from 0 at its edge to 1 at full tilt, in the
/// same direction. Round, so that a diagonal is no faster or slower than straight on.
pub fn dead_zone([x, y]: [f32; 2]) -> [f32; 2] {
    let length = x.hypot(y);
    // Also a stick that reads nothing (NaN).
    if length.is_nan() || length <= DEAD_ZONE {
        return [0.0; 2];
    }
    let scaled = ((length - DEAD_ZONE) / (1.0 - DEAD_ZONE)).min(1.0);
    [x / length * scaled, y / length * scaled]
}

/// Slow near the centre, fast at full tilt (the lean squared): aiming finely and turning around quickly, both.
fn finer([x, y]: [f32; 2]) -> [f32; 2] {
    let length = x.hypot(y);
    [x * length, y * length]
}

/// `v` shortened to length 1 if longer (two pads pushed together are not faster than one).
fn at_most_one([x, y]: [f32; 2]) -> [f32; 2] {
    let length = x.hypot(y);
    if length > 1.0 {
        [x / length, y / length]
    } else {
        [x, y]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn length([x, y]: [f32; 2]) -> f32 {
        x.hypot(y)
    }

    #[test]
    fn a_stick_at_rest_or_reading_nothing_does_nothing() {
        assert_eq!(dead_zone([0.0, 0.0]), [0.0, 0.0]);
        assert_eq!(dead_zone([0.1, -0.1]), [0.0, 0.0]);
        assert_eq!(dead_zone([f32::NAN, 0.5]), [0.0, 0.0]);
    }

    #[test]
    fn the_dead_zone_is_round_and_full_tilt_is_one() {
        // Straight on and diagonally, full tilt is a lean of 1, however far past the edge the stick reports.
        assert!((length(dead_zone([1.0, 0.0])) - 1.0).abs() < 1e-6);
        assert!((length(dead_zone([0.9, 0.9])) - 1.0).abs() < 1e-6);
        // Just past the edge is almost nothing, in the stick's direction.
        let [x, y] = dead_zone([0.0, -(DEAD_ZONE + 0.01)]);
        assert_eq!(x, 0.0);
        assert!(y < 0.0 && y > -0.05);
        // Halfway between the edge and full tilt is half.
        let half = DEAD_ZONE + (1.0 - DEAD_ZONE) / 2.0;
        let [x, y] = dead_zone([half * 0.6, half * 0.8]);
        assert!((x.hypot(y) - 0.5).abs() < 1e-5);
        assert!((x / y - 0.75).abs() < 1e-5);
    }

    #[test]
    fn looking_is_finer_near_the_centre() {
        assert_eq!(finer([1.0, 0.0]), [1.0, 0.0]);
        let [x, y] = finer([0.3, -0.4]);
        assert!((x - 0.15).abs() < 1e-6 && (y + 0.2).abs() < 1e-6);
    }

    #[test]
    fn two_pads_are_not_faster_than_one() {
        assert_eq!(at_most_one([0.3, 0.4]), [0.3, 0.4]);
        let [x, y] = at_most_one([1.2, 1.6]);
        assert!((x - 0.6).abs() < 1e-6 && (y - 0.8).abs() < 1e-6);
    }

    #[test]
    fn buttons_do_what_the_keys_do() {
        assert_eq!(action(Button::South), Some(Action::Use));
        assert_eq!(action(Button::North), Some(Action::ToggleFlying));
        assert_eq!(action(Button::RightTrigger), Some(Action::NextLevel));
        assert_eq!(action(Button::LeftTrigger), Some(Action::PreviousLevel));
        assert_eq!(action(Button::Select), Some(Action::Reset));
        assert_eq!(action(Button::Start), Some(Action::Fullscreen));
        // Held, not pressed once: B (down), the triggers (faster), the D-pad; and the Guide button belongs to Steam.
        assert_eq!(action(Button::East), None);
        assert_eq!(action(Button::LeftTrigger2), None);
        assert_eq!(action(Button::DPadUp), None);
        assert_eq!(action(Button::Mode), None);
    }
}
