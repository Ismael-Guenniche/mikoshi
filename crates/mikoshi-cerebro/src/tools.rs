//! Las cuentas y las fechas las hace el código. El modelo solo elige la operación.

use crate::numbers::{has_numbers, is_faithful, part_of_day, plain, say_time, show};
use anyhow::{bail, ensure, Context, Result};
use chrono::{Datelike, Days, Duration, Months, NaiveDate, NaiveDateTime};
use serde_json::{json, Value};

pub const CALCULATE: &str = "calcular";
pub const DATES: &str = "calcular_fecha";
pub const TIME: &str = "decir_hora";

const DAYS: [&str; 7] = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
const MONTHS: [&str; 12] = [
    "enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre",
    "diciembre",
];
/// Las que caen siempre el mismo día. Sin tildes.
const HOLIDAYS: [(&str, u32, u32); 9] = [
    ("nochebuena", 24, 12),
    ("navidad", 25, 12),
    ("nochevieja", 31, 12),
    ("fin de ano", 31, 12),
    ("ano nuevo", 1, 1),
    ("reyes", 6, 1),
    ("san valentin", 14, 2),
    ("halloween", 31, 10),
    ("constitucion", 6, 12),
];

/// Lo que sale de una herramienta.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// Frase completa y correcta: la que se dice si el modelo no la repite bien.
    pub text: String,
    /// Lo que no puede faltar en la respuesta.
    pub must: String,
    /// Con esas palabras exactas. Para la hora: "las una y doce" lleva los números bien.
    pub literal: bool,
}

impl Found {
    fn new(text: String, must: impl Into<String>) -> Self {
        Self { text, must: must.into(), literal: false }
    }

    /// El modelo lo ha contado bien: está el resultado y no hay números inventados.
    pub fn is_told_by(&self, reply: &str, question: &str) -> bool {
        is_faithful(reply, &self.must, &[&self.text, question])
            && (!self.literal || format!(" {} ", plain(reply)).contains(&format!(" {} ", plain(&self.must))))
    }
}

pub fn definitions() -> Value {
    json!([{
        "type": "function",
        "function": {
            "name": CALCULATE,
            "description": "Calculadora. Úsala para cualquier cuenta, por fácil que parezca.",
            "parameters": {
                "type": "object",
                "properties": {
                    "expresion": {
                        "type": "string",
                        "description": "Solo números y operadores: + - * / ^ % paréntesis y raiz(). Ejemplos: \"12*12\", \"15% * 80\", \"raiz(81)\"."
                    }
                },
                "required": ["expresion"]
            }
        }
    }, {
        "type": "function",
        "function": {
            "name": DATES,
            "description": "Calendario. Úsalo para contar días, saber en qué día cae una fecha o sumar tiempo a hoy o a ahora.",
            "parameters": {
                "type": "object",
                "properties": {
                    "operacion": {
                        "type": "string",
                        "enum": ["dias_hasta", "dia_de_la_semana", "sumar"],
                        "description": "dias_hasta: cuántos días faltan para una fecha o han pasado desde ella. dia_de_la_semana: en qué día cae. sumar: qué día u hora será dentro de un tiempo."
                    },
                    "fecha": {
                        "type": "string",
                        "description": "DD-MM-AAAA, DD-MM si no se dice el año, o el nombre de la fiesta (\"navidad\"). En sumar, solo si no se cuenta desde hoy."
                    },
                    "cantidad": { "type": "integer", "description": "Solo en sumar. Negativa para ir hacia atrás." },
                    "unidad": { "type": "string", "enum": ["minutos", "horas", "dias", "semanas", "meses", "años"] }
                },
                "required": ["operacion"]
            }
        }
    }, {
        "type": "function",
        "function": {
            "name": TIME,
            "description": "Dice qué hora es ahora.",
            "parameters": { "type": "object", "properties": {} }
        }
    }])
}

/// Si la herramienta viene a cuento. El modelo pequeño a veces saca la calculadora o el reloj
/// para una pregunta que no va de eso. `context`: la pregunta y lo último que se ha hablado.
pub fn fits(name: &str, context: &str) -> bool {
    match name {
        CALCULATE => has_numbers(context),
        // "¿Qué hora será dentro de un rato?" es del calendario.
        TIME => {
            let words = plain(context);
            let any = |list: &[&str]| words.split(' ').any(|w| list.contains(&w));
            any(&["hora", "horas", "tarde", "temprano", "reloj"]) && !any(&["sera", "seran", "dentro", "falta", "faltan"])
        }
        _ => true,
    }
}

