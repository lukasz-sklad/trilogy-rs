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

/// Whether weapon `weapon` takes clips.
fn takes_clips(weapon: usize) -> bool {
    matches!(weapon, 0 | 2 | 4)
}

/// Adds `more` to `count`, to no more than `most`.
fn add(count: &mut u16, more: u16, most: u16) {
    *count = count.saturating_add(more).min(most);
}

/// What the player carries. A new level starts them as a new game does; what a hypo and boots do over time, and
/// carrying things on to the next level, come later.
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
            kind::HYPO => self.health = self.health.max(FULL_HEALTH),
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
            kind::BOOTS => {}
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
    /// goggles, lamps, identity tags, its map).
    pub fn next_level(&mut self) {
        self.batteries = 0;
        self.goggles = 0;
        self.lamps = 0;
        self.tags = 0;
        self.mapper = false;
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
        let mut next = inventory.clone();
        next.next_level();
        assert_eq!(
            (
                next.batteries,
                next.goggles,
                next.lamps,
                next.tags,
                next.mapper
            ),
            (0, 0, 0, 0, false)
        );
        next.batteries = inventory.batteries;
        next.goggles = inventory.goggles;
        next.lamps = inventory.lamps;
        next.tags = inventory.tags;
        next.mapper = inventory.mapper;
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
}
