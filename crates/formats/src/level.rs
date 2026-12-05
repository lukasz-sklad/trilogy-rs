//! Levels (`SECTnn/LnnnLEV.MAP`): a FORM of kind `0000` holding the map (`MAP0`) and further numbered chunks
//! (`D000`..., `L000`...). Decoding the map itself is the next milestone (the level viewer); this checks the
//! container and hands out the pieces.

use crate::iff::{self, Chunk};
use crate::{Error, Result};

#[derive(Debug, Clone)]
pub struct LevelFile<'a> {
    pub map: &'a [u8],
    /// The other chunks, in file order.
    pub extra: Vec<Chunk<'a>>,
}

pub fn parse(data: &[u8]) -> Result<LevelFile<'_>> {
    let form = iff::parse(data)?;
    if &form.kind != b"0000" {
        return Err(Error::new(format!(
            "FORM kind {} is not a level",
            iff::fourcc(&form.kind)
        )));
    }
    let mut maps = form.chunks.iter().filter(|c| &c.id == b"MAP0");
    let map = maps.next().ok_or_else(|| Error::new("no MAP0 chunk"))?.data;
    if maps.next().is_some() {
        return Err(Error::new("more than one MAP0 chunk"));
    }
    let extra = form
        .chunks
        .iter()
        .filter(|c| &c.id != b"MAP0")
        .copied()
        .collect();
    Ok(LevelFile { map, extra })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_map_from_the_rest() {
        let data = iff::build(b"0000", &[(b"MAP0", &[1, 2, 3, 4]), (b"D000", &[5])]);
        let level = parse(&data).unwrap();
        assert_eq!(level.map, &[1, 2, 3, 4]);
        assert_eq!(level.extra.len(), 1);
        assert!(parse(&iff::build(b"0000", &[(b"D000", &[5])])).is_err());
    }
}
