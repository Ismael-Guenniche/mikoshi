pub mod audio;
pub mod phrases;
pub mod piper;
pub mod player;
pub mod resample;
pub mod robot;
pub mod segmenter;
pub mod stt;
pub mod tts;
pub mod vad;
mod vocoder;

pub use audio::Audio;
pub use phrases::split_phrases;
pub use piper::PiperTts;
pub use player::{Player, DEFAULT_OUTPUT_PRIORITY};
pub use resample::{resample, Resampler};
pub use robot::{robotize, RobotConfig, RobotFilter, RobotPreset};
pub use segmenter::{Segmenter, SpeechEvent};
pub use stt::Whisper;
pub use tts::{Tts, WindowsTts};
pub use vad::{Vad, HEARING_RATE, VAD_FRAME};

/// Entorno de ONNX Runtime, sin la telemetría que envía a Microsoft por defecto.
fn onnx_environment() -> anyhow::Result<ort::environment::Environment> {
    Ok(ort::init().with_telemetry(false).build()?)
}
