//! VGA palettes (`PALS/*.PAL`): red, green and blue triples of 6 bits each. Many files hold only part of the
//! 256 colours; where in the palette they go is a question for the level loader.

use crate::{Error, Result};

pub fn parse_vga(data: &[u8]) -> Result<Vec<[u8; 3]>> {
    if data.is_empty() || !data.len().is_multiple_of(3) {
        return Err(Error::new(format!(
            "{} bytes is not a whole number of colours",
            data.len()
        )));
    }
    if let Some(at) = data.iter().position(|&v| v > 63) {
        return Err(Error::new(format!(
            "value {} at offset {at} does not fit in 6 bits",
            data[at]
        )));
    }
    let expand = |v: u8| (v << 2) | (v >> 4);
    Ok(data
        .as_chunks::<3>()
        .0
        .iter()
        .map(|c| c.map(expand))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_6_bit_values() {
        assert_eq!(parse_vga(&[0, 63, 32]).unwrap(), vec![[0, 255, 130]]);
        assert!(parse_vga(&[0, 64, 0]).is_err());
        assert!(parse_vga(&[0, 1]).is_err());
    }
}
