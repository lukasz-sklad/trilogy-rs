//! Sound effects and music. The level's `SFX/<level>SFX.TXT` lists the game's own sound bank: the first 29
//! slots are the shared weapon and player sounds, the rest the level's doors, pickups, explosions and creature
//! cries. Each file is headerless unsigned 8-bit mono PCM at 11025 Hz (silence at 0x80), as the recovered host
//! mixer plays it. Music is the disc's own CD audio: `Music/alien-NN.ogg` (or `alien-NN.ogg`) is preferred;
//! PCM WAV rips at `Music/trackNN.wav` (or `trackNN.wav`) remain supported. Tracks loop like the original,
//! and the level-to-track mapping comes from the original table (recovered from `TRILOGY.EXE` at 0xac040).
//!
//! The mixer follows the game's recovered host mixer: a fixed pool of voices, stereo pan from the listener's
//! yaw, distance gain `1/(1 + d/1400)` for placed sounds, the weapon rule that re-fires cut their own tail and
//! stop looping ones, and ambient sounds keyed by their source. Pausing silences the gameplay voices without
//! forgetting them (a vent keeps hissing when the window comes back). The browser uses the same mixer through
//! Web Audio; playback starts after the player interacts with the game canvas.

use std::collections::HashMap;
use std::sync::Arc;

use trilogy_formats::sound::{self, Wav};

pub use cue::Cue;

/// The mixer's own output rate when the device has none to say.
pub const OUTPUT_RATE: u32 = 48_000;
/// The game's own sample rate for the RAW effects.
pub const SAMPLE_RATE: u32 = 11_025;
/// The most voices at once (the game's own pool).
pub const VOICES: usize = 16;
/// The most ambient voices at once.
pub const AMBIENT: usize = 8;
/// Placed sounds are heard no farther than this.
pub const REACH: f32 = 8192.0;

/// One decoded sound: `f32` samples at its own rate, 1 or 2 channels.
#[derive(Debug, Clone)]
pub struct Sound {
    pub samples: Vec<f32>,
    pub rate: u32,
    pub channels: u16,
}

// Validate the Vorbis setup packet before lewton parses it. lewton 0.10.2
// calculates lookup1_values(entries, dimensions) without handling dimensions == 0,
// which can request a multi-gigabyte allocation from an untrusted setup header.
fn validate_ogg_setup(bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Cursor;

    let mut packets = ogg::PacketReader::new(Cursor::new(bytes));
    let first = packets.read_packet_expected()?;
    let serial = first.stream_serial();
    let ident = lewton::header::read_header_ident(&first.data)?;
    let comment = packets.read_packet_expected()?;
    if comment.stream_serial() != serial {
        anyhow::bail!("Ogg Vorbis headers are not in one logical stream");
    }
    validate_vorbis_comment(&comment.data)?;
    let setup = packets.read_packet_expected()?;
    if setup.stream_serial() != serial {
        anyhow::bail!("Ogg Vorbis setup header belongs to another logical stream");
    }
    validate_vorbis_codebooks(&setup.data)?;
    lewton::header::read_header_setup(
        &setup.data,
        ident.audio_channels,
        (ident.blocksize_0, ident.blocksize_1),
    )?;
    Ok(())
}

fn validate_vorbis_comment(packet: &[u8]) -> anyhow::Result<()> {
    if packet.len() < 12 || packet[0] != 3 || &packet[1..7] != b"vorbis" {
        anyhow::bail!("invalid Vorbis comment header");
    }
    let mut offset = 7usize;
    let vendor_len = u32::from_le_bytes(packet[offset..offset + 4].try_into()?) as usize;
    offset += 4;
    if vendor_len > 1_048_576
        || offset
            .checked_add(vendor_len)
            .is_none_or(|end| end + 4 > packet.len())
    {
        anyhow::bail!("invalid or oversized Vorbis vendor string");
    }
    offset += vendor_len;
    let count = u32::from_le_bytes(packet[offset..offset + 4].try_into()?) as usize;
    offset += 4;
    if count > 4096 {
        anyhow::bail!("Vorbis comment count exceeds the limit");
    }
    for _ in 0..count {
        let end_len = offset
            .checked_add(4)
            .ok_or_else(|| anyhow::anyhow!("Vorbis comment offset overflow"))?;
        let length_bytes: [u8; 4] = packet
            .get(offset..end_len)
            .ok_or_else(|| anyhow::anyhow!("truncated Vorbis comment length"))?
            .try_into()?;
        let length = u32::from_le_bytes(length_bytes) as usize;
        offset = end_len;
        if length > 1_048_576
            || offset
                .checked_add(length)
                .is_none_or(|end| end > packet.len())
        {
            anyhow::bail!("invalid or oversized Vorbis comment");
        }
        offset += length;
    }
    if packet.get(offset) != Some(&1) {
        anyhow::bail!("invalid Vorbis comment framing bit");
    }
    Ok(())
}