/// Hace la operación que pide el modelo. `None`: no es una herramienta de aquí.
/// `question`: si nombra una fiesta, vale esa y no la que haya entendido el modelo.
pub fn run(name: &str, arguments: &Value, question: &str, now: NaiveDateTime) -> Option<Result<Found>> {
    match name {
        CALCULATE => Some(arguments["expresion"].as_str().context("Falta la expresión").and_then(|expression| {
            let value = show(calculate(expression)?);
            Ok(Found::new(format!("El resultado es {value}."), value))
        })),
        DATES => {
            let mut arguments = arguments.clone();
            if let (Some(name), Some(all)) = (holiday_in(question), arguments.as_object_mut()) {
                if all.contains_key("fecha") {
                    all.insert("fecha".into(), name.into());
                }
            }
            Some(dates(&arguments, now))
        }
        TIME => Some(Ok(time(now))),
        _ => None,
    }
}

/// "lunes, 21 de diciembre de 2026"
pub fn say_date(date: NaiveDate) -> String {
    format!("{}, {}", weekday(date), day_and_year(date))
}

fn weekday(date: NaiveDate) -> &'static str {
    DAYS[date.weekday().num_days_from_monday() as usize]
}

fn day_and_year(date: NaiveDate) -> String {
    format!("{} de {} de {}", date.day(), MONTHS[date.month0() as usize], date.year())
}

fn time(now: NaiveDateTime) -> Found {
    let time = say_time(now.time());
    let verb = if time.starts_with("la ") { "Es" } else { "Son" };
    Found { text: format!("{verb} {time} {}.", part_of_day(now.time())), must: time, literal: true }
}

fn dates(arguments: &Value, now: NaiveDateTime) -> Result<Found> {
    let today = now.date();
    let given = arguments["fecha"].as_str().filter(|d| !d.trim().is_empty());
    let date = given.map(|d| parse_date(d, today)).transpose()?;
    match arguments["operacion"].as_str().context("Falta la operación")? {
        "dias_hasta" => {
            let date = date.context("Falta la fecha")?;
            let days = (date - today).num_days();
            let when = say_date(date);
            let plural = if days.abs() == 1 { "" } else { "s" };
            Ok(match days {
                0 => Found::new(format!("Es hoy, {when}."), "hoy"),
                1.. => Found::new(
                    format!("Falta{} {days} día{plural}{}: es el {when}.", if days == 1 { "" } else { "n" }, in_weeks(days)),
                    days_in_reply(days),
                ),
                _ => Found::new(format!("Hace {} día{plural}: fue el {when}.", -days), days_in_reply(-days)),
            })
        }
        "dia_de_la_semana" => {
            let date = date.context("Falta la fecha")?;
            let verb = if date < today { "cayó en" } else { "cae en" };
            Ok(Found::new(format!("El {} {verb} {}.", day_and_year(date), weekday(date)), weekday(date)))
        }
        "sumar" => {
            let amount = arguments["cantidad"].as_i64().or_else(|| arguments["cantidad"].as_str()?.trim().parse().ok());
            let amount = amount.context("Falta la cantidad")?;
            ensure!(amount.abs() <= 1_000_000, "Demasiado lejos");
            let start = date.map_or(now, |d| d.and_time(now.time()));
            let unit = plain(arguments["unidad"].as_str().unwrap_or("dias"));
            let (end, is_time) = match unit.as_str() {
                "minutos" => (start.checked_add_signed(Duration::minutes(amount)), true),
                "horas" => (start.checked_add_signed(Duration::hours(amount)), true),
                "dias" => (add_days(start, amount), false),
                "semanas" => (add_days(start, amount * 7), false),
                "meses" => (add_months(start, amount), false),
                "anos" => (add_months(start, amount * 12), false),
                other => bail!("No conozco la unidad \"{other}\""),
            };
            let end = end.context("Demasiado lejos")?;
            let past = end < now;
            if is_time {
                let time = say_time(end.time());
                let one = time.starts_with("la ");
                let verb = match (past, one) {
                    (true, true) => "Era",
                    (true, false) => "Eran",
                    (false, true) => "Será",
                    (false, false) => "Serán",
                };
                let day = if end.date() == today { String::new() } else { format!(" del {}", say_date(end.date())) };
                let text = format!("{verb} {time} {}{day}.", part_of_day(end.time()));
                return Ok(Found { text, must: time, literal: true });
            }
            let when = say_date(end.date());
            Ok(Found::new(format!("{} {when}.", if past { "Fue el" } else { "Será el" }), end.day().to_string()))
        }
        other => bail!("No conozco la operación \"{other}\""),
    }
}

