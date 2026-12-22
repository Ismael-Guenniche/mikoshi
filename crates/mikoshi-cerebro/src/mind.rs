use crate::claude::{Answer, Claude};
use crate::numbers::{part_of_day, plain};
use crate::ollama::{Call, Message, Ollama, ToolCall};
use crate::phrases::Phrases;
use crate::tools::{self, Found};
use anyhow::Result;
use chrono::{Local, NaiveDateTime};
use serde_json::{json, Value};
use std::cell::Cell;
use std::ops::ControlFlow;

/// Mensajes que recuerda de la conversación, contando los dos lados.
const MEMORY: usize = 20;
const DELEGATE: &str = "preguntar_a_claude";

const RULES: &str = "\
Lo que escribes se lee en voz alta. Contesta en una o dos frases cortas, sin listas, markdown ni emojis.

Antes de contestar, decide quién responde:
- Tú: saludos, despedidas, desahogos, charla, opiniones, la fecha de hoy, traducciones cortas, definiciones y cultura general que sepas seguro.
- Las herramientas decir_hora, calcular y calcular_fecha: la hora, y cualquier cuenta, porcentaje, cambio de unidades o fecha que haya que contar. Nunca calcules de cabeza.
- Claude, con la herramienta preguntar_a_claude: programar, depurar o explicar código; buscar en internet o cualquier dato actual (tiempo, noticias, precios, resultados, horarios); textos largos (redacciones, correos, resúmenes); planes, comparaciones y problemas de varios pasos; todo lo que trate de archivos o proyectos del usuario; y siempre que pida hablar con Claude.
Si dudas de un dato, no te lo inventes: pásaselo a Claude. No digas que hay que preguntarle: usa la herramienta, y no escribas nada más.
La fecha, solo si te la preguntan.";

/// En qué ha quedado una pregunta.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Ha contestado el modelo local.
    Answered,
    /// Le toca a Claude, con esta pregunta. Aún no se le ha preguntado: gasta cuota.
    AskClaude(String),
    /// Han cortado la respuesta a mitad.
    Interrupted,
}

/// El modelo local con la personalidad de un personaje y la memoria de la conversación.
pub struct Mind {
    ollama: Ollama,
    personality: String,
    /// Frases que no dice nunca, sin tildes ni signos, y la que dice si no le queda otra.
    banned: Vec<String>,
    instead: String,
    memory: Vec<Message>,
}

impl Mind {
    pub fn new(ollama: Ollama, personality: &str) -> Self {
        Self {
            ollama,
            personality: personality.trim().to_string(),
            banned: Vec::new(),
            instead: String::new(),
            memory: Vec::new(),
        }
    }

    /// Se salta las frases que contengan algo de `banned`. Si se queda sin nada que decir, `instead`.
    pub fn never_says(mut self, banned: &[String], instead: &str) -> Self {
        self.banned = banned.iter().map(|b| plain(b)).filter(|b| !b.is_empty()).collect();
        self.instead = instead.to_string();
        self
    }

    /// Carga el modelo y le hace leer las instrucciones, para que la primera pregunta no espere.
    pub fn warm_up(&self) -> Result<()> {
        let now = Local::now().naive_local();
        let messages = [Message::new("system", system(&self.personality, now)), Message::new("user", "Hola")];
        self.ollama.chat(&messages, &definitions(), |_| ControlFlow::Break(())).map(|_| ())
    }