fn validate_vorbis_codebooks(packet: &[u8]) -> anyhow::Result<()> {
    let mut bits = VorbisBits {
        bytes: packet,
        position: 0,
    };
    if bits.read(8)? != 5
        || bits.read(32)? != u32::from_le_bytes(*b"vorb")
        || bits.read(16)? != u32::from(u16::from_le_bytes(*b"is"))
    {
        anyhow::bail!("invalid Vorbis setup packet signature");
    }
    let count = bits.read(8)? as usize + 1;
    let mut total_entries = 0usize;
    for _ in 0..count {
        if bits.read(24)? != 0x564342 {
            anyhow::bail!("invalid Vorbis codebook sync pattern");
        }
        let dimensions = bits.read(16)? as usize;
        let entries = bits.read(24)? as usize;
        if dimensions == 0 || entries == 0 || entries > 65_536 {
            anyhow::bail!("unsafe Vorbis codebook dimensions or entry count");
        }
        total_entries = total_entries
            .checked_add(entries)
            .ok_or_else(|| anyhow::anyhow!("Vorbis codebook entry count overflow"))?;
        if total_entries > 1_048_576 {
            anyhow::bail!("Vorbis setup exceeds the codebook entry limit");
        }
        let ordered = bits.read(1)? != 0;
        if ordered {
            let mut length = bits.read(5)?;
            let mut current = 0usize;
            while current < entries {
                let width = usize::BITS - (entries - current).leading_zeros();
                let run = bits.read(width)? as usize;
                if run > entries - current {
                    anyhow::bail!("invalid ordered Vorbis codebook lengths");
                }
                current += run;
                length += 1;
                if length > 32 {
                    anyhow::bail!("invalid Vorbis codeword length");
                }
            }
        } else {
            let sparse = bits.read(1)? != 0;
            for _ in 0..entries {
                if !sparse || bits.read(1)? != 0 {
                    bits.skip(5)?;
                }
            }
        }
        let lookup_type = bits.read(4)?;
        if lookup_type > 2 {
            anyhow::bail!("invalid Vorbis codebook lookup type");
        }
        if lookup_type != 0 {
            bits.skip(32 + 32)?;
            let value_bits = bits.read(4)? + 1;
            bits.skip(1)?;
            let lookup_values = if lookup_type == 1 {
                vorbis_lookup1_values(entries, dimensions)
            } else {
                entries
                    .checked_mul(dimensions)
                    .ok_or_else(|| anyhow::anyhow!("Vorbis lookup size overflow"))?
            };
            let decoded_values = entries
                .checked_mul(dimensions)
                .ok_or_else(|| anyhow::anyhow!("Vorbis decoded codebook size overflow"))?;
            if lookup_values > 1_048_576 || decoded_values > 1_048_576 {
                anyhow::bail!("Vorbis codebook lookup exceeds the allocation limit");
            }
            bits.skip(
                lookup_values
                    .checked_mul(value_bits as usize)
                    .ok_or_else(|| anyhow::anyhow!("Vorbis lookup bit count overflow"))?,
            )?;
        }
    }
    Ok(())
}

fn vorbis_lookup1_values(entries: usize, dimensions: usize) -> usize {
    let mut low = 1usize;
    let mut high = entries.min(65_536);
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        let fits = (0..dimensions)
            .try_fold(1usize, |value, _| value.checked_mul(mid))
            .is_some_and(|value| value <= entries);
        if fits {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    low
}

struct VorbisBits<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl VorbisBits<'_> {
    fn read(&mut self, count: u32) -> anyhow::Result<u32> {
        if count > 32
            || self
                .position
                .checked_add(count as usize)
                .is_none_or(|end| end > self.bytes.len().saturating_mul(8))
        {
            anyhow::bail!("truncated Vorbis setup header");
        }
        let mut value = 0u32;
        for bit in 0..count {
            let offset = self.position + bit as usize;
            value |= u32::from((self.bytes[offset / 8] >> (offset % 8)) & 1) << bit;
        }
        self.position += count as usize;
        Ok(value)
    }

    fn skip(&mut self, count: usize) -> anyhow::Result<()> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| anyhow::anyhow!("Vorbis setup bit offset overflow"))?;
        if end > self.bytes.len().saturating_mul(8) {
            anyhow::bail!("truncated Vorbis setup header");
        }
        self.position = end;
        Ok(())
    }
}

impl Sound {
    /// The game's RAW effects: unsigned 8-bit mono at 11025 Hz, silence at 0x80.
    pub fn from_raw(samples: &[u8]) -> Self {
        Self {
            samples: samples
                .iter()
                .map(|sample| (*sample as f32 - 128.0) / 128.0)
                .collect(),
            rate: SAMPLE_RATE,
            channels: 1,
        }
    }

    /// A PCM WAV track.
    pub fn from_wav(wav: Wav) -> Self {
        Self {
            samples: wav.samples,
            rate: wav.rate,
            channels: wav.channels,
        }
    }

