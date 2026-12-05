//! Sprite and model banks: a FORM whose kind is the number of entries as four decimal digits (`0011`), holding
//! sprite frames (`F000`, `F001`...) with, in the `.B16` versions, colour tables (`C000`...), or 3D models
//! (`M000`...). The frames and models themselves are decoded in a later step; this checks the container.

use crate::iff::{self, Chunk};
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankKind {
    Sprites,
    Models,
}

#[derive(Debug, Clone)]
pub struct Bank<'a> {
    pub kind: BankKind,
    pub entries: Vec<Chunk<'a>>,
    pub colour_tables: Vec<Chunk<'a>>,
}

/// The entry count a FORM kind spells out, if it is four digits.
pub fn count_in_kind(kind: &iff::FourCc) -> Option<usize> {
    kind.iter()
        .all(u8::is_ascii_digit)
        .then(|| kind.iter().fold(0, |n, d| n * 10 + (d - b'0') as usize))
}

pub fn parse(data: &[u8]) -> Result<Bank<'_>> {
    let form = iff::parse(data)?;
    let count = count_in_kind(&form.kind).ok_or_else(|| {
        Error::new(format!(
            "FORM kind {} is not a count",
            iff::fourcc(&form.kind)
        ))
    })?;
    let frames: Vec<_> = form.numbered(b"F").into_iter().map(|(_, c)| *c).collect();
    let models: Vec<_> = form.numbered(b"M").into_iter().map(|(_, c)| *c).collect();
    let colour_tables = form.numbered(b"C").into_iter().map(|(_, c)| *c).collect();
    let (kind, entries) = match (frames.is_empty(), models.is_empty()) {
        (false, true) => (BankKind::Sprites, frames),
        (true, false) => (BankKind::Models, models),
        _ => return Err(Error::new("neither only frames nor only models")),
    };
    if entries.len() != count {
        return Err(Error::new(format!(
            "the kind says {count} entries, there are {}",
            entries.len()
        )));
    }
    Ok(Bank {
        kind,
        entries,
        colour_tables,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_sprite_bank() {
        let data = iff::build(
            b"0002",
            &[(b"F000", &[1]), (b"F001", &[2, 3]), (b"C000", &[0; 512])],
        );
        let bank = parse(&data).unwrap();
        assert_eq!(bank.kind, BankKind::Sprites);
        assert_eq!(bank.entries.len(), 2);
        assert_eq!(bank.colour_tables.len(), 1);
    }

    #[test]
    fn checks_the_count() {
        let data = iff::build(b"0003", &[(b"M000", &[1])]);
        assert!(parse(&data).is_err());
        assert_eq!(count_in_kind(b"0042"), Some(42));
        assert_eq!(count_in_kind(b"PSXT"), None);
    }
}
