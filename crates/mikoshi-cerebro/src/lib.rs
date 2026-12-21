//! El cerebro: recibe texto y devuelve texto, sin saber nada de audio.
//! Un modelo local contesta lo fácil y delega lo difícil, en una sola llamada.

mod mind;
mod ollama;
mod phrases;

pub use mind::{Mind, Outcome};
pub use ollama::Ollama;
