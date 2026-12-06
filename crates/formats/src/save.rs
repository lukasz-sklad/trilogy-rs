//! The PC release's saved games (`TRIL.SG0` to `TRIL.SG9`, beside the game), as `TRILOGY.EXE` writes and reads them
//! (at 0x3f750 and 0x3f640).
//!
//! What is saved is the PlayStation release's level password: 20 bytes of the mission and what the player carries
//! (at 0x3ef70), with a sum of them all, cut into 32 groups of five bits, each written as a letter of
//! [`ALPHABET`] moved up by 0x5f. A file is 256 bytes: the slot's name (22 bytes, ended by a NUL), the place in
//! [`SKIPS`] the letters start at, then the letters, each followed by as many bytes of noise as that place in
//! [`SKIPS`] says, and noise to the end.

use crate::{Error, Result};

/// The letters a group of five bits is written as (`TRILOGY.EXE` at 0x64d0 of its data).
pub const ALPHABET: &[u8; 32] = b"BCDFGHJKLMNPQRSTVWXYZ0123456789?";
/// What each letter is moved up by in the file.
const SHIFT: u8 = 0x5f;
/// The bytes of noise after each letter, in turn (at 0x64f0, ended there by `'2'`).
pub const SKIPS: [u8; 12] = [6, 4, 9, 7, 4, 2, 8, 4, 2, 4, 7, 1];
/// The size of a saved game.
pub const FILE_SIZE: usize = 256;
/// The slot's name at the start of the file, its NUL included.
pub const NAME_SIZE: usize = 22;
/// The letters the game writes and reads: those of the password, a NUL, and three more.
const LETTERS: usize = 36;
const PACKET: usize = 20;
/// The password's sum starts at 5 and takes one more for each byte.
const SUM_START: u8 = 5;

/// What a saved game holds: the mission it starts, and what the player carries into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Saved {
    /// The mission, from 0 (the campaign's first).
    pub mission: u8,
    pub health: u16,
    /// Armour: 14 bits.
    pub armour: u16,
    /// The game's settings, as they were: the difficulty (bits 0 and 1) and two more (bit 4, bits 5 and 6). With bit
    /// 7 set they are left as they are.
    pub settings: u8,
    /// The weapons carried, a bit each: pistol, shotgun, pulse rifle, flamethrower, smartgun.
    pub weapons: u8,
    /// The weapon in hand, in the same order.
    pub weapon: u8,
    pub pistol_rounds: u8,
    pub pistol_clips: u8,
    pub shotgun_rounds: u8,
    pub pulse_rounds: u16,
    pub pulse_clips: u8,
    pub fuel: u16,
    pub smartgun_rounds: u8,
    pub smartgun_clips: u8,
    pub grenades: u8,
    pub charges: u8,
}

impl Saved {
    /// The password's 20 bytes, as the game lays them out (0x3ef70), with their sum.
    pub fn packet(&self) -> [u8; PACKET] {
        let mut p = [0u8; PACKET];
        p[0..2].copy_from_slice(&self.health.to_le_bytes());
        p[2..4].copy_from_slice(&(self.armour & 0x3fff).to_le_bytes());
        p[4] = self.smartgun_rounds;
        p[6] = self.settings;
        p[7] = self.pistol_rounds;
        p[8] = self.shotgun_rounds;
        p[9] = self.charges;
        p[10..12].copy_from_slice(&self.pulse_rounds.to_le_bytes());
        p[12..14].copy_from_slice(&self.fuel.to_le_bytes());
        p[14] = self.pistol_clips;
        p[15] = self.pulse_clips;
        p[16] = self.mission;
        p[17] = (self.weapons & 0x1f) | (self.weapon.min(7) << 5);
        p[18] = self.grenades;
        p[19] = self.smartgun_clips;
        p[5] = sum(&p);
        p
    }

    /// What 20 bytes of a password hold, if their sum is right (0x3f120).
    pub fn from_packet(p: &[u8; PACKET]) -> Result<Self> {
        let sum = sum(p);
        if sum != p[5] {
            return Err(Error::new(format!(
                "the saved game's sum is {:#04x}, its bytes add up to {sum:#04x}",
                p[5]
            )));
        }
        let word = |at: usize| u16::from_le_bytes([p[at], p[at + 1]]);
        Ok(Self {
            mission: p[16],
            health: word(0),
            armour: word(2) & 0x3fff,
            settings: p[6],
            weapons: p[17] & 0x1f,
            weapon: p[17] >> 5,
            pistol_rounds: p[7],
            pistol_clips: p[14],
            shotgun_rounds: p[8],
            pulse_rounds: word(10),
            pulse_clips: p[15],
            fuel: word(12),
            smartgun_rounds: p[4],
            smartgun_clips: p[19],
            grenades: p[18],
            charges: p[9],
        })
    }
}

