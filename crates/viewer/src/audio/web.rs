//! Web Audio output for the browser. The game logic and mixer are shared with desktop builds.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{AudioContext, AudioProcessingEvent, ScriptProcessorNode};

use super::{Bank, Cue, Mixer, Sound};

thread_local! {
    /// Kept separately so the exported resume function can be called from a browser user gesture.
    static CONTEXT: RefCell<Option<AudioContext>> = const { RefCell::new(None) };
}

/// The game's audio rendered by a Web Audio ScriptProcessorNode.
pub struct Audio {
    bank: Bank,
    mixer: Rc<RefCell<Mixer>>,
    /// Keeps the JavaScript callback alive for as long as the node is connected.
    #[allow(dead_code)]
    callback: Closure<dyn FnMut(AudioProcessingEvent)>,
    /// Keeps the output node connected to the destination.
    #[allow(dead_code)]
    node: ScriptProcessorNode,
}

impl Audio {
    /// Creates a browser audio graph. It remains suspended until a user interacts with the canvas.
    pub fn new() -> Option<Self> {
        let context = AudioContext::new().ok()?;
        let rate = context.sample_rate() as u32;
        let mixer = Rc::new(RefCell::new(Mixer {
            output_rate: rate,
            ..Mixer::new()
        }));

        // A 1024-frame callback keeps latency modest and works without a separate AudioWorklet module.
        let node = context
            .create_script_processor_with_buffer_size_and_number_of_input_channels_and_number_of_output_channels(
                1024, 0, 2,
            )
            .ok()?;
        let callback_mixer = Rc::clone(&mixer);
        let callback = Closure::wrap(Box::new(move |event: AudioProcessingEvent| {
            let Ok(output) = event.output_buffer() else {
                return;
            };
            let frames = (output.length() as usize).min(1024);
            if frames == 0 {
                return;
            }

            // The node was created with a fixed 1024-frame buffer. Stack buffers avoid
            // allocating memory in the audio callback, where jitter is especially audible.
            let mut stereo = [0.0f32; 2048];
            callback_mixer
                .borrow_mut()
                .fill(&mut stereo[..frames * 2], frames);

            let mut left_samples = [0.0f32; 1024];
            let mut right_samples = [0.0f32; 1024];
            for frame in 0..frames {
                left_samples[frame] = stereo[frame * 2];
                right_samples[frame] = stereo[frame * 2 + 1];
            }
            if let Err(err) = output.copy_to_channel(&left_samples[..frames], 0) {
                web_sys::console::error_1(&err);
            }
            if let Err(err) = output.copy_to_channel(&right_samples[..frames], 1) {
                web_sys::console::error_1(&err);
            }
        }) as Box<dyn FnMut(AudioProcessingEvent)>);
        node.set_onaudioprocess(Some(callback.as_ref().unchecked_ref()));
        node.connect_with_audio_node(&context.destination()).ok()?;

        CONTEXT.with(|slot| *slot.borrow_mut() = Some(context));

        Some(Self {
            bank: Bank::default(),
            mixer,
            callback,
            node,
        })
    }

    /// Replaces the level's sound bank and clears voices while retaining device settings.
    pub fn set_bank(&mut self, bank: Bank) {
        let mut mixer = self.mixer.borrow_mut();
        let output_rate = mixer.output_rate;
        let sfx_volume = mixer.sfx_volume;
        let music_volume = mixer.music_volume;
        let paused = mixer.paused;
        *mixer = Mixer {
            output_rate,
            sfx_volume,
            music_volume,
            paused,
            ..Mixer::default()
        };
        drop(mixer);
        self.bank = bank;
    }

    /// Plays one cue from the scene.
    pub fn play_cue(&self, cue: Cue) {
        let mut mixer = self.mixer.borrow_mut();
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
        self.mixer.borrow_mut().menu(&self.bank, event);
    }

    /// Sets the listener from the camera.
    pub fn set_listener(&self, x: f32, z: f32, yaw: f32) {
        self.mixer.borrow_mut().set_listener(x, z, yaw);
    }

    /// The looping music track (None for silence).
    pub fn set_music(&self, track: Option<Arc<Sound>>) {
        self.mixer.borrow_mut().set_music(track);
    }

    /// Music on or off.
    pub fn music(&self, on: bool) {
        self.mixer.borrow_mut().music(on);
    }

    /// Pauses gameplay audio while preserving active ambient voices.
    pub fn pause(&self, value: bool) {
        self.mixer.borrow_mut().pause(value);
    }
}

/// Called by the page's pointer/keyboard handlers while a browser user activation is active.
pub fn resume() {
    CONTEXT.with(|slot| {
        if let Some(context) = slot.borrow().as_ref() {
            let _ = context.resume();
        }
    });
}
