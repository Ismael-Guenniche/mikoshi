pub mod audio;
pub mod phrases;
pub mod player;
pub mod robot;
pub mod tts;

pub use audio::Audio;
pub use phrases::split_phrases;
pub use player::{Player, DEFAULT_OUTPUT_PRIORITY};
pub use robot::{robotize, RobotConfig, RobotFilter, RobotPreset};
pub use tts::{Tts, WindowsTts};