/// The sum of a password's bytes but its own (byte 5).
fn sum(p: &[u8; PACKET]) -> u8 {
    p.iter()
        .enumerate()
        .filter(|&(at, _)| at != 5)
        .fold(SUM_START.wrapping_add(PACKET as u8), |sum, (_, &b)| {
            sum.wrapping_add(b)
        })
}

/// The 32 letters of a password: five bits at a time, the highest first, each a letter of [`ALPHABET`].
pub fn password(packet: &[u8; PACKET]) -> [u8; 32] {
    std::array::from_fn(|group| {
        let value = (0..5).fold(0usize, |value, bit| {
            let at = group * 5 + bit;
            (value << 1) | usize::from((packet[at / 8] >> (7 - at % 8)) & 1)
        });
        ALPHABET[value]
    })
}

/// The 20 bytes a password's letters hold.
pub fn from_password(letters: &[u8; 32]) -> Result<[u8; PACKET]> {
    let mut packet = [0u8; PACKET];
    for (group, &letter) in letters.iter().enumerate() {
        let value = ALPHABET.iter().position(|&a| a == letter).ok_or_else(|| {
            Error::new(format!(
                "the saved game's letter {group} is {letter:#04x}, no password's"
            ))
        })?;
        for bit in 0..5 {
            let at = group * 5 + bit;
            packet[at / 8] |= (((value >> (4 - bit)) & 1) as u8) << (7 - at % 8);
        }
    }
    Ok(packet)
}

/// A saved game's slot: its name (without the NUL) and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub name: Vec<u8>,
    pub saved: Saved,
}

/// The name a saved game's file starts with (what the game lists for the slot), without its NUL.
pub fn name(file: &[u8]) -> Vec<u8> {
    let name = &file[..file.len().min(NAME_SIZE)];
    name.split(|&b| b == 0).next().unwrap_or_default().to_vec()
}

/// A saved game, as the game reads it (0x3f640): 256 bytes, the letters where [`SKIPS`] puts them.
pub fn read(file: &[u8]) -> Result<Slot> {
    if file.len() != FILE_SIZE {
        return Err(Error::new(format!(
            "a saved game has {FILE_SIZE} bytes, not {}",
            file.len()
        )));
    }
    let mut skip = usize::from(file[NAME_SIZE]);
    if skip >= SKIPS.len() {
        return Err(Error::new(format!(
            "the saved game's letters start at place {skip} of {} (byte {NAME_SIZE})",
            SKIPS.len()
        )));
    }
    let mut at = NAME_SIZE + 1;
    let mut letters = [0u8; 32];
    for letter in &mut letters {
        *letter = file
            .get(at)
            .ok_or_else(|| Error::new("the saved game ends before its letters do"))?
            .wrapping_sub(SHIFT);
        at += 1 + usize::from(SKIPS[skip]);
        skip = (skip + 1) % SKIPS.len();
    }
    let packet = from_password(&letters)?;
    Ok(Slot {
        name: name(file),
        saved: Saved::from_packet(&packet)?,
    })
}