/// ", o sea 1 semana y 2 días": por si preguntan en semanas.
fn in_weeks(days: i64) -> String {
    let count = |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    match (days / 7, days % 7) {
        (0, _) => String::new(),
        (weeks, 0) => format!(", o sea {}", count(weeks, "semana", "semanas")),
        (weeks, rest) => format!(", o sea {} y {}", count(weeks, "semana", "semanas"), count(rest, "día", "días")),
    }
}

/// "1" se dice "un día", y "un" no cuenta como número.
fn days_in_reply(days: i64) -> String {
    if days == 1 { "dia".into() } else { days.to_string() }
}

fn add_days(from: NaiveDateTime, days: i64) -> Option<NaiveDateTime> {
    let step = Days::new(days.unsigned_abs());
    if days < 0 { from.checked_sub_days(step) } else { from.checked_add_days(step) }
}

fn add_months(from: NaiveDateTime, months: i64) -> Option<NaiveDateTime> {
    let step = Months::new(u32::try_from(months.unsigned_abs()).ok()?);
    if months < 0 { from.checked_sub_months(step) } else { from.checked_add_months(step) }
}

/// Sin año, la próxima vez que toque. Las fiestas, siempre: el año que pone el modelo sobra.
fn parse_date(text: &str, today: NaiveDate) -> Result<NaiveDate> {
    let text = plain(&text.replace(['-', '/', '.'], " "));
    if let Some(offset) = ["hoy", "manana", "pasado manana"].iter().position(|w| *w == text) {
        return Ok(today + Days::new(offset as u64));
    }
    if let Some((_, day, month)) = HOLIDAYS.iter().find(|(name, ..)| text.contains(name)) {
        return next(*day, *month, today);
    }
    let words: Vec<&str> = text.split(' ').filter(|w| !["de", "del", "el"].contains(w)).collect();
    let number = |word: &str| word.parse::<u32>().ok();
    let month = |word: &str| number(word).or_else(|| Some(MONTHS.iter().position(|m| *m == word)? as u32 + 1));
    let date = match words[..] {
        [d, m] => return next(number(d).context("Día no válido")?, month(m).context("Mes no válido")?, today),
        [y, m, d] if y.len() == 4 => (number(y), month(m), number(d)),
        [d, m, y] => (number(y), month(m), number(d)),
        _ => bail!("No entiendo la fecha \"{text}\""),
    };
    let (Some(y), Some(m), Some(d)) = date else { bail!("No entiendo la fecha \"{text}\"") };
    NaiveDate::from_ymd_opt(y as i32, m, d).with_context(|| format!("No existe la fecha \"{text}\""))
}

/// La fiesta que nombra un texto, si es solo una.
fn holiday_in(text: &str) -> Option<&'static str> {
    let text = plain(text);
    let mut found = HOLIDAYS.iter().map(|(name, ..)| *name).filter(|name| text.contains(name));
    found.next().filter(|_| found.next().is_none())
}

fn next(day: u32, month: u32, today: NaiveDate) -> Result<NaiveDate> {
    // Ocho años: el 29 de febrero puede tardar tanto.
    (today.year()..=today.year() + 8)
        .filter_map(|year| NaiveDate::from_ymd_opt(year, month, day))
        .find(|date| *date >= today)
        .with_context(|| format!("No existe el {day}-{month}"))
}

/// Resuelve una expresión: "15% de 80", "(3,5 + 2) * 4", "raiz(81)".
pub fn calculate(expression: &str) -> Result<f64> {
    let text = expression.to_lowercase().replace("raíz", "raiz").replace("sqrt", "raiz").replace("**", "^");
    // "15% de 80" es una multiplicación, y "raiz de 81" no lleva nada en medio.
    let text = text.replace("raiz de", "raiz").replace(" de ", " * ");
    let mut parser = Parser { rest: text.chars().filter(|c| !c.is_whitespace()).collect(), at: 0, depth: 0 };
    let value = parser.sum()?;
    ensure!(parser.at == parser.rest.len(), "No entiendo la cuenta \"{expression}\"");
    ensure!(value.is_finite(), "Esa cuenta no tiene resultado");
    Ok(value)
}