    /// Decodes an Ogg Vorbis music track to interleaved floating-point samples.
    pub fn from_ogg(bytes: &[u8]) -> anyhow::Result<Self> {
        validate_ogg_setup(bytes)?;
        let mut stream = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(bytes))?;
        let channels = u16::from(stream.ident_hdr.audio_channels);
        let rate = stream.ident_hdr.audio_sample_rate;
        if rate == 0 || !matches!(channels, 1 | 2) {
            anyhow::bail!("unsupported Ogg Vorbis stream: {rate} Hz, {channels} channels");
        }

        // Bound decoded PCM to 64 MiB so a small compressed file cannot exhaust memory while loading a level.
        const MAX_DECODED_SAMPLES: usize = 64 * 1024 * 1024 / std::mem::size_of::<f32>();
        let mut samples = Vec::new();
        while let Some(packet) = stream.read_dec_packet_itl()? {
            if stream.ident_hdr.audio_sample_rate != rate
                || u16::from(stream.ident_hdr.audio_channels) != channels
            {
                anyhow::bail!("Ogg Vorbis stream parameters changed while decoding");
            }
            if samples.len().saturating_add(packet.len()) > MAX_DECODED_SAMPLES {
                anyhow::bail!("Ogg Vorbis track exceeds the 64 MiB decoded audio limit");
            }
            samples.extend(packet.into_iter().map(|sample| sample as f32 / 32768.0));
        }
        if samples.is_empty() || !samples.len().is_multiple_of(channels as usize) {
            anyhow::bail!("unsupported or empty Ogg Vorbis stream: {rate} Hz, {channels} channels");
        }
        Ok(Self {
            samples,
            rate,
            channels,
        })
    }

    /// The sound's length in frames (samples per channel).
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels)
    }
}

/// The game's sound bank: the level list's order (slots), with each file's name looked up for events.
#[derive(Debug, Default)]
pub struct Bank {
    pub slots: Vec<Option<Arc<Sound>>>,
    by_name: HashMap<String, usize>,
    /// The entries the level list named but whose files were not there.
    pub missing: usize,
}

impl Bank {
    /// Builds the bank from the level's sound list (`SFX/<level>SFX.TXT`), reading `SFX/` for each RAW file.
    pub fn load(text: &str, read: &mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Self {
        let Ok(list) = sound::parse_sound_list(text) else {
            return Self::default();
        };
        let mut bank = Self::default();
        for entry in list {
            let slot = bank.slots.len();
            bank.by_name
                .entry(entry.file.trim_end_matches(".RAW").to_ascii_lowercase())
                .or_insert(slot);
            let Some(bytes) = read(&format!("SFX/{}", entry.file)) else {
                bank.slots.push(None);
                bank.missing += 1;
                continue;
            };
            let sound = Sound::from_raw(&bytes);
            bank.slots
                .push((sound.frames() > 0).then(|| Arc::new(sound)));
        }
        bank
    }

    /// The slot a sound file is loaded in, by its name without the extension (as the game's list spells it).
    pub fn slot(&self, name: &str) -> Option<usize> {
        self.by_name.get(&name.to_ascii_lowercase()).copied()
    }
}

/// One playing voice, as the recovered host mixer keeps it.
#[derive(Debug, Clone)]
struct Voice {
    sound: Arc<Sound>,
    position: f64,
    gain: f32,
    pan: f32,
    looping: bool,
    weapon: bool,
    menu: bool,
    ambient: Option<u32>,
    spatial: Option<(f32, f32)>,
}

impl Voice {
    fn frames(&self) -> usize {
        self.sound.frames()
    }

    fn finished(&self) -> bool {
        !self.looping && self.position >= self.frames() as f64
    }

    /// The gain after the distance falloff (the ambient pool compares these).
    fn effective_gain(&self, listener_x: f32, listener_z: f32) -> f32 {
        match self.spatial {
            Some((x, z)) => {
                let dx = x - listener_x;
                let dz = z - listener_z;
                let distance = (dx * dx + dz * dz).sqrt().max(1.0);
                self.gain / (1.0 + distance / 1400.0)
            }
            None => self.gain,
        }
    }
}

/// The headless mixing core: voices, listener and volumes. Tested without a device.
#[derive(Debug, Default)]
pub struct Mixer {
    voices: Vec<Voice>,
    music: Option<Arc<Sound>>,
    music_playing: bool,
    /// Where the music plays on, across output buffers.
    music_position: f64,
    pub sfx_volume: f32,
    pub music_volume: f32,
    paused: bool,
    /// The output device's rate (the mix resamples to it).
    pub output_rate: u32,
    listener_x: f32,
    listener_z: f32,
    listener_yaw: f32,
}

impl Mixer {
    /// The mixer at its usual rate.
    pub fn new() -> Self {
        Self {
            output_rate: OUTPUT_RATE,
            sfx_volume: 1.0,
            music_volume: 1.0,
            ..Self::default()
        }
    }

