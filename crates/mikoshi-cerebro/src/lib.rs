//! El cerebro: recibe texto y devuelve texto, sin saber nada de audio.
//! Un modelo local contesta lo fácil y delega lo difícil, en una sola llamada.

mod claude;
mod mind;
mod numbers;
mod ollama;
mod phrases;
mod tools;

pub use claude::{Answer, Claude};
pub use mind::{Mind, Outcome};
pub use ollama::Ollama;
