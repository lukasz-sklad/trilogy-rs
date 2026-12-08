//! What the player carries: health and armour, weapons and their ammunition, batteries and the rest. Picking
//! something up adds to it as far as each thing goes ([`Inventory::take`]); what is full already is left lying.

/// What a pickup is ([`trilogy_formats::level::Pickup::kind`]).
pub mod kind {
    /// The weapons, 0 to 4, in the order of [`super::Inventory::weapons`].
    pub const PISTOL: u8 = 0;
    pub const SHOTGUN: u8 = 1;
    pub const PULSE_RIFLE: u8 = 2;
    pub const FLAMETHROWER: u8 = 3;
    pub const SMARTGUN: u8 = 4;
    pub const CHARGES: u8 = 6;
    pub const BATTERY: u8 = 7;
    pub const GOGGLES: u8 = 8;
    pub const PISTOL_CLIP: u8 = 9;
    pub const SHELLS: u8 = 10;
    pub const PULSE_CLIP: u8 = 11;
    pub const GRENADES: u8 = 12;
    pub const FUEL: u8 = 13;
    pub const SMARTGUN_AMMUNITION: u8 = 14;
    pub const TAG: u8 = 15;
    pub const MAPPER: u8 = 16;
    pub const HYPO: u8 = 17;
    pub const LIGHT_ARMOUR: u8 = 18;
    pub const HEAVY_ARMOUR: u8 = 19;
    pub const MEDIKIT: u8 = 20;
    pub const PATCH: u8 = 21;
    pub const BOOTS: u8 = 22;
    pub const ADRENALINE: u8 = 23;
    /// Another patch: the game lays it out as one ([`PATCH`]).
    pub const PATCH_TOO: u8 = 24;
    pub const LAMP: u8 = 25;

    /// What the player is told they picked up, in our own words.
    pub fn name(kind: u8) -> &'static str {
        match kind {
            PISTOL => "a pistol",
            SHOTGUN => "a shotgun",
            PULSE_RIFLE => "a pulse rifle",
            FLAMETHROWER => "a flamethrower",
            SMARTGUN => "a smartgun",
            CHARGES => "explosive charges",
            BATTERY => "a battery",
            GOGGLES => "night-vision goggles",
            PISTOL_CLIP => "pistol ammunition",
            SHELLS => "shotgun shells",
            PULSE_CLIP => "pulse rifle ammunition",
            GRENADES => "grenades",
            FUEL => "flamethrower fuel",
            SMARTGUN_AMMUNITION => "smartgun ammunition",
            TAG => "an identity tag",
            MAPPER => "a map of the level",
            HYPO => "a hypo (health)",
            LIGHT_ARMOUR => "light armour",
            HEAVY_ARMOUR => "heavy armour",
            MEDIKIT => "a medikit",
            PATCH | PATCH_TOO => "a skin patch (health)",
            BOOTS => "boots",
            ADRENALINE => "adrenaline",
            LAMP => "a shoulder lamp",
            _ => "something",
        }
    }
}

/// The weapons.
pub const WEAPONS: usize = 5;
/// The most rounds each weapon holds (the flamethrower: fuel), and spare clips (those that take clips: the pistol,
/// the pulse rifle and the smartgun).
const MOST_ROUNDS: [u16; WEAPONS] = [15, 100, 100, 500, 100];
const MOST_CLIPS: u16 = 9;
const MOST_GRENADES: u16 = 20;
/// Health at the start; a medikit heals up to it, a hypo at least to it. Adrenaline gives this much more.
const FULL_HEALTH: u16 = 100;
const MOST_HEALTH: u16 = 200;
/// The fuel in a can, whatever the level says.
const FUEL_CAN: u16 = 100;
/// Item durations and post-hit invulnerability, in game ticks (30 a second, `TRILOGY.EXE` at 0x605f2, 0x605ac,
/// 0x6c8dd, 0x6c91f, 0x65f6d).
pub const HYPO_TICKS: u16 = 900;
pub const BOOTS_PER_UNIT: u16 = 30;
pub const LAMP_TICKS: u16 = 1800;
pub const GOGGLES_TICKS: u16 = 2700;
pub const HURT_PAUSE: u16 = 30;

