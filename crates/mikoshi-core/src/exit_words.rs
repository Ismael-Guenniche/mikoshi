/// Whisper escribe los nombres de mil maneras: "Micosi", "Nicosia"...
const NAME_TYPOS: usize = 2;
/// Los nombres más cortos tienen que sonar igual: "Toni" no es "Yoni".
const LONG_NAME: usize = 6;
/// Parte de lo oído que tiene que coincidir para darlo por eco.
const OWN_VOICE: f32 = 0.7;

/// La frase entera son órdenes de salida, una o varias seguidas ("eso es todo, gracias").
/// "Para" cierra; "¿para qué sirve?" no.
pub fn matches(heard: &str, exit_words: &[String], names: &[String]) -> bool {
    let heard = without_name(heard, names);
    let exits: Vec<Vec<String>> = exit_words.iter().map(|w| words(w)).filter(|w| !w.is_empty()).collect();
    !heard.is_empty() && only_exits(&heard, &exits)
}

fn only_exits(heard: &[String], exits: &[Vec<String>]) -> bool {
    heard.is_empty()
        || exits.iter().any(|e| heard.strip_prefix(e.as_slice()).is_some_and(|rest| only_exits(rest, exits)))
}

/// Contesta a "¿se lo pregunto?": sí, no, o habla de otra cosa.
pub fn consent(heard: &str, names: &[String]) -> Option<bool> {
    const YES: [&str; 14] = [
        "si", "claro", "vale", "venga", "adelante", "dale", "ok", "okay", "hazlo", "preguntaselo", "pregunta",
        "preguntale", "perfecto", "bueno",
    ];
    const NO: [&str; 5] = ["no", "dejalo", "nada", "olvidalo", "mejor"];
    // Primero el nombre suelto: "Mikoshi, sí" se parece demasiado a "Mikoshi".
    let heard = without_name(strip_leading_name(heard, names), names);
    // Una frase larga que empieza por "sí" o "no" suele ser otra cosa: "no me funciona el micro".
    if heard.len() > 5 {
        return None;
    }
    let first = heard.first()?.as_str();
    if NO.contains(&first) {
        return Some(false);
    }
    (YES.contains(&first) && !heard.iter().any(|w| w == "no")).then_some(true)
}

/// No ha dicho nada, o solo el nombre.
pub fn is_only_name(heard: &str, names: &[String]) -> bool {
    without_name(heard, names).is_empty()
}

/// Quita el nombre del principio: "Silverhand, ¿qué hora es?" → "¿qué hora es?".
pub fn strip_leading_name<'a>(text: &'a str, names: &[String]) -> &'a str {
    let mut rest = text.trim_start();
    while let Some((first, after)) = rest.split_once(char::is_whitespace) {
        if !is_name(&words(first).concat(), names) {
            break;
        }
        rest = after.trim_start();
    }
    rest
}

/// Lo oído es lo que él mismo estaba diciendo: eco que se ha colado, no una respuesta.
pub fn is_own_voice(heard: &str, said: &str) -> bool {
    let (heard, said) = (words(heard), words(said));
    if heard.is_empty() {
        return false;
    }
    // Palabras en común y en el mismo orden (subsecuencia más larga).
    let mut row = vec![0; said.len() + 1];
    for h in &heard {
        let mut diagonal = 0;
        for (j, s) in said.iter().enumerate() {
            let typos = usize::from(h.len() >= LONG_NAME);
            let same = distance(&sound(h), &sound(s)) <= typos;
            let best = if same { diagonal + 1 } else { row[j].max(row[j + 1]) };
            diagonal = std::mem::replace(&mut row[j + 1], best);
        }
    }
    row[said.len()] as f32 >= OWN_VOICE * heard.len() as f32
}

