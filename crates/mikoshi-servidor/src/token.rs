//! La contraseña del servidor. Se genera en este PC y vive fuera del repositorio, que es público.

use anyhow::{anyhow, ensure, Context, Result};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// 128 bits: no se adivina probando.
const BYTES: usize = 16;

/// Sin `Debug` ni `Display`, para que no acabe impreso.
pub struct Token(String);

impl Token {
    /// Dónde se guarda: en la carpeta de datos del usuario, que git no ve ni por error.
    pub fn path() -> Result<PathBuf> {
        let folder = std::env::var_os("LOCALAPPDATA").context("Falta la variable LOCALAPPDATA")?;
        Ok(Path::new(&folder).join("Mikoshi").join("token-movil.txt"))
    }

    /// Lee el token o, si no hay, crea uno. Para cambiarlo basta con borrar el archivo.
    pub fn load_or_create(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Self::check(&text).with_context(|| format!("{}: bórralo y se creará otro", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Self::create(path),
            Err(e) => Err(e).with_context(|| format!("No se pudo leer {}", path.display())),
        }
    }

    #[cfg(test)]
    pub(crate) fn fixed(text: &str) -> Self {
        Self(text.into())
    }

    pub(crate) fn admits(&self, given: &str) -> bool {
        // Tarda lo mismo se parezca o no: el tiempo no da pistas.
        given.len() == self.0.len() && given.bytes().zip(self.0.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0
    }

    fn check(text: &str) -> Result<Self> {
        let text = text.trim();
        // Uno puesto a mano también vale, si es igual de largo.
        ensure!(text.len() >= BYTES * 2 && text.chars().all(|c| c.is_ascii_alphanumeric()), "El token no es válido");
        Ok(Self(text.to_string()))
    }

    fn create(path: &Path) -> Result<Self> {
        let mut bytes = [0; BYTES];
        getrandom::fill(&mut bytes).map_err(|e| anyhow!("Windows no da números aleatorios: {e}"))?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).with_context(|| format!("No se pudo crear {}", folder.display()))?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("No se pudo crear {}", path.display()))?;
        file.write_all(token.as_bytes()).with_context(|| format!("No se pudo escribir {}", path.display()))?;
        Ok(Self(token))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("mikoshi-token-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder.join("dentro").join("token.txt")
    }

    #[test]
    fn se_crea_una_vez_y_se_conserva() {
        let path = temporary("crea");
        let first = Token::load_or_create(&path).unwrap();
        assert_eq!(first.0.len(), 32);
        assert_eq!(fs::read_to_string(&path).unwrap(), first.0);
        assert!(Token::load_or_create(&path).unwrap().admits(&first.0));
        fs::remove_file(&path).unwrap();
        assert!(!Token::load_or_create(&path).unwrap().admits(&first.0));
    }

    #[test]
    fn solo_admite_el_exacto() {
        let token = Token("0123456789abcdef0123456789abcdef".into());
        assert!(token.admits("0123456789abcdef0123456789abcdef"));
        for wrong in ["", "0123", "0123456789abcdef0123456789abcdee", "0123456789abcdef0123456789abcdef0", "0123456789ABCDEF0123456789ABCDEF"] {
            assert!(!token.admits(wrong), "{wrong}");
        }
    }

    #[test]
    fn no_acepta_un_archivo_vacio_ni_uno_corto() {
        let path = temporary("corto");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for bad in ["", "  \n", "1234", "0123456789abcdef 0123456789abcdef"] {
            fs::write(&path, bad).unwrap();
            assert!(Token::load_or_create(&path).is_err(), "{bad:?}");
        }
        fs::write(&path, "0123456789abcdef0123456789abcdef\r\n").unwrap();
        assert!(Token::load_or_create(&path).unwrap().admits("0123456789abcdef0123456789abcdef"));
    }

    #[test]
    fn se_guarda_fuera_del_repositorio() {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
        assert!(repository.join("Cargo.lock").exists());
        assert!(!Token::path().unwrap().starts_with(repository));
    }
}