/// Which light item was switched on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lit {
    Lamp,
    Goggles,
}

/// Whether weapon `weapon` takes clips.
fn takes_clips(weapon: usize) -> bool {
    matches!(weapon, 0 | 2 | 4)
}

/// Adds `more` to `count`, to no more than `most`.
fn add(count: &mut u16, more: u16, most: u16) {
    *count = count.saturating_add(more).min(most);
}

/// What the player carries, along with active item timers and health state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    pub health: u16,
    pub armour: u16,
    /// The weapons carried: pistol, shotgun, pulse rifle, flamethrower, smartgun.
    pub weapons: [bool; WEAPONS],
    /// The weapon in hand.
    pub weapon: usize,
    /// Rounds for each weapon (the flamethrower: fuel), and spare clips.
    pub rounds: [u16; WEAPONS],
    pub clips: [u16; WEAPONS],
    pub grenades: u16,
    pub charges: u16,
    pub batteries: u16,
    pub goggles: u16,
    pub lamps: u16,
    pub tags: u16,
    /// Whether the player has the map of the level.
    pub mapper: bool,
    /// Ticks of hypo protection left (`TRILOGY.EXE` at 0x10a44).
    pub hypo: u16,
    /// Ticks of protective boots left (`TRILOGY.EXE` at 0x10a1c).
    pub boots: u16,
    /// Ticks the shoulder lamp stays lit (`TRILOGY.EXE` at 0x10a36).
    pub lamp_ticks: u16,
    /// Ticks the night-vision goggles stay on (`TRILOGY.EXE` at 0x10a3a).
    pub goggles_ticks: u16,
    /// Ticks after a hit before the next can hurt (`TRILOGY.EXE` at 0x10a90).
    pub hurt_pause: u16,
    /// Set when damage kills the player (`TRILOGY.EXE` at 0x10bf8 bit 0x20).
    pub dead: bool,
}

impl Default for Inventory {
    /// As a game starts: full health, a pistol with a clip in and six spare.
    fn default() -> Self {
        let mut inventory = Self {
            health: FULL_HEALTH,
            armour: 0,
            weapons: [false; WEAPONS],
            weapon: 0,
            rounds: [0; WEAPONS],
            clips: [0; WEAPONS],
            grenades: 0,
            charges: 0,
            batteries: 0,
            goggles: 0,
            lamps: 0,
            tags: 0,
            mapper: false,
            hypo: 0,
            boots: 0,
            lamp_ticks: 0,
            goggles_ticks: 0,
            hurt_pause: 0,
            dead: false,
        };
        inventory.weapons[0] = true;
        inventory.rounds[0] = MOST_ROUNDS[0];
        inventory.clips[0] = 6;
        inventory
    }
}