    /// Contesta o delega. `on_phrase` recibe cada frase en cuanto está entera; con `Break`, esa ya
    /// no se dice y se calla.
    pub fn ask(&mut self, question: &str, mut on_phrase: impl FnMut(&str) -> ControlFlow<()>) -> Result<Outcome> {
        // Si lo pide por su nombre no hay nada que decidir.
        if names_claude(question) {
            self.remember(question, "");
            return Ok(Outcome::AskClaude(question.to_string()));
        }
        let now = Local::now().naive_local();
        let mut messages = vec![Message::new("system", system(&self.personality, now))];
        messages.extend(self.memory.iter().cloned());
        messages.push(Message::new("user", question));

        let mut phrases = Phrases::default();
        let mut said: Vec<String> = Vec::new();
        let stopped = Cell::new(false);
        let mut skipped = false;
        let mut say = |phrase: String| {
            let bare = plain(&phrase);
            if self.banned.iter().any(|b| bare.contains(b.as_str())) {
                skipped = true;
                return ControlFlow::Continue(());
            }
            stopped.set(on_phrase(&phrase).is_break());
            if stopped.get() {
                return ControlFlow::Break(());
            }
            said.push(phrase);
            ControlFlow::Continue(())
        };
        let recent = self.memory.iter().rev().take(2).map(|m| m.content.as_str());
        let context = recent.chain([question]).collect::<Vec<_>>().join(" ");
        let mut tools = definitions();
        let calls = loop {
            let calls = self.ollama.chat(&messages, &tools, |text| phrases.push(text).into_iter().try_for_each(&mut say))?;
            // Una herramienta que no pinta nada: otra vez, sin ella.
            match calls.iter().find(|c| !tools::fits(&c.name, &context)) {
                Some(call) if !stopped.get() && remove(&mut tools, &call.name) => {}
                _ => break calls,
            }
        };
        let delegated = calls.iter().find(|c| c.name == DELEGATE);
        if delegated.is_none() && !stopped.get() {
            if let Some(rest) = phrases.finish() {
                let _ = say(rest);
            }
        }
        let worked_out = calls.iter().find_map(|c| Some((c, tools::run(&c.name, &c.arguments, question, now)?)));
        let mut unsolved = false;
        if let (None, false, Some((call, found))) = (delegated, stopped.get(), worked_out) {
            match found {
                Ok(found) => {
                    let reply = self.tell(messages, question, call, &found);
                    let _ = reply.into_iter().try_for_each(&mut say);
                }
                Err(_) => unsolved = true,
            }
        }

        if skipped && said.is_empty() && delegated.is_none() && !self.instead.is_empty() {
            stopped.set(on_phrase(&self.instead).is_break());
            said.push(self.instead.clone());
        }

        let outcome = match delegated {
            _ if stopped.get() => Outcome::Interrupted,
            // Con las palabras de la persona: el modelo, al copiarlas, convierte "DAW" en audio.
            Some(_) => Outcome::AskClaude(question.to_string()),
            // "Eso, pregúntaselo a Claude": ha delegado de palabra, sin usar la herramienta.
            // La cuenta que pedía no tiene sentido: que la haga quien sepa.
            None if unsolved => Outcome::AskClaude(question.to_string()),
            None if said.iter().any(|p| names_claude(p)) => Outcome::AskClaude(question.to_string()),
            None => Outcome::Answered,
        };
        // Cortado antes de decir nada: como si no hubiera preguntado, que lo repetirá.
        if outcome != Outcome::Interrupted || !said.is_empty() {
            self.remember(question, &said.join(" "));
        }
        Ok(outcome)
    }

    /// Le hace a Claude la pregunta que `ask` acaba de delegar. Gasta cuota: avisa antes.
    /// `None` si `stop` lo ha parado.
    pub fn ask_claude(
        &mut self,
        claude: &Claude,
        question: &str,
        on_summary: impl FnMut(&str),
        stop: impl Fn() -> bool,
    ) -> Result<Option<Answer>> {
        // La pregunta ya está en la memoria, al final.
        let before = match self.memory.iter().rposition(|m| m.content == question) {
            Some(i) => &self.memory[..i],
            None => &self.memory[..],
        };
        let answer = claude.ask(question, before, &self.personality, on_summary, stop)?;
        if let Some(answer) = &answer {
            self.memory.push(Message::new("assistant", answer.summary.clone()));
        }
        Ok(answer)
    }

    /// Cuenta un resultado con la personalidad del personaje. Si el modelo cambia el número o
    /// falla, se dice la frase del código.
    fn tell(&self, mut messages: Vec<Message>, question: &str, call: &Call, found: &Found) -> Vec<String> {
        let mut request = Message::new("assistant", "");
        request.tool_calls.push(ToolCall { function: call.clone() });
        messages.push(request);
        messages.push(Message::new("tool", format!("{} Di este resultado en una frase, con las mismas cifras.", found.text)));
        let mut reply = String::new();
        let told = self.ollama.chat(&messages, &json!([]), |text| {
            reply.push_str(text);
            ControlFlow::Continue(())
        });
        if told.is_err() || !found.is_told_by(&reply, question) {
            reply = found.text.clone();
        }
        let mut phrases = Phrases::default();
        let mut all = phrases.push(&reply);
        all.extend(phrases.finish());
        all
    }

    fn remember(&mut self, question: &str, answer: &str) {
        self.memory.push(Message::new("user", question));
        if !answer.is_empty() {
            self.memory.push(Message::new("assistant", answer));
        }
        let old = self.memory.len().saturating_sub(MEMORY);
        self.memory.drain(..old);
    }
}

fn names_claude(text: &str) -> bool {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| w == "claude")
}