struct Parser {
    rest: Vec<char>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.rest.get(self.at).copied()
    }

    fn take(&mut self, options: &[char]) -> Option<char> {
        let c = self.peek().filter(|c| options.contains(c))?;
        self.at += 1;
        Some(c)
    }

    fn sum(&mut self) -> Result<f64> {
        // Un millar de paréntesis abiertos tiraría el programa.
        self.depth += 1;
        ensure!(self.depth < 50, "Demasiados paréntesis");
        let mut value = self.product()?;
        while let Some(op) = self.take(&['+', '-', '−']) {
            let from = self.at;
            let right = self.product()?;
            // "80 - 15%" quita el 15 % de 80, como en cualquier calculadora.
            let term = &self.rest[from..self.at];
            let percent = term.last() == Some(&'%') && !term.iter().any(|c| "*/×÷x".contains(*c));
            let right = if percent { value * right } else { right };
            value = if op == '+' { value + right } else { value - right };
        }
        self.depth -= 1;
        Ok(value)
    }

    fn product(&mut self) -> Result<f64> {
        let mut value = self.signed()?;
        while let Some(op) = self.take(&['*', '/', '×', '÷', 'x', ':']) {
            let right = self.signed()?;
            value = if matches!(op, '*' | '×' | 'x') { value * right } else { value / right };
        }
        Ok(value)
    }

    fn signed(&mut self) -> Result<f64> {
        let mut negative = false;
        while let Some(sign) = self.take(&['-', '−', '+']) {
            negative ^= sign != '+';
        }
        let value = self.power()?;
        Ok(if negative { -value } else { value })
    }

    fn power(&mut self) -> Result<f64> {
        let mut base = self.atom()?;
        while self.take(&['%']).is_some() {
            base /= 100.0;
        }
        match self.take(&['^']) {
            Some(_) => {
                self.depth += 1;
                ensure!(self.depth < 50, "Demasiadas potencias");
                let exponent = self.signed()?;
                self.depth -= 1;
                Ok(base.powf(exponent))
            }
            None => Ok(base),
        }
    }

    fn atom(&mut self) -> Result<f64> {
        if self.rest[self.at..].starts_with(&['r', 'a', 'i', 'z']) {
            self.at += 4;
            return Ok(self.atom()?.sqrt());
        }
        if self.take(&['(']).is_some() {
            let value = self.sum()?;
            ensure!(self.take(&[')']).is_some(), "Falta cerrar un paréntesis");
            return Ok(value);
        }
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.' || c == ',') {
            self.at += 1;
        }
        let digits: String = self.rest[start..self.at].iter().collect();
        ensure!(!digits.is_empty(), "Falta un número");
        parse_number(&digits)
    }
}

