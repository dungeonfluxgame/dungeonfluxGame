use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use js_sys::{ArrayBuffer, Uint8Array};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{AudioBuffer, AudioContext};

use super::BattleAudio;
use super::session::{now_page_ms, seed};
use crate::audio::AudioManifest;
use crate::audio_cues::CueDirector;
use crate::audio_loader::{AssetState, AudioFetchQueue, FetchFailure};
use crate::dropped_gear::{Material, SAMPLE_RATE};
use crate::fetch;
use crate::vfx::VfxManifest;
use crate::wire::{
    AUDIO_MANIFEST_FILE, VFX_MANIFEST_FILE, audio_file_address, vfx_file_address,
};

/// A file of the library or a music track, as far as the page has it.
#[derive(Clone)]
pub(super) enum Loaded {
    Loading,
    Ready(AudioBuffer),
    Failed,
}

/// Bounded concurrent fetch state shared across audio loader tasks.
#[derive(Default)]
pub(super) struct AudioLoader {
    queue: AudioFetchQueue,
    buffers: BTreeMap<String, AudioBuffer>,
}

impl BattleAudio {
    /// Enqueues every manifest file once both the audio graph and library manifest are ready.
    pub(super) fn preload_manifest(&mut self) {
        if self.preloaded || self.graph.is_none() {
            return;
        }
        let files: Vec<String> = {
            let director = self.director.borrow();
            let Some(director) = director.as_ref() else {
                return;
            };
            director.manifest().files().map(str::to_owned).collect()
        };
        self.preloaded = true;
        let mut loader = self.loader.borrow_mut();
        for file in files {
            loader.queue.enqueue_preload(&audio_file_address(&file));
        }
    }

    /// Dispatches queued or backoff-ready audio fetches up to the bounded concurrency limit.
    pub(super) fn pump_loader(&self, page_ms: f64) {
        let Some(context) = self.graph.as_ref().map(|graph| graph.context.clone()) else {
            return;
        };
        dispatch_audio_fetches(context, Rc::clone(&self.loader), page_ms_u64(page_ms));
    }

    pub(super) fn buffer(&self, address: &str) -> Option<Loaded> {
        let now_ms = page_ms_u64(now_page_ms());
        let state = {
            let mut loader = self.loader.borrow_mut();
            if let Some(buffer) = loader.buffers.get(address) {
                return Some(Loaded::Ready(buffer.clone()));
            }
            loader.queue.request_now(address, now_ms);
            loader.queue.state(address)
        };
        if let Some(context) = self.graph.as_ref().map(|graph| graph.context.clone()) {
            dispatch_audio_fetches(context, Rc::clone(&self.loader), now_ms);
        }
        match state {
            Some(AssetState::PermanentFailed) => Some(Loaded::Failed),
            Some(AssetState::TransientFailed { .. }) => {
                // Retryable on a future play once cooldown elapses; drop this one-shot attempt
                // rather than blocking waiting queues forever while still allowing recovery.
                Some(Loaded::Failed)
            }
            Some(
                AssetState::Queued { .. }
                | AssetState::Loading { .. }
                | AssetState::Backoff { .. }
                | AssetState::Ready,
            ) => Some(Loaded::Loading),
            None => None,
        }
    }

    pub(super) fn evict_buffer(&self, address: &str) {
        let mut loader = self.loader.borrow_mut();
        loader.buffers.remove(address);
        loader.queue.remove(address);
    }

    pub(super) fn drop_buffer(&mut self, material: Material) -> Option<AudioBuffer> {
        if let Some(buffer) = self.drop_sounds.get(&material) {
            return Some(buffer.clone());
        }
        let context = &self.graph.as_ref()?.context;
        let samples = material.sample();
        let buffer = context
            .create_buffer(1, samples.len() as u32, SAMPLE_RATE as f32)
            .ok()?;
        buffer.copy_to_channel(&samples, 0).ok()?;
        self.drop_sounds.insert(material, buffer.clone());
        Some(buffer)
    }
}

fn page_ms_u64(page_ms: f64) -> u64 {
    if page_ms.is_finite() && page_ms > 0.0 {
        page_ms as u64
    } else {
        0
    }
}

fn dispatch_audio_fetches(context: AudioContext, loader: Rc<RefCell<AudioLoader>>, now_ms: u64) {
    loop {
        let next = loader.borrow_mut().queue.pop_next(now_ms);
        let Some(address) = next else {
            break;
        };
        let task_context = context.clone();
        let task_loader = Rc::clone(&loader);
        spawn_local(async move {
            let outcome = decode(&task_context, &address).await;
            let done_ms = page_ms_u64(now_page_ms());
            {
                let mut state = task_loader.borrow_mut();
                match outcome {
                    Ok(buffer) => {
                        state.buffers.insert(address.clone(), buffer);
                        state.queue.finish_ready(&address);
                    }
                    Err(failure) => {
                        let next_state = state.queue.finish_failed(&address, failure, done_ms);
                        match next_state {
                            AssetState::PermanentFailed => {
                                web_sys::console::warn_1(
                                    &format!("BATTLE audio load_failed permanent file={address}")
                                        .into(),
                                );
                            }
                            AssetState::TransientFailed { .. } => {
                                let msg = format!(
                                    "BATTLE audio load_failed transient_exhausted file={address}"
                                );
                                web_sys::console::warn_1(&msg.into());
                            }
                            _ => {}
                        }
                    }
                }
            }
            dispatch_audio_fetches(task_context, task_loader, done_ms);
        });
    }
}

async fn decode(context: &AudioContext, address: &str) -> Result<AudioBuffer, FetchFailure> {
    let bytes = fetch::bytes(address).await.map_err(|error| {
        if error.is_transient() {
            FetchFailure::Transient
        } else {
            FetchFailure::Permanent
        }
    })?;
    let array: ArrayBuffer = Uint8Array::from(bytes.as_slice()).buffer();
    let promise = context
        .decode_audio_data(&array)
        .map_err(|_| FetchFailure::Permanent)?;
    match JsFuture::from(promise)
        .await
        .map(JsCast::dyn_into::<AudioBuffer>)
    {
        Ok(Ok(buffer)) => Ok(buffer),
        _ => Err(FetchFailure::Permanent),
    }
}

/// Loads the sound library and the effect library (for the effects' families) and makes the
/// director; a library that fails leaves the page silent, said once on the console.
pub(super) async fn load_library(director: Rc<RefCell<Option<CueDirector>>>) {
    let sounds: Result<AudioManifest, _> =
        fetch::json(&audio_file_address(AUDIO_MANIFEST_FILE)).await;
    let effects: Result<VfxManifest, _> = fetch::json(&vfx_file_address(VFX_MANIFEST_FILE)).await;
    match (sounds, effects) {
        (Ok(sounds), Ok(effects)) => match sounds.validate() {
            Ok(()) => {
                let count = sounds.sounds.len();
                let mut cue_director = CueDirector::new(sounds, effects, seed());
                cue_director.set_physical_falls(true);
                *director.borrow_mut() = Some(cue_director);
                web_sys::console::info_1(&format!("BATTLE audio library sounds={count}").into());
            }
            Err(error) => web_sys::console::warn_1(&format!("BATTLE audio library {error}").into()),
        },
        (Err(error), _) | (_, Err(error)) => {
            web_sys::console::warn_1(&format!("BATTLE audio library {error}").into());
        }
    }
}