impl Inventory {
    /// Picks up a pickup of kind `kind` with `amount` and `reserve` ([`trilogy_formats::level::Pickup`]). Returns
    /// whether it was taken: ammunition the player has their fill of, health when healthy, armour no better than
    /// theirs and a second map are left where they lie.
    pub fn take(&mut self, kind: u8, amount: u8, reserve: u8) -> bool {
        let (amount, reserve) = (u16::from(amount), u16::from(reserve));
        let wanted = |inventory: &Self, weapon: usize| {
            inventory.rounds[weapon] < MOST_ROUNDS[weapon]
                || (takes_clips(weapon) && inventory.clips[weapon] < MOST_CLIPS)
        };
        match kind {
            kind::PISTOL..=kind::SMARTGUN => {
                let weapon = usize::from(kind);
                self.weapons[weapon] = true;
                self.refill(weapon, amount, reserve);
            }
            kind::PISTOL_CLIP | kind::SHELLS | kind::PULSE_CLIP | kind::SMARTGUN_AMMUNITION => {
                let weapon = match kind {
                    kind::PISTOL_CLIP => 0,
                    kind::SHELLS => 1,
                    kind::PULSE_CLIP => 2,
                    _ => 4,
                };
                if !wanted(self, weapon) {
                    return false;
                }
                self.refill(weapon, amount, reserve);
            }
            kind::FUEL => {
                if !wanted(self, 3) {
                    return false;
                }
                self.refill(3, FUEL_CAN, 0);
            }
            kind::GRENADES => {
                if self.grenades >= MOST_GRENADES {
                    return false;
                }
                add(&mut self.grenades, amount, MOST_GRENADES);
            }
            kind::CHARGES => self.charges = self.charges.saturating_add(amount),
            kind::BATTERY => self.batteries = self.batteries.saturating_add(1),
            kind::GOGGLES => self.goggles = self.goggles.saturating_add(1),
            kind::TAG => self.tags = self.tags.saturating_add(1),
            kind::LAMP => self.lamps = self.lamps.saturating_add(1),
            kind::MAPPER => {
                if self.mapper {
                    return false;
                }
                self.mapper = true;
            }
            kind::HYPO => {
                self.health = self.health.max(FULL_HEALTH);
                self.hypo = HYPO_TICKS;
            }
            kind::LIGHT_ARMOUR | kind::HEAVY_ARMOUR => {
                if self.armour >= amount {
                    return false;
                }
                self.armour = amount;
            }
            kind::MEDIKIT => {
                if self.health >= FULL_HEALTH {
                    return false;
                }
                add(&mut self.health, amount, FULL_HEALTH);
            }
            kind::PATCH | kind::PATCH_TOO => self.health = self.health.saturating_add(amount),
            kind::BOOTS => {
                self.boots = self
                    .boots
                    .saturating_add(amount.saturating_mul(BOOTS_PER_UNIT));
            }
            kind::ADRENALINE => {
                if self.health >= MOST_HEALTH {
                    return false;
                }
                self.health = MOST_HEALTH;
            }
            _ => return false,
        }
        true
    }

    /// What the player takes on to the next level: all but what belongs to the level they leave (batteries,
    /// goggles, lamps, identity tags, its map) and active level-scoped timers (`TRILOGY.EXE` at 0x68102).
    pub fn next_level(&mut self) {
        self.batteries = 0;
        self.goggles = 0;
        self.lamps = 0;
        self.tags = 0;
        self.mapper = false;
        self.hypo = 0;
        self.boots = 0;
        self.lamp_ticks = 0;
        self.goggles_ticks = 0;
        self.hurt_pause = 0;
        self.dead = false;
    }

    /// Seconds shown on the HUD for a timer in ticks: `0` when inactive, else `ticks / 30` rounded down but at
    /// least `1` while any tick remains (`TRILOGY.EXE` at 0x61772, 0x618fd).
    pub fn timer_seconds(ticks: u16) -> u16 {
        if ticks == 0 { 0 } else { (ticks / 30).max(1) }
    }

    /// Switches on a shoulder lamp, or night-vision goggles when carrying no lamp, provided neither is already lit
    /// (`TRILOGY.EXE` at 0x6c893).
    pub fn use_light(&mut self) -> Option<Lit> {
        if self.lamp_ticks > 0 || self.goggles_ticks > 0 {
            return None;
        }
        if self.lamps > 0 {
            self.lamps -= 1;
            self.lamp_ticks = LAMP_TICKS;
            Some(Lit::Lamp)
        } else if self.goggles > 0 {
            self.goggles -= 1;
            self.goggles_ticks = GOGGLES_TICKS;
            Some(Lit::Goggles)
        } else {
            None
        }
    }

    /// Uses one secondary charge: the pulse rifle throws one of its grenades, every other weapon a seismic charge.
    /// Returns whether there was one to use.
    pub fn use_secondary(&mut self, weapon: usize) -> bool {
        if weapon == 2 {
            if self.grenades == 0 {
                return false;
            }
            self.grenades -= 1;
        } else {
            if self.charges == 0 {
                return false;
            }
            self.charges -= 1;
        }
        true
    }

