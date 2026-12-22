pub mod audio;
pub mod echo;
pub mod phrases;
pub mod piper;
pub mod player;
pub mod resample;
pub mod robot;
pub mod room;
pub mod segmenter;
pub mod stt;
pub mod tts;
pub mod vad;
mod vocoder;

use std::sync::Mutex;

pub use audio::Audio;
pub use echo::{EchoCanceller, Heard};
pub use phrases::split_phrases;
pub use piper::PiperTts;
pub use player::{Playback, Player, DEFAULT_OUTPUT_PRIORITY};
pub use room::Room;
pub use resample::{resample, Resampler};
pub use robot::{robotize, RobotConfig, RobotFilter, RobotPreset};
pub use segmenter::{Segmenter, SpeechEvent};
pub use stt::Whisper;
pub use tts::{Tts, WindowsTts};
pub use vad::{Vad, HEARING_RATE, VAD_FRAME};

/// Entorno de ONNX Runtime, sin la telemetría que envía a Microsoft por defecto.
/// Solo puede haber uno por proceso: lo comparten Piper y el VAD.
fn onnx_environment() -> anyhow::Result<ort::environment::Environment> {
    static SHARED: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(environment) = &*shared {
        return Ok(environment.clone());
    }
    let environment = ort::init().with_telemetry(false).build()?;
    *shared = Some(environment.clone());
    Ok(environment)
}