/// Las reglas van antes que el personaje: detrás, uno con mucho carácter se las salta.
/// La fecha va al final: así Ollama aprovecha lo ya leído de una pregunta a otra.
fn system(personality: &str, now: NaiveDateTime) -> String {
    format!("{RULES}\n\nTu personaje. Cambia cómo hablas, no quién responde:\n{personality}\n\n{}", today(now))
}

fn today(now: NaiveDateTime) -> String {
    // Sin la hora exacta: el modelo la dice mal, así que tiene que pedirla.
    format!("Hoy es {}. Es una hora {}.", tools::say_date(now.date()), part_of_day(now.time()))
}

/// Quita una herramienta. `false` si ya no estaba.
fn remove(tools: &mut Value, name: &str) -> bool {
    let Value::Array(all) = tools else { return false };
    let before = all.len();
    all.retain(|t| t["function"]["name"] != name);
    all.len() < before
}

/// Delegar, calcular y contar fechas.
fn definitions() -> Value {
    let mut all = json!([{
        "type": "function",
        "function": {
            "name": DELEGATE,
            "description": "Pasa la pregunta a Claude, un modelo mucho más capaz, con acceso a internet y a los archivos del usuario.",
            "parameters": {
                "type": "object",
                "properties": {
                    "pregunta": { "type": "string", "description": "Lo que pide el usuario." }
                },
                "required": ["pregunta"]
            }
        }
    }]);
    if let (Value::Array(all), Value::Array(more)) = (&mut all, tools::definitions()) {
        all.extend(more);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    /// Un Ollama de mentira que da estas respuestas, una por pregunta, y devuelve lo que le piden.
    fn fake(replies: &'static [&'static str]) -> (Mind, std::thread::JoinHandle<Vec<Value>>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let requests = std::thread::spawn(move || {
            replies
                .iter()
                .map(|reply| {
                    let (mut client, _) = server.accept().unwrap();
                    let (mut data, mut buffer) = (Vec::new(), [0; 4096]);
                    let body = loop {
                        let n = client.read(&mut buffer).unwrap();
                        data.extend(&buffer[..n]);
                        let Some(head) = data.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                        if let Ok(json) = serde_json::from_slice::<Value>(&data[head + 4..]) {
                            break json;
                        }
                    };
                    let _ = write!(client, "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}", reply.len());
                    body
                })
                .collect()
        });
        (Mind::new(Ollama::new(&url, "x", Duration::from_secs(60)), "Eres frío."), requests)
    }

    const TWO: &str = "{\"message\":{\"content\":\"Uno. Dos\"}}\n{\"message\":{\"content\":\" y medio.\"},\"done\":true}\n";
    const CLAUDE: &str = "{\"message\":{\"tool_calls\":[{\"function\":{\"name\":\"preguntar_a_claude\",\"arguments\":{\"pregunta\":\"¿Lloverá en Madrid?\"}}}]},\"done\":true}\n";

    #[test]
    fn contesta_por_frases_y_recuerda() {
        let (mut mind, requests) = fake(&[TWO, CLAUDE]);
        let mut heard = Vec::new();
        let first = mind.ask("Cuenta", |p| {
            heard.push(p.to_string());
            ControlFlow::Continue(())
        });
        assert_eq!(first.unwrap(), Outcome::Answered);
        assert_eq!(heard, ["Uno.", "Dos y medio."]);
        let second = mind.ask("¿Y lloverá?", |_| panic!("no hay nada que decir"));
        assert_eq!(second.unwrap(), Outcome::AskClaude("¿Y lloverá?".into()));

        let sent = &requests.join().unwrap()[1]["messages"];
        assert!(sent[0]["content"].as_str().unwrap().contains("Eres frío."));
        let rest: Vec<&str> = sent.as_array().unwrap()[1..].iter().map(|m| m["content"].as_str().unwrap()).collect();
        assert_eq!(rest, ["Cuenta", "Uno. Dos y medio.", "¿Y lloverá?"]);
    }

    #[test]
    fn nombrar_a_claude_basta() {
        const SPOKEN: &str = "{\"message\":{\"content\":\"Eso es cosa de Claude.\"},\"done\":true}\n";
        let (mut mind, _requests) = fake(&[SPOKEN]);
        let go = |_: &str| ControlFlow::Continue(());
        assert_eq!(mind.ask("Haz las tablas", go).unwrap(), Outcome::AskClaude("Haz las tablas".into()));
        // Sin llamar al modelo: el de mentira solo contesta una vez.
        let asked = "Que me ayude Claude con esto";
        assert_eq!(mind.ask(asked, go).unwrap(), Outcome::AskClaude(asked.into()));
    }

    #[test]
    fn el_resultado_lo_da_el_codigo() {
        const SUM: &str = "{\"message\":{\"tool_calls\":[{\"function\":{\"name\":\"calcular\",\"arguments\":{\"expresion\":\"15% * 80\"}}}]},\"done\":true}\n";
        const RIGHT: &str = "{\"message\":{\"content\":\"Doce, choom.\"},\"done\":true}\n";
        const WRONG: &str = "{\"message\":{\"content\":\"Ocho, choom.\"},\"done\":true}\n";
        const NONSENSE: &str = "{\"message\":{\"tool_calls\":[{\"function\":{\"name\":\"calcular\",\"arguments\":{\"expresion\":\"x\"}}}]},\"done\":true}\n";
        let (mut mind, requests) = fake(&[SUM, RIGHT, SUM, WRONG, NONSENSE]);
        let mut heard = Vec::new();
        for expected in [Outcome::Answered, Outcome::Answered, Outcome::AskClaude("¿15 % de 80?".into())] {
            let outcome = mind.ask("¿15 % de 80?", |p| {
                heard.push(p.to_string());
                ControlFlow::Continue(())
            });
            assert_eq!(outcome.unwrap(), expected);
        }
        assert_eq!(heard, ["Doce, choom.", "El resultado es 12."]);
        let told = &requests.join().unwrap()[1]["messages"];
        assert_eq!(told[2]["tool_calls"][0]["function"]["name"], "calcular");
        assert!(told[3]["content"].as_str().unwrap().contains("es 12."));
    }

    #[test]
    fn repite_sin_la_herramienta_que_no_viene_a_cuento() {
        const CLOCK: &str = "{\"message\":{\"tool_calls\":[{\"function\":{\"name\":\"decir_hora\",\"arguments\":{}}}]},\"done\":true}\n";
        let (mut mind, requests) = fake(&[CLOCK, TWO]);
        let mut heard = Vec::new();
        let outcome = mind.ask("Me aburro", |p| {
            heard.push(p.to_string());
            ControlFlow::Continue(())
        });
        assert_eq!(outcome.unwrap(), Outcome::Answered);
        assert_eq!(heard, ["Uno.", "Dos y medio."]);
        let requests = requests.join().unwrap();
        let count = |i: usize| requests[i]["tools"].as_array().unwrap().len();
        assert_eq!((count(0), count(1)), (4, 3));
    }

    #[test]
    fn se_calla_si_le_cortan_y_recuerda_solo_lo_dicho() {
        let (mut mind, _requests) = fake(&[TWO, TWO]);
        assert_eq!(mind.ask("Cuenta", |_| ControlFlow::Break(())).unwrap(), Outcome::Interrupted);
        assert!(mind.memory.is_empty());
        let one = |p: &str| if p == "Uno." { ControlFlow::Continue(()) } else { ControlFlow::Break(()) };
        assert_eq!(mind.ask("Cuenta", one).unwrap(), Outcome::Interrupted);
        assert_eq!(mind.memory[1].content, "Uno.");
    }

    #[test]
    fn hay_frases_que_no_dice() {
        const OFFER: &str = "{\"message\":{\"content\":\"Todo bien. ¿Qué necesitas?\"},\"done\":true}\n";
        const ONLY: &str = "{\"message\":{\"content\":\"¿Y qué necesitas hoy?\"},\"done\":true}\n";
        let (mind, _requests) = fake(&[OFFER, ONLY]);
        let mut mind = mind.never_says(&["qué necesitas".into()], "Te escucho.");
        let mut heard = Vec::new();
        for _ in 0..2 {
            let outcome = mind.ask("Hola", |p| {
                heard.push(p.to_string());
                ControlFlow::Continue(())
            });
            assert_eq!(outcome.unwrap(), Outcome::Answered);
        }
        assert_eq!(heard, ["Todo bien.", "Te escucho."]);
    }

    #[test]
    fn olvida_lo_mas_antiguo() {
        let mut mind = Mind::new(Ollama::new("", "", Duration::ZERO), "");
        (0..30).for_each(|i| mind.remember(&i.to_string(), "ok"));
        assert_eq!(mind.memory.len(), MEMORY);
        assert_eq!(mind.memory[0].content, "20");
    }

    #[test]
    fn sabe_que_dia_es() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap().and_hms_opt(9, 5, 0).unwrap();
        assert_eq!(today(now), "Hoy es lunes, 21 de diciembre de 2026. Es una hora de la mañana.");
    }
}
