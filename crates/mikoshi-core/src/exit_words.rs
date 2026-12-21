/// El nombre tal como queda en `sound`.
const NAME: &str = "mikosi";
/// Whisper escribe el nombre de mil maneras: "Micosi", "Nicosia"...
const NAME_TYPOS: usize = 2;

/// La frase entera son órdenes de salida, una o varias seguidas ("eso es todo, gracias").
/// "Para" cierra; "¿para qué sirve?" no.
pub fn matches(heard: &str, exit_words: &[String]) -> bool {
    let heard = without_name(heard);
    let exits: Vec<Vec<String>> = exit_words.iter().map(|w| words(w)).filter(|w| !w.is_empty()).collect();
    !heard.is_empty() && only_exits(&heard, &exits)
}

fn only_exits(heard: &[String], exits: &[Vec<String>]) -> bool {
    heard.is_empty()
        || exits.iter().any(|e| heard.strip_prefix(e.as_slice()).is_some_and(|rest| only_exits(rest, exits)))
}

/// No ha dicho nada, o solo el nombre.
pub fn is_only_name(heard: &str) -> bool {
    without_name(heard).is_empty()
}

fn without_name(text: &str) -> Vec<String> {
    let mut words = words(text);
    // El nombre solo cuenta al principio o al final, como al dirigirse a alguien.
    // A veces llega partido en dos: "Nico si, para".
    for n in [1, 2] {
        if words.len() >= n && is_name(&words[words.len() - n..].concat()) {
            words.truncate(words.len() - n);
            break;
        }
    }
    for n in [1, 2] {
        if words.len() >= n && is_name(&words[..n].concat()) {
            words.drain(..n);
            break;
        }
    }
    words
}

fn words(text: &str) -> Vec<String> {
    let plain: String = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' => 'a',
            'é' => 'e',
            'í' => 'i',
            'ó' => 'o',
            'ú' | 'ü' => 'u',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect();
    plain.split_whitespace().map(String::from).collect()
}

fn is_name(word: &str) -> bool {
    // Mismo sonido, misma letra: "micoshi" y "mikosi" son lo mismo.
    let sound = word.replace('c', "k").replace('h', "");
    sound.contains("ko") && distance(&sound, NAME) <= NAME_TYPOS
}

/// Distancia de edición.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let replace = diagonal + usize::from(ca != *cb);
            diagonal = row[j + 1];
            row[j + 1] = replace.min(row[j] + 1).min(diagonal + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<String> {
        ["para", "gracias", "eso es todo", "adiós"].map(String::from).to_vec()
    }

    #[test]
    fn sale_solo_si_es_toda_la_frase() {
        for yes in ["Para.", "¡Gracias, Mikoshi!", "Micosi, para", "Eso es todo.", "Adios", "Gracias, Nicosia.", "Eso es todo, gracias.", "Nico si para."] {
            assert!(matches(yes, &list()), "{yes}");
        }
        for no in ["¿Para qué sirve esto?", "Gracias por nada", "", "Mikoshi", "Para el servidor", "Mi cocina, gracias"] {
            assert!(!matches(no, &list()), "{no}");
        }
    }

    #[test]
    fn reconoce_el_nombre_suelto() {
        assert!(is_only_name("Mikoshi."));
        assert!(is_only_name("¿Micoshi?"));
        assert!(is_only_name("…"));
        assert!(!is_only_name("Música"));
        assert!(!is_only_name("Correo"));
        assert!(!is_only_name("Abre el correo"));
    }
}
