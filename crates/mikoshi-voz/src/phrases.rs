/// Abreviaturas cuyo punto no cierra la frase.
const ABBREVIATIONS: &[&str] = &["sr.", "sra.", "dr.", "dra.", "d.", "dña.", "p.", "ej.", "núm.", "pág."];

/// Divide un texto en frases para empezar a hablar antes de sintetizarlo entero.
pub fn split_phrases(text: &str) -> Vec<String> {
    let mut phrases = Vec::new();
    for line in text.lines() {
        let mut phrase = String::new();
        for word in line.split_whitespace() {
            if !phrase.is_empty() {
                phrase.push(' ');
            }
            phrase.push_str(word);
            if closes_phrase(word) {
                phrases.push(std::mem::take(&mut phrase));
            }
        }
        if !phrase.is_empty() {
            phrases.push(phrase);
        }
    }
    // Un trozo sin letras ni números no se puede pronunciar.
    phrases.retain(|p| p.chars().any(char::is_alphanumeric));
    phrases
}

fn closes_phrase(word: &str) -> bool {
    let bare = word.trim_end_matches(['"', '\'', '»', '”', ')']);
    bare.ends_with(['.', '!', '?', '…'])
        && !ABBREVIATIONS.contains(&bare.trim_start_matches(['(', '«', '"', '¿', '¡']).to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corta_por_signos_y_saltos_de_linea() {
        assert_eq!(
            split_phrases("Hola.  ¿Qué quieres? «Nada.» Espera…\nSin punto\n\n... Fin!"),
            ["Hola.", "¿Qué quieres?", "«Nada.»", "Espera…", "Sin punto", "Fin!"]
        );
    }

    #[test]
    fn no_corta_decimales_ni_abreviaturas() {
        assert_eq!(
            split_phrases("El Sr. López usa 3.5 GB, p. ej. en Whisper."),
            ["El Sr. López usa 3.5 GB, p. ej. en Whisper."]
        );
        assert!(split_phrases(" ... \n").is_empty());
    }
}