fn without_name(text: &str, names: &[String]) -> Vec<String> {
    let mut words = words(text);
    // El nombre solo cuenta al principio o al final, como al dirigirse a alguien.
    // A veces llega partido en dos: "Nico si, para". Y puede ser doble: "Johnny Silverhand".
    while let Some(n) = (1..=2).find(|&n| words.len() >= n && is_name(&words[words.len() - n..].concat(), names)) {
        words.truncate(words.len() - n);
    }
    while let Some(n) = (1..=2).find(|&n| words.len() >= n && is_name(&words[..n].concat(), names)) {
        words.drain(..n);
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

fn is_name(word: &str, names: &[String]) -> bool {
    let word = sound(word);
    names.iter().map(|n| sound(n)).any(|name| {
        let typos = if name.len() < LONG_NAME { 0 } else { NAME_TYPOS };
        // "Mi casa" se parece demasiado a "Mikoshi": la sílaba "ko" tiene que estar.
        (!name.contains("ko") || word.contains("ko")) && distance(&word, &name) <= typos
    })
}

/// Mismo sonido, mismas letras: "micoshi" y "mikosi", o "Johnny" y "Yoni".
fn sound(word: &str) -> String {
    let mut out = String::new();
    for c in word.chars() {
        let c = match c {
            'h' => continue,
            'c' => 'k',
            'j' => 'y',
            c => c,
        };
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    if out.ends_with('y') {
        out.pop();
        out.push('i');
    }
    out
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

    fn mikoshi() -> Vec<String> {
        vec!["mikoshi".into()]
    }

    fn johnny() -> Vec<String> {
        vec!["johnny".into(), "silverhand".into()]
    }

    #[test]
    fn cada_personaje_atiende_por_su_nombre() {
        for name in ["Johnny.", "Yoni", "Jonny Silverhand", "Silver Hand."] {
            assert!(is_only_name(name, &johnny()), "{name}");
        }
        for other in ["Mikoshi", "Toni", "John", "Mano de plata"] {
            assert!(!is_only_name(other, &johnny()), "{other}");
        }
        assert!(matches("Gracias, Johnny.", &list(), &johnny()));
        assert!(!matches("Gracias, Johnny.", &list(), &mikoshi()));
        assert_eq!(strip_leading_name("Silverhand, ¿qué hora es?", &johnny()), "¿qué hora es?");
        assert_eq!(strip_leading_name("¿Qué hora es, Johnny?", &johnny()), "¿Qué hora es, Johnny?");
    }

    #[test]
    fn reconoce_su_propia_voz() {
        let said = "Recibido. Mañana hará sol en casi toda la península.";
        for echo in ["Recibido.", "mañana hará sol", "Recibida, mañana hará sola en casi toda"] {
            assert!(is_own_voice(echo, said), "{echo}");
        }
        for other in ["", "¿Y pasado mañana?", "Calla un momento", "Sol en Madrid, por favor"] {
            assert!(!is_own_voice(other, said), "{other}");
        }
    }

    #[test]
    fn sale_solo_si_es_toda_la_frase() {
        for yes in ["Para.", "¡Gracias, Mikoshi!", "Micosi, para", "Eso es todo.", "Adios", "Gracias, Nicosia.", "Eso es todo, gracias.", "Nico si para."] {
            assert!(matches(yes, &list(), &mikoshi()), "{yes}");
        }
        for no in ["¿Para qué sirve esto?", "Gracias por nada", "", "Mikoshi", "Para el servidor", "Mi cocina, gracias"] {
            assert!(!matches(no, &list(), &mikoshi()), "{no}");
        }
    }

    #[test]
    fn entiende_si_le_dan_permiso() {
        for yes in ["Sí.", "Sí, claro.", "Vale, pregúntaselo.", "Mikoshi, sí.", "Venga, dale."] {
            assert_eq!(consent(yes, &mikoshi()), Some(true), "{yes}");
        }
        for no in ["No.", "No, gracias.", "Déjalo.", "Mejor no.", "Nada, déjalo."] {
            assert_eq!(consent(no, &mikoshi()), Some(false), "{no}");
        }
        // Su propia voz colándose no puede dar permiso.
        for other in ["", "¿Qué hora es?", "¿Se lo pregunto?", "Eso es para Claude.", "Vale, no.", "Sí pero antes dime qué hora es"] {
            assert_eq!(consent(other, &mikoshi()), None, "{other}");
        }
    }

    #[test]
    fn reconoce_el_nombre_suelto() {
        assert!(is_only_name("Mikoshi.", &mikoshi()));
        assert!(is_only_name("¿Micoshi?", &mikoshi()));
        assert!(is_only_name("…", &mikoshi()));
        assert!(!is_only_name("Música", &mikoshi()));
        assert!(!is_only_name("Correo", &mikoshi()));
        assert!(!is_only_name("Abre el correo", &mikoshi()));
    }
}
