//! What happens in a level, as its actions say ([`trilogy_formats::level::Action`]): walking into a cell runs the
//! action it names, and using a switch or a door runs the action that turns it on or opens it. An action runs its
//! chain of commands: switch presses for doors, lifts, lights and animated textures, switches turned on (some take
//! a battery), pickups brought out, the level's exit. A command that cannot be done (a door that needs another
//! switch first, a lift on its way) ends the chain there.

use std::collections::HashMap;
use std::fmt;

use trilogy_formats::level::{self, Command, Grid};

use crate::animation::Animations;
use crate::doors::{Door, Unlock};
use crate::enemies::Enemies;
use crate::inventory::{Inventory, kind};
use crate::lifts::Lift;
use crate::lighting::Lights;
use crate::panels::Panels;
use crate::pickups::Pickups;
use crate::vents::Vents;

/// Commands run at most in one go: a chain that goes round in a circle must end.
const MOST_COMMANDS: usize = 512;
/// How far from a switch the player can use it: from anywhere this near, or from ahead of it `REACH_AHEAD` near;
/// within `REACH_HEIGHT` of its floor.
const REACH_NEAR: f32 = 350.0;
const REACH_AHEAD: f32 = 1100.0;
const REACH_HEIGHT: f32 = 1024.0;
/// How nearly ahead of the player a switch has to be: the cosine of the angle.
const AHEAD: f32 = 0.55;
/// Steps along a line of sight, in world units.
const SIGHT_STEP: f32 = 96.0;

/// What the player is told (in the game's own words when there is a HUD to show them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// A door that needs a switch pressed first.
    Locked,
    /// A door that only a switch opens.
    UseItsSwitch,
    /// A lift on its way, waiting to go back, or that needs another switch first.
    LiftNotReady,
    /// A switch that is on already.
    AlreadyOn,
    /// A switch that nothing is linked to.
    NothingLinked,
    /// A switch that takes a battery, and the player has none.
    NeedsBattery,
    /// A door's lock had a switch press, and needs more.
    DoorPowered,
    /// A door's lock had the last press it needs: it opens.
    DoorOpened,
    /// Something the player picked up, by its kind.
    PickedUp(u8),
    /// A vent's valve closed: its steam or flames stop, and the mission counts it.
    VentClosed,
    /// The level's exit.
    Exit,
    /// A damaged chain of commands, or one the game's logic here does not know yet.
    Unknown,
}

impl Said {
    /// Whether it is said on the way through a chain, not as the reason it stopped.
    fn on_the_way(&self) -> bool {
        matches!(
            self,
            Said::DoorPowered | Said::DoorOpened | Said::PickedUp(_)
        )
    }
}

impl fmt::Display for Said {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        out.write_str(match self {
            Said::Locked => "locked: another switch first",
            Said::UseItsSwitch => "this door opens from a switch",
            Said::LiftNotReady => {
                "the lift is not ready: it is moving, or needs another switch first"
            }
            Said::AlreadyOn => "this switch is on already",
            Said::NothingLinked => "this switch is linked to nothing",
            Said::NeedsBattery => "this switch takes a battery",
            Said::DoorPowered => "a door's lock has a press, and needs more",
            Said::DoorOpened => "a door's lock has all it needs: it opens",
            Said::PickedUp(what) => return write!(out, "picked up {}", kind::name(*what)),
            Said::VentClosed => return write!(out, "a vent's valve closed: it stops blowing"),
            Said::Exit => "the level's exit",
            Said::Unknown => "this does something the game's logic here does not do yet",
        })
    }
}

/// What the commands change.
pub struct World<'a> {
    pub grid: &'a Grid,
    pub doors: &'a mut [Door],
    pub lifts: &'a mut [Lift],
    pub lights: &'a mut Lights,
    pub animations: &'a mut Animations,
    pub panels: &'a mut Panels,
    pub pickups: &'a mut Pickups,
    pub enemies: &'a mut Enemies,
    pub vents: &'a mut Vents,
    pub inventory: &'a mut Inventory,
}

/// How a chain of commands is run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    /// The player used something (else they walked into a cell).
    used: bool,
    /// They are still in the cell whose action ran last: what it does is not done again.
    again: bool,
    /// A battery switch on already is used again: turning it on counts as done.
    on_again: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Logic {
    actions: Vec<level::Action>,
    commands: Vec<Command>,
    /// The action of the cell the player walked into last, if it ran.
    walked: u8,
    /// The switches the last chain turned on.
    switched: Vec<usize>,
    /// What the last chain said, in order.
    said: Vec<Said>,
    /// Whether battery switches take a battery: not in a level with none to pick up (those of the ninth section
    /// have such switches and no battery).
    batteries: bool,
}

impl Logic {
    /// The level's actions and commands; `batteries`: whether its battery switches take a battery.
    pub fn new(actions: Vec<level::Action>, commands: Vec<Command>, batteries: bool) -> Self {
        Self {
            actions,
            commands,
            batteries,
            ..Self::default()
        }
    }

    /// Maximum `Command::ENEMY` positive spawn counts that reachable level triggers can deliver to each
    /// enemy record index.
    pub fn enemy_spawn_supply(
        &self,
        grid: &Grid,
        panels: &Panels,
        doors: &[Door],
        pickups: &Pickups,
    ) -> HashMap<usize, u8> {
        self.command_supply(grid, panels, doors, pickups, |c| {
            let delta = c.delta as i8;
            (c.op == Command::ENEMY && delta > 0).then_some((usize::from(c.target), c.delta))
        })
    }

