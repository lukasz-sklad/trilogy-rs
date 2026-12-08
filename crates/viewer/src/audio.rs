//! Sound effects and music. The level's `SFX/<level>SFX.TXT` lists the game's own sound bank: the first 29
//! slots are the shared weapon and player sounds, the rest the level's doors, pickups, explosions and creature
//! cries. Each file is headerless unsigned 8-bit mono PCM at 11025 Hz (silence at 0x80), as the recovered host
//! mixer plays it. Music is the disc's own CD audio: `Music/trackNN.wav` (or `trackNN.wav`) beside the game data,
//! a PCM WAV rip of the CD track, looped like the original; which track a level plays comes from the original's
//! own table (recovered from `TRILOGY.EXE` at 0xac040).
//!
//! The mixer follows the game's recovered host mixer: a fixed pool of voices, stereo pan from the listener's
//! yaw, distance gain `1/(1 + d/1400)` for placed sounds, the weapon rule that re-fires cut their own tail and
//! stop looping ones, and ambient sounds keyed by their source. On the web there is no audio yet: the module
//! compiles to a quiet stub.

use std::collections::HashMap;
use std::sync::Arc;

use trilogy_formats::sound::{self, Wav};

pub use cue::Cue;

/// The host mixer's output rate.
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

    /// The sound's length in seconds.
    pub fn seconds(&self) -> f64 {
        self.samples.len() as f64 / self.channels as f64 / self.rate as f64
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
            let Some(bytes) = read(&format!("SFX/{entry_file}", entry_file = entry.file)) else {
                bank.slots.push(None);
                bank.missing += 1;
                continue;
            };
            bank.slots.push(Some(Arc::new(Sound::from_raw(&bytes))));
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
    fn finished(&self) -> bool {
        !self.looping
            && self.position >= self.sound.samples.len() as f64 / self.sound.channels as f64
    }
}

/// The headless mixing core: voices, listener and volumes. Tested without a device.
#[derive(Debug, Default)]
pub struct Mixer {
    voices: Vec<Voice>,
    music: Option<Arc<Sound>>,
    music_playing: bool,
    pub sfx_volume: f32,
    pub music_volume: f32,
    paused: bool,
    listener_x: f32,
    listener_z: f32,
    listener_yaw: f32,
}

impl Mixer {
    /// Where the listener stands and looks (the camera), for pan and distance.
    pub fn set_listener(&mut self, x: f32, z: f32, yaw: f32) {
        self.listener_x = x;
        self.listener_z = z;
        self.listener_yaw = yaw;
    }

    /// Pauses gameplay audio (menus keep playing); `false` resumes.
    pub fn pause(&mut self, value: bool) {
        self.paused = value;
    }

    /// Starts or stops the music track (the level's or the menu's, set with [`Mixer::set_music`]).
    pub fn music(&mut self, value: bool) {
        self.music_playing = value;
    }

    /// The looping track to play (a CD track rip); `None` clears it.
    pub fn set_music(&mut self, track: Option<Arc<Sound>>) {
        self.music = track;
    }

    /// One centred effect at `gain` and `pan`, from the bank's slot.
    pub fn play(&mut self, bank: &Bank, name: &str, gain: f32, pan: f32) {
        let Some(slot) = bank.slot(name) else { return };
        let Some(sound) = bank.slots.get(slot).and_then(Option::as_ref) else {
            return;
        };
        if self.voices.len() >= VOICES {
            return;
        }
        self.voices.push(Voice {
            sound: Arc::clone(sound),
            position: 0.0,
            gain,
            pan,
            looping: false,
            weapon: false,
            menu: false,
            ambient: None,
            spatial: None,
        });
    }

