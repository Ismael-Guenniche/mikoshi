/// Tras estas, el punto no cierra la frase.
const ABBREVIATIONS: &[&str] = &["sr.", "sra.", "dr.", "dra.", "ud.", "uds.", "p.", "ej.", "núm.", "pág.", "aprox."];

/// Corta en frases un texto que llega a trozos, para decir cada una en cuanto está entera.
#[derive(Default)]
pub struct Phrases {
    pending: String,
}

impl Phrases {
    /// Añade un trozo y devuelve las frases que hayan quedado cerradas.
    pub fn push(&mut self, piece: &str) -> Vec<String> {
        self.pending.push_str(piece);
        let mut done = Vec::new();
        while let Some(end) = phrase_end(&self.pending) {
            let rest = self.pending.split_off(end);
            done.extend(speakable(&std::mem::replace(&mut self.pending, rest)));
        }
        done
    }

    /// Lo que quede al terminar, aunque no acabe en punto.
    pub fn finish(&mut self) -> Option<String> {
        speakable(&std::mem::take(&mut self.pending))
    }
}

/// Dónde acaba la primera frase. Hace falta ver el espacio de después: "3." puede ser "3.5".
fn phrase_end(text: &str) -> Option<usize> {
    let mut word_start = 0;
    for (i, c) in text.char_indices() {
        if c == '\n' {
            return Some(i + 1);
        }
        if c.is_whitespace() {
            if closes_phrase(&text[word_start..i]) {
                return Some(i);
            }
            word_start = i + c.len_utf8();
        }
    }
    None
}

fn closes_phrase(word: &str) -> bool {
    let bare = word.trim_end_matches(['"', '\'', '»', '”', ')', '*', '_']);
    let start = bare.trim_start_matches(['(', '«', '"', '¿', '¡', '*', '_']).to_lowercase();
    // "1." al principio de una lista tampoco es una frase.
    let numbered = start.strip_suffix('.').is_some_and(|n| !n.is_empty() && n.len() <= 2 && n.chars().all(|c| c.is_ascii_digit()));
    bare.ends_with(['.', '!', '?', '…']) && !numbered && !ABBREVIATIONS.contains(&start.as_str())
}

/// Quita lo que no se puede decir en voz alta: marcas de markdown y emojis.
fn speakable(phrase: &str) -> Option<String> {
    let line = phrase.trim();
    let line = line.strip_prefix("- ").unwrap_or(line);
    let plain: String = line.chars().filter(|c| !matches!(c, '*' | '`' | '#' | '_') && !is_emoji(*c)).collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    plain.chars().any(char::is_alphanumeric).then_some(plain)
}

fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0x200D)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(pieces: &[&str]) -> Vec<String> {
        let mut phrases = Phrases::default();
        let mut all: Vec<String> = pieces.iter().flat_map(|p| phrases.push(p)).collect();
        all.extend(phrases.finish());
        all
    }

    #[test]
    fn da_cada_frase_en_cuanto_se_cierra() {
        let mut phrases = Phrases::default();
        assert!(phrases.push("Son las tr").is_empty());
        assert!(phrases.push("es.").is_empty());
        assert_eq!(phrases.push(" Duer"), ["Son las tres."]);
        assert_eq!(phrases.finish().as_deref(), Some("Duer"));
        assert_eq!(phrases.finish(), None);
    }

    #[test]
    fn no_corta_decimales_abreviaturas_ni_listas() {
        assert_eq!(cut(&["Usa 3", ".", "5 GB, p. ej. el Sr. López."]), ["Usa 3.5 GB, p. ej. el Sr. López."]);
        assert_eq!(cut(&["1. Abre el menú.\n2. Cierra."]), ["1. Abre el menú.", "2. Cierra."]);
    }

    #[test]
    fn quita_lo_que_no_se_puede_decir() {
        assert_eq!(cut(&["**Hecho.** 😎 ✅\n\n- `cargo build`\n# Fin\n---"]), ["Hecho.", "cargo build", "Fin"]);
    }
}
