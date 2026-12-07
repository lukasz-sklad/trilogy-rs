//! The game's missions, one after another. Their order is that of the briefings (`LANGUAGE/MISSION?.TXT` in the
//! player's copy, a heading such as `1.1.2` for each); what each asks of the player and which are the bonus missions
//! are tables of the game's program, `TRILOGY.EXE` (it is not on the disc image, so they are here).
//!
//! A mission ends at its exit, or when a bonus mission's time is up. The player goes on to the next one if they did
//! enough of what it asks; else it starts again. A bonus mission is only reached with 85% of the one before.

/// What each mission asks the player to do, by kind of thing done: enemies killed (1 to 14), vents shut (16 to 19),
/// objects destroyed (20, 21, 23, 25, 28, 29), switches turned on (22, 24, 26, 27), doors unlocked (33), lifts set
/// off (34), identity tags picked up (35). From `TRILOGY.EXE` at 0xB4999, five bytes a mission (255: none).
const OBJECTIVES: [&[u8]; MISSIONS] = [
    &[20, 25, 23],
    &[22, 24, 27, 26],
    &[],
    &[22, 24, 27, 26],
    &[35],
    &[],
    &[20, 25],
    &[],
    &[13],
    &[],
    &[10],
    &[7],
    &[21],
    &[35],
    &[34, 33],
    &[19, 17],
    &[],
    &[20, 25],
    &[18, 16],
    &[],
    &[33],
    &[7],
    &[34],
    &[],
    &[5],
    &[],
    &[5, 35],
    &[],
    &[],
    &[13],
    &[],
    &[],
    &[1],
    &[],
    &[7],
];
/// The missions there are.
pub const MISSIONS: usize = 35;
/// The bonus missions, by number (`TRILOGY.EXE` at 0xB481E), and the share of the one before that leads to them.
const BONUS: [usize; 8] = [2, 5, 7, 9, 16, 19, 27, 30];
const BONUS_LEAST: u8 = 85;

/// The kinds of things done that are counted yet: switches turned on, doors unlocked, lifts set off, identity tags.
/// The others wait for enemies and shooting.
pub const SWITCHES: [u8; 4] = [22, 24, 26, 27];
pub const DOORS: u8 = 33;
pub const LIFTS: u8 = 34;
pub const TAGS: u8 = 35;

/// Whether only shooting does what kind `kind` counts: enemies killed, vents shut, objects destroyed.
pub fn needs_shooting(kind: u8) -> bool {
    !(SWITCHES.contains(&kind) || [DOORS, LIFTS, TAGS].contains(&kind))
}

/// Whether `kind` is still pre-credited as done on exit until interactive targets exist (vents and destructible
/// objects; enemies `1..=14` are counted at runtime from kills).
pub fn pre_credited(kind: u8) -> bool {
    !(1..=14).contains(&kind) && needs_shooting(kind)
}

/// What mission `mission` asks the player to do.
pub fn objectives(mission: usize) -> &'static [u8] {
    OBJECTIVES.get(mission).copied().unwrap_or_default()
}

/// The share of what mission `mission` asks that the player has to do to go on, in percent: more as the game goes
/// on.
fn least(mission: usize) -> u8 {
    match mission {
        0..12 => 16,
        12..22 => 26,
        _ => 46,
    }
}

/// How long bonus mission `mission` lasts, in seconds; `None` for one that is not a bonus mission.
pub fn time(mission: usize) -> Option<f32> {
    BONUS.contains(&mission).then_some(match mission {
        9 => 30.0,
        27 | 30 => 45.0,
        _ => 60.0,
    })
}

/// Where a mission leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// On to mission `n`.
    Next(usize),
    /// Not enough done: the mission again.
    Again,
    /// The last mission is done.
    End,
}

/// The missions in order, by the code of their level (`111` for `L111LEV.MAP`).
#[derive(Debug, Clone, Default)]
pub struct Campaign {
    codes: Vec<String>,
}