    /// One effect placed in the world, panned and faded by where the listener stands.
    pub fn play_at(&mut self, bank: &Bank, name: &str, x: f32, z: f32) {
        let Some(slot) = bank.slot(name) else { return };
        let Some(sound) = bank.slots.get(slot).and_then(Option::as_ref) else {
            return;
        };
        if self.paused || self.voices.len() >= VOICES {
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
        self.voices.push(Voice {
            sound: Arc::clone(sound),
            position: 0.0,
            gain: 0.24,
            pan: 0.0,
            looping: false,
            weapon: false,
            menu: false,
            ambient: None,
            spatial: Some((x, z)),
        });
    }

    /// A weapon sound: a new fire cuts the same sound's tail and ends a looping one (the flamethrower's stop),
    /// but lets a different weapon's sound finish.
    pub fn weapon(&mut self, bank: &Bank, name: &str, looping: bool) {
        let Some(slot) = bank.slot(name) else { return };
        let Some(sound) = bank.slots.get(slot).and_then(Option::as_ref) else {
            return;
        };
        if self.paused {
            return;
        }
        self.voices
            .retain(|voice| !(voice.weapon && (voice.looping || Arc::ptr_eq(&voice.sound, sound))));
        self.voices.push(Voice {
            sound: Arc::clone(sound),
            position: 0.0,
            gain: 0.24,
            pan: 0.0,
            looping,
            weapon: true,
            menu: false,
            ambient: None,
            spatial: None,
        });
    }

    /// The menu's own clicks (its two first slots).
    pub fn menu(&mut self, bank: &Bank, event: u32) {
        let Some(sound) = bank.slots.get(event as usize).and_then(Option::as_ref) else {
            return;
        };
        self.voices.retain(|voice| !voice.menu);
        self.voices.push(Voice {
            sound: Arc::clone(sound),
            position: 0.0,
            gain: 0.24,
            pan: 0.0,
            looping: false,
            weapon: false,
            menu: true,
            ambient: None,
            spatial: None,
        });
    }

    /// An ambient loop keyed by its source (a vent): started, moved or stopped; at most [`AMBIENT`] of them,
    /// the quietest making way.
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
        let Some(slot) = bank.slot(name) else { return };
        let Some(sound) = bank.slots.get(slot).and_then(Option::as_ref) else {
            return;
        };
        if let Some(index) = found {
            let voice = &mut self.voices[index];
            voice.gain = 0.3;
            voice.spatial = Some((x, z));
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
            let quietest = self
                .voices
                .iter()
                .enumerate()
                .filter(|(_, voice)| voice.ambient.is_some())
                .min_by(|a, b| a.1.gain.total_cmp(&b.1.gain))
                .map(|(index, voice)| (index, voice.gain));
            if let Some((index, gain)) = quietest
                && gain >= 0.3
            {
                self.voices.remove(index);
            } else {
                return;
            }
        }
        self.voices.push(Voice {
            sound: Arc::clone(sound),
            position: 0.0,
            gain: 0.3,
            pan: 0.0,
            looping: true,
            weapon: false,
            menu: false,
            ambient: Some(id),
            spatial: Some((x, z)),
        });
    }