    /// Applies `damage` to the player (`TRILOGY.EXE` at 0x65fa0), returning whether it took effect. No hit lands
    /// while dead, during `hurt_pause`, or while hypo protection is active; armour absorbs the hit without spilling
    /// over into health.
    pub fn hurt(&mut self, damage: u16) -> bool {
        if self.dead || self.hurt_pause > 0 || self.hypo > 0 {
            return false;
        }
        if self.armour > 0 {
            self.armour = self.armour.saturating_sub(damage);
        } else {
            self.health = self.health.saturating_sub(damage);
            if self.health == 0 {
                self.dead = true;
            }
        }
        self.hurt_pause = HURT_PAUSE;
        true
    }

    /// Kills the player outright, as a deadly floor does (`TRILOGY.EXE` at 0x65e54, 0x65ed0).
    pub fn kill(&mut self) {
        self.hurt_pause = 0;
        self.hypo = 0;
        self.health = 0;
        self.dead = true;
    }

    /// Applies floor damage for cell kind `cell_kind` when standing on the floor (`TRILOGY.EXE` at 0x65ddc).
    pub fn floor_damage(&mut self, cell_kind: u8) {
        match cell_kind {
            10 => self.kill(),
            7 | 8 | 12 if self.boots == 0 && self.hypo == 0 => {
                let damage = match cell_kind {
                    7 => 5,
                    8 => 10,
                    _ => 1,
                };
                self.hurt(damage);
            }
            _ => {}
        }
    }

    /// Runs the item and post-hit timers on by one game tick (`TRILOGY.EXE` at 0x661a0). Returns whether a lamp or
    /// goggles just went out.
    pub fn tick(&mut self) -> bool {
        self.hypo = self.hypo.saturating_sub(1);
        self.hurt_pause = self.hurt_pause.saturating_sub(1);
        self.boots = self.boots.saturating_sub(1);
        let mut went_out = false;
        if self.lamp_ticks > 0 {
            self.lamp_ticks -= 1;
            went_out |= self.lamp_ticks == 0;
        }
        if self.goggles_ticks > 0 {
            self.goggles_ticks -= 1;
            went_out |= self.goggles_ticks == 0;
        }
        went_out
    }

    /// Takes weapon `weapon` in hand, if it is carried. Returns whether it was.
    pub fn select(&mut self, weapon: usize) -> bool {
        if !self.weapons.get(weapon).copied().unwrap_or(false) {
            return false;
        }
        self.weapon = weapon;
        true
    }

    /// Takes the next weapon carried in hand, after the last the first.
    pub fn next_weapon(&mut self) {
        for step in 1..=WEAPONS {
            if self.select((self.weapon + step) % WEAPONS) {
                return;
            }
        }
    }

    /// The rounds in the weapon in hand, and those with its spare clips too.
    pub fn ammunition(&self) -> (u16, u32) {
        let rounds = self.rounds[self.weapon];
        let mut all = u32::from(rounds);
        if takes_clips(self.weapon) {
            all += u32::from(self.clips[self.weapon]) * u32::from(MOST_ROUNDS[self.weapon]);
        }
        (rounds, all)
    }

    /// Consumes rounds for one shot from the weapon in hand (up to 3 for a pulse-rifle burst, 1 otherwise),
    /// returning the rounds fired (0 if the magazine is empty).
    pub fn fire_round(&mut self) -> u16 {
        let rounds = &mut self.rounds[self.weapon];
        if *rounds == 0 {
            return 0;
        }
        let burst = if self.weapon == usize::from(kind::PULSE_RIFLE) {
            (*rounds).min(3)
        } else {
            1
        };
        *rounds -= burst;
        burst
    }

    /// Whether weapon `weapon` is carried and has rounds loaded or a spare clip (`TRILOGY.EXE` at 0x60630).
    pub fn has_ammo(&self, weapon: usize) -> bool {
        self.weapons.get(weapon).copied().unwrap_or(false)
            && (self.rounds[weapon] > 0 || (takes_clips(weapon) && self.clips[weapon] > 0))
    }

