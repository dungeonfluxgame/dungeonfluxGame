use std::collections::BTreeMap;

use web_sys::{AudioBuffer, AudioBufferSourceNode, AudioContext, AudioNode, GainNode};

use super::BattleAudio;
use super::session::log_entry;
use crate::audio::Bus;
use crate::audio_levels::Ducks;
use crate::audio_meter::Tap;
use crate::wire::AudioVerb;

/// How fast a duck goes down and comes back (time constants), in seconds.
const DUCK_DOWN_S: f64 = 0.04;
const DUCK_BACK_S: f64 = 0.35;
/// How long a scene's ambience beds take to fade in or out, in seconds.
pub(super) const BED_FADE_S: f64 = 4.0;

/// The audio graph: the master and each bus. A bus is its volume gain, fed by its duck gain;
/// sounds go into the duck, music stingers straight into the bus. The meters tap the master and
/// each bus after its volume.
pub(super) struct Graph {
    pub(super) context: AudioContext,
    pub(super) master: GainNode,
    _makeup: GainNode,
    _limiter: web_sys::DynamicsCompressorNode,
    _pre_shaper: GainNode,
    _shaper: web_sys::WaveShaperNode,
    _capture: Option<web_sys::MediaStreamAudioDestinationNode>,
    pub(super) buses: BTreeMap<Bus, (GainNode, GainNode)>,
    /// The master's tap, then each bus's in [`Bus::ALL`] order.
    pub(super) taps: Vec<Tap>,
    /// The ducks holding each bus down.
    pub(super) ducks: BTreeMap<Bus, Ducks>,
}

impl Graph {
    pub(super) fn new(context: AudioContext) -> Option<Self> {
        let master = context.create_gain().ok()?;
        // +6.0 dB theatrical make-up gain into a 6:1 / -3 dB compressor so integrated loudness
        // sits near -19 LUFS while the 4x-oversampled soft-knee shaper caps AAC true peak <= -1.4.
        let makeup = context.create_gain().ok()?;
        makeup.gain().set_value(2.00);
        let limiter = context.create_dynamics_compressor().ok()?;
        limiter.threshold().set_value(-3.0);
        limiter.knee().set_value(4.0);
        limiter.ratio().set_value(6.0);
        limiter.attack().set_value(0.003);
        limiter.release().set_value(0.14);
        let pre_shaper = context.create_gain().ok()?;
        pre_shaper.gain().set_value(0.5);
        let shaper = context.create_wave_shaper().ok()?;
        let knee = 0.36_f32;
        let headroom = 0.14_f32; // knee + headroom = 0.50 (-6.0 dBFS, keeps AAC <= -1.4 dBTP)
        let mut curve = vec![0.0_f32; 4097];
        for (i, sample) in curve.iter_mut().enumerate() {
            let x = (i as f32 / 2048.0) - 1.0; // maps [-1, 1] after 0.5x pad => [-2, 2] (+6 dBFS)
            let u = 2.0 * x;
            let mag = u.abs();
            *sample = if mag <= knee {
                u
            } else {
                u.signum() * (knee + headroom * ((mag - knee) / headroom).tanh())
            };
        }
        #[allow(deprecated, reason = "web-sys WaveShaperNode::set_curve")]
        shaper.set_curve(Some(&mut curve));
        shaper.set_oversample(web_sys::OverSampleType::N4x);
        master.connect_with_audio_node(&makeup).ok()?;
        makeup.connect_with_audio_node(&limiter).ok()?;
        limiter.connect_with_audio_node(&pre_shaper).ok()?;
        pre_shaper.connect_with_audio_node(&shaper).ok()?;
        shaper
            .connect_with_audio_node(&context.destination())
            .ok()?;
        let capture = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .and_then(|q| web_sys::UrlSearchParams::new_with_str(&q).ok())
            .filter(|params| params.has("audio_tap"))
            .and_then(|_| context.create_media_stream_destination().ok());
        if let Some(ref dest) = capture
            && shaper.connect_with_audio_node(dest).is_ok()
            && let Some(window) = web_sys::window()
            && let Err(err) =
                js_sys::Reflect::set(&window, &"__dfAudioStream".into(), &dest.stream())
        {
            web_sys::console::warn_1(&err);
        }
        let mut buses = BTreeMap::new();
        let mut taps = vec![Tap::new(&context, &shaper)?];
        for bus in Bus::ALL {
            let volume = context.create_gain().ok()?;
            let duck = context.create_gain().ok()?;
            duck.connect_with_audio_node(&volume).ok()?;
            volume.connect_with_audio_node(&master).ok()?;
            taps.push(Tap::new(&context, &volume)?);
            buses.insert(bus, (volume, duck));
        }
        Some(Self {
            context,
            master,
            _makeup: makeup,
            _limiter: limiter,
            _pre_shaper: pre_shaper,
            _shaper: shaper,
            _capture: capture,
            buses,
            taps,
            ducks: BTreeMap::new(),
        })
    }

