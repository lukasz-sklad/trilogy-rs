//! Compressed sprites (`GFX/*.B16` and `NME/*.B16`): LZSS-compressed indexed pixel frames and 256-colour 15-bit
//! palettes (`C000`).

use crate::psxt;
use crate::{Error, Result, u16le};

/// Largest frame accepted when decoding a stream of unknown size (256 × 256 pixels).
const MAX_FRAME: usize = 256 * 256;
/// Upper bound on streams and total decoded pixel bytes within one `Fnnn` chunk.
const MAX_STREAMS: usize = 512;
const MAX_CHUNK_DECODED: usize = 4 * 1024 * 1024;

/// Decodes one LZSS stream from `data` starting at `start`, returning the decompressed bytes and the byte offset
/// immediately after the end-of-stream marker.
fn decode_lzss(data: &[u8], start: usize, limit: usize) -> Result<(Vec<u8>, usize)> {
    let mut out = Vec::new();
    let mut p = start;
    let mut mask = 0u32;
    let next_byte = |p: &mut usize, decoded: usize| -> Result<u8> {
        let b = *data.get(*p).ok_or_else(|| {
            Error::new(format!(
                "truncated sprite stream starting at {start}: ended at offset {} after {decoded} decoded bytes (of {} total)",
                *p,
                data.len()
            ))
        })?;
        *p += 1;
        Ok(b)
    };
    loop {
        mask >>= 1;
        if (mask & 0xff00) == 0 {
            mask = 0xff00 | u32::from(next_byte(&mut p, out.len())?);
        }
        if (mask & 1) == 0 {
            if out.len() >= limit {
                return Err(Error::new(format!(
                    "sprite stream starting at {start} exceeds limit {limit} bytes at offset {p} ({} decoded)",
                    out.len()
                )));
            }
            let b = next_byte(&mut p, out.len())?;
            out.push(b);
            continue;
        }
        let code = next_byte(&mut p, out.len())?;
        let (distance, count) = if code >= 96 {
            (256 - usize::from(code), 2)
        } else {
            let low = usize::from(next_byte(&mut p, out.len())?);
            let distance = ((usize::from(code) & 15) << 8) | low;
            if distance == 0 {
                break;
            }
            let kind = code >> 4;
            let count = if kind == 5 {
                usize::from(next_byte(&mut p, out.len())?) + 8
            } else {
                usize::from(kind) + 3
            };
            (distance, count)
        };
        if distance == 0 || distance > out.len() {
            return Err(Error::new(format!(
                "invalid back-reference in sprite stream starting at {start}: distance {distance} with {} bytes decoded (offset {p})",
                out.len()
            )));
        }
        if out.len() + count > limit {
            return Err(Error::new(format!(
                "sprite stream starting at {start} exceeds limit {limit} bytes at offset {p}: {} + {count}",
                out.len()
            )));
        }
        for _ in 0..count {
            let b = out[out.len() - distance];
            out.push(b);
        }
    }
    Ok((out, p))
}

/// Decodes a sprite frame of `expected` pixels starting at `start` in `data` (or takes raw pixels directly when an
/// uncompressed tail frame has exact length `expected`).
pub fn decode_frame(data: &[u8], start: usize, expected: usize) -> Result<Vec<u8>> {
    if data.len().checked_sub(start) == Some(expected) {
        return Ok(data[start..].to_vec());
    }
    let (out, _) = decode_lzss(data, start, expected)?;
    if out.len() != expected {
        return Err(Error::new(format!(
            "sprite frame decoded to {} bytes, expected {expected}",
            out.len()
        )));
    }
    Ok(out)
}

/// Decodes all back-to-back 4-byte-aligned LZSS streams inside a sprite chunk (`Fnnn`).
pub fn decode_streams(data: &[u8]) -> Result<Vec<Vec<u8>>> {
    let mut frames = Vec::new();
    let mut p = 0;
    let mut total = 0usize;
    while p < data.len() {
        if frames.len() >= MAX_STREAMS {
            return Err(Error::new(format!(
                "sprite chunk has more than {MAX_STREAMS} streams at offset {p}"
            )));
        }
        let remaining = MAX_CHUNK_DECODED.saturating_sub(total);
        let limit = MAX_FRAME.min(remaining);
        let (frame, end) = decode_lzss(data, p, limit).map_err(|error| {
            Error::new(format!(
                "stream {} at chunk offset {p}: {error}",
                frames.len()
            ))
        })?;
        total += frame.len();
        frames.push(frame);
        p = (end + 3) & !3;
    }
    Ok(frames)
}