    /// Another carried weapon that still has rounds or spare clips, if any.
    pub fn weapon_with_ammo(&self) -> Option<usize> {
        (1..WEAPONS)
            .map(|step| (self.weapon + step) % WEAPONS)
            .find(|&w| self.has_ammo(w))
    }

    /// Reloads the weapon in hand when its magazine is empty (`TRILOGY.EXE` at 0x6779f): consumes a spare clip, or
    /// grants a single emergency pistol round when every other carried weapon is out of ammunition.
    pub fn reload(&mut self) -> bool {
        let w = self.weapon;
        if self.rounds[w] > 0 || !takes_clips(w) {
            return false;
        }
        if self.clips[w] > 0 {
            self.clips[w] -= 1;
            self.rounds[w] = MOST_ROUNDS[w];
            true
        } else if w == 0 && self.weapon_with_ammo().is_none() {
            self.rounds[0] = 1;
            true
        } else {
            false
        }
    }

    /// Adds `rounds` and `clips` to weapon `weapon`'s, as far as they go.
    /// Carries weapon `weapon` with `rounds` and `clips` more, to no more than it holds (as a saved game gives it,
    /// `TRILOGY.EXE` at 0x60170).
    pub fn carry(&mut self, weapon: usize, rounds: u16, clips: u16) {
        self.weapons[weapon] = true;
        self.refill(weapon, rounds, clips);
    }

