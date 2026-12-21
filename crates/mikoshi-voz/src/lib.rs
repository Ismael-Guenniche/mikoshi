pub mod audio;
pub mod phrases;
pub mod piper;
pub mod player;
pub mod resample;
pub mod robot;
pub mod tts;
mod vocoder;

pub use audio::Audio;
pub use phrases::split_phrases;
pub use piper::PiperTts;
pub use player::{Player, DEFAULT_OUTPUT_PRIORITY};
pub use resample::resample;
pub use robot::{robotize, RobotConfig, RobotFilter, RobotPreset};
pub use tts::{Tts, WindowsTts};
