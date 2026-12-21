use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

/// Ajustes de fábrica, por si no existe el archivo.
const BUILTIN: &str = include_str!("../../../config/mikoshi.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(rename = "pronunciacion", default)]
    pub pronunciation: BTreeMap<String, String>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BUILTIN.to_string(),
            other => other.with_context(|| format!("No se pudo leer {}", path.display()))?,
        };
        toml::from_str(&text).with_context(|| format!("Error en {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_ajustes_de_fabrica_son_validos() {
        let config: Config = toml::from_str(BUILTIN).unwrap();
        assert!(config.pronunciation.contains_key("mikoshi"));
    }
}