/// "1.500" son mil quinientos y "1.5", uno y medio. Con coma, la coma es el decimal.
fn parse_number(digits: &str) -> Result<f64> {
    let groups: Vec<&str> = digits.split('.').collect();
    let thousands = groups.len() > 1
        && !groups[0].is_empty()
        && groups[0] != "0"
        && groups[0].len() <= 3
        && groups[1..].iter().all(|g| g.split(',').next().is_some_and(|g| g.len() == 3));
    let plain = if thousands || digits.contains(',') { digits.replace('.', "") } else { digits.to_string() };
    plain.replace(',', ".").parse().with_context(|| format!("\"{digits}\" no es un número"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 22).unwrap().and_hms_opt(0, 20, 0).unwrap()
    }

    #[test]
    fn hace_cuentas() {
        for (expression, expected) in [
            ("12*12", 144.0),
            ("15% * 80", 12.0),
            ("15% de 80", 12.0),
            ("80 - 15%", 68.0),
            ("80 + 10*50%", 85.0),
            ("0,15 x 80", 12.0),
            ("2+3*4", 14.0),
            ("(2+3)*4", 20.0),
            ("-2^2", -4.0),
            ("2^-1", 0.5),
            ("2**10", 1024.0),
            ("raíz(81) + sqrt(9)", 12.0),
            ("raiz de 81", 9.0),
            ("1.500 / 2", 750.0),
            ("1.5 * 2", 3.0),
            ("0.125 * 8", 1.0),
            ("1.234,5 - 0,5", 1234.0),
            ("10 : 4", 2.5),
        ] {
            assert!((calculate(expression).unwrap() - expected).abs() < 1e-9, "{expression}");
        }
        for bad in ["", "1/0", "doce por doce", "2+", "(2", "2 3 +", "raiz(-1)", &"(".repeat(5000), &"2^".repeat(5000)] {
            assert!(calculate(bad).is_err(), "{}", &bad[..bad.len().min(20)]);
        }
    }

    #[test]
    fn cada_herramienta_a_lo_suyo() {
        assert!(fits(CALCULATE, "¿Cuánto es doce por doce?") && !fits(CALCULATE, "¿Cuántos días tiene febrero?"));
        assert!(fits(TIME, "¿Tienes hora?") && !fits(TIME, "Me aburro."));
        assert!(!fits(TIME, "¿Qué hora será en media hora?"));
    }

    #[test]
    fn cuenta_dias() {
        let ask = |arguments: Value| dates(&arguments, now()).unwrap();
        let days = |date: &str| ask(json!({"operacion": "dias_hasta", "fecha": date}));
        for date in ["25-12-2026", "25-12", "navidad", "Navidad 2025", "2026-12-25", "25 de diciembre", "25/12/2026"] {
            assert_eq!(days(date).text, "Faltan 3 días: es el viernes, 25 de diciembre de 2026.", "{date}");
        }
        assert_eq!(days("reyes").must, "15");
        assert_eq!(days("mañana").text, "Falta 1 día: es el miércoles, 23 de diciembre de 2026.");
        assert_eq!(days("22-12-2026").must, "hoy");
        assert_eq!(days("20-12-2026").text, "Hace 2 días: fue el domingo, 20 de diciembre de 2026.");
        assert_eq!(days("29-02").text, "Faltan 434 días, o sea 62 semanas: es el martes, 29 de febrero de 2028.");
        assert_eq!(ask(json!({"operacion": "dia_de_la_semana", "fecha": "31-12"})).must, "jueves");
        for bad in ["31-02-2027", "31-02", "pronto", "5-13"] {
            assert!(dates(&json!({"operacion": "dias_hasta", "fecha": bad}), now()).is_err(), "{bad}");
        }
    }

    #[test]
    fn la_hora_va_con_sus_palabras() {
        let at = |h, m| time(now().date().and_hms_opt(h, m, 0).unwrap());
        assert_eq!(at(0, 20).text, "Son las doce y veinte de la noche.");
        let one = at(1, 12);
        assert_eq!(one.text, "Es la una y doce de la madrugada.");
        assert!(one.is_told_by("La una y doce, choom.", "¿Qué hora es?"));
        for bad in ["Las una y doce.", "La 01:12.", "La una y doce del día 22.", "Tarde."] {
            assert!(!one.is_told_by(bad, "¿Qué hora es?"), "{bad}");
        }
    }

    #[test]
    fn manda_la_fiesta_de_la_pregunta() {
        let ask = |question: &str| run(DATES, &json!({"operacion": "dias_hasta", "fecha": "navidad"}), question, now()).unwrap().unwrap();
        assert_eq!(ask("¿Cuántas semanas quedan para fin de año?").text, "Faltan 9 días, o sea 1 semana y 2 días: es el jueves, 31 de diciembre de 2026.");
        assert_eq!(ask("¿Y cuánto falta?").must, "3");
    }

    #[test]
    fn suma_tiempo() {
        let add = |amount: i64, unit: &str| dates(&json!({"operacion": "sumar", "cantidad": amount, "unidad": unit}), now()).unwrap().text;
        assert_eq!(add(45, "dias"), "Será el viernes, 5 de febrero de 2027.");
        assert_eq!(add(-1, "años"), "Fue el lunes, 22 de diciembre de 2025.");
        assert_eq!(add(3, "horas"), "Serán las tres y veinte de la madrugada.");
        assert_eq!(add(-30, "minutos"), "Eran las doce menos diez de la noche del lunes, 21 de diciembre de 2026.");
    }
}
