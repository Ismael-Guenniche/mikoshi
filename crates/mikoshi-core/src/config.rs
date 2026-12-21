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
    #[serde(rename = "frases")]
    pub phrases: Phrases,
    #[serde(rename = "conversacion")]
    pub conversation: Conversation,
    #[serde(rename = "pronunciacion", default)]
    pub pronunciation: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Phrases {
    #[serde(rename = "activacion")]
    pub wake: Vec<String>,
    #[serde(rename = "despedida")]
    pub farewell: Vec<String>,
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
        ensure!(
            !config.phrases.wake.is_empty() && !config.phrases.farewell.is_empty(),
            "Hace falta al menos una frase de activación y una de despedida"
        );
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
