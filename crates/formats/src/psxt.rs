//! Texture files (FORM kind `PSXT`, in `.BND`, `.B16`, `.BIN` and `.16` files): 256×256 pages of palette indices
//! at 8 or 4 bits per pixel (`TPnn`), their palettes as banks of 15-bit colours (`CLnn`), and the rectangles the
//! game cuts from each page (`BXnn`).

use crate::iff;
use crate::{Error, Result, u16le, u32le};

pub const PAGE_SIZE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Bits4,
    Bits8,
}

impl Depth {
    pub fn colors(self) -> usize {
        match self {
            Depth::Bits4 => 16,
            Depth::Bits8 => 256,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u8,
    pub y: u8,
    pub width: u16,
    pub height: u16,
    /// The palette bank on a 4-bit page; 8-bit pages hold their own page number here.
    pub palette: u16,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub number: u32,
    pub depth: Depth,
    /// One palette index per pixel, row by row, `PAGE_SIZE` × `PAGE_SIZE`.
    pub indices: Vec<u8>,
    /// Palette banks of `depth.colors()` 15-bit colours each.
    pub banks: Vec<Vec<u16>>,
    pub rects: Vec<Rect>,
}

#[derive(Debug, Clone)]
pub struct TextureFile {
    pub info: Vec<u8>,
    pub pages: Vec<Page>,
}

pub fn parse(data: &[u8]) -> Result<TextureFile> {
    let form = iff::parse(data)?;
    if &form.kind != b"PSXT" {
        return Err(Error::new(format!(
            "FORM kind {} is not PSXT",
            iff::fourcc(&form.kind)
        )));
    }
    let info = form
        .chunk(b"INFO")
        .map(|c| c.data.to_vec())
        .unwrap_or_default();
    let mut pages = Vec::new();
    for (number, chunk) in form.numbered(b"TP") {
        let digits = &chunk.id[2..];
        let depth = match chunk.data.len() {
            65536 => Depth::Bits8,
            32768 => Depth::Bits4,
            n => {
                return Err(Error::new(format!(
                    "page {number} has {n} bytes, not 65536 or 32768"
                )));
            }
        };
        let indices = match depth {
            Depth::Bits8 => chunk.data.to_vec(),
            // Two pixels a byte, the left one in the low nibble.
            Depth::Bits4 => chunk.data.iter().flat_map(|&b| [b & 15, b >> 4]).collect(),
        };
        let clut = form
            .chunk(&[b'C', b'L', digits[0], digits[1]])
            .ok_or_else(|| Error::new(format!("page {number} has no palette")))?;
        let banks = palette_banks(clut.data, depth.colors())
            .map_err(|e| Error::new(format!("palette {number}: {e}")))?;
        let rects = match form.chunk(&[b'B', b'X', digits[0], digits[1]]) {
            Some(bx) => {
                rects(bx.data).map_err(|e| Error::new(format!("rectangles {number}: {e}")))?
            }
            None => Vec::new(),
        };
        pages.push(Page {
            number,
            depth,
            indices,
            banks,
            rects,
        });
    }
    if pages.is_empty() {
        return Err(Error::new("no texture pages"));
    }
    Ok(TextureFile { info, pages })
}

/// A palette chunk: the number of banks (32-bit), then each bank's colours (16-bit each).
fn palette_banks(data: &[u8], colors: usize) -> Result<Vec<Vec<u16>>> {
    let count = u32le(data, 0)?;
    let fits = usize::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(colors * 2))
        .and_then(|size| size.checked_add(4))
        .is_some_and(|needed| needed <= data.len());
    if count == 0 || !fits {
        return Err(Error::new(format!(
            "{count} banks of {colors} colours do not fit in {} bytes",
            data.len()
        )));
    }
    let count = count as usize; // fits in the data, so in usize
    (0..count)
        .map(|bank| {
            (0..colors)
                .map(|i| u16le(data, 4 + (bank * colors + i) * 2))
                .collect()
        })
        .collect()
}

/// A rectangle table: the count (16-bit), then six bytes each (x, y, width - 1, height - 1, palette), padded.
fn rects(data: &[u8]) -> Result<Vec<Rect>> {
    let count = u16le(data, 0)? as usize;
    let needed = 2 + count * 6;
    if needed > data.len() || data.len() - needed >= 6 {
        return Err(Error::new(format!(
            "{count} rectangles in {} bytes",
            data.len()
        )));
    }
    (0..count)
        .map(|i| {
            let r = &data[2 + i * 6..8 + i * 6];
            Ok(Rect {
                x: r[0],
                y: r[1],
                width: r[2] as u16 + 1,
                height: r[3] as u16 + 1,
                palette: u16le(r, 4)?,
            })
        })
        .collect()
}

/// The colour the PC release keys out: magenta (red and blue full, no green). Black is drawn as black.
pub const TRANSPARENT: u16 = 0x7c1f;

/// A 15-bit colour (5 bits each of red, green and blue, from the low bits up) as RGBA, [`TRANSPARENT`] with
/// alpha 0.
pub fn rgba(color: u16) -> [u8; 4] {
    let expand = |v: u16| ((v << 3) | (v >> 2)) as u8;
    [
        expand(color & 31),
        expand((color >> 5) & 31),
        expand((color >> 10) & 31),
        if color & 0x7fff == TRANSPARENT {
            0
        } else {
            255
        },
    ]
}

impl Page {
    /// The page as RGBA pixels through one of its palette banks.
    pub fn to_rgba(&self, bank: usize) -> Vec<u8> {
        let colors = &self.banks[bank.min(self.banks.len() - 1)];
        self.indices
            .iter()
            .flat_map(|&i| rgba(colors[i as usize]))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette(banks: u32, colors: usize, value: impl Fn(usize) -> u16) -> Vec<u8> {
        let mut out = banks.to_le_bytes().to_vec();
        for i in 0..banks as usize * colors {
            out.extend_from_slice(&value(i).to_le_bytes());
        }
        out
    }

    #[test]
    fn reads_an_8_bit_page() {
        let mut page = vec![0u8; 65536];
        page[1] = 7;
        page[2] = 8;
        let clut = palette(1, 256, |i| match i {
            7 => 31,
            8 => TRANSPARENT,
            _ => 0,
        });
        let bx = [1, 0, 10, 20, 15, 31, 0, 0, 0, 0];
        let data = iff::build(
            b"PSXT",
            &[
                (b"INFO", &[0; 16]),
                (b"TP00", &page),
                (b"CL00", &clut),
                (b"BX00", &bx),
            ],
        );
        let file = parse(&data).unwrap();
        let page = &file.pages[0];
        assert_eq!(page.depth, Depth::Bits8);
        assert_eq!(
            page.rects,
            vec![Rect {
                x: 10,
                y: 20,
                width: 16,
                height: 32,
                palette: 0
            }]
        );
        let pixels = page.to_rgba(0);
        assert_eq!(&pixels[0..4], &[0, 0, 0, 255]);
        assert_eq!(&pixels[4..8], &[255, 0, 0, 255]);
        assert_eq!(pixels[11], 0);
    }

    #[test]
    fn rejects_bank_counts_that_cannot_fit() {
        // 0x0080_0000 banks of 256 two-byte colours is 2^32 bytes: it wrapped to 0 in 32-bit arithmetic.
        for (count, colors) in [
            (0x0080_0000u32, 256),
            (0x0800_0000, 16),
            (u32::MAX, 256),
            (0, 16),
        ] {
            let mut data = count.to_le_bytes().to_vec();
            data.extend([0; 32]);
            assert!(palette_banks(&data, colors).is_err(), "{count} banks");
        }
    }

    #[test]
    fn unpacks_4_bit_pages_low_nibble_first() {
        let mut page = vec![0u8; 32768];
        page[0] = 0x21;
        let clut = palette(2, 16, |i| i as u16);
        let data = iff::build(b"PSXT", &[(b"TP03", &page), (b"CL03", &clut)]);
        let file = parse(&data).unwrap();
        let page = &file.pages[0];
        assert_eq!(page.number, 3);
        assert_eq!(page.depth, Depth::Bits4);
        assert_eq!(&page.indices[..3], &[1, 2, 0]);
        assert_eq!(page.banks.len(), 2);
        assert_eq!(page.indices.len(), PAGE_SIZE * PAGE_SIZE);
    }

    #[test]
    fn colours_expand_to_full_range() {
        assert_eq!(rgba(0x7fff), [255, 255, 255, 255]);
        assert_eq!(rgba(31 << 10), [0, 0, 255, 255]);
        assert_eq!(rgba(0), [0, 0, 0, 255]);
        assert_eq!(rgba(TRANSPARENT)[3], 0);
        assert_eq!(rgba(TRANSPARENT | 0x8000)[3], 0);
    }

    #[test]
    fn rejects_a_page_without_palette() {
        let data = iff::build(b"PSXT", &[(b"TP00", &vec![0u8; 65536])]);
        assert!(parse(&data).is_err());
    }
}