    /// Where the listener stands and looks (the camera), for pan and distance.
    pub fn set_listener(&mut self, x: f32, z: f32, yaw: f32) {
        self.listener_x = x;
        self.listener_z = z;
        self.listener_yaw = yaw;
    }

    /// Pauses the gameplay audio (menus keep playing); `false` resumes. The voices stay: a vent keeps its loop.
    pub fn pause(&mut self, value: bool) {
        self.paused = value;
    }

    /// Starts or stops the music track (the level's or the menu's, set with [`Mixer::set_music`]).
    pub fn music(&mut self, value: bool) {
        self.music_playing = value;
    }

    /// The looping track to play (a CD track rip); `None` clears it and its cursor.
    pub fn set_music(&mut self, track: Option<Arc<Sound>>) {
        self.music = track.filter(|sound| sound.frames() > 0);
        self.music_position = 0.0;
    }

    /// Pushes a voice; when the pool is full, a priority voice takes the oldest one's place.
    fn push(&mut self, voice: Voice, priority: bool) {
        if self.voices.len() >= VOICES {
            if !priority {
                return;
            }
            self.voices.remove(0);
        }
        self.voices.push(voice);
    }

    /// One centred effect at `gain` and `pan`, from the bank's slot.
    pub fn play(&mut self, bank: &Bank, name: &str, gain: f32, pan: f32) {
        let Some(sound) = bank
            .slot(name)
            .and_then(|slot| bank.slots.get(slot).and_then(Option::as_ref))
        else {
            return;
        };
        self.push(
            Voice {
                sound: Arc::clone(sound),
                position: 0.0,
                gain,
                pan,
                looping: false,
                weapon: false,
                menu: false,
                ambient: None,
                spatial: None,
            },
            false,
        );
    }

    /// One effect placed in the world, panned and faded by where the listener stands.
    pub fn play_at(&mut self, bank: &Bank, name: &str, x: f32, z: f32) {
        let Some(sound) = bank
            .slot(name)
            .and_then(|slot| bank.slots.get(slot).and_then(Option::as_ref))
        else {
            return;
        };
        if self.paused {
            return;
        }
        let dx = x - self.listener_x;
        let dz = z - self.listener_z;
        if dx * dx + dz * dz > REACH * REACH {
            return;
        }
        let same = self
            .voices
            .iter()
            .filter(|voice| {
                Arc::ptr_eq(&voice.sound, sound) && !voice.looping && voice.spatial.is_some()
            })
            .count();
        if same >= 2 {
            return;
        }
        self.push(
            Voice {
                sound: Arc::clone(sound),
                position: 0.0,
                gain: 0.24,
                pan: 0.0,
                looping: false,
                weapon: false,
                menu: false,
                ambient: None,
                spatial: Some((x, z)),
            },
            false,
        );
    }

    /// A weapon sound: a new fire cuts the same sound's tail and ends a looping one (the flamethrower's stop),
    /// but lets a different weapon's sound finish. The pool never grows past its limit: a fire makes way.
    pub fn weapon(&mut self, bank: &Bank, name: &str, looping: bool) {
        let Some(sound) = bank
            .slot(name)
            .and_then(|slot| bank.slots.get(slot).and_then(Option::as_ref))
        else {
            return;
        };
        if self.paused {
            return;
        }
        self.voices
            .retain(|voice| !(voice.weapon && (voice.looping || Arc::ptr_eq(&voice.sound, sound))));
        self.push(
            Voice {
                sound: Arc::clone(sound),
                position: 0.0,
                gain: 0.24,
                pan: 0.0,
                looping,
                weapon: true,
                menu: false,
                ambient: None,
                spatial: None,
            },
            true,
        );
    }

    /// Ends a weapon's looping stream (the flamethrower's stop when the trigger is released).
    pub fn weapon_stop(&mut self, bank: &Bank, name: &str) {
        let Some(sound) = bank
            .slot(name)
            .and_then(|slot| bank.slots.get(slot).and_then(Option::as_ref))
        else {
            return;
        };
        self.voices
            .retain(|voice| !(voice.weapon && Arc::ptr_eq(&voice.sound, sound)));
    }

    /// The menu's own clicks (its two first slots).
    pub fn menu(&mut self, bank: &Bank, event: u32) {
        let Some(sound) = bank.slots.get(event as usize).and_then(Option::as_ref) else {
            return;
        };
        self.voices.retain(|voice| !voice.menu);
        self.push(
            Voice {
                sound: Arc::clone(sound),
                position: 0.0,
                gain: 0.24,
                pan: 0.0,
                looping: false,
                weapon: false,
                menu: true,
                ambient: None,
                spatial: None,
            },
            true,
        );
    }

