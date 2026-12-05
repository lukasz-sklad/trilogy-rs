//! The container most files use, in the style of IFF: `FORM`, a big-endian size, a four-character kind, then
//! chunks (four-character id, big-endian size, the data, and a pad byte after an odd size).

use crate::{Error, Result, u32be};

pub type FourCc = [u8; 4];

#[derive(Debug, Clone)]
pub struct Form<'a> {
    pub kind: FourCc,
    pub chunks: Vec<Chunk<'a>>,
}

#[derive(Debug, Clone, Copy)]
pub struct Chunk<'a> {
    pub id: FourCc,
    pub data: &'a [u8],
}

pub fn is_form(data: &[u8]) -> bool {
    data.len() >= 12 && &data[..4] == b"FORM"
}

pub fn parse(data: &[u8]) -> Result<Form<'_>> {
    if !is_form(data) {
        return Err(Error::new("not a FORM container"));
    }
    let size = u32be(data, 4)?;
    if size < 4 {
        return Err(Error::new(format!(
            "FORM declares {size} bytes, too few for its kind"
        )));
    }
    let end = usize::try_from(size)
        .ok()
        .and_then(|size| size.checked_add(8))
        .filter(|&end| end <= data.len())
        .ok_or_else(|| {
            Error::new(format!(
                "FORM declares {size} bytes after its header, the data has {}",
                data.len() - 8
            ))
        })?;
    let kind = data[8..12].try_into().expect("12 bytes checked");
    let mut chunks = Vec::new();
    let mut at = 12;
    while at < end {
        if at + 8 > end {
            return Err(Error::new(format!("chunk header cut short at offset {at}")));
        }
        let id: FourCc = data[at..at + 4].try_into().expect("8 bytes checked");
        let size = u32be(data, at + 4)? as usize;
        let start = at + 8;
        let stop = start
            .checked_add(size)
            .filter(|&stop| stop <= end)
            .ok_or_else(|| {
                Error::new(format!(
                    "chunk {} at offset {at} runs past the end",
                    fourcc(&id)
                ))
            })?;
        chunks.push(Chunk {
            id,
            data: &data[start..stop],
        });
        at = stop + (size & 1);
        if at > end {
            return Err(Error::new(format!(
                "chunk {} at offset {} has an odd size and no pad byte at offset {stop}",
                fourcc(&id),
                start - 8
            )));
        }
    }
    Ok(Form { kind, chunks })
}

impl<'a> Form<'a> {
    pub fn chunk(&self, id: &FourCc) -> Option<&Chunk<'a>> {
        self.chunks.iter().find(|c| &c.id == id)
    }

    /// The chunks whose id starts with `prefix` and ends in a number (`F000`, `TP01`...), with that number.
    pub fn numbered(&self, prefix: &[u8]) -> Vec<(u32, &Chunk<'a>)> {
        self.chunks
            .iter()
            .filter_map(|c| {
                let rest = c.id.strip_prefix(prefix)?;
                let digits = std::str::from_utf8(rest).ok()?;
                (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| (digits.parse().ok(), c))
            })
            .filter_map(|(n, c)| Some((n?, c)))
            .collect()
    }
}

/// A four-character code as text, with anything unprintable shown as `?`.
pub fn fourcc(id: &FourCc) -> String {
    id.iter()
        .map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '?'
            }
        })
        .collect()
}

/// Builds a FORM, for tests (here and in other crates).
pub fn build(kind: &FourCc, chunks: &[(&FourCc, &[u8])]) -> Vec<u8> {
    let mut body = kind.to_vec();
    for (id, data) in chunks {
        body.extend_from_slice(*id);
        body.extend_from_slice(&(data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
        if data.len() % 2 == 1 {
            body.push(0);
        }
    }
    let mut out = b"FORM".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_damaged_sizes() {
        // A size that overflows the end offset, one too small for the kind, and an odd chunk without its pad byte.
        let mut huge = b"FORM\xff\xff\xff\xffPSXT".to_vec();
        huge.extend([0; 8]);
        assert!(parse(&huge).is_err());
        assert!(parse(b"FORM\0\0\0\x03PSXT").is_err());
        let unpadded = b"FORM\0\0\0\x0dTESTABCD\0\0\0\x01x";
        assert!(parse(unpadded).is_err());
        let padded = b"FORM\0\0\0\x0eTESTABCD\0\0\0\x01x\0";
        assert_eq!(padded.len(), 22);
        assert_eq!(parse(padded).unwrap().chunks[0].data, b"x");
        assert!(parse(b"FORM\0\0\0\x04TEST").unwrap().chunks.is_empty());
    }

    #[test]
    fn reads_chunks_with_padding() {
        let data = build(b"TEST", &[(b"ODD0", &[1, 2, 3]), (b"EVN1", &[4, 5])]);
        let form = parse(&data).unwrap();
        assert_eq!(&form.kind, b"TEST");
        assert_eq!(form.chunks.len(), 2);
        assert_eq!(form.chunks[0].data, &[1, 2, 3]);
        assert_eq!(form.chunk(b"EVN1").unwrap().data, &[4, 5]);
        let numbered = form.numbered(b"EVN");
        assert_eq!(numbered.len(), 1);
        assert_eq!(numbered[0].0, 1);
    }

    #[test]
    fn rejects_truncated_data() {
        let mut data = build(b"TEST", &[(b"DATA", &[0; 16])]);
        data.truncate(data.len() - 4);
        assert!(parse(&data).is_err());
        assert!(parse(b"RIFF....AVI ").is_err());
    }
}