    pub(super) fn input(&self, bus: Bus) -> Option<&GainNode> {
        self.buses.get(&bus).map(|(_, duck)| duck)
    }

    /// Seconds the speakers lag the audio clock: the context's processing and output latency,
    /// each 0 where the browser does not say.
    pub(super) fn latency_s(&self) -> f64 {
        ["baseLatency", "outputLatency"]
            .iter()
            .filter_map(|key| js_sys::Reflect::get(&self.context, &(*key).into()).ok())
            .filter_map(|value| value.as_f64())
            .sum()
    }
}

impl BattleAudio {
    /// Lowers each of `buses` to its share for `hold_ms` from `heard_ms`, then brings it back. A
    /// bus already further down for longer stays as it is; only a duck that moved a bus is logged.
    pub(super) fn duck(
        &mut self,
        hold_ms: f64,
        sound: &str,
        seq: Option<u64>,
        heard_ms: f64,
        buses: &[(Bus, f32)],
    ) {
        let Some(graph) = &mut self.graph else {
            return;
        };
        let now_s = graph.context.current_time();
        let until_s = now_s + hold_ms / 1000.0;
        let mut moved = false;
        for (bus, share) in buses {
            let Some((_, duck)) = graph.buses.get(bus) else {
                continue;
            };
            let ducks = graph.ducks.entry(*bus).or_default();
            let Some(steps) = ducks.add(*share, now_s, until_s) else {
                continue;
            };
            let gain = duck.gain();
            // A refused automation leaves the bus where it is; the duck line still records it.
            let mut level = gain.value();
            let _ = gain.cancel_scheduled_values(now_s);
            for (at_s, to) in steps {
                let glide_s = if to < level { DUCK_DOWN_S } else { DUCK_BACK_S };
                let _ = gain.set_target_at_time(to, at_s, glide_s);
                level = to;
            }
            moved = true;
        }
        if moved {
            let mut entry = log_entry(AudioVerb::Duck, sound, seq, "duck", heard_ms);
            entry.duration_ms = hold_ms;
            self.log.entries.push(entry);
        }
    }
}

/// How one sound plays.
pub(super) struct Voice {
    pub(super) gain: f32,
    pub(super) pan: f32,
    pub(super) rate: f32,
    /// When it starts, on the audio clock, in seconds.
    pub(super) when_s: f64,
}

pub(super) fn start_voice(
    graph: &Graph,
    buffer: &AudioBuffer,
    bus: Bus,
    voice: Voice,
    layer: Option<(AudioBuffer, f32)>,
) -> Option<()> {
    let input = graph.input(bus)?;
    let panner = graph.context.create_stereo_panner().ok()?;
    panner.pan().set_value(voice.pan);
    panner.connect_with_audio_node(input).ok()?;
    let (source, _) = start_into(
        graph,
        buffer,
        &panner,
        voice.gain,
        0.0,
        voice.rate,
        voice.when_s,
    )?;
    drop(source);
    if let Some((accent, gain)) = layer {
        // One placement and one scheduled onset for both parts of this voice.
        let _started = start_into(
            graph,
            &accent,
            &panner,
            voice.gain * gain,
            0.,
            voice.rate,
            voice.when_s,
        );
    }
    Some(())
}

/// Plays `buffer` from `offset_s` at `rate` into `into` through its own gain of `gain`, at
/// `when_s` on the audio clock (now when it has passed).
pub(super) fn start_into(
    graph: &Graph,
    buffer: &AudioBuffer,
    into: &AudioNode,
    gain: f32,
    offset_s: f64,
    rate: f32,
    when_s: f64,
) -> Option<(AudioBufferSourceNode, GainNode)> {
    let source = graph.context.create_buffer_source().ok()?;
    source.set_buffer(Some(buffer));
    source.playback_rate().set_value(rate);
    let level = graph.context.create_gain().ok()?;
    level.gain().set_value(gain);
    source.connect_with_audio_node(&level).ok()?;
    level.connect_with_audio_node(into).ok()?;
    source
        .start_with_when_and_grain_offset(when_s, offset_s)
        .ok()?;
    Some((source, level))
}

pub(super) fn start_bed(
    graph: &Graph,
    buffer: &AudioBuffer,
    gain: f32,
    offset_s: f64,
) -> Option<(AudioBufferSourceNode, GainNode)> {
    let input = graph.input(Bus::Ambience)?;
    let (source, level) = start_into(graph, buffer, input, 0.0, offset_s, 1.0, 0.0)?;
    source.set_loop(true);
    let now_s = graph.context.current_time();
    let _ = level.gain().set_value_at_time(0.0, now_s);
    let _ = level
        .gain()
        .linear_ramp_to_value_at_time(gain, now_s + BED_FADE_S);
    Some((source, level))
}
