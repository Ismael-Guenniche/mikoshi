//! Números y horas dichos en español, y comprobar que el modelo no se inventa ninguno.

use chrono::{NaiveTime, Timelike};

const UNITS: [&str; 30] = [
    "cero", "uno", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho", "nueve", "diez", "once", "doce",
    "trece", "catorce", "quince", "dieciséis", "diecisiete", "dieciocho", "diecinueve", "veinte", "veintiuno",
    "veintidós", "veintitrés", "veinticuatro", "veinticinco", "veintiséis", "veintisiete", "veintiocho",
    "veintinueve",
];
const TENS: [&str; 7] = ["treinta", "cuarenta", "cincuenta", "sesenta", "setenta", "ochenta", "noventa"];
/// Trozos de números más grandes: se prefieren en cifras, que no dan lugar a dudas.
const BIG: [&str; 16] = [
    "cien", "ciento", "doscientos", "trescientos", "cuatrocientos", "quinientos", "seiscientos", "setecientos",
    "ochocientos", "novecientos", "mil", "millon", "millones", "medio", "media", "docena",
];

const WEEKDAYS: [&str; 7] = ["lunes", "martes", "miercoles", "jueves", "viernes", "sabado", "domingo"];

/// De 0 a 99.
fn spell(n: u32) -> String {
    match n {
        0..=29 => UNITS[n as usize].to_string(),
        _ => {
            let ten = TENS[(n / 10 - 3) as usize];
            if n % 10 == 0 { ten.to_string() } else { format!("{ten} y {}", UNITS[(n % 10) as usize]) }
        }
    }
}

/// La hora como se dice: "las doce y veinte", "la una menos cuarto".
pub fn say_time(time: NaiveTime) -> String {
    let (hour, minute) = (time.hour(), time.minute());
    let (shown, rest) = match minute {
        0 => (hour, String::new()),
        15 => (hour, " y cuarto".into()),
        30 => (hour, " y media".into()),
        1..=34 => (hour, format!(" y {}", spell(minute))),
        45 => (hour + 1, " menos cuarto".into()),
        _ => (hour + 1, format!(" menos {}", spell(60 - minute))),
    };
    let shown = shown % 24;
    let name = match shown % 12 {
        0 => "las doce".to_string(),
        1 => "la una".to_string(),
        h => format!("las {}", spell(h)),
    };
    format!("{name}{rest}")
}

/// "de la noche", para detrás de la hora que se dice: a las 20:45, "las nueve menos cuarto de la noche".
pub fn part_of_day(time: NaiveTime) -> &'static str {
    let shown = (time.hour() + u32::from(time.minute() > 34)) % 24;
    match shown {
        1..=5 => "de la madrugada",
        6..=11 => "de la mañana",
        12 => "del mediodía",
        13..=20 => "de la tarde",
        _ => "de la noche",
    }
}

/// Un número como lo lee bien la voz: coma decimal y sin puntos de millar.
pub fn show(value: f64) -> String {
    let rounded = (value * 1e4).round() / 1e4;
    // Sin "-0".
    format!("{}", rounded + 0.0).replace('.', ",")
}

/// Minúsculas, sin tildes ni signos. Conserva la coma o el punto entre cifras.
pub fn plain(text: &str) -> String {
    let chars: Vec<char> = text.to_lowercase().chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let digit = |j: Option<usize>| j.and_then(|j| chars.get(j)).is_some_and(char::is_ascii_digit);
        out.push(match c {
            'á' => 'a',
            'é' => 'e',
            'í' => 'i',
            'ó' => 'o',
            'ú' | 'ü' => 'u',
            'ñ' => 'n',
            c if c.is_alphanumeric() => c,
            ',' | '.' if digit(i.checked_sub(1)) && digit(Some(i + 1)) => ',',
            '-' if digit(Some(i + 1)) && !digit(i.checked_sub(1)) => '-',
            _ => ' ',
        });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Los números de un texto, en cifras o en letra.
fn numbers(text: &str) -> Vec<String> {
    let mut text = format!(" {} ", plain(text));
    // De mayor a menor: "treinta y dos" antes que "dos". "Uno" casi nunca es un número.
    for n in (2..=99).rev() {
        text = text.replace(&format!(" {} ", plain(&spell(n))), &format!(" {n} "));
    }
    text.split_whitespace()
        .filter(|w| BIG.contains(w) || w.trim_start_matches('-').starts_with(|c: char| c.is_ascii_digit()))
        .map(String::from)
        .collect()
}

/// Habla de algún número.
pub fn has_numbers(text: &str) -> bool {
    !numbers(text).is_empty()
}

/// `reply` dice el resultado (`must`) y ningún número ni día de la semana que no esté en `known_texts`.
pub fn is_faithful(reply: &str, must: &str, known_texts: &[&str]) -> bool {
    let known: Vec<String> = known_texts.iter().flat_map(|t| numbers(t)).collect();
    let said = numbers(reply);
    let wanted = numbers(must);
    let days = |text: &str| -> Vec<&str> { WEEKDAYS.into_iter().filter(|d| plain(text).split(' ').any(|w| w == *d)).collect() };
    let known_days: Vec<&str> = known_texts.iter().flat_map(|t| days(t)).collect();
    if days(reply).iter().any(|d| !known_days.contains(d)) {
        return false;
    }
    let has_words = wanted.is_empty() && plain(reply).contains(&plain(must));
    (has_words || (!wanted.is_empty() && wanted.iter().all(|n| said.contains(n)))) && said.iter().all(|n| known.contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dice_la_hora_como_una_persona() {
        for (h, m, said) in [
            (0, 20, "las doce y veinte de la noche"),
            (0, 0, "las doce de la noche"),
            (1, 1, "la una y uno de la madrugada"),
            (9, 5, "las nueve y cinco de la mañana"),
            (12, 15, "las doce y cuarto del mediodía"),
            (12, 45, "la una menos cuarto de la tarde"),
            (17, 30, "las cinco y media de la tarde"),
            (20, 37, "las nueve menos veintitrés de la noche"),
            (23, 58, "las doce menos dos de la noche"),
        ] {
            let time = NaiveTime::from_hms_opt(h, m, 0).unwrap();
            assert_eq!(format!("{} {}", say_time(time), part_of_day(time)), said);
        }
    }

    #[test]
    fn escribe_los_numeros_para_la_voz() {
        assert_eq!([show(12.0), show(12.5), show(1.0 / 3.0), show(-0.0), show(1234567.0)], ["12", "12,5", "0,3333", "0", "1234567"]);
    }

    #[test]
    fn caza_los_numeros_inventados() {
        let known = ["15% * 80 = 12", "¿Cuánto es el quince por ciento de ochenta?"];
        for good in ["12.", "Doce, choom.", "El 15 % de 80 son 12.", "El quince por ciento de ochenta: doce."] {
            assert!(is_faithful(good, "12", &known), "{good}");
        }
        for bad in ["Ocho.", "Fácil, choom.", "12, o sea ciento veinte.", "Son 12,5.", "Doce y medio."] {
            assert!(!is_faithful(bad, "12", &known), "{bad}");
        }
        assert!(!is_faithful("12, y hoy es lunes.", "12", &known));
        assert!(is_faithful("Cae en viernes.", "viernes", &["es viernes"]));
        assert!(!is_faithful("Cae en jueves.", "viernes", &["es viernes"]));
    }
}