    /// Maximum negative `Command::ENEMY` shut counts that reachable level triggers can deliver to each
    /// vent record index.
    pub fn vent_shut_supply(
        &self,
        grid: &Grid,
        panels: &Panels,
        doors: &[Door],
        pickups: &Pickups,
    ) -> HashMap<usize, u8> {
        self.command_supply(grid, panels, doors, pickups, |c| {
            let delta = c.delta as i8;
            (c.op == Command::ENEMY && delta < 0)
                .then(|| (usize::from(c.target), (-i16::from(delta)) as u8))
        })
    }

    /// Maximum `Command::PICKUP` counts that reachable level triggers can deliver to each pickup index.
    pub fn pickup_spawn_supply(
        &self,
        grid: &Grid,
        panels: &Panels,
        doors: &[Door],
        pickups: &Pickups,
    ) -> HashMap<usize, u8> {
        self.command_supply(grid, panels, doors, pickups, |c| {
            (c.op == Command::PICKUP && c.delta > 0).then_some((usize::from(c.target), c.delta))
        })
    }

    fn command_supply(
        &self,
        grid: &Grid,
        panels: &Panels,
        doors: &[Door],
        pickups: &Pickups,
        mut amount: impl FnMut(&Command) -> Option<(usize, u8)>,
    ) -> HashMap<usize, u8> {
        let mut reachable = vec![false; self.actions.len()];
        let mut reusable = vec![false; self.actions.len()];
        for cell in &grid.cells {
            let action = usize::from(cell.action());
            if action > 0 && action < reachable.len() {
                reachable[action] = true;
            }
        }
        for panel in &panels.panels {
            if let Some(action) = self.switch_action(panel.object)
                && action < reachable.len()
            {
                reachable[action] = true;
                if panel.takes_a_battery() {
                    reusable[action] = true;
                }
            }
        }
        for door in doors {
            if let Some(action) = (1..self.actions.len()).find(|&a| {
                self.has(a, Command::OPEN_DOOR, Some(door.number))
                    && !self.has(a, Command::SWITCH, None)
            }) {
                reachable[action] = true;
            }
        }

        let command_can_refuse = |c: &Command| match c.op {
            Command::NOTHING
            | Command::LIGHT
            | Command::ANIMATION
            | Command::EXIT
            | Command::ENEMY => false,
            Command::UNLOCK_DOOR => doors
                .iter()
                .find(|d| d.number == usize::from(c.target))
                .is_none_or(Door::sealed),
            Command::PICKUP => usize::from(c.target) >= pickups.items.len(),
            _ => true,
        };

        let mut supply: HashMap<usize, u8> = HashMap::new();
        for (idx, action) in self.actions.iter().enumerate().skip(1) {
            if !reachable[idx]
                || action.runs == 0
                || action.by & (level::BY_PLAYER | level::BY_SHOT) == 0
            {
                continue;
            }
            let mut seen = [false; 256];
            let mut at = action.first;
            let mut chain = Vec::new();
            let clean_end = loop {
                if at == 255 {
                    break true;
                }
                if seen[usize::from(at)] {
                    break false;
                }
                seen[usize::from(at)] = true;
                let Some(&command) = self.commands.get(usize::from(at)) else {
                    break false;
                };
                chain.push(command);
                at = command.next;
            };
            // An action that cannot be run by using something runs with `used` unset: a switch (or opening a
            // door) in its chain always refuses there, and nothing after it ever runs.
            let usable = action.by & level::BY_PLAYER != 0;
            let always_refuses =
                |c: &Command| !usable && matches!(c.op, Command::SWITCH | Command::OPEN_DOOR);
            for (pos, command) in chain.iter().enumerate() {
                if always_refuses(command) {
                    break;
                }
                if let Some((target, delta)) = amount(command) {
                    let later_can_refuse = !clean_end
                        || chain[pos + 1..]
                            .iter()
                            .any(|c| command_can_refuse(c) || always_refuses(c));
                    let add = if action.runs == 255 || reusable[idx] || later_can_refuse {
                        u8::MAX
                    } else {
                        action.runs.saturating_mul(delta)
                    };
                    supply
                        .entry(target)
                        .and_modify(|v| *v = v.saturating_add(add))
                        .or_insert(add);
                }
            }
        }
        supply
    }

    /// The player is in a cell whose action is `action` (0: none). It runs as they walk in; while they stay, what
    /// it does is not done again. Returns what they are told.
    pub fn walk_into(&mut self, action: u8, world: &mut World) -> Vec<Said> {
        if action == 0 {
            self.walked = 0;
            return Vec::new();
        }
        let run = Run {
            used: false,
            again: action == self.walked,
            on_again: false,
        };
        self.said.clear();
        if self.run(action, level::BY_PLAYER, run, world) {
            self.walked = action;
        }
        std::mem::take(&mut self.said)
    }

    /// A shot entered a cell whose action is `action` (0: none). It runs if shots may trigger it.
    pub fn shot_into(&mut self, action: u8, world: &mut World) -> Vec<Said> {
        if action == 0 {
            return Vec::new();
        }
        let run = Run {
            used: false,
            again: false,
            on_again: false,
        };
        self.said.clear();
        self.run(action, level::BY_SHOT, run, world);
        std::mem::take(&mut self.said)
    }

