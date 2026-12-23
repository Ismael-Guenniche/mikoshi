//! `mikoshi servidor`: el cerebro para el móvil, por Tailscale. El protocolo, en docs/MOVIL.md.

use crate::ask::{claude, mind};
use crate::characters;
use crate::config::Config;
use crate::CONFIG;
use anyhow::Result;
use mikoshi_servidor::{Cast, Character, Token};
use std::path::Path;
use std::sync::Arc;

/// `only_here`: sin Tailscale, para pruebas en este PC.
pub fn serve(only_here: bool) -> Result<()> {
    let config = Arc::new(Config::load(Path::new(CONFIG))?);
    let characters = characters::load()?;
    let path = Token::path()?;
    let token = Token::load_or_create(&path)?;
    // Al salir así, Windows mata a Claude si estaba en marcha.
    ctrlc::set_handler(|| {
        println!("\nMikoshi fuera.");
        std::process::exit(0);
    })?;
    println!("Token en {}", path.display());
    let cast = Cast {
        // El mismo Claude que `preguntar`: solo lee, y solo su carpeta.
        claude: claude(&config),
        characters: characters
            .into_iter()
            .map(|character| {
                let config = config.clone();
                Character { name: character.name.clone(), mind: Box::new(move || mind(&config, &character)) }
            })
            .collect(),
    };
    mikoshi_servidor::run(cast, token, config.server.port, only_here)
}
