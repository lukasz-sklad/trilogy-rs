//! Sound effects (`SFX/*.RAW`): headerless unsigned 8-bit mono PCM, silence at 0x80. The files do not store
//! their rate; `DEFAULT_RATE` is a guess to confirm by ear. Each level lists the effects it loads in
//! `SFX/<level>SFX.TXT`: one DOS path and a number (a flag) a line.

use crate::{Error, Result};

pub const DEFAULT_RATE: u32 = 11_025;

/// Unsigned 8-bit mono PCM as a WAV file. Fails on a rate of 0 or more samples than a WAV header can count.
pub fn wav(samples: &[u8], rate: u32) -> Result<Vec<u8>> {
    if rate == 0 {
        return Err(Error::new("a sample rate of 0 Hz"));
    }
    let length = u32::try_from(samples.len()).ok();
    let (Some(length), Some(riff_size)) =
        (length, length.and_then(|n| n.checked_add(36 + (n & 1))))
    else {
        return Err(Error::new(format!(
            "{} samples do not fit in a WAV file",
            samples.len()
        )));
    };
    let mut out = Vec::with_capacity(44 + samples.len() + 1);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes()); // bytes a second
    out.extend_from_slice(&1u16.to_le_bytes()); // bytes a frame
    out.extend_from_slice(&8u16.to_le_bytes()); // bits a sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(samples);
    if samples.len() % 2 == 1 {
        out.push(0);
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundListEntry {
    /// The file name, upper case, as it is in `SFX/`.
    pub file: String,
    pub flag: u32,
}

/// The list's lines, up to the DOS end-of-file mark (Ctrl-Z, 0x1A) if it has one.
pub fn parse_sound_list(text: &str) -> Result<Vec<SoundListEntry>> {
    let text = text.split('\u{1a}').next().unwrap_or_default();
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut parts = line.split_whitespace();
            let path = parts.next().unwrap_or_default();
            let flag = parts
                .next()
                .and_then(|f| f.parse().ok())
                .ok_or_else(|| Error::new(format!("no flag after the path in {line:?}")))?;
            let file = path
                .rsplit(['\\', '/', ':'])
                .next()
                .unwrap_or(path)
                .to_ascii_uppercase();
            Ok(SoundListEntry { file, flag })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_wav_header() {
        let out = wav(&[0x80, 0x90, 0x70], 22050).unwrap();
        assert_eq!(&out[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(out[4..8].try_into().unwrap()), 40);
        assert_eq!(u32::from_le_bytes(out[24..28].try_into().unwrap()), 22050);
        assert_eq!(u32::from_le_bytes(out[40..44].try_into().unwrap()), 3);
        assert_eq!(out.len(), 48);
        assert!(wav(&[0x80], 0).is_err());
    }

    #[test]
    fn reads_a_sound_list() {
        let list =
            parse_sound_list("X:cd\\sfx\\0001test.raw 0\r\nX:cd\\sfx\\0002loop.raw 1\r\n\r\n")
                .unwrap();
        assert_eq!(
            list[0],
            SoundListEntry {
                file: "0001TEST.RAW".into(),
                flag: 0
            }
        );
        assert_eq!(list[1].flag, 1);
        assert!(parse_sound_list("no-flag.raw").is_err());
        let ended = parse_sound_list("X:cd\\sfx\\0001test.raw 0\r\n\u{1a}").unwrap();
        assert_eq!(ended.len(), 1);
    }
}