    /// The player, at `at` (x, z) with their feet at `feet`, looking along `ahead` (a unit vector, x and z), uses
    /// what is in front of them: a switch, else a door. Returns what they are told.
    pub fn use_ahead(
        &mut self,
        at: [f32; 2],
        feet: f32,
        ahead: [f32; 2],
        world: &mut World,
    ) -> Vec<Said> {
        self.said.clear();
        if let Some(object) = switch_ahead(at, feet, ahead, world) {
            self.use_switch(object, world);
            return std::mem::take(&mut self.said);
        }
        let door = world
            .doors
            .iter()
            .enumerate()
            .filter_map(|(i, door)| Some((i, door.reach(at, ahead)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);
        let Some(door) = door else {
            return Vec::new();
        };
        if world.doors[door].powered() {
            world.doors[door].open();
            return Vec::new();
        }
        let number = world.doors[door].number;
        // The action that opens it, not one a switch turns on with it.
        let Some(action) = (1..self.actions.len()).find(|&action| {
            self.has(action, Command::OPEN_DOOR, Some(number))
                && !self.has(action, Command::SWITCH, None)
        }) else {
            return vec![Said::UseItsSwitch];
        };
        // Refused with no reason given: locked.
        if !self.run_used(action, world) && self.said.iter().all(|said| said.on_the_way()) {
            self.said.push(Said::Locked);
        }
        std::mem::take(&mut self.said)
    }

    /// Uses switch `object` (what it says is in `said`).
    fn use_switch(&mut self, object: usize, world: &mut World) {
        let Some(panel) = world.panels.object(object) else {
            return;
        };
        let (on, battery) = (panel.on(), panel.takes_a_battery());
        let Some(action) = self.switch_action(object) else {
            self.said.push(Said::NothingLinked);
            return;
        };
        if on {
            // One on already does nothing more; but a battery switch runs its action again, with no other battery
            // (in the game it does not, and then a lift that comes back by itself can leave the player with no way
            // on).
            if !battery {
                return;
            }
            let Some(first) = self.actions.get(action).map(|a| a.first) else {
                return;
            };
            let run = Run {
                used: true,
                again: false,
                on_again: true,
            };
            self.switched.clear();
            let done = self.chain(first, run, world);
            self.settle(action, done, world);
            return;
        }
        self.run_used(action, world);
    }

    /// Runs action `action` as the player uses something ([`Logic::settle`] after).
    fn run_used(&mut self, action: usize, world: &mut World) -> bool {
        let run = Run {
            used: true,
            again: false,
            on_again: false,
        };
        let Ok(index) = u8::try_from(action) else {
            return false;
        };
        // Only the switches this action turns on: not those an earlier battery switch's run turned on, even when
        // this action is refused before its chain starts.
        self.switched.clear();
        let done = self.run(index, level::BY_PLAYER, run, world);
        self.settle(action, done, world);
        done
    }

    /// After action `action`'s chain ran as the player used something (`done`: to its end), the switches it turned
    /// on are pressed; one goes back off if the chain could not be done (to be used again, its battery given back),
    /// and so does one of the kind whose action runs every time (it sends a lift back and forth).
    fn settle(&mut self, action: usize, done: bool, world: &mut World) {
        let every_time = self.actions.get(action).is_some_and(|a| a.runs == 255);
        for object in std::mem::take(&mut self.switched) {
            if let Some(panel) = world.panels.object(object) {
                if !done || (every_time && panel.kind == 24) {
                    panel.set(false);
                }
                if !done && self.batteries && panel.takes_a_battery() {
                    world.inventory.batteries = world.inventory.batteries.saturating_add(1);
                }
                if done {
                    world.panels.pressed(object);
                }
            }
        }
    }

    /// Runs action `action`, if `who` (`BY_PLAYER` or `BY_SHOT`) may run it and it has runs left. Returns whether
    /// it was done.
    fn run(&mut self, action: u8, who: u8, run: Run, world: &mut World) -> bool {
        let index = usize::from(action);
        let Some(record) = self.actions.get(index).copied() else {
            return false;
        };
        if index == 0 || record.runs == 0 || record.by & who == 0 {
            return false;
        }
        let done = self.chain(record.first, run, world);
        if done && record.runs != 255 {
            self.actions[index].runs -= 1;
        }
        done
    }

    /// Runs the chain of commands from `first`. Returns whether something was done and nothing refused.
    fn chain(&mut self, first: u8, run: Run, world: &mut World) -> bool {
        self.switched.clear();
        let mut at = first;
        let mut done = false;
        for _ in 0..MOST_COMMANDS {
            if at == 255 {
                return done;
            }
            let Some(&command) = self.commands.get(usize::from(at)) else {
                self.said.push(Said::Unknown);
                return false;
            };
            if !self.command(command, run, world) {
                return false;
            }
            done |= command.op != Command::NOTHING;
            at = command.next;
        }
        self.said.push(Said::Unknown);
        false
    }

    /// Does one command. Returns whether it was done.
    fn command(&mut self, command: Command, run: Run, world: &mut World) -> bool {
        let target = usize::from(command.target);
        match command.op {
            Command::LIGHT => {
                if run.again {
                    return false;
                }
                world.lights.switch(target, command.delta);
            }
            Command::UNLOCK_DOOR | Command::OPEN_DOOR => {
                let open = command.op == Command::OPEN_DOOR;
                let Some(door) = world.doors.iter_mut().find(|door| door.number == target) else {
                    return false;
                };
                if (open && !run.used) || (!open && run.again) {
                    return false;
                }
                // Unlocked already (by another switch, or from its other side): done, the chain goes on.
                if door.unlocked() {
                    if open {
                        door.open();
                    }
                    return true;
                }
                match door.unlock(command.delta, open) {
                    Unlock::Refused => {
                        self.said.push(Said::Locked);
                        return false;
                    }
                    Unlock::Pressed => self.said.push(Said::DoorPowered),
                    Unlock::Opened => self.said.push(Said::DoorOpened),
                }
            }
            Command::PICKUP => {
                if run.again || !world.pickups.count(target, command.delta) {
                    return false;
                }
            }
            Command::ENEMY => {
                if run.again {
                    return false;
                }
                match world.vents.count(target, command.delta as i8) {
                    None => {
                        let _ = world.enemies.count(target, command.delta, world.grid);
                    }
                    Some((_, true)) => self.said.push(Said::VentClosed),
                    Some(_) => {}
                }
            }
            Command::SWITCH => {
                if !run.used {
                    return false;
                }
                let Some(panel) = world.panels.object(target) else {
                    // A switch not drawn (a kind not known): turning it on is done.
                    return true;
                };
                if panel.on() {
                    if run.on_again {
                        return true;
                    }
                    self.said.push(Said::AlreadyOn);
                    return false;
                }
                if self.batteries && panel.takes_a_battery() {
                    if world.inventory.batteries == 0 {
                        self.said.push(Said::NeedsBattery);
                        return false;
                    }
                    world.inventory.batteries -= 1;
                }
                panel.set(true);
                self.switched.push(target);
            }
            Command::LAST_LIFT_PRESS | Command::LIFT => {
                let Some(lift) = world.lifts.iter_mut().find(|lift| lift.number == target) else {
                    return false;
                };
                if run.again {
                    return false;
                }
                if !lift.switch(command.delta, command.op == Command::LAST_LIFT_PRESS) {
                    self.said.push(Said::LiftNotReady);
                    return false;
                }
            }
            Command::EXIT => self.said.push(Said::Exit),
            Command::ANIMATION => {
                if run.again {
                    return false;
                }
                world.animations.switch(target, command.delta);
            }
            Command::NOTHING => {}
            _ => {
                self.said.push(Said::Unknown);
                return false;
            }
        }
        true
    }

    /// Whether action `action`'s chain has a command `op` (for `target`, or any).
    fn has(&self, action: usize, op: u8, target: Option<usize>) -> bool {
        let Some(record) = self.actions.get(action) else {
            return false;
        };
        let mut seen = [false; 256];
        let mut at = record.first;
        while at != 255 && !seen[usize::from(at)] {
            seen[usize::from(at)] = true;
            let Some(command) = self.commands.get(usize::from(at)) else {
                return false;
            };
            if command.op == op && target.is_none_or(|t| usize::from(command.target) == t) {
                return true;
            }
            at = command.next;
        }
        false
    }

    /// The action that turns switch `object` on: first one the player runs that begins by it, then one the player
    /// runs that turns it on later in its chain, then any that begins by it, then any that turns it on.
    fn switch_action(&self, object: usize) -> Option<usize> {
        let begins = |action: usize| {
            self.commands
                .get(usize::from(self.actions[action].first))
                .is_some_and(|c| c.op == Command::SWITCH && usize::from(c.target) == object)
        };
        let player = |action: usize| self.actions[action].by & level::BY_PLAYER != 0;
        let actions = 1..self.actions.len();
        let has = |action: usize| self.has(action, Command::SWITCH, Some(object));
        actions
            .clone()
            .find(|&a| player(a) && begins(a))
            .or_else(|| actions.clone().find(|&a| player(a) && has(a)))
            .or_else(|| actions.clone().find(|&a| begins(a)))
            .or_else(|| actions.clone().find(|&a| has(a)))
    }
}

/// The switch the player, at `at` (x, z) with their feet at `feet` looking along `ahead`, can use: the nearest one
/// in reach whose front they are in front of, with nothing solid in between.
fn switch_ahead(at: [f32; 2], feet: f32, ahead: [f32; 2], world: &World) -> Option<usize> {
    world
        .panels
        .panels
        .iter()
        .filter_map(|panel| {
            let (dx, dz) = (panel.at[0] - at[0], panel.at[2] - at[1]);
            let distance = dx.hypot(dz);
            // Behind it: no.
            if let Some([fx, fz]) = panel.front
                && dx * fx + dz * fz > 0.0
            {
                return None;
            }
            let facing = (dx * ahead[0] + dz * ahead[1]) / distance.max(1.0);
            let reached = distance < REACH_AHEAD
                && (feet - panel.at[1]).abs() < REACH_HEIGHT
                && (distance < REACH_NEAR || facing > AHEAD)
                && in_sight(world.grid, at, [panel.at[0], panel.at[2]]);
            reached.then_some((panel.object, distance))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(object, _)| object)
}

/// Whether nothing solid is between `from` and `to` (x, z): the cells on the way, all but the last, are inside the
/// level, not walls, and have room between floor and ceiling.
fn in_sight(grid: &Grid, from: [f32; 2], to: [f32; 2]) -> bool {
    let (dx, dz) = (to[0] - from[0], to[1] - from[1]);
    let steps = (dx.hypot(dz) / SIGHT_STEP) as usize + 1;
    let last = grid.locate(to[0] as i32, to[1] as i32);
    (1..steps).all(|i| {
        let t = i as f32 / steps as f32;
        let (x, z) = ((from[0] + dx * t) as i32, (from[1] + dz * t) as i32);
        let Some(cell) = grid.locate(x, z) else {
            return false;
        };
        if Some(cell) == last {
            return true;
        }
        grid.cell(cell.0, cell.1).is_some_and(|cell| {
            cell.face().is_some() && !cell.solid() && cell.ceiling() > cell.floor()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::{LOOKS, Panel};
    use crate::pickups::Item;
    use trilogy_formats::level::{Cell, Light};

    /// A 12×12 grid of open cells, floor 64: the world spans -3072 to 3072 both ways.
    fn grid() -> Grid {
        let mut open = [0u8; 16];
        open[11] = 2;
        Grid {
            width: 12,
            depth: 12,
            cells: vec![Cell(open); 144],
        }
    }

    fn door(cell: (u8, u8), lock: u8) -> level::Door {
        level::Door {
            cell,
            flags: 0,
            hold: 0,
            lock,
            rotation: 2,
            model: 0,
        }
    }

    fn action(by: u8, first: u8, runs: u8) -> level::Action {
        level::Action { by, first, runs }
    }

    fn command(op: u8, delta: u8, target: u8, next: u8) -> Command {
        Command {
            op,
            next,
            delta,
            target,
        }
    }

    /// Where a switch stands, its front to +z: from (256, -1792) at cell (6, 2), one on the other side of the grid
    /// at (-2816, -1792), cell (0, 2).
    const SWITCH: [f32; 2] = [256.0, -1792.0];
    const IN_FRONT: [f32; 2] = [256.0, -1192.0];
    const BEHIND: [f32; 2] = [256.0, -2392.0];
    const NORTH: [f32; 2] = [0.0, -1.0];
    const SOUTH: [f32; 2] = [0.0, 1.0];
    const EAST: [f32; 2] = [1.0, 0.0];

    /// A level: door 0 (lock 2) at cell (2, 8), door 1 (lock 1) at (9, 8), door 2 (lock 1) at (5, 8), lift 0 at (9, 2), switch object 3 (kind
    /// 24) at cell (6, 2), battery switch object 5 at (0, 2) and battery switch object 6 (that no action turns on) at
    /// (11, 11), light 0 that waits for 2 presses. Its actions:
    ///
    /// 1. switch 3: turns it on, a press for door 0, sends the lift; once.
    /// 2. opening door 0 with its last press, every time.
    /// 3. a press for the light, every time (walked into).
    /// 4. a press for door 1, when shot.
    /// 5. the exit, twice.
    /// 6. a command not known.
    /// 7. a chain that goes round in a circle.
    /// 8. battery switch 5: turns it on and sends the lift.
    /// 9. opening door 2, then the exit.
    /// 10. a count towards pickup 0 (a battery that needs 2), every time (walked into).
    struct Level {
        grid: Grid,
        doors: Vec<Door>,
        lifts: Vec<Lift>,
        lights: Lights,
        animations: Animations,
        panels: Panels,
        pickups: Pickups,
        enemies: Enemies,
        vents: Vents,
        inventory: Inventory,
        logic: Logic,
    }

    impl Level {
        fn new() -> Self {
            let grid = grid();
            let doors = [door((2, 8), 2), door((9, 8), 1), door((5, 8), 1)]
                .iter()
                .enumerate()
                .map(|(number, record)| Door::new(number, record, &grid, 0..0, Vec::new()).unwrap())
                .collect();
            let lift = level::Lift {
                cell: (9, 2),
                size: (1, 1),
                rise: 40,
                flags: 0,
                returns: 0,
                hold: 0,
                switches: 1,
                pressed: 0,
                model: 0,
            };
            let lifts = vec![Lift::new(0, &lift, &grid, 0..0, Vec::new()).unwrap()];
            let mut light = Light([0; 28]);
            light.0[27] = 2;
            let vertices = Vec::new();
            let looks = || std::array::from_fn::<_, LOOKS, _>(|_| 0..0);
            let switches = vec![
                Panel::new(
                    3,
                    24,
                    [SWITCH[0], 64.0, SWITCH[1]],
                    Some(SOUTH),
                    looks(),
                    &vertices,
                ),
                Panel::new(
                    5,
                    26,
                    [-2816.0, 64.0, -1792.0],
                    Some(SOUTH),
                    looks(),
                    &vertices,
                ),
                Panel::new(
                    6,
                    22,
                    [2816.0, 64.0, 2816.0],
                    Some(SOUTH),
                    looks(),
                    &vertices,
                ),
            ];
            let actions = vec![
                action(0, 255, 0),
                action(1, 0, 1),
                action(1, 3, 255),
                action(1, 4, 255),
                action(2, 5, 255),
                action(1, 6, 2),
                action(1, 7, 255),
                action(1, 8, 255),
                action(1, 9, 1),
                action(1, 11, 255),
                action(1, 13, 255),
            ];
            let commands = vec![
                command(Command::SWITCH, 1, 3, 1),
                command(Command::UNLOCK_DOOR, 1, 0, 2),
                command(Command::LIFT, 1, 0, 255),
                command(Command::OPEN_DOOR, 1, 0, 255),
                command(Command::LIGHT, 1, 0, 255),
                command(Command::UNLOCK_DOOR, 1, 1, 255),
                command(Command::EXIT, 0, 0, 255),
                command(99, 0, 0, 255),
                command(Command::NOTHING, 0, 0, 8),
                command(Command::SWITCH, 1, 5, 10),
                command(Command::LIFT, 1, 0, 255),
                command(Command::OPEN_DOOR, 1, 2, 12),
                command(Command::EXIT, 0, 0, 255),
                command(Command::PICKUP, 1, 0, 255),
            ];
            let battery = Item::new(
                (kind::BATTERY, 1, 1),
                2,
                [256.0, 256.0],
                64.0,
                0..0,
                Vec::new(),
            );
            let mut enemy_bytes = [0u8; 20];
            enemy_bytes[0] = 2;
            enemy_bytes[1] = 1;
            enemy_bytes[2] = 1;
            enemy_bytes[5] = 1;
            enemy_bytes[8] = 1;
            let enemy_rec = level::Enemy {
                kind: 2,
                bytes: enemy_bytes,
            };
            let mut vertices = vertices;
            let enemies = Enemies::new(
                &[enemy_rec],
                &grid,
                Default::default(),
                &mut vertices,
                &mut Vec::new(),
            );
            let pickups = Pickups::new(vec![Some(battery)], 0..0, &grid, &mut []);
            Self {
                panels: Panels::new(switches, &mut vertices),
                grid,
                doors,
                lifts,
                lights: Lights::new(&[light]),
                animations: Animations::default(),
                pickups,
                enemies,
                vents: Vents::default(),
                inventory: Inventory {
                    batteries: 1,
                    ..Inventory::default()
                },
                logic: Logic::new(actions, commands, true),
            }
        }

        fn world(&mut self) -> (&mut Logic, World<'_>) {
            (
                &mut self.logic,
                World {
                    grid: &self.grid,
                    doors: &mut self.doors,
                    lifts: &mut self.lifts,
                    lights: &mut self.lights,
                    animations: &mut self.animations,
                    panels: &mut self.panels,
                    pickups: &mut self.pickups,
                    enemies: &mut self.enemies,
                    vents: &mut self.vents,
                    inventory: &mut self.inventory,
                },
            )
        }

        fn use_from(&mut self, at: [f32; 2], ahead: [f32; 2]) -> Vec<Said> {
            let (logic, mut world) = self.world();
            logic.use_ahead(at, 64.0, ahead, &mut world)
        }

        fn walk_into(&mut self, action: u8) -> Vec<Said> {
            let (logic, mut world) = self.world();
            logic.walk_into(action, &mut world)
        }

        fn switch_on(&mut self, object: usize) -> bool {
            self.panels.object(object).unwrap().on()
        }

        /// Lets the lifts run for `seconds`.
        fn wait(&mut self, seconds: f32) {
            for _ in 0..(seconds * 100.0) as usize {
                for lift in &mut self.lifts {
                    lift.update(0.01, &mut self.grid);
                }
            }
        }
    }

    /// Where the player stands to use door 0 (its middle at (-1792, 1536)), door 1 ((1792, 1536)) and door 2
    /// ((-256, 1536)).
    /// Nothing said.
    const NOTHING: [Said; 0] = [];

    const AT_DOOR_0: [f32; 2] = [-2492.0, 1536.0];
    const AT_DOOR_1: [f32; 2] = [1092.0, 1536.0];
    const AT_DOOR_2: [f32; 2] = [-956.0, 1536.0];

    #[test]
    fn a_door_says_it_is_locked_until_its_switch_and_then_opens() {
        let mut level = Level::new();
        assert_eq!(level.use_from(AT_DOOR_0, EAST), [Said::Locked]);
        assert!(!level.doors[0].unlocked());
        // The switch: on, a press for the door (which says so), the lift sent.
        assert_eq!(level.use_from(IN_FRONT, NORTH), [Said::DoorPowered]);
        assert!(level.switch_on(3));
        assert!(!level.doors[0].unlocked());
        assert!(!level.lifts[0].switch(1, false));
        // On already, it does nothing more.
        assert_eq!(level.use_from(IN_FRONT, NORTH), NOTHING);
        // The door has its last press from being used.
        assert_eq!(level.use_from(AT_DOOR_0, EAST), [Said::DoorOpened]);
        assert!(level.doors[0].unlocked() && !level.doors[0].powered());
        // One that no action opens says so.
        assert_eq!(level.use_from(AT_DOOR_1, EAST), [Said::UseItsSwitch]);
    }

    #[test]
    fn a_switch_is_used_from_its_front_in_reach_and_in_sight() {
        let mut level = Level::new();
        assert_eq!(level.use_from(BEHIND, SOUTH), NOTHING);
        assert_eq!(level.use_from([256.0, 0.0], NORTH), NOTHING);
        assert_eq!(level.use_from(IN_FRONT, SOUTH), NOTHING);
        assert!(!level.switch_on(3));
        // A wall between: not in sight.
        level.grid.cell_mut(6, 3).unwrap().0[10] = 1;
        assert_eq!(level.use_from([256.0, -892.0], NORTH), NOTHING);
        assert!(!level.switch_on(3));
        level.grid.cell_mut(6, 3).unwrap().0[10] = 0;
        assert_eq!(level.use_from([256.0, -892.0], NORTH), [Said::DoorPowered]);
        assert!(level.switch_on(3));
    }

    #[test]
    fn a_switch_whose_chain_cannot_be_done_goes_back_off() {
        let mut level = Level::new();
        assert!(level.lifts[0].switch(1, false));
        // The door's press is said as it is given, before the lift refuses.
        assert_eq!(
            level.use_from(IN_FRONT, NORTH),
            [Said::DoorPowered, Said::LiftNotReady]
        );
        assert!(!level.switch_on(3));
        // Once the lift has arrived, it can be used again: the press given before stays, this one is the door's
        // last.
        level.wait(3.0);
        assert_eq!(level.use_from(IN_FRONT, NORTH), [Said::DoorOpened]);
        assert!(level.switch_on(3));
    }

    #[test]
    fn a_battery_switch_takes_a_battery_and_on_already_runs_its_action_again() {
        let mut level = Level::new();
        let at = [-2816.0, -1192.0];
        level.inventory.batteries = 0;
        assert_eq!(level.use_from(at, NORTH), [Said::NeedsBattery]);
        assert!(!level.switch_on(5));
        level.inventory.batteries = 1;
        assert_eq!(level.use_from(at, NORTH), NOTHING);
        assert!(level.switch_on(5));
        assert_eq!(level.inventory.batteries, 0);
        assert!(!level.lifts[0].switch(1, false));
        level.wait(3.0);
        // Again, with no battery left.
        assert_eq!(level.use_from(at, NORTH), NOTHING);
        assert!(level.switch_on(5));
        assert!(!level.lifts[0].switch(1, false));
    }

    #[test]
    fn a_battery_switch_whose_chain_cannot_be_done_gives_its_battery_back() {
        let mut level = Level::new();
        // The lift on its way: the switch's action turns it on, then cannot send the lift.
        assert!(level.lifts[0].switch(1, false));
        let at = [-2816.0, -1192.0];
        assert_eq!(level.use_from(at, NORTH), [Said::LiftNotReady]);
        assert!(!level.switch_on(5));
        assert_eq!(level.inventory.batteries, 1);
    }

    #[test]
    fn a_battery_switch_used_again_gives_back_the_batteries_of_a_chain_not_done() {
        let mut level = Level::new();
        let at = [-2816.0, -1192.0];
        assert_eq!(level.use_from(at, NORTH), NOTHING);
        level.wait(3.0);
        // Its chain now turns battery switch 6 on before sending the lift, and the lift is on its way.
        level.logic.commands[10] = command(Command::SWITCH, 1, 6, 2);
        level.inventory.batteries = 1;
        assert!(level.lifts[0].switch(1, false));
        assert_eq!(level.use_from(at, NORTH), [Said::LiftNotReady]);
        assert!(level.switch_on(5) && !level.switch_on(6));
        assert_eq!(level.inventory.batteries, 1);
    }

    #[test]
    fn a_level_without_batteries_has_battery_switches_take_none() {
        let mut level = Level::new();
        level.logic.batteries = false;
        level.inventory.batteries = 0;
        assert_eq!(level.use_from([-2816.0, -1192.0], NORTH), NOTHING);
        assert!(level.switch_on(5));
        assert_eq!(level.inventory.batteries, 0);
    }

    #[test]
    fn counts_bring_a_pickup_out_and_walking_by_picks_it_up() {
        let mut level = Level::new();
        let lying = |level: &Level| level.pickups.items[0].as_ref().unwrap().lying();
        level.walk_into(10);
        assert!(!lying(&level));
        // Still in the cell: no second count.
        level.walk_into(10);
        assert!(!lying(&level));
        level.walk_into(0);
        level.walk_into(10);
        assert!(lying(&level));
        let floor = level.grid.floor_at(256, 256).unwrap() as f32;
        let taken = level.pickups.pick_up(
            [256.0, floor, 256.0],
            &level.grid,
            &mut level.inventory,
            &mut [],
        );
        assert_eq!(taken, [kind::BATTERY]);
        assert_eq!(level.inventory.batteries, 2);
    }

    #[test]
    fn walking_in_runs_a_cells_action_once_while_the_player_stays() {
        let mut level = Level::new();
        assert_eq!(level.walk_into(3), NOTHING);
        assert_eq!(level.lights.presses(0), Some(1));
        level.walk_into(3);
        assert_eq!(level.lights.presses(0), Some(1));
        level.walk_into(0);
        level.walk_into(3);
        assert_eq!(level.lights.presses(0), Some(2));
        // Shot only: walking in does nothing.
        level.walk_into(4);
        assert!(!level.doors[1].unlocked());
        // As many runs as it has.
        level.walk_into(0);
        assert_eq!(level.walk_into(5), [Said::Exit]);
        level.walk_into(0);
        assert_eq!(level.walk_into(5), [Said::Exit]);
        level.walk_into(0);
        assert_eq!(level.walk_into(5), NOTHING);
        // A switch is not turned on by walking in.
        level.walk_into(1);
        assert!(!level.switch_on(3));
    }

    #[test]
    fn a_door_opened_by_a_chain_says_what_the_chain_said() {
        let mut level = Level::new();
        assert_eq!(
            level.use_from(AT_DOOR_2, EAST),
            [Said::DoorOpened, Said::Exit]
        );
        assert!(level.doors[2].unlocked());
    }

    #[test]
    fn commands_name_doors_by_their_number_in_the_level() {
        let mut level = Level::new();
        // Door 0 left out (its cell outside the grid, say): the switch's press for it goes to no other door.
        level.doors.remove(0);
        assert_eq!(level.use_from(IN_FRONT, NORTH), NOTHING);
        assert!(!level.switch_on(3));
        assert!(!level.doors[0].unlocked() && !level.doors[1].unlocked());
    }

    #[test]
    fn pickup_and_vent_supply_cover_reachable_commands() {
        let mut level = Level::new();
        let next = level.logic.commands.len() as u8;
        // Cell action (runs = 1): PICKUP(target=0, delta=2) -> ENEMY(target=7, delta=-1).
        level.logic.actions.push(action(1, next, 1));
        level
            .logic
            .commands
            .push(command(Command::PICKUP, 2, 0, next + 1));
        level
            .logic
            .commands
            .push(command(Command::ENEMY, (-1i8) as u8, 7, 255));
        let action_id = (level.logic.actions.len() - 1) as u8;
        level.grid.cell_mut(3, 0).unwrap().0[15] = action_id;

        let p_supply = level.logic.pickup_spawn_supply(
            &level.grid,
            &level.panels,
            &level.doors,
            &level.pickups,
        );
        // Pickup 0 also has action 10 (unreferenced by grid, not reachable) so only cell (3,0)'s supply=2 counts.
        assert_eq!(p_supply.get(&0), Some(&2));
        let v_supply =
            level
                .logic
                .vent_shut_supply(&level.grid, &level.panels, &level.doors, &level.pickups);
        assert_eq!(v_supply.get(&7), Some(&1));
    }

    #[test]
    fn a_damaged_chain_ends() {
        let mut level = Level::new();
        assert_eq!(level.walk_into(6), [Said::Unknown]);
        assert_eq!(level.walk_into(7), [Said::Unknown]);
        assert_eq!(level.walk_into(200), NOTHING);
    }

    #[test]
    fn shots_run_by_shot_actions_only() {
        let mut level = Level::new();
        let shot = |level: &mut Level, action| {
            let mut world = World {
                grid: &level.grid,
                doors: &mut level.doors,
                lifts: &mut level.lifts,
                lights: &mut level.lights,
                animations: &mut level.animations,
                panels: &mut level.panels,
                pickups: &mut level.pickups,
                enemies: &mut level.enemies,
                vents: &mut level.vents,
                inventory: &mut level.inventory,
            };
            level.logic.shot_into(action, &mut world)
        };
        // Action 3 is BY_PLAYER only: shot_into ignores it.
        assert_eq!(shot(&mut level, 3), NOTHING);
        assert_eq!(level.lights.presses(0), Some(0));
        // Action 4 is BY_SHOT: unlocks door 1.
        assert_eq!(shot(&mut level, 4), [Said::DoorOpened]);
        assert!(level.doors[1].unlocked());
        // Runs once (runs = 1): second shot does nothing.
        assert_eq!(shot(&mut level, 4), NOTHING);

        // Action referencing ENEMY command spawns the waiting enemy.
        level.logic.actions.push(action(1, 14, 1));
        level
            .logic
            .commands
            .push(command(Command::ENEMY, 1, 0, 255));
        assert_eq!(
            level.enemies.items[0].as_ref().unwrap().state,
            crate::enemies::State::Waiting
        );
        level.walk_into(11);
        assert_eq!(
            level.enemies.items[0].as_ref().unwrap().state,
            crate::enemies::State::Idle
        );
    }

    #[test]
    fn enemy_spawn_supply_treats_repeatable_battery_and_refusable_chains_as_unbounded() {
        let mut level = Level::new();
        let next = level.logic.commands.len() as u8;
        // Cell action (runs = 1): plain ENEMY(target=1, delta=1) -> exact supply 1.
        level.logic.actions.push(action(1, next, 1));
        level
            .logic
            .commands
            .push(command(Command::ENEMY, 1, 1, 255));
        let plain_action = (level.logic.actions.len() - 1) as u8;

        // Cell action (runs = 1): ENEMY(target=2, delta=1) -> OPEN_DOOR (can refuse and preserve runs) -> unbounded.
        let door_cmd = level.logic.commands.len() as u8;
        level.logic.actions.push(action(1, door_cmd, 1));
        level
            .logic
            .commands
            .push(command(Command::ENEMY, 1, 2, door_cmd + 1));
        level
            .logic
            .commands
            .push(command(Command::OPEN_DOOR, 1, 0, 255));
        let refusable_action = (level.logic.actions.len() - 1) as u8;

        // Battery switch 5 (action 8, runs = 1): SWITCH(target=5) -> ENEMY(target=3, delta=1) -> unbounded.
        let bat_cmd = level.logic.commands.len() as u8;
        level.logic.commands[10].next = bat_cmd;
        level
            .logic
            .commands
            .push(command(Command::ENEMY, 1, 3, 255));

        // Chain ENEMY(target=4, delta=1) -> ENEMY(target=5, delta=1) -> 255 (runs = 1): exact supply 1 each.
        let pair_cmd = level.logic.commands.len() as u8;
        level.logic.actions.push(action(1, pair_cmd, 1));
        level
            .logic
            .commands
            .push(command(Command::ENEMY, 1, 4, pair_cmd + 1));
        level
            .logic
            .commands
            .push(command(Command::ENEMY, 1, 5, 255));
        let pair_action = (level.logic.actions.len() - 1) as u8;

        // Non-battery switch (kind 24, object 7, runs = 1): SWITCH -> ENEMY(target=6, delta=1) -> UNLOCK_DOOR(0).
        level.panels.panels.push(Panel::new(
            7,
            24,
            [2560.0, 64.0, 2560.0],
            Some(SOUTH),
            std::array::from_fn(|_| 0..0),
            &[],
        ));
        let sw_cmd = level.logic.commands.len() as u8;
        level.logic.actions.push(action(1, sw_cmd, 1));
        level
            .logic
            .commands
            .push(command(Command::SWITCH, 1, 7, sw_cmd + 1));
        level
            .logic
            .commands
            .push(command(Command::ENEMY, 1, 6, sw_cmd + 2));
        level
            .logic
            .commands
            .push(command(Command::UNLOCK_DOOR, 1, 0, 255));

        level.grid.cell_mut(0, 0).unwrap().0[15] = plain_action;
        level.grid.cell_mut(1, 0).unwrap().0[15] = refusable_action;
        level.grid.cell_mut(2, 0).unwrap().0[15] = pair_action;

        let supply = level.logic.enemy_spawn_supply(
            &level.grid,
            &level.panels,
            &level.doors,
            &level.pickups,
        );
        assert_eq!(supply.get(&1), Some(&1));
        assert_eq!(supply.get(&2), Some(&u8::MAX));
        assert_eq!(supply.get(&3), Some(&u8::MAX));
        assert_eq!(supply.get(&4), Some(&1));
        assert_eq!(supply.get(&5), Some(&1));
        assert_eq!(supply.get(&6), Some(&1));

        // Out-of-range ENEMY target does not abort subsequent commands such as EXIT.
        let oob_cmd = level.logic.commands.len() as u8;
        level.logic.actions.push(action(1, oob_cmd, 1));
        level
            .logic
            .commands
            .push(command(Command::ENEMY, 1, 200, oob_cmd + 1));
        level.logic.commands.push(command(Command::EXIT, 0, 0, 255));
        let oob_action = (level.logic.actions.len() - 1) as u8;
        assert_eq!(level.walk_into(oob_action), [Said::Exit]);
    }
}
