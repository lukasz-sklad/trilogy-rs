//! Switches on walls: map objects the player turns on (an action's command does it, [`crate::logic`]). Each is
//! drawn as one of four models: two while it waits (its red lights blink), two once pressed (they blink for a
//! moment, then stay lit). All four are in the scene; those not shown have their corners drawn together at one
//! point.

use std::ops::Range;

use crate::clock::Clock;
use crate::scene::Vertex;

/// Ticks between the blinks of a waiting switch's lights.
const WAITING_BLINK: u32 = 17;
/// Ticks a pressed switch blinks for, and between its blinks.
const PRESSED_FOR: u32 = 32;
const PRESSED_BLINK: u32 = 4;

/// The four looks of a switch, by the model each is drawn with.
pub const LOOKS: usize = 4;

#[derive(Debug, Clone)]
pub struct Panel {
    /// Its number among the map's objects: commands name it so.
    pub object: usize,
    pub kind: u8,
    /// Where it stands: (x, its floor, z).
    pub at: [f32; 3],
    /// Which way its front faces: a unit vector (x, z). `None` for one used from any side (a pod).
    pub front: Option<[f32; 2]>,
    on: bool,
    /// Whether it was turned on once, its action done (it counts so for the mission, [`crate::campaign`]).
    pub counted: bool,
    /// The tick it was last pressed.
    pressed: Option<u32>,
    /// The vertices of each look, together `vertices`, and where they go when it is shown.
    looks: [Range<usize>; LOOKS],
    positions: Vec<[f32; 3]>,
    pub vertices: Range<usize>,
    shown: Option<usize>,
}

impl Panel {
    /// A switch, its looks' vertices in the scene (one after another, together `vertices`).
    pub fn new(
        object: usize,
        kind: u8,
        at: [f32; 3],
        front: Option<[f32; 2]>,
        looks: [Range<usize>; LOOKS],
        vertices: &[Vertex],
    ) -> Self {
        let all = looks[0].start..looks[LOOKS - 1].end;
        Self {
            object,
            kind,
            at,
            front,
            on: false,
            counted: false,
            pressed: None,
            positions: vertices[all.clone()].iter().map(|v| v.position).collect(),
            looks,
            vertices: all,
            shown: None,
        }
    }

    pub fn on(&self) -> bool {
        self.on
    }

    /// Whether it takes a battery to turn on.
    pub fn takes_a_battery(&self) -> bool {
        matches!(self.kind, 22 | 26)
    }

    /// Turns it on, or (`false`) back off, ready to be pressed again.
    pub fn set(&mut self, on: bool) {
        self.on = on;
    }

    /// The look it has at tick `tick`.
    fn look(&self, tick: u32) -> usize {
        let since = self.pressed.map(|pressed| tick.wrapping_sub(pressed));
        match since {
            Some(since) if since < PRESSED_FOR => {
                if (since / PRESSED_BLINK) & 1 != 0 {
                    3
                } else {
                    2
                }
            }
            _ if self.on => 3,
            _ => ((tick / WAITING_BLINK) & 1) as usize,
        }
    }

    /// Puts the vertices of the look it has at `tick` where they go, those of the others together at one point.
    /// Returns whether they changed.
    fn show(&mut self, tick: u32, vertices: &mut [Vertex]) -> bool {
        let look = self.look(tick);
        if self.shown == Some(look) {
            return false;
        }
        self.shown = Some(look);
        let first = self.vertices.start;
        let hidden = self.positions.first().copied().unwrap_or_default();
        for (i, range) in self.looks.iter().enumerate() {
            for at in range.clone() {
                vertices[at].position = if i == look {
                    self.positions[at - first]
                } else {
                    hidden
                };
            }
        }
        true
    }
}

/// The level's switches, and the game's clock that makes their lights blink.
#[derive(Debug, Clone, Default)]
pub struct Panels {
    pub panels: Vec<Panel>,
    clock: Clock,
    tick: u32,
}

impl Panels {
    pub fn new(panels: Vec<Panel>, vertices: &mut [Vertex]) -> Self {
        let mut panels = Self {
            panels,
            ..Self::default()
        };
        for panel in &mut panels.panels {
            panel.show(0, vertices);
        }
        panels
    }

    /// The switch that is map object `object`.
    pub fn object(&mut self, object: usize) -> Option<&mut Panel> {
        self.panels.iter_mut().find(|panel| panel.object == object)
    }

    /// Says that switch `object` was pressed just now: its lights blink.
    pub fn pressed(&mut self, object: usize) {
        let tick = self.tick;
        if let Some(panel) = self.object(object) {
            panel.pressed = Some(tick);
            panel.counted = true;
        }
    }

    /// Runs them on by `seconds`, putting their vertices where their looks are. Returns the vertices that changed.
    pub fn update(&mut self, seconds: f32, vertices: &mut [Vertex]) -> Vec<Range<usize>> {
        self.tick = self.tick.wrapping_add(self.clock.run(seconds));
        let tick = self.tick;
        self.panels
            .iter_mut()
            .filter_map(|panel| panel.show(tick, vertices).then(|| panel.vertices.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(x: f32) -> Vertex {
        Vertex {
            position: [x, 0.0, 0.0],
            uv: [0.0; 2],
            layer: 0,
            light: 0,
        }
    }

    /// A switch with one vertex a look, at x 1 to 4.
    fn setting() -> (Panels, Vec<Vertex>) {
        let mut vertices: Vec<Vertex> = (1..=4).map(|x| vertex(x as f32)).collect();
        let panel = Panel::new(
            7,
            24,
            [0.0; 3],
            Some([0.0, 1.0]),
            [0..1, 1..2, 2..3, 3..4],
            &vertices,
        );
        (Panels::new(vec![panel], &mut vertices), vertices)
    }

    /// Which look is shown: the one vertex not at the first's place, or the first.
    fn shown(vertices: &[Vertex]) -> usize {
        (1..4)
            .find(|&i| vertices[i].position[0] == (i + 1) as f32)
            .unwrap_or(0)
    }

    const TICK: f32 = 1.0 / 30.0;

    #[test]
    fn a_waiting_switch_blinks_and_a_pressed_one_blinks_then_stays_lit() {
        let (mut panels, mut vertices) = setting();
        assert_eq!(shown(&vertices), 0);
        let mut seen = Vec::new();
        for _ in 0..40 {
            if !panels.update(TICK, &mut vertices).is_empty() {
                seen.push(shown(&vertices));
            }
        }
        assert_eq!(seen, [1, 0]);
        panels.object(7).unwrap().set(true);
        assert!(!panels.object(7).unwrap().counted);
        panels.pressed(7);
        assert!(panels.object(7).unwrap().counted);
        assert!(panels.object(3).is_none());
        let mut seen = Vec::new();
        for _ in 0..60 {
            panels.update(TICK, &mut vertices);
            seen.push(shown(&vertices));
        }
        assert_eq!(seen[0], 2);
        assert!(seen[..30].contains(&3) && seen[..30].contains(&2));
        assert!(seen[32..].iter().all(|&look| look == 3));
        // Back off, it blinks red again.
        panels.object(7).unwrap().set(false);
        let looks: Vec<usize> = (0..40)
            .map(|_| {
                panels.update(TICK, &mut vertices);
                shown(&vertices)
            })
            .collect();
        assert!(looks.contains(&0) && looks.contains(&1));
    }
}