    fn refill(&mut self, weapon: usize, rounds: u16, clips: u16) {
        add(&mut self.rounds[weapon], rounds, MOST_ROUNDS[weapon]);
        if takes_clips(weapon) {
            add(&mut self.clips[weapon], clips, MOST_CLIPS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_with_a_pistol_and_full_health() {
        let inventory = Inventory::default();
        assert_eq!(inventory.weapons, [true, false, false, false, false]);
        assert_eq!((inventory.rounds[0], inventory.clips[0]), (15, 6));
        assert_eq!(
            (inventory.health, inventory.armour, inventory.batteries),
            (100, 0, 0)
        );
    }

    #[test]
    fn ammunition_is_taken_until_it_is_full() {
        let mut inventory = Inventory::default();
        // The pistol is full but its clips are not: taken, three more clips.
        assert!(inventory.take(kind::PISTOL_CLIP, 15, 3));
        assert_eq!((inventory.rounds[0], inventory.clips[0]), (15, 9));
        assert!(!inventory.take(kind::PISTOL_CLIP, 15, 1));
        // Shells for a shotgun not carried yet: taken all the same, to 100.
        for _ in 0..10 {
            inventory.take(kind::SHELLS, 20, 1);
        }
        assert_eq!(inventory.rounds[1], 100);
        assert!(!inventory.take(kind::SHELLS, 20, 1));
        assert!(!inventory.weapons[1]);
        // A weapon is taken however full it is.
        assert!(inventory.take(kind::SHOTGUN, 10, 1));
        assert!(inventory.weapons[1]);
        // Fuel comes in cans of 100, to 500.
        for _ in 0..6 {
            inventory.take(kind::FUEL, 30, 1);
        }
        assert_eq!(inventory.rounds[3], 500);
        assert!(!inventory.take(kind::FUEL, 30, 1));
        assert!(inventory.take(kind::GRENADES, 25, 1));
        assert_eq!(inventory.grenades, 20);
        assert!(!inventory.take(kind::GRENADES, 5, 1));
    }

    #[test]
    fn health_and_armour_are_taken_when_they_help() {
        let mut inventory = Inventory::default();
        assert!(!inventory.take(kind::MEDIKIT, 25, 1));
        inventory.health = 90;
        assert!(inventory.take(kind::MEDIKIT, 25, 1));
        assert_eq!(inventory.health, 100);
        // A patch heals past full; adrenaline to 200, once.
        assert!(inventory.take(kind::PATCH, 10, 1));
        assert_eq!(inventory.health, 110);
        assert!(inventory.take(kind::ADRENALINE, 200, 1));
        assert!(!inventory.take(kind::ADRENALINE, 200, 1));
        assert_eq!(inventory.health, 200);
        assert!(inventory.take(kind::HEAVY_ARMOUR, 200, 1));
        assert!(!inventory.take(kind::LIGHT_ARMOUR, 100, 1));
        assert_eq!(inventory.armour, 200);
    }

    #[test]
    fn only_a_weapon_carried_is_taken_in_hand() {
        let mut inventory = Inventory::default();
        assert_eq!(inventory.ammunition(), (15, 15 + 6 * 15));
        assert!(!inventory.select(2));
        inventory.next_weapon();
        assert_eq!(inventory.weapon, 0);
        inventory.take(kind::PULSE_RIFLE, 40, 2);
        inventory.take(kind::FLAMETHROWER, 50, 1);
        inventory.next_weapon();
        assert_eq!(inventory.weapon, 2);
        assert_eq!(inventory.ammunition(), (40, 240));
        inventory.next_weapon();
        assert_eq!(inventory.weapon, 3);
        // Fuel comes in no clips.
        assert_eq!(inventory.ammunition(), (50, 50));
        inventory.next_weapon();
        assert_eq!(inventory.weapon, 0);
        assert!(!inventory.select(9));
    }

    #[test]
    fn what_belongs_to_the_level_is_left_behind() {
        let mut inventory = Inventory::default();
        for (kind, amount) in [
            (kind::PULSE_RIFLE, 40),
            (kind::GRENADES, 5),
            (kind::CHARGES, 2),
            (kind::PATCH, 10),
            (kind::HEAVY_ARMOUR, 200),
            (kind::BATTERY, 1),
            (kind::GOGGLES, 1),
            (kind::LAMP, 1),
            (kind::TAG, 1),
            (kind::MAPPER, 1),
        ] {
            assert!(inventory.take(kind, amount, 1), "{kind}");
        }
        inventory.select(2);
        inventory.hypo = HYPO_TICKS;
        inventory.boots = 30 * BOOTS_PER_UNIT;
        inventory.lamp_ticks = LAMP_TICKS;
        inventory.goggles_ticks = GOGGLES_TICKS;
        inventory.hurt_pause = HURT_PAUSE;
        inventory.dead = true;
        let mut next = inventory.clone();
        next.next_level();
        assert_eq!(
            (
                next.batteries,
                next.goggles,
                next.lamps,
                next.tags,
                next.mapper,
                next.hypo,
                next.boots,
                next.lamp_ticks,
                next.goggles_ticks,
                next.hurt_pause,
                next.dead,
            ),
            (0, 0, 0, 0, false, 0, 0, 0, 0, 0, false)
        );
        next.batteries = inventory.batteries;
        next.goggles = inventory.goggles;
        next.lamps = inventory.lamps;
        next.tags = inventory.tags;
        next.mapper = inventory.mapper;
        next.hypo = inventory.hypo;
        next.boots = inventory.boots;
        next.lamp_ticks = inventory.lamp_ticks;
        next.goggles_ticks = inventory.goggles_ticks;
        next.hurt_pause = inventory.hurt_pause;
        next.dead = inventory.dead;
        assert_eq!(next, inventory);
        assert_eq!((next.health, next.armour, next.weapon), (110, 200, 2));
    }

    #[test]
    fn batteries_add_up_and_a_second_map_is_left() {
        let mut inventory = Inventory::default();
        assert!(inventory.take(kind::BATTERY, 1, 1));
        assert!(inventory.take(kind::BATTERY, 1, 1));
        assert_eq!(inventory.batteries, 2);
        assert!(inventory.take(kind::MAPPER, 1, 1));
        assert!(!inventory.take(kind::MAPPER, 1, 1));
        // Kind 5 is nothing.
        assert!(!inventory.take(5, 1, 1));
    }

    #[test]
    fn hypo_heals_to_100_gives_30s_protection_and_resets_rather_than_stacks() {
        let mut inventory = Inventory {
            health: 40,
            ..Default::default()
        };
        assert!(inventory.take(kind::HYPO, 1, 1));
        assert_eq!(inventory.health, 100);
        assert_eq!(inventory.hypo, HYPO_TICKS);
        assert!(!inventory.hurt(50));
        assert_eq!(inventory.health, 100);
        // Taking another hypo resets the timer to 900 ticks (does not add), and keeps health above 100.
        for _ in 0..100 {
            inventory.tick();
        }
        assert_eq!(inventory.hypo, HYPO_TICKS - 100);
        inventory.health = 150;
        assert!(inventory.take(kind::HYPO, 1, 1));
        assert_eq!(inventory.health, 150);
        assert_eq!(inventory.hypo, HYPO_TICKS);
    }

    #[test]
    fn boots_stack_and_shield_harmful_floors_but_not_hits_or_deadly_floors() {
        let mut inventory = Inventory::default();
        assert!(inventory.take(kind::BOOTS, 30, 1));
        assert_eq!(inventory.boots, 900);
        assert!(inventory.take(kind::BOOTS, 30, 1));
        assert_eq!(inventory.boots, 1800);

        for kind in [7, 8, 12] {
            inventory.floor_damage(kind);
            assert_eq!(inventory.health, 100);
            assert_eq!(inventory.hurt_pause, 0);
        }
        // Boots do not protect against plain hits.
        assert!(inventory.hurt(10));
        assert_eq!(inventory.health, 90);
        assert_eq!(inventory.hurt_pause, HURT_PAUSE);

        // Once boots and pause run out, floor kinds 7, 8, 12 hurt by 5, 10, 1 with a 30-tick pause.
        inventory.boots = 0;
        inventory.hurt_pause = 0;
        inventory.floor_damage(7);
        assert_eq!(inventory.health, 85);
        assert_eq!(inventory.hurt_pause, HURT_PAUSE);
        // Pause blocks the next hit until 30 ticks pass.
        inventory.floor_damage(8);
        assert_eq!(inventory.health, 85);
        for _ in 0..HURT_PAUSE {
            inventory.tick();
        }
        inventory.floor_damage(8);
        assert_eq!(inventory.health, 75);
        for _ in 0..HURT_PAUSE {
            inventory.tick();
        }
        inventory.floor_damage(12);
        assert_eq!(inventory.health, 74);
        // Plain floors do nothing.
        for _ in 0..HURT_PAUSE {
            inventory.tick();
        }
        inventory.floor_damage(0);
        assert_eq!(inventory.health, 74);
    }

    #[test]
    fn deadly_floor_kills_even_through_boots_hypo_armour_and_pause() {
        let mut inventory = Inventory {
            armour: 200,
            boots: 900,
            hypo: 900,
            hurt_pause: 30,
            ..Default::default()
        };
        inventory.floor_damage(10);
        assert!(inventory.dead);
        assert_eq!(inventory.health, 0);
        assert_eq!(inventory.hypo, 0);
        assert_eq!(inventory.hurt_pause, 0);
        assert!(!inventory.hurt(10));
    }

    #[test]
    fn use_secondary_spends_the_pulse_rifles_grenade_or_an_explosive_charge() {
        let mut inventory = Inventory {
            charges: 3,
            grenades: 2,
            ..Default::default()
        };
        // The pulse rifle throws its own grenades; everything else a seismic charge.
        assert!(inventory.use_secondary(2));
        assert_eq!(inventory.grenades, 1);
        assert_eq!(inventory.charges, 3);
        assert!(inventory.use_secondary(0));
        assert_eq!(inventory.charges, 2);
        // Nothing is spent when the right pile is empty.
        inventory.grenades = 0;
        assert!(!inventory.use_secondary(2));
        assert_eq!(inventory.charges, 2);
        inventory.charges = 0;
        assert!(!inventory.use_secondary(0));
        assert!(!inventory.use_secondary(2));
    }

    #[test]
    fn armour_absorbs_full_hit_without_spilling_into_health_and_lethal_hit_kills() {
        let mut inventory = Inventory {
            armour: 3,
            ..Default::default()
        };
        assert!(inventory.hurt(10));
        assert_eq!(inventory.armour, 0);
        assert_eq!(inventory.health, 100);
        assert!(!inventory.dead);

        for _ in 0..HURT_PAUSE {
            inventory.tick();
        }
        assert!(inventory.hurt(120));
        assert_eq!(inventory.health, 0);
        assert!(inventory.dead);
    }

    #[test]
    fn use_light_prefers_lamp_blocks_while_lit_and_tick_reports_expiry() {
        let mut inventory = Inventory::default();
        assert_eq!(inventory.use_light(), None);
        inventory.take(kind::GOGGLES, 1, 1);
        inventory.take(kind::LAMP, 1, 1);

        // Lamp is used before goggles.
        assert_eq!(inventory.use_light(), Some(Lit::Lamp));
        assert_eq!(inventory.lamps, 0);
        assert_eq!(inventory.lamp_ticks, LAMP_TICKS);
        assert_eq!(inventory.goggles, 1);

        // Cannot switch on goggles while lamp is lit.
        assert_eq!(inventory.use_light(), None);
        for _ in 0..LAMP_TICKS - 1 {
            assert!(!inventory.tick());
        }
        assert_eq!(inventory.lamp_ticks, 1);
        assert!(inventory.tick());
        assert_eq!(inventory.lamp_ticks, 0);

        // Now goggles can be switched on.
        assert_eq!(inventory.use_light(), Some(Lit::Goggles));
        assert_eq!(inventory.goggles, 0);
        assert_eq!(inventory.goggles_ticks, GOGGLES_TICKS);
        assert_eq!(inventory.use_light(), None);
        for _ in 0..GOGGLES_TICKS - 1 {
            assert!(!inventory.tick());
        }
        assert!(inventory.tick());
        assert_eq!(inventory.goggles_ticks, 0);
    }

    #[test]
    fn timer_seconds_rounds_down_with_one_second_minimum() {
        assert_eq!(Inventory::timer_seconds(0), 0);
        assert_eq!(Inventory::timer_seconds(1), 1);
        assert_eq!(Inventory::timer_seconds(29), 1);
        assert_eq!(Inventory::timer_seconds(30), 1);
        assert_eq!(Inventory::timer_seconds(59), 1);
        assert_eq!(Inventory::timer_seconds(60), 2);
        assert_eq!(Inventory::timer_seconds(900), 30);
    }

    #[test]
    fn firing_and_reloading_follow_weapon_rules() {
        let mut inventory = Inventory::default();
        assert_eq!(inventory.fire_round(), 1);
        assert_eq!(inventory.rounds[0], 14);
        // Empty pistol reloads from spare clips.
        inventory.rounds[0] = 0;
        assert!(inventory.reload());
        assert_eq!((inventory.rounds[0], inventory.clips[0]), (15, 5));

        // Out of clips with no other loaded weapon: pistol gets one emergency round.
        inventory.rounds[0] = 0;
        inventory.clips[0] = 0;
        assert!(inventory.reload());
        assert_eq!(inventory.rounds[0], 1);

        // With another loaded weapon carried, empty pistol points to it instead of giving an emergency round.
        inventory.rounds[0] = 0;
        inventory.take(kind::SHOTGUN, 10, 0);
        assert!(!inventory.reload());
        assert_eq!(inventory.weapon_with_ammo(), Some(1));

        // Pulse rifle fires bursts of up to 3 rounds.
        inventory.take(kind::PULSE_RIFLE, 4, 1);
        assert!(inventory.select(2));
        assert_eq!(inventory.fire_round(), 3);
        assert_eq!(inventory.fire_round(), 1);
        assert_eq!(inventory.fire_round(), 0);
        assert!(inventory.reload());
        assert_eq!((inventory.rounds[2], inventory.clips[2]), (100, 0));
    }
}