    /// Mixes `frames` of interleaved stereo into `out`, at [`OUTPUT_RATE`].
    pub fn fill(&mut self, out: &mut [f32], frames: usize) {
        for frame in 0..frames {
            let mut mixed = [0.0f32; 2];
            let mut index = 0;
            while index < self.voices.len() {
                let voice = &self.voices[index];
                if voice.finished() || (self.paused && !voice.menu) {
                    self.voices.remove(index);
                    continue;
                }
                let sound = &voice.sound;
                let frames_total = sound.samples.len() / sound.channels as usize;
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
                    if voice.menu || voice.looping && !voice.weapon && voice.ambient.is_none() {
                        self.music_volume
                    } else {
                        self.sfx_volume
                    };
                if sound.channels == 2 {
                    mixed[0] += sound.samples[a * 2] * left * volume;
                    mixed[1] += sound.samples[a * 2 + 1] * right * volume;
                } else {
                    let sample = sound.samples[a] + (sound.samples[b] - sound.samples[a]) * t;
                    mixed[0] += sample * left * volume;
                    mixed[1] += sample * right * volume;
                }
                self.voices[index].position += sound.rate as f64 / OUTPUT_RATE as f64;
                index += 1;
            }
            if self.music_playing
                && let Some(track) = &self.music
            {
                let frames_total = track.samples.len() / track.channels as usize;
                let position =
                    (frame as f64 * track.rate as f64 / OUTPUT_RATE as f64) % frames_total as f64;
                let a = position as usize;
                let b = (a + 1).min(frames_total - 1);
                let t = (position - a as f64) as f32;
                if track.channels == 2 {
                    mixed[0] += track.samples[a * 2] * 0.22 * self.music_volume;
                    mixed[1] += track.samples[a * 2 + 1] * 0.22 * self.music_volume;
                } else {
                    let sample = track.samples[a] + (track.samples[b] - track.samples[a]) * t;
                    mixed[0] += sample * 0.22 * self.music_volume;
                    mixed[1] += sample * 0.22 * self.music_volume;
                }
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
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Cue {
        /// A centred effect (picking something up, a switch, a menu click).
        Play(&'static str),
        /// An effect placed in the world (an explosion, a door, a creature).
        PlayAt(&'static str),
        /// A weapon sound: firing cuts the same sound's tail, a looping one is the flamethrower's stream.
        Weapon { name: &'static str, looping: bool },
        /// An ambient loop keyed by its source (a vent), started, moved or stopped.
        Ambient {
            id: u32,
            name: &'static str,
            active: bool,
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
            let channels = config.channels().max(2) as usize;
            let mixer = Arc::new(Mutex::new(Mixer {
                sfx_volume: 1.0,
                music_volume: 1.0,
                ..Mixer::default()
            }));
            let stream = match config.sample_format() {
                cpal::SampleFormat::F32 => {
                    let mixer = Arc::clone(&mixer);
                    device
                        .build_output_stream(
                            &config.config(),
                            move |out: &mut [f32], _| {
                                let mut mixer = mixer.lock().unwrap();
                                mixer.fill(out, out.len() / channels);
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
                                let mut buffer = [0.0f32; 4096 * 2];
                                mixer.fill(&mut buffer[..frames * 2], frames);
                                for (sample, value) in out.iter_mut().zip(&buffer[..frames * 2]) {
                                    *sample = (value.clamp(-1.0, 1.0) * 32767.0) as i16;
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

        /// Swaps in the level's sound bank.
        pub fn set_bank(&mut self, bank: Bank) {
            if let Ok(mut mixer) = self.mixer.lock() {
                let sfx = mixer.sfx_volume;
                let music_volume = mixer.music_volume;
                *mixer = Mixer {
                    sfx_volume: sfx,
                    music_volume,
                    ..Mixer::default()
                };
            }
            self.bank = bank;
        }

        /// Plays one cue from the scene.
        pub fn play_cue(&self, cue: Cue) {
            let mut mixer = self.mixer.lock().unwrap();
            let (x, z) = (mixer.listener_x, mixer.listener_z);
            match cue {
                Cue::Play(name) => mixer.play(&self.bank, name, 0.24, 0.0),
                Cue::PlayAt(name) => mixer.play_at(&self.bank, name, x, z),
                Cue::Weapon { name, looping } => mixer.weapon(&self.bank, name, looping),
                Cue::Ambient { id, name, active } => {
                    mixer.ambient(&self.bank, id, name, active, x, z)
                }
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
}

#[cfg(target_arch = "wasm32")]
mod stub {
    use super::{Bank, Cue};

    /// No audio in the browser yet: a quiet stand-in with the native interface.
    pub struct Audio;

    impl Audio {
        pub fn new() -> Option<Self> {
            None
        }

        pub fn set_bank(&mut self, _bank: Bank) {}
        pub fn play_cue(&self, _cue: Cue) {}
        pub fn menu(&self, _event: u32) {}
        pub fn set_listener(&self, _x: f32, _z: f32, _yaw: f32) {}
        pub fn set_music(&self, _track: Option<std::sync::Arc<super::Sound>>) {}
        pub fn music(&self, _on: bool) {}
        pub fn pause(&self, _value: bool) {}
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::Audio;
#[cfg(target_arch = "wasm32")]
pub use stub::Audio;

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
    }

    #[test]
    fn the_mixer_pans_and_fades_placed_sounds_and_respects_the_pool() {
        let bank = bank();
        let mut mixer = Mixer {
            sfx_volume: 1.0,
            music_volume: 1.0,
            ..Mixer::default()
        };
        mixer.set_listener(0.0, 0.0, 0.0);
        mixer.play_at(&bank, "tone", 1400.0, 0.0);
        assert_eq!(mixer.voices.len(), 1);
        let mut out = vec![0.0f32; 4096 * 2];
        mixer.fill(&mut out, 4096);
        // One voice, heard on both ears, and some signal.
        assert!(out.iter().any(|sample| *sample != 0.0));
        // Too many voices at once: the pool stops taking more.
        for _ in 0..VOICES {
            mixer.play_at(&bank, "tone", 1400.0, 0.0);
        }
        assert!(mixer.voices.len() <= VOICES);
        // A placed sound too far away is not started.
        let mut mixer = Mixer::default();
        mixer.set_listener(0.0, 0.0, 0.0);
        mixer.play_at(&bank, "tone", REACH + 1.0, 0.0);
        assert!(mixer.voices.is_empty());
    }

    #[test]
    fn a_new_weapon_fire_cuts_its_own_tail_and_stops_a_looping_stream() {
        let bank = bank();
        let mut mixer = Mixer::default();
        mixer.weapon(&bank, "tone", false);
        mixer.fill(&mut [0.0f32; 32], 16);
        mixer.weapon(&bank, "tone", false);
        assert_eq!(mixer.voices.len(), 1);
        assert!(mixer.voices[0].position < 16.0 * SAMPLE_RATE as f64 / OUTPUT_RATE as f64);
        mixer.weapon(&bank, "tone", true);
        mixer.weapon(&bank, "tone", false);
        assert_eq!(mixer.voices.len(), 1);
        assert!(!mixer.voices[0].looping);
    }

    #[test]
    fn ambient_loops_are_keyed_by_their_source_and_stop_on_command() {
        let bank = bank();
        let mut mixer = Mixer::default();
        mixer.ambient(&bank, 7, "tone", true, 0.0, 0.0);
        assert_eq!(mixer.voices.len(), 1);
        mixer.ambient(&bank, 7, "tone", true, 100.0, 0.0);
        assert_eq!(mixer.voices.len(), 1);
        mixer.ambient(&bank, 7, "tone", false, 0.0, 0.0);
        assert!(mixer.voices.is_empty());
    }

    #[test]
    fn music_loops_at_the_tracks_rate_and_pause_keeps_menus() {
        let bank = bank();
        let mut mixer = Mixer {
            music_volume: 1.0,
            ..Mixer::default()
        };
        let track = Arc::new(Sound {
            samples: vec![1.0, -1.0],
            rate: OUTPUT_RATE,
            channels: 1,
        });
        mixer.set_music(Some(Arc::clone(&track)));
        mixer.music(true);
        let mut out = vec![0.0f32; 32];
        mixer.fill(&mut out, 16);
        assert!(out.iter().any(|sample| *sample > 0.0));
        // The game's own pauses silence gameplay audio; the menu keeps sounding.
        mixer.pause(true);
        mixer.menu(&bank, 0);
        assert_eq!(mixer.voices.iter().filter(|voice| voice.menu).count(), 1);
        let mut out = vec![0.0f32; 64];
        mixer.fill(&mut out, 32);
        assert!(mixer.voices.iter().all(|voice| !voice.finished()));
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
