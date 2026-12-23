//! El servidor para el móvil: un WebSocket que recibe texto y devuelve frases. La IA se queda en
//! este PC. El protocolo está en docs/MOVIL.md.

mod net;
mod protocol;
mod session;
mod tailscale;
#[cfg(all(test, windows))]
mod tests;
mod token;

pub use net::run;
pub use token::Token;

use mikoshi_cerebro::{Claude, Mind};

/// Quién contesta. Lo da el binario, que es quien lee la configuración.
pub struct Cast {
    /// El primero es el de por defecto.
    pub characters: Vec<Character>,
    pub claude: Claude,
}

pub struct Character {
    pub name: String,
    /// Una mente nueva, sin nada en la memoria: hay una por conversación.
    pub mind: Box<dyn Fn() -> Mind + Send + Sync>,
}