impl Campaign {
    /// The missions in the order of the headings in a briefings file (`1.1.2 Title`, at the start of a line).
    pub fn from_briefings(text: &str) -> Self {
        let codes = text
            .lines()
            .filter_map(|line| {
                let heading: Vec<char> = line.chars().take(6).collect();
                let digits = [heading.first()?, heading.get(2)?, heading.get(4)?];
                let heading_like = heading.get(1) == Some(&'.')
                    && heading.get(3) == Some(&'.')
                    && heading.get(5).is_some_and(|c| c.is_whitespace())
                    && digits.iter().all(|c| c.is_ascii_digit());
                heading_like.then(|| digits.into_iter().collect())
            })
            .take(MISSIONS)
            .collect();
        Self { codes }
    }

    /// Whether it has no missions (the briefings had no headings).
    pub fn is_empty(&self) -> bool {
        self.codes.is_empty()
    }

    /// How many missions it has: all of them ([`MISSIONS`]) unless the briefings miss some headings.
    pub fn len(&self) -> usize {
        self.codes.len()
    }

    /// The number of the mission played on level `code`, if it is one of the game's missions.
    pub fn mission(&self, code: &str) -> Option<usize> {
        self.codes.iter().position(|c| c == code)
    }

    /// The level of mission `mission`.
    pub fn code(&self, mission: usize) -> Option<&str> {
        self.codes.get(mission).map(String::as_str)
    }

    /// Where mission `mission` leads with `percent` of what it asks done.
    pub fn after(&self, mission: usize, percent: u8) -> After {
        if percent < least(mission) {
            return After::Again;
        }
        let mut next = mission + 1;
        if percent < BONUS_LEAST && BONUS.contains(&next) {
            next += 1;
        }
        if next < self.codes.len() {
            After::Next(next)
        } else {
            After::End
        }
    }
}

/// The share done of what is asked, in percent: all of it when nothing is.
pub fn percent(done: usize, total: usize) -> u8 {
    if total == 0 {
        return 100;
    }
    (done.min(total) * 100 / total) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Headings like the briefings' (made-up codes), with other lines between.
    fn campaign() -> Campaign {
        let mut text = String::new();
        for code in ["101", "102", "103", "201", "202", "203", "301"] {
            let [a, b, c]: [char; 3] = code.chars().collect::<Vec<_>>().try_into().unwrap();
            text += &format!("{a}.{b}.{c} Title\r\n*\r\nText 1.2 of it\r\n2.2.2\r\n*\r\n");
        }
        Campaign::from_briefings(&text)
    }

    #[test]
    fn missions_go_in_the_order_of_the_briefings() {
        let campaign = campaign();
        assert_eq!(campaign.mission("101"), Some(0));
        assert_eq!(campaign.mission("201"), Some(3));
        assert_eq!(campaign.mission("222"), None);
        assert_eq!(campaign.code(4), Some("202"));
        // Briefings with no headings (as the French ones): no missions.
        assert!(Campaign::from_briefings("*\r\nText 1.1.1 here\r\n#\r\n*\r\n").is_empty());
    }

    #[test]
    fn a_mission_leads_on_with_enough_done_and_to_a_bonus_with_more() {
        let campaign = campaign();
        // 16% in the first missions.
        assert_eq!(campaign.after(0, 15), After::Again);
        assert_eq!(campaign.after(0, 16), After::Next(1));
        // Mission 2 is a bonus: 85% leads there, less past it.
        assert_eq!(campaign.after(1, 84), After::Next(3));
        assert_eq!(campaign.after(1, 85), After::Next(2));
        // The last: the end.
        assert_eq!(campaign.after(6, 100), After::End);
        assert_eq!((least(12), least(22)), (26, 46));
    }

    #[test]
    fn bonus_missions_are_timed_and_ask_nothing() {
        for mission in BONUS {
            assert!(time(mission).is_some());
            assert!(objectives(mission).is_empty());
        }
        assert_eq!(time(9), Some(30.0));
        assert_eq!(time(0), None);
        assert_eq!(objectives(4), [TAGS]);
        assert!(
            needs_shooting(5) && needs_shooting(20) && !needs_shooting(22) && !needs_shooting(TAGS)
        );
        assert!(
            !pre_credited(5)
                && !pre_credited(6)
                && pre_credited(16)
                && pre_credited(20)
                && !pre_credited(22)
                && !pre_credited(TAGS)
        );
        assert_eq!(objectives(99), []);
        assert_eq!(
            (percent(1, 3), percent(0, 0), percent(5, 3)),
            (33, 100, 100)
        );
    }
}