/// How the final frame in a sprite chunk (`Fnnn`) is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailFrame {
    /// Every frame in the chunk, including the last, is an LZSS stream.
    Lzss,
    /// The final frame in the chunk is stored uncompressed as raw palette indices (used by `BURSTER.B16 F004`).
    Raw,
}

/// Decodes a sprite chunk (`Fnnn`) whose streams have known pixel sizes `expected`. When `tail` is
/// [`TailFrame::Raw`], the final frame is read as uncompressed palette indices matching `size` bytes.
pub fn decode_chunk_frames(
    data: &[u8],
    expected: &[usize],
    tail: TailFrame,
) -> Result<Vec<Vec<u8>>> {
    if expected.len() > MAX_STREAMS {
        return Err(Error::new(format!(
            "sprite chunk requests {} frames, exceeds {MAX_STREAMS} stream limit",
            expected.len()
        )));
    }
    let total: usize = expected.iter().try_fold(0usize, |acc, &n| {
        acc.checked_add(n)
            .filter(|&sum| sum <= MAX_CHUNK_DECODED)
            .ok_or_else(|| Error::new("sprite chunk total decoded size exceeds limit"))
    })?;
    let _ = total;
    let mut frames = Vec::with_capacity(expected.len());
    let mut p = 0;
    for (i, &size) in expected.iter().enumerate() {
        if tail == TailFrame::Raw && i + 1 == expected.len() {
            let tail_bytes = data.get(p..).ok_or_else(|| {
                Error::new(format!(
                    "raw tail frame {i} offset {p} exceeds chunk length {}",
                    data.len()
                ))
            })?;
            if tail_bytes.len() != size {
                return Err(Error::new(format!(
                    "raw tail frame {i} at chunk offset {p} has {} bytes, expected {size}",
                    tail_bytes.len()
                )));
            }
            frames.push(tail_bytes.to_vec());
            break;
        }
        let (frame, end) = decode_lzss(data, p, size)
            .map_err(|error| Error::new(format!("stream {i} at chunk offset {p}: {error}")))?;
        if frame.len() != size {
            return Err(Error::new(format!(
                "stream {i} at chunk offset {p} decoded to {} bytes, expected {size}",
                frame.len()
            )));
        }
        frames.push(frame);
        p = (end + 3) & !3;
    }
    Ok(frames)
}