    /// An ambient loop keyed by its source (a vent): started, moved or stopped; at most [`AMBIENT`] of them, and
    /// a new source replaces the quietest one only when it is louder (after the distance falloff).
    pub fn ambient(&mut self, bank: &Bank, id: u32, name: &str, active: bool, x: f32, z: f32) {
        let found = self
            .voices
            .iter()
            .position(|voice| voice.ambient == Some(id));
        if !active {
            if let Some(index) = found {
                self.voices.remove(index);
            }
            return;
        }
        let Some(sound) = bank
            .slot(name)
            .and_then(|slot| bank.slots.get(slot).and_then(Option::as_ref))
        else {
            return;
        };
        let candidate = Voice {
            sound: Arc::clone(sound),
            position: 0.0,
            gain: 0.3,
            pan: 0.0,
            looping: true,
            weapon: false,
            menu: false,
            ambient: Some(id),
            spatial: Some((x, z)),
        };
        if let Some(index) = found {
            self.voices[index] = candidate;
            return;
        }
        if self.voices.len() >= VOICES {
            return;
        }
        let ambient = self
            .voices
            .iter()
            .filter(|voice| voice.ambient.is_some())
            .count();
        if ambient >= AMBIENT {
            let candidate_gain = candidate.effective_gain(self.listener_x, self.listener_z);
            let quietest = self
                .voices
                .iter()
                .enumerate()
                .filter(|(_, voice)| voice.ambient.is_some())
                .min_by(|a, b| {
                    a.1.effective_gain(self.listener_x, self.listener_z)
                        .total_cmp(&b.1.effective_gain(self.listener_x, self.listener_z))
                })
                .map(|(index, voice)| {
                    (
                        index,
                        voice.effective_gain(self.listener_x, self.listener_z),
                    )
                });
            if let Some((index, gain)) = quietest {
                if candidate_gain > gain {
                    self.voices.remove(index);
                } else {
                    return;
                }
            }
        }
        self.voices.push(candidate);
    }

