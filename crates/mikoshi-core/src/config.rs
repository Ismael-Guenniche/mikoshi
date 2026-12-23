use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::collections::hash_map::RandomState;
use std::collections::BTreeMap;
use std::hash::BuildHasher;
use std::path::Path;
use std::time::Duration;

/// Ajustes de fábrica, por si no existe el archivo.
const BUILTIN: &str = include_str!("../../../config/mikoshi.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(rename = "conversacion")]
    pub conversation: Conversation,
    #[serde(default)]
    pub whisper: Hints,
    #[serde(rename = "cerebro", default)]
    pub brain: Brain,
    #[serde(rename = "servidor", default)]
    pub server: Server,
    #[serde(rename = "pronunciacion", default)]
    pub pronunciation: BTreeMap<String, String>,
}

/// El modelo local, servido por Ollama.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Brain {
    #[serde(rename = "modelo")]
    pub model: String,
    #[serde(rename = "ollama")]
    pub url: String,
    /// El programa de Claude Code.
    pub claude: String,
    #[serde(rename = "modelo_claude")]
    pub claude_model: String,
    /// Lo único que Claude puede leer.
    #[serde(rename = "carpeta_claude")]
    pub claude_folder: String,
}

impl Default for Brain {
    fn default() -> Self {
        Self {
            model: "qwen3.5:4b".into(),
            url: "http://127.0.0.1:11434".into(),
            claude: "claude".into(),
            claude_model: "sonnet".into(),
            claude_folder: "cache/claude".into(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hints {
    /// Palabras que Whisper no conoce y tiene que escribir bien.
    #[serde(rename = "vocabulario", default)]
    vocabulary: Vec<String>,
}

impl Hints {
    /// La pista de Whisper, con cada palabra en una frase. En una lista a secas, "Oye, Mikoshi"
    /// pasaba a "Oye, mi coche". Vacía, sin pista.
    pub fn prompt(&self) -> String {
        self.vocabulary.iter().map(|word| format!("Oye, {word}.")).collect::<Vec<_>>().join(" ")
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Conversation {
    #[serde(rename = "silencio_s")]
    silence_s: f32,
    #[serde(rename = "saludo_s")]
    greet_s: f32,
    #[serde(rename = "palabras_salida")]
    pub exit_words: Vec<String>,
    #[serde(rename = "descarga_min")]
    sleep_min: f32,
    #[serde(rename = "interrupcion", default)]
    pub interruption: Interruption,
    #[serde(rename = "cancelar_eco", default = "yes")]
    pub cancel_echo: bool,
}

fn yes() -> bool {
    true
}

/// Qué le hace callarse cuando está hablando.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub enum Interruption {
    /// Que alguien hable.
    #[default]
    #[serde(rename = "voz")]
    Voice,
    /// Solo el wake word de quien habla.
    #[serde(rename = "nombre")]
    Name,
}

impl Conversation {
    pub fn silence(&self) -> Duration {
        Duration::from_secs_f32(self.silence_s)
    }

    pub fn greet_after(&self) -> Duration {
        Duration::from_secs_f32(self.greet_s)
    }

    pub fn sleep_after(&self) -> Duration {
        Duration::from_secs_f32(self.sleep_min * 60.0)
    }
}

/// Elige una frase al azar distinta de la anterior.
pub fn pick<'a>(phrases: &'a [String], last: Option<&str>) -> &'a str {
    let options: Vec<&String> = phrases.iter().filter(|p| Some(p.as_str()) != last).collect();
    if options.is_empty() {
        return &phrases[0];
    }
    // RandomState usa claves aleatorias: basta para elegir una frase.
    let random = RandomState::new().hash_one(0) as usize;
    options[random % options.len()]
}

/// `mikoshi servidor`, para el móvil.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Server {
    #[serde(rename = "puerto")]
    pub port: u16,
}

impl Default for Server {
    fn default() -> Self {
        Self { port: 7780 }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BUILTIN.to_string(),
            other => other.with_context(|| format!("No se pudo leer {}", path.display()))?,
        };
        Self::parse(&text).with_context(|| format!("Error en {}", path.display()))
    }

    fn parse(text: &str) -> Result<Self> {
        let config: Self = toml::from_str(text)?;
        let conversation = &config.conversation;
        ensure!(
            (1.0..=3600.0).contains(&conversation.silence_s),
            "`silencio_s` debe estar entre 1 y 3600"
        );
        ensure!(
            (0.2..=5.0).contains(&conversation.greet_s),
            "`saludo_s` debe estar entre 0.2 y 5"
        );
        ensure!(
            (0.05..=1440.0).contains(&conversation.sleep_min),
            "`descarga_min` debe estar entre 0.05 y 1440"
        );
        ensure!(config.server.port >= 1024, "`puerto` debe estar entre 1024 y 65535");
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_ajustes_de_fabrica_son_validos() {
        let config = Config::parse(BUILTIN).unwrap();
        assert!(config.pronunciation.contains_key("mikoshi"));
        assert!(config.conversation.cancel_echo);
        // Demasiado común: cerraba la conversación sin querer.
        assert!(!config.conversation.exit_words.contains(&"vale".to_string()));
        assert_eq!(config.whisper.prompt(), "Oye, Mikoshi. Oye, Johnny. Oye, Silverhand. Oye, choom. Oye, Night City.");
        assert_eq!(Hints::default().prompt(), "");
        assert_eq!(config.conversation.interruption, Interruption::Voice);
        let by_name = BUILTIN.replace("interrupcion = \"voz\"", "interrupcion = \"nombre\"");
        assert_eq!(Config::parse(&by_name).unwrap().conversation.interruption, Interruption::Name);
        assert!(Config::parse(&BUILTIN.replace("= \"voz\"", "= \"grito\"")).is_err());
        assert_eq!(config.server.port, Server::default().port);
        assert!(Config::parse(&BUILTIN.replace("puerto = 7780", "puerto = 80")).is_err());
    }

    #[test]
    fn no_repite_la_frase_anterior() {
        let phrases = ["a".to_string(), "b".to_string()];
        for _ in 0..50 {
            assert_eq!(pick(&phrases, Some("a")), "b");
        }
        assert_eq!(pick(&phrases[..1], Some("a")), "a");
    }
}