/// Parses a `.B16` sprite palette chunk (`C000`: 256 little-endian 15-bit colours) into RGBA pixels, with index 0
/// transparent.
pub fn parse_palette_16(data: &[u8]) -> Result<Vec<[u8; 4]>> {
    if data.len() != 512 {
        return Err(Error::new(format!(
            "sprite palette is {} bytes, expected 512",
            data.len()
        )));
    }
    let mut colours = Vec::with_capacity(256);
    for i in 0..256 {
        let c = u16le(data, i * 2)?;
        colours.push(if i == 0 { [0, 0, 0, 0] } else { psxt::rgba(c) });
    }
    Ok(colours)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_literals_short_long_and_extended_matches() {
        // Stream:
        // 1-2: literals 'A', 'B'
        // 3: short match distance 2 (code = 256 - 2 = 254 >= 96), count 2 -> "ABAB"
        // 4: long match (kind 1 => count 4, dist 4 -> code = 0x10, low = 4) -> "ABABABAB"
        // 5: extended match (kind 5 => count = 0 + 8 = 8, dist 2 -> code = 0x50, low = 2, ext = 0) -> "AB" * 8 (16 bytes)
        // 6: end marker (code = 0x00, low = 0x00)
        // mask bits (LSB first): 0, 0, 1, 1, 1, 1 -> 0b0011_1100 = 0x3c
        let stream = [0x3c, b'A', b'B', 254, 0x10, 4, 0x50, 2, 0, 0x00, 0x00];
        assert_eq!(decode_frame(&stream, 0, 16).unwrap(), b"ABABABABABABABAB");
    }

    #[test]
    fn decodes_back_to_back_aligned_streams_and_uncompressed_tail() {
        // Two streams: "XY" (mask=0b100 = 0x04, end=0,0 => 5 bytes -> aligned to 8) and "Z" (4 bytes).
        let data = [
            0x04, b'X', b'Y', 0x00, 0x00, 0, 0, 0, // stream 0 + 3 padding bytes
            0x02, b'Z', 0x00, 0x00, // stream 1
        ];
        let streams = decode_streams(&data).unwrap();
        assert_eq!(streams, vec![b"XY".to_vec(), b"Z".to_vec()]);

        // Uncompressed exact-size tail frame.
        assert_eq!(decode_frame(&[1, 2, 3, 4], 1, 3).unwrap(), vec![2, 3, 4]);

        // Mixed chunk: LZSS stream followed by an uncompressed tail frame.
        let mut mixed = vec![0x04, b'X', b'Y', 0x00, 0x00, 0, 0, 0];
        mixed.extend_from_slice(b"TAIL");
        let frames = decode_chunk_frames(&mixed, &[2, 4], TailFrame::Raw).unwrap();
        assert_eq!(frames, vec![b"XY".to_vec(), b"TAIL".to_vec()]);
        assert!(decode_chunk_frames(&mixed, &[2, 5], TailFrame::Raw).is_err());
        assert!(decode_chunk_frames(&mixed, &[2, 4], TailFrame::Lzss).is_err());

        // Regression: a 7-byte LZSS stream whose compressed byte length equals its decoded size (7) must
        // still be LZSS-decoded under TailFrame::Lzss rather than treated as raw pixels.
        let same_len_lzss = [0x1e, 65, 255, 255, 255, 0, 0];
        assert_eq!(
            decode_chunk_frames(&same_len_lzss, &[7], TailFrame::Lzss).unwrap(),
            vec![vec![65; 7]]
        );

        // Regression: alignment advancing past the end of a truncated chunk returns Err instead of panicking,
        // while an empty raw tail aligned right at `data.len()` remains valid.
        assert!(decode_chunk_frames(&[0x01, 0, 0], &[0, 0], TailFrame::Raw).is_err());
        assert_eq!(
            decode_chunk_frames(&[0x01, 0, 0, 0], &[0, 0], TailFrame::Raw).unwrap(),
            vec![vec![], vec![]]
        );
    }

    #[test]
    fn rejects_invalid_streams_and_palettes() {
        // Distance past output start: error includes offset and distance.
        let err = decode_frame(&[0x01, 254, 0, 0], 0, 2)
            .unwrap_err()
            .to_string();
        assert!(err.contains("distance 2"), "{err}");
        assert!(err.contains("offset"), "{err}");
        // Truncated stream: error mentions truncation and offset.
        let err = decode_frame(&[0x00, 1], 0, 4).unwrap_err().to_string();
        assert!(err.contains("truncated") && err.contains("offset"), "{err}");
        // Decoded size mismatch.
        assert!(decode_frame(&[0x02, b'A', 0, 0], 0, 2).is_err());
        // Too many empty streams in one chunk are rejected cleanly before exhausting memory.
        let many = [0x01u8, 0x00, 0x00, 0x00].repeat(MAX_STREAMS + 1);
        let err = decode_streams(&many).unwrap_err().to_string();
        assert!(err.contains(&MAX_STREAMS.to_string()), "{err}");
        // Wrong palette size.
        assert!(parse_palette_16(&[0; 510]).is_err());

        let mut pal = vec![0u8; 512];
        pal[0..2].copy_from_slice(&0x7fffu16.to_le_bytes()); // index 0 stays clear
        pal[2..4].copy_from_slice(&0x001fu16.to_le_bytes()); // index 1 red
        let parsed = parse_palette_16(&pal).unwrap();
        assert_eq!(parsed[0], [0, 0, 0, 0]);
        assert_eq!(parsed[1], [255, 0, 0, 255]);
    }
}