/// A saved game's file, as the game writes it (0x3f750): `noise` gives the bytes between the letters and after them,
/// and where in [`SKIPS`] they start (as the game, eleven parts of one in 255). A name longer than the file has room
/// for is cut.
pub fn write(slot: &Slot, mut noise: impl FnMut() -> u8) -> [u8; FILE_SIZE] {
    let mut file = [0u8; FILE_SIZE];
    let name = &slot.name[..slot.name.len().min(NAME_SIZE - 1)];
    file[..name.len()].copy_from_slice(name);
    let mut skip = usize::from(noise()) * 11 / 255;
    file[NAME_SIZE] = skip as u8;
    let password = password(&slot.saved.packet());
    // The letters, their NUL and three more: the game writes 36.
    let letters = password.map(|letter| letter + SHIFT);
    let mut at = NAME_SIZE + 1;
    for index in 0..LETTERS {
        let letter = letters.get(index).copied().unwrap_or(0);
        if let Some(byte) = file.get_mut(at) {
            *byte = letter;
        }
        at += 1;
        for _ in 0..SKIPS[skip] {
            if let Some(byte) = file.get_mut(at) {
                *byte = noise();
            }
            at += 1;
        }
        skip = (skip + 1) % SKIPS.len();
    }
    for byte in file.iter_mut().skip(at) {
        *byte = noise();
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> Saved {
        Saved {
            mission: 12,
            health: 87,
            armour: 50,
            settings: 0x61,
            weapons: 0b10111,
            weapon: 4,
            pistol_rounds: 9,
            pistol_clips: 3,
            shotgun_rounds: 40,
            pulse_rounds: 99,
            pulse_clips: 2,
            fuel: 0,
            smartgun_rounds: 100,
            smartgun_clips: 9,
            grenades: 5,
            charges: 1,
        }
    }

    /// A plain counter for noise: the same file each time.
    fn counter() -> impl FnMut() -> u8 {
        let mut n = 0u8;
        move || {
            n = n.wrapping_add(37);
            n
        }
    }

    #[test]
    fn a_packet_is_laid_out_as_the_game_lays_it_and_summed() {
        let p = saved().packet();
        assert_eq!(&p[0..2], &87u16.to_le_bytes());
        assert_eq!(p[16], 12);
        assert_eq!(p[17], 0b100_10111);
        let others: u32 = p
            .iter()
            .enumerate()
            .filter(|&(at, _)| at != 5)
            .map(|(_, &b)| u32::from(b))
            .sum();
        assert_eq!(u32::from(p[5]), (25 + others) % 256);
        assert_eq!(Saved::from_packet(&p), Ok(saved()));
        let mut wrong = p;
        wrong[0] ^= 1;
        assert!(Saved::from_packet(&wrong).is_err());
    }

    #[test]
    fn a_made_up_state_has_the_password_the_playstation_release_gives_it() {
        // Its password as the PlayStation release computes it (its routine at 0x80047584); the PC adds only the
        // settings' upper bits, none here.
        let saved = Saved {
            mission: 24,
            health: 123,
            armour: 72,
            settings: 1,
            weapons: 0b11111,
            weapon: 4,
            pistol_rounds: 7,
            pistol_clips: 2,
            shotgun_rounds: 12,
            pulse_rounds: 88,
            pulse_clips: 3,
            fuel: 333,
            smartgun_rounds: 99,
            smartgun_clips: 4,
            grenades: 15,
            charges: 5,
        };
        assert_eq!(
            &password(&saved.packet()),
            b"TQBGVBFF4ZBVSFBHPBBG5BLDBQQM9F3G"
        );
    }

    #[test]
    fn a_password_is_five_bits_a_letter_the_highest_first() {
        let mut packet = [0u8; PACKET];
        packet[0] = 0b0000_1000;
        let letters = password(&packet);
        // The first five bits are 00001, the next five 000(00).
        assert_eq!(letters[0], ALPHABET[1]);
        assert_eq!(letters[1], ALPHABET[0]);
        assert_eq!(from_password(&letters), Ok(packet));
        let full = [0xffu8; PACKET];
        assert_eq!(password(&full), [b'?'; 32]);
        let mut wrong = letters;
        wrong[3] = b'A';
        assert!(from_password(&wrong).is_err());
    }

    #[test]
    fn a_file_has_its_name_and_its_letters_where_the_skips_put_them() {
        let slot = Slot {
            name: b"Prison".to_vec(),
            saved: saved(),
        };
        let file = write(&slot, counter());
        assert_eq!(&file[..7], b"Prison\0");
        assert_eq!(name(&file), b"Prison");
        let start = usize::from(file[NAME_SIZE]);
        assert!(start < SKIPS.len());
        // The first letter right after, the second past the first skip.
        let letters = password(&saved().packet());
        assert_eq!(file[NAME_SIZE + 1], letters[0] + SHIFT);
        assert_eq!(
            file[NAME_SIZE + 2 + usize::from(SKIPS[start])],
            letters[1] + SHIFT
        );
        assert_eq!(read(&file), Ok(slot));
    }

    #[test]
    fn every_start_reads_back_and_long_names_are_cut() {
        for first in 0..=255u8 {
            let mut started = false;
            let mut noise = counter();
            let file = write(
                &Slot {
                    name: vec![b'x'; 40],
                    saved: saved(),
                },
                || {
                    if started {
                        noise()
                    } else {
                        started = true;
                        first
                    }
                },
            );
            let slot = read(&file).expect("reads back");
            assert_eq!(slot.name.len(), NAME_SIZE - 1);
            assert_eq!(slot.saved, saved());
        }
    }

    #[test]
    fn a_file_that_is_no_saved_game_is_refused() {
        assert!(read(&[0u8; 100]).is_err());
        let mut file = write(
            &Slot {
                name: Vec::new(),
                saved: saved(),
            },
            counter(),
        );
        file[NAME_SIZE] = 12;
        assert!(read(&file).is_err());
        file[NAME_SIZE] = 0;
        file[NAME_SIZE + 1] = 0;
        assert!(read(&file).is_err());
    }
}