    /// Mixes `frames` of interleaved stereo into `out`, at the device's rate.
    pub fn fill(&mut self, out: &mut [f32], frames: usize) {
        let rate = self.output_rate as f64;
        for frame in 0..frames {
            let mut mixed = [0.0f32; 2];
            let mut index = 0;
            while index < self.voices.len() {
                if self.voices[index].finished() {
                    self.voices.remove(index);
                    continue;
                }
                if self.paused && !self.voices[index].menu {
                    index += 1;
                    continue;
                }
                let voice = &self.voices[index];
                let frames_total = voice.frames();
                let a = voice.position as usize;
                let b = (a + 1).min(frames_total - 1);
                let t = (voice.position - a as f64) as f32;
                let (mut pan, mut gain) = (voice.pan, voice.gain);
                if let Some((x, z)) = voice.spatial {
                    let dx = x - self.listener_x;
                    let dz = z - self.listener_z;
                    let distance = (dx * dx + dz * dz).sqrt().max(1.0);
                    pan = (-(dx * self.listener_yaw.cos() + dz * self.listener_yaw.sin())
                        / distance)
                        .clamp(-1.0, 1.0);
                    gain = voice.gain / (1.0 + distance / 1400.0);
                }
                let left = (1.0 - pan.max(0.0)) * gain;
                let right = (1.0 + pan.min(0.0)) * gain;
                let volume =
                    if voice.menu || (voice.looping && !voice.weapon && voice.ambient.is_none()) {
                        self.music_volume
                    } else {
                        self.sfx_volume
                    };
                if voice.sound.channels == 2 {
                    mixed[0] += voice.sound.samples[a * 2] * left * volume;
                    mixed[1] += voice.sound.samples[a * 2 + 1] * right * volume;
                } else {
                    let sample = voice.sound.samples[a]
                        + (voice.sound.samples[b] - voice.sound.samples[a]) * t;
                    mixed[0] += sample * left * volume;
                    mixed[1] += sample * right * volume;
                }
                let step = voice.sound.rate as f64 / rate;
                self.voices[index].position += step;
                if self.voices[index].looping {
                    self.voices[index].position %= frames_total as f64;
                }
                index += 1;
            }
            if self.music_playing
                && !self.paused
                && let Some(track) = &self.music
            {
                let frames_total = track.frames();
                let position = self.music_position;
                let a = position as usize;
                let b = (a + 1).min(frames_total - 1);
                let t = (position - a as f64) as f32;
                let (left, right) = if track.channels == 2 {
                    (track.samples[a * 2], track.samples[a * 2 + 1])
                } else {
                    let sample = track.samples[a] + (track.samples[b] - track.samples[a]) * t;
                    (sample, sample)
                };
                mixed[0] += left * 0.22 * self.music_volume;
                mixed[1] += right * 0.22 * self.music_volume;
                self.music_position =
                    (self.music_position + track.rate as f64 / rate) % frames_total as f64;
            }
            out[frame * 2] = mixed[0].clamp(-1.0, 1.0);
            out[frame * 2 + 1] = mixed[1].clamp(-1.0, 1.0);
        }
    }
}

/// The CD track the game's own table (recovered from `TRILOGY.EXE` at 0xac040) plays for a level code:
/// 5 for the first four missions, 6 for the next four, 5, 4, 3, 2 down the campaign, 4 for the end and the
/// hidden levels. The game's CD has the music as tracks 2..17; track 2 the menu theme.
pub fn music_track(code: &str) -> u32 {
    const CAMPAIGN: [&str; 35] = [
        "111", "112", "113", "122", "131", "114", "141", "115", "154", "155", "161", "162", "211",
        "212", "213", "222", "242", "231", "232", "243", "262", "263", "311", "321", "331", "322",
        "351", "352", "323", "371", "353", "324", "381", "325", "391",
    ];
    const TRACKS: [u32; 45] = [
        5, 5, 5, 5, 6, 6, 6, 6, 5, 5, 4, 4, 4, 4, 3, 3, 3, 3, 3, 3, 3, 3, 3, 2, 2, 2, 2, 2, 2, 2,
        2, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4,
    ];
    if let Some(index) = CAMPAIGN.iter().position(|entry| *entry == code) {
        return TRACKS[index];
    }
    if code.len() == 3 && code.starts_with('9') {
        return TRACKS[35];
    }
    0
}

/// What the game's logic asks the audio to do; the scene collects these and the app plays them.
pub mod cue {
    /// One sound event, by the bank's file name (without the extension, as the level list spells it).
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Cue {
        /// A centred effect (picking something up, a switch, a menu click).
        Play(&'static str),
        /// An effect placed in the world (an explosion, a door, a creature), panned and faded from there.
        PlayAt { name: &'static str, x: f32, z: f32 },
        /// A weapon sound: firing cuts the same sound's tail, a looping one is the flamethrower's stream.
        Weapon { name: &'static str, looping: bool },
        /// Ends a weapon's looping stream (the flamethrower's stop when the trigger is released).
        WeaponStop(&'static str),
        /// An ambient loop keyed by its source (a vent), started, moved or stopped.
        Ambient {
            id: u32,
            name: &'static str,
            active: bool,
            x: f32,
            z: f32,
        },
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::sync::{Arc, Mutex};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    use super::{Bank, Cue, Mixer, Sound};

    /// The game's audio: the level's sound bank, and the mixer on the default output device.
    pub struct Audio {
        bank: Bank,
        mixer: Arc<Mutex<Mixer>>,
        /// The output stream, held so it keeps playing.
        #[allow(dead_code)]
        stream: cpal::Stream,
    }

    impl Audio {
        /// Opens the default output device; `None` when the machine has no audio (the game stays silent).
        pub fn new() -> Option<Self> {
            let host = cpal::default_host();
            let device = host.default_output_device()?;
            let config = device.default_output_config().ok()?;
            let channels = config.channels() as usize;
            let rate = config.sample_rate().0;
            let mixer = Arc::new(Mutex::new(Mixer {
                output_rate: rate,
                ..Mixer::new()
            }));
            let stream = match config.sample_format() {
                cpal::SampleFormat::F32 => {
                    let mixer = Arc::clone(&mixer);
                    device
                        .build_output_stream(
                            &config.config(),
                            move |out: &mut [f32], _| {
                                let mut mixer = mixer.lock().unwrap();
                                mix_into(&mut mixer, out, channels);
                            },
                            |error| eprintln!("audio: {error}"),
                            None,
                        )
                        .ok()?
                }
                _ => {
                    let mixer = Arc::clone(&mixer);
                    device
                        .build_output_stream(
                            &config.config(),
                            move |out: &mut [i16], _| {
                                let mut mixer = mixer.lock().unwrap();
                                let frames = (out.len() / channels).min(4096);
                                let mut stereo = [0.0f32; 4096 * 2];
                                mixer.fill(&mut stereo[..frames * 2], frames);
                                for (frame, samples) in out.chunks_exact_mut(channels).enumerate() {
                                    let left = if channels == 1 {
                                        (stereo[frame * 2] + stereo[frame * 2 + 1]) * 0.5
                                    } else {
                                        stereo[frame * 2]
                                    };
                                    samples[0] = (left.clamp(-1.0, 1.0) * 32767.0) as i16;
                                    if channels >= 2 {
                                        samples[1] = (stereo[frame * 2 + 1].clamp(-1.0, 1.0)
                                            * 32767.0)
                                            as i16;
                                    }
                                    for sample in samples.iter_mut().skip(2) {
                                        *sample = 0;
                                    }
                                }
                            },
                            |error| eprintln!("audio: {error}"),
                            None,
                        )
                        .ok()?
                }
            };
            stream.play().ok()?;
            Some(Self {
                bank: Bank::default(),
                mixer,
                stream,
            })
        }

        /// Swaps in the level's sound bank (the old voices go out with it; the device and pause stay).
        pub fn set_bank(&mut self, bank: Bank) {
            if let Ok(mut mixer) = self.mixer.lock() {
                *mixer = Mixer {
                    output_rate: mixer.output_rate,
                    sfx_volume: mixer.sfx_volume,
                    music_volume: mixer.music_volume,
                    paused: mixer.paused,
                    ..Mixer::default()
                };
            }
            self.bank = bank;
        }

        /// Plays one cue from the scene.
        pub fn play_cue(&self, cue: Cue) {
            let mut mixer = self.mixer.lock().unwrap();
            match cue {
                Cue::Play(name) => mixer.play(&self.bank, name, 0.24, 0.0),
                Cue::PlayAt { name, x, z } => mixer.play_at(&self.bank, name, x, z),
                Cue::Weapon { name, looping } => mixer.weapon(&self.bank, name, looping),
                Cue::WeaponStop(name) => mixer.weapon_stop(&self.bank, name),
                Cue::Ambient {
                    id,
                    name,
                    active,
                    x,
                    z,
                } => mixer.ambient(&self.bank, id, name, active, x, z),
            }
        }

        /// The menu's clicks (its two first slots).
        pub fn menu(&self, event: u32) {
            if let Ok(mut mixer) = self.mixer.lock() {
                mixer.menu(&self.bank, event);
            }
        }

        /// Sets the listener from the camera.
        pub fn set_listener(&self, x: f32, z: f32, yaw: f32) {
            if let Ok(mut mixer) = self.mixer.lock() {
                mixer.set_listener(x, z, yaw);
            }
        }

        /// The looping music track (`None` for silence).
        pub fn set_music(&self, track: Option<Arc<Sound>>) {
            if let Ok(mut mixer) = self.mixer.lock() {
                mixer.set_music(track);
            }
        }

        /// Music on or off.
        pub fn music(&self, on: bool) {
            if let Ok(mut mixer) = self.mixer.lock() {
                mixer.music(on);
            }
        }

        /// Pauses the gameplay audio (menus keep playing).
        pub fn pause(&self, value: bool) {
            if let Ok(mut mixer) = self.mixer.lock() {
                mixer.pause(value);
            }
        }
    }

    /// Mixes the stereo frames into a device buffer of any channel count: mono averages, extra channels are quiet.
    fn mix_into(mixer: &mut Mixer, out: &mut [f32], channels: usize) {
        let frames = (out.len() / channels).min(4096);
        let mut stereo = [0.0f32; 4096 * 2];
        mixer.fill(&mut stereo[..frames * 2], frames);
        for (frame, samples) in out.chunks_exact_mut(channels).enumerate() {
            let left = stereo[frame * 2];
            let right = stereo[frame * 2 + 1];
            samples[0] = if channels == 1 {
                (left + right) * 0.5
            } else {
                left
            };
            if channels >= 2 {
                samples[1] = right;
            }
            for sample in samples.iter_mut().skip(2) {
                *sample = 0.0;
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[path = "audio/web.rs"]
mod web;

#[cfg(not(target_arch = "wasm32"))]
pub use native::Audio;
#[cfg(target_arch = "wasm32")]
pub use web::Audio;

#[cfg(target_arch = "wasm32")]
pub fn resume_web_audio() {
    web::resume();
}

#[cfg(test)]
mod ogg_header_tests {
    use super::*;

    #[test]
    fn rejects_zero_dimension_codebook_before_decoder_allocation() {
        // Vorbis setup signature, one codebook, valid sync, zero dimensions.
        let packet = [
            0x05, b'v', b'o', b'r', b'b', b'i', b's', 0x00, 0x42, 0x43, 0x56, 0x00, 0x00,
        ];
        assert!(validate_vorbis_codebooks(&packet).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank() -> Bank {
        let mut read = |name: &str| match name {
            "SFX/TONE.RAW" => Some(vec![0x80, 0x80, 0xFF, 0x00, 0x80, 0x80]),
            _ => None,
        };
        Bank::load("X:cd\\sfx\\tone.raw 0\n", &mut read)
    }

    #[test]
    fn the_bank_loads_the_games_raw_samples_by_name() {
        let bank = bank();
        assert_eq!(bank.slots.len(), 1);
        assert_eq!(bank.missing, 0);
        assert_eq!(bank.slot("tone"), Some(0));
        assert_eq!(bank.slot("missing"), None);
        let sound = bank.slots[0].as_ref().unwrap();
        assert_eq!(sound.samples.len(), 6);
        assert_eq!(sound.rate, SAMPLE_RATE);
        assert!((sound.samples[2] - 127.0 / 128.0).abs() < 1e-3);
        // An empty RAW file makes a silent slot, not a panicking one.
        let mut read = |name: &str| match name {
            "SFX/TONE.RAW" => Some(Vec::new()),
            _ => None,
        };
        let bank = Bank::load("X:cd\\sfx\\tone.raw 0\n", &mut read);
        assert!(bank.slots[0].is_none());
    }

    #[test]
    fn the_mixer_pans_and_fades_placed_sounds_and_respects_the_pool() {
        let bank = bank();
        let mut mixer = Mixer::new();
        mixer.set_listener(0.0, 0.0, 0.0);
        mixer.play_at(&bank, "tone", 1400.0, 0.0);
        assert_eq!(mixer.voices.len(), 1);
        let mut out = vec![0.0f32; 4096 * 2];
        mixer.fill(&mut out, 4096);
        // Some signal, and the sound's tail is gone after it plays out.
        assert!(out.iter().any(|sample| *sample != 0.0));
        assert!(mixer.voices.is_empty());
        // Too many voices at once: the pool stops taking more.
        for _ in 0..VOICES + 2 {
            mixer.play_at(&bank, "tone", 1400.0, 0.0);
        }
        assert!(mixer.voices.len() <= VOICES);
        // A placed sound too far away is not started.
        let mut mixer = Mixer::new();
        mixer.set_listener(0.0, 0.0, 0.0);
        mixer.play_at(&bank, "tone", REACH + 1.0, 0.0);
        assert!(mixer.voices.is_empty());
    }

    #[test]
    fn a_new_weapon_fire_cuts_its_own_tail_and_stops_a_looping_stream() {
        let bank = bank();
        let mut mixer = Mixer::new();
        mixer.weapon(&bank, "tone", false);
        mixer.fill(&mut [0.0f32; 32], 16);
        mixer.weapon(&bank, "tone", false);
        assert_eq!(mixer.voices.len(), 1);
        assert!(mixer.voices[0].position < 16.0 * SAMPLE_RATE as f64 / OUTPUT_RATE as f64);
        mixer.weapon(&bank, "tone", true);
        mixer.weapon_stop(&bank, "tone");
        assert!(mixer.voices.is_empty());
    }

    #[test]
    fn a_looping_voice_wraps_instead_of_running_past_its_samples() {
        let bank = bank();
        let mut mixer = Mixer::new();
        mixer.weapon(&bank, "tone", true);
        for _ in 0..3 {
            let mut out = vec![0.0f32; 4096 * 2];
            mixer.fill(&mut out, 4096);
        }
        assert_eq!(mixer.voices.len(), 1);
        assert!(mixer.voices[0].position < mixer.voices[0].frames() as f64);
    }

    #[test]
    fn ambient_loops_are_keyed_by_their_source_and_stop_on_command() {
        let bank = bank();
        let mut mixer = Mixer::new();
        mixer.ambient(&bank, 7, "tone", true, 0.0, 0.0);
        assert_eq!(mixer.voices.len(), 1);
        mixer.ambient(&bank, 7, "tone", true, 100.0, 0.0);
        assert_eq!(mixer.voices.len(), 1);
        mixer.ambient(&bank, 7, "tone", false, 0.0, 0.0);
        assert!(mixer.voices.is_empty());
    }

    #[test]
    fn pausing_silences_but_keeps_gameplay_voices_and_menus_keep_sounding() {
        let bank = bank();
        let mut mixer = Mixer::new();
        mixer.ambient(&bank, 7, "tone", true, 0.0, 0.0);
        mixer.pause(true);
        let mut out = vec![1.0f32; 64];
        mixer.fill(&mut out, 32);
        // The ambient voice survives the pause, and the output was silence.
        assert_eq!(mixer.voices.len(), 1);
        assert!(out.iter().all(|sample| *sample == 0.0));
        mixer.menu(&bank, 0);
        let mut out = vec![0.0f32; 64];
        mixer.fill(&mut out, 32);
        assert!(out.iter().any(|sample| *sample != 0.0));
    }

    #[test]
    fn music_plays_on_across_buffers_and_pauses_with_the_game() {
        let mut mixer = Mixer::new();
        let track = Arc::new(Sound {
            samples: vec![1.0, -1.0, 0.5, -0.5, 0.25, -0.25, 0.75, -0.75],
            rate: OUTPUT_RATE,
            channels: 1,
        });
        mixer.set_music(Some(Arc::clone(&track)));
        mixer.music(true);
        let mut first = vec![0.0f32; 8];
        let mut second = vec![0.0f32; 8];
        mixer.fill(&mut first, 4);
        mixer.fill(&mut second, 4);
        // The second buffer continues the track at its fifth sample.
        assert!((second[0] - 0.25 * 0.22).abs() < 1e-3);
        // Pausing silences the music too.
        mixer.pause(true);
        let mut out = vec![1.0f32; 8];
        mixer.fill(&mut out, 4);
        assert!(out.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn the_music_table_names_the_discs_tracks() {
        assert_eq!(music_track("111"), 5);
        assert_eq!(music_track("131"), 6);
        assert_eq!(music_track("154"), 5);
        assert_eq!(music_track("161"), 4);
        assert_eq!(music_track("222"), 3);
        assert_eq!(music_track("321"), 2);
        assert_eq!(music_track("391"), 4);
        assert_eq!(music_track("900"), 4);
        assert_eq!(music_track("nope"), 0);
    }
}
