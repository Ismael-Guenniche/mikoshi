//! `mikoshi preguntar`: el cerebro por escrito, sin voz ni micro.

use crate::characters::{self, Character};
use crate::config::Config;
use crate::CONFIG;
use anyhow::Result;
use mikoshi_cerebro::{Claude, Mind, Ollama, Outcome};
use std::io::{self, BufRead, Write};
use std::ops::ControlFlow;
use std::path::Path;
use std::time::Instant;

pub fn claude(config: &Config) -> Claude {
    let brain = &config.brain;
    Claude::new(&brain.claude, &brain.claude_model, Path::new(&brain.claude_folder))
}

/// La mente de un personaje: el modelo local con su personalidad.
pub fn mind(config: &Config, character: &Character) -> Mind {
    let ollama = Ollama::new(&config.brain.url, &config.brain.model, config.conversation.sleep_after());
    Mind::new(ollama, &character.personality).never_says(&character.never_says, &character.greetings[0])
}

pub fn ask(text: Option<&str>, who: Option<&str>) -> Result<()> {
    let config = Config::load(Path::new(CONFIG))?;
    let characters = characters::load()?;
    let character = &characters[characters::find(&characters, who)?];
    let mut mind = mind(&config, character);
    let claude = claude(&config);
    if let Some(text) = text {
        return answer(&mut mind, &claude, &character.name, text);
    }
    println!("Línea vacía para salir.");
    loop {
        print!("Tú: ");
        io::stdout().flush()?;
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line)? == 0 || line.trim().is_empty() {
            return Ok(());
        }
        // Un fallo no acaba la conversación: puede que Ollama solo esté arrancando.
        if let Err(e) = answer(&mut mind, &claude, &character.name, line.trim()) {
            eprintln!("{e:#}");
        }
    }
}

fn answer(mind: &mut Mind, claude: &Claude, name: &str, question: &str) -> Result<()> {
    let start = Instant::now();
    let mut first = None;
    let outcome = mind.ask(question, |phrase| {
        first.get_or_insert_with(|| start.elapsed());
        println!("{name}: {phrase}");
        ControlFlow::Continue(())
    })?;
    if let Outcome::AskClaude(question) = outcome {
        return delegate(mind, claude, name, &question);
    }
    println!(
        "[primera frase en {} ms, todo en {} ms]",
        first.unwrap_or_else(|| start.elapsed()).as_millis(),
        start.elapsed().as_millis()
    );
    Ok(())
}

/// Pregunta a Claude, si le dan permiso: gasta cuota de la suscripción.
fn delegate(mind: &mut Mind, claude: &Claude, name: &str, question: &str) -> Result<()> {
    print!("Esto es para Claude y gasta cuota de tu suscripción. ¿Se lo pregunto? (s/n) ");
    io::stdout().flush()?;
    let mut reply = String::new();
    io::stdin().lock().read_line(&mut reply)?;
    if !matches!(reply.trim().to_lowercase().as_str(), "s" | "si" | "sí") {
        println!("No se lo pregunto.");
        return Ok(());
    }
    let start = Instant::now();
    let answer = mind.ask_claude(
        claude,
        question,
        |summary| println!("{name}: {summary}\n[resumen en {} ms]", start.elapsed().as_millis()),
        || false,
    )?;
    if let Some(answer) = answer {
        println!("\n── Claude ──\n{}\n────────────\n[todo en {} ms]", answer.full, start.elapsed().as_millis());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Battery {
        local: Vec<String>,
        claude: Vec<String>,
    }

    fn battery() -> Battery {
        toml::from_str(include_str!("../pruebas/router.toml")).unwrap()
    }

    fn unseen() -> Battery {
        toml::from_str(include_str!("../pruebas/router_nuevas.toml")).unwrap()
    }

    #[test]
    fn las_baterias_son_validas() {
        assert_eq!((battery().local.len(), battery().claude.len()), (20, 20));
        assert_eq!((unseen().local.len(), unseen().claude.len()), (10, 10));
    }

    /// Necesita Ollama con el modelo. A mano:
    /// `cargo test --release -p mikoshi-core reparte -- --ignored --nocapture`
    #[test]
    #[ignore = "necesita Ollama"]
    fn reparte_bien_las_preguntas() {
        for (name, right, total) in route(&battery()) {
            assert!(right * 10 >= total * 9, "{name} reparte bien {right} de {total}");
        }
    }

    /// El acierto de verdad. Solo informa: si exigiera un mínimo, acabaría ajustándose el prompt a ellas.
    /// `cargo test --release -p mikoshi-core nuevas -- --ignored --nocapture`
    #[test]
    #[ignore = "necesita Ollama"]
    fn reparte_preguntas_nuevas() {
        route(&unseen());
    }

    fn route(battery: &Battery) -> Vec<(String, usize, usize)> {
        let config = Config::load(Path::new("../../config/mikoshi.toml")).unwrap();
        let mut results = Vec::new();
        for character in characters::load().unwrap() {
            let (mut right, mut total) = (0, 0);
            for (questions, to_claude) in [(&battery.local, false), (&battery.claude, true)] {
                for question in questions {
                    // Cada una en frío: sin la memoria de las anteriores.
                    let (mut said, start) = (String::new(), Instant::now());
                    let outcome = mind(&config, &character).ask(question, |phrase| {
                        said += phrase;
                        said.push(' ');
                        ControlFlow::Continue(())
                    });
                    let outcome = outcome.unwrap();
                    let ok = matches!(outcome, Outcome::AskClaude(_)) == to_claude;
                    total += 1;
                    right += usize::from(ok);
                    println!(
                        "{} {:4} ms  {question} → {}",
                        if ok { "bien" } else { "MAL " },
                        start.elapsed().as_millis(),
                        if let Outcome::AskClaude(q) = outcome { format!("[Claude] {q}") } else { said }
                    );
                }
            }
            println!("{}: {right}/{total}\n", character.name);
            results.push((character.name, right, total));
        }
        results
    }

    /// Necesita Ollama. A mano: `cargo test --release -p mikoshi-core cuentas -- --ignored --nocapture`
    #[test]
    #[ignore = "necesita Ollama"]
    fn acierta_las_cuentas() {
        #[derive(Deserialize)]
        struct Sums {
            cuentas: Vec<[String; 3]>,
        }
        let sums: Sums = toml::from_str(include_str!("../pruebas/cuentas.toml")).unwrap();
        let config = Config::load(Path::new("../../config/mikoshi.toml")).unwrap();
        let mut wrong = 0;
        for character in characters::load().unwrap() {
            for [question, digits, words] in &sums.cuentas {
                let mut said = String::new();
                let outcome = mind(&config, &character).ask(question, |phrase| {
                    said += phrase;
                    said.push(' ');
                    ControlFlow::Continue(())
                });
                let text = said.to_lowercase();
                let ok = outcome.unwrap() == Outcome::Answered && (text.contains(digits.as_str()) || text.contains(words.as_str()));
                wrong += usize::from(!ok);
                println!("{} {question} → {said}", if ok { "bien" } else { "MAL " });
            }
        }
        assert_eq!(wrong, 0);
    }
}
