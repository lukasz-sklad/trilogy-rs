//! Colour lookup tables for the 8-bit renderer, rows of 256 palette indices: `.DPQ` (64 rows, likely the fade
//! with distance) and `.TNT` (128 rows, likely tints). What each row means is worked out with the renderer.

use crate::{Error, Result};

#[derive(Debug, Clone)]
pub struct ShadeTable {
    pub data: Vec<u8>,
}

impl ShadeTable {
    pub fn parse(data: &[u8], rows: usize) -> Result<Self> {
        if rows.checked_mul(256) != Some(data.len()) {
            return Err(Error::new(format!(
                "{} bytes, expected {rows} rows of 256",
                data.len()
            )));
        }
        Ok(Self {
            data: data.to_vec(),
        })
    }

    pub fn rows(&self) -> usize {
        self.data.len() / 256
    }

    /// Row `row`, or `None` past the last one.
    pub fn row(&self, row: usize) -> Option<&[u8]> {
        self.data
            .as_chunks::<256>()
            .0
            .get(row)
            .map(|r| r.as_slice())
    }
}

pub const DEPTH_CUE_ROWS: usize = 64;
pub const TINT_ROWS: usize = 128;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_the_size() {
        let table = ShadeTable::parse(&[1; 512], 2).unwrap();
        assert_eq!(table.rows(), 2);
        assert_eq!(table.row(1).map(<[u8]>::len), Some(256));
        assert_eq!(table.row(2), None);
        assert!(ShadeTable::parse(&[], usize::MAX).is_err());
        assert!(ShadeTable::parse(&[0; 300], 2).is_err());
    }
}
