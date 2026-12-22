use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Personajes de fábrica, por si no existe el archivo.
const BUILTIN: &str = include_str!("../../../config/personajes.toml");
const CONFIG: &str = "config/personajes.toml";
const PIPER_DIR: &str = "modelos/piper";
/// Voces que no se suben nunca: está en .gitignore.
const PRIVATE_DIR: &str = "modelos/privado";
/// Con menos letras el wake word salta solo.
const MIN_LETTERS: usize = 5;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    personaje: Vec<Character>,
}

/// Un alma con personalidad.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Character {
    #[serde(rename = "nombre")]
    pub name: String,
    pub wake_words: Vec<String>,
    #[serde(rename = "umbral")]
    pub threshold: f32,
    piper: String,
    pub preset: String,
    rvc: Option<String>,
    #[serde(rename = "saludos")]
    pub greetings: Vec<String>,
    #[serde(rename = "despedidas")]
    pub farewells: Vec<String>,
    /// Instrucciones para el modelo de lenguaje (Fase 3).
    #[serde(rename = "personalidad")]
    pub personality: String,
    /// Si una frase del modelo contiene algo de esto, no se dice.
    #[serde(rename = "nunca_dice", default)]
    pub never_says: Vec<String>,
    /// Para hacer tiempo cuando la respuesta tarda.
    #[serde(rename = "esperas", default = "waits")]
    pub waits: Vec<String>,
    /// Pide permiso para preguntar a Claude.
    #[serde(rename = "avisa_claude", default = "asks_claude")]
    pub asks_claude: String,
    /// Le han dicho que no.
    #[serde(rename = "sin_claude", default = "without_claude")]
    pub without_claude: String,
    /// Ha fallado el modelo local.
    #[serde(rename = "fallo_local", default = "local_broken")]
    pub local_broken: String,
    #[serde(rename = "fallo_claude", default = "claude_broken")]
    pub claude_broken: String,
}

fn waits() -> Vec<String> {
    vec!["Un momento.".into()]
}

fn asks_claude() -> String {
    "Eso es para Claude y gasta cuota. ¿Se lo pregunto?".into()
}

fn without_claude() -> String {
    "Descartado.".into()
}

fn local_broken() -> String {
    "El modelo local no responde.".into()
}

fn claude_broken() -> String {
    "Claude no responde.".into()
}

impl Character {
    pub fn piper_model(&self) -> PathBuf {
        Path::new(PIPER_DIR).join(format!("{}.onnx", self.piper))
    }

    /// Voz RVC privada, si tiene. Aún no hay motor que la use.
    pub fn rvc_model(&self) -> Option<PathBuf> {
        self.rvc.as_ref().map(|file| Path::new(PRIVATE_DIR).join(file))
    }

    /// Todo lo que dice tal cual está escrito.
    pub fn fixed_phrases(&self) -> Vec<String> {
        let single = [&self.asks_claude, &self.without_claude, &self.local_broken, &self.claude_broken];
        [&self.greetings, &self.farewells, &self.waits].into_iter().flatten().chain(single).cloned().collect()
    }

    /// Las palabras sueltas con las que se le llama.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            self.wake_words.iter().flat_map(|w| w.split_whitespace()).map(String::from).collect();
        names.sort();
        names.dedup();
        names
    }

    fn validate(&self) -> Result<()> {
        ensure!(!self.wake_words.is_empty(), "Necesita al menos un wake word");
        for word in &self.wake_words {
            ensure!(
                word.split(' ').all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase())),
                "\"{word}\": los wake words van en minúsculas, sin tildes ni signos"
            );
            ensure!(
                word.chars().filter(|c| *c != ' ').count() >= MIN_LETTERS,
                "\"{word}\" es demasiado corto: saltaría solo. Mínimo {MIN_LETTERS} letras"
            );
        }
        ensure!((0.1..=0.95).contains(&self.threshold), "`umbral` debe estar entre 0.1 y 0.95");
        ensure!(
            !self.greetings.is_empty() && !self.farewells.is_empty() && !self.waits.is_empty(),
            "Hace falta al menos un saludo, una despedida y una espera"
        );
        for file in [Some(&self.piper), self.rvc.as_ref()].into_iter().flatten() {
            ensure!(!file.contains(['/', '\\', ':']), "\"{file}\": solo el nombre, sin carpetas");
        }
        Ok(())
    }
}

/// Lee los personajes. Siempre hay al menos uno: el primero es el de por defecto.
pub fn load() -> Result<Vec<Character>> {
    let text = match std::fs::read_to_string(CONFIG) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BUILTIN.to_string(),
        other => other.with_context(|| format!("No se pudo leer {CONFIG}"))?,
    };
    parse(&text).with_context(|| format!("Error en {CONFIG}"))
}

fn parse(text: &str) -> Result<Vec<Character>> {
    let characters = toml::from_str::<File>(text)?.personaje;
    ensure!(!characters.is_empty(), "No hay ningún personaje");
    let mut taken: Vec<&str> = Vec::new();
    for character in &characters {
        character.validate().with_context(|| format!("Personaje \"{}\"", character.name))?;
        for word in &character.wake_words {
            ensure!(!taken.contains(&word.as_str()), "El wake word \"{word}\" está repetido");
            taken.push(word);
        }
    }
    Ok(characters)
}

/// Busca por nombre; sin él, el de por defecto.
pub fn find(characters: &[Character], name: Option<&str>) -> Result<usize> {
    let Some(name) = name else { return Ok(0) };
    characters.iter().position(|c| c.name.eq_ignore_ascii_case(name)).with_context(|| {
        let names: Vec<&str> = characters.iter().map(|c| c.name.as_str()).collect();
        format!("No existe el personaje \"{name}\". Hay: {}", names.join(", "))
    })
}

/// A quién despierta un wake word.
pub fn woken_by(characters: &[Character], word: &str) -> Option<usize> {
    characters.iter().position(|c| c.wake_words.iter().any(|w| w == word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_personajes_de_fabrica_son_validos() {
        let all = parse(BUILTIN).unwrap();
        assert_eq!(find(&all, None).unwrap(), 0);
        let johnny = find(&all, Some("johnny")).unwrap();
        for word in ["johnny", "silverhand", "johnny silverhand"] {
            assert_eq!(woken_by(&all, word), Some(johnny));
        }
        assert_eq!(woken_by(&all, "mikoshi"), Some(0));
        for name in ["johnny", "silverhand"] {
            assert!(all[johnny].names().contains(&name.to_string()));
        }
        assert!(all.iter().all(|c| !c.personality.trim().is_empty()));
    }

    #[test]
    fn rechaza_palabras_cortas_repetidas_y_rutas() {
        for (from, to) in [
            ("[\"johnny\",", "[\"john\","),
            ("[\"johnny\",", "[\"mikoshi\","),
            ("# rvc = \"johnny.pth\"", "rvc = \"../johnny.pth\""),
        ] {
            let bad = BUILTIN.replace(from, to);
            assert_ne!(bad, BUILTIN);
            assert!(parse(&bad).is_err(), "{to}");
        }
    }
}
