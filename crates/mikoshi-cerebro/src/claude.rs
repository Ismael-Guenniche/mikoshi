//! Claude Code por línea de comandos (`claude -p`), con la suscripción. Solo lee: no puede
//! escribir archivos ni ejecutar nada. Quien lo llama avisa antes: gasta cuota.

use crate::ollama::Message;
use crate::phrases::Phrases;
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
#[cfg(windows)]
use win32job::Job;

/// Las únicas herramientas que tiene. Sin WebFetch: una web maliciosa podría sacar datos por ahí.
const TOOLS: &str = "Read,Glob,Grep,WebSearch";
/// Más que esto es que se ha colgado.
const PATIENCE: Duration = Duration::from_secs(180);
/// Cada cuánto se mira si hay que parar.
const TICK: Duration = Duration::from_millis(50);
const SUMMARY: &str = "RESUMEN:";
/// Si Mikoshi se abre desde una sesión de Claude Code, que esta no se crea parte de ella.
const INHERITED: [&str; 6] = [
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

pub struct Claude {
    program: String,
    model: String,
    folder: PathBuf,
    patience: Duration,
}

/// Lo que contesta Claude.
#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    /// Una o dos frases, para decirlas.
    pub summary: String,
    /// Para leer en pantalla.
    pub full: String,
}

impl Claude {
    /// `folder`: la única carpeta que puede leer. Se crea si no existe.
    pub fn new(program: &str, model: &str, folder: &Path) -> Self {
        Self { program: program.into(), model: model.into(), folder: folder.into(), patience: PATIENCE }
    }

    /// Pregunta y espera. `on_summary` recibe el resumen en cuanto está, antes que el resto.
    /// Si `stop` devuelve `true`, mata a Claude y devuelve `None`.
    pub fn ask(
        &self,
        question: &str,
        memory: &[Message],
        personality: &str,
        mut on_summary: impl FnMut(&str),
        stop: impl Fn() -> bool,
    ) -> Result<Option<Answer>> {
        let mut process = self.start(personality)?;
        let mut input = process.child.stdin.take().context("Claude sin entrada")?;
        // Si muere antes de leer, el error de verdad sale al leer su respuesta.
        let _ = input.write_all(request(question, memory).as_bytes());
        drop(input);

        let start = Instant::now();
        let mut reader = Reader::default();
        loop {
            if stop() {
                return Ok(None);
            }
            ensure!(start.elapsed() < self.patience, "Claude no contesta en {} s", self.patience.as_secs());
            let line = match process.lines.recv_timeout(TICK) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => bail!("Claude se ha cerrado sin contestar{}", process.complaint()),
            };
            match reader.read(&line)? {
                Progress::Nothing => {}
                Progress::Summary(summary) => on_summary(&summary),
                Progress::Done(answer) => {
                    if !reader.summarized {
                        on_summary(&answer.summary);
                    }
                    return Ok(Some(answer));
                }
            }
        }
    }

    fn start(&self, personality: &str) -> Result<Process> {
        std::fs::create_dir_all(&self.folder)
            .with_context(|| format!("No se pudo crear {}", self.folder.display()))?;
        let mut command = Command::new(&self.program);
        command
            .args(["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"])
            .args(["--model", &self.model])
            // Sin ajustes, plugins, hooks ni servidores MCP del usuario, y sin salir de la carpeta.
            .args(["--safe-mode", "--restricted", "--strict-mcp-config", "--no-session-persistence"])
            .args(["--tools", TOOLS, "--allowedTools", TOOLS])
            .args(["--permission-mode", "dontAsk", "--permission-prompts", "none"])
            .args(["--system-prompt", &instructions(personality)])
            .current_dir(&self.folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Con una clave de API en el entorno, Claude Code cobraría por uso en vez de ir con la suscripción.
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy();
            if name.starts_with("ANTHROPIC_") || INHERITED.contains(&name.as_ref()) {
                command.env_remove(name.as_ref());
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match command.spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                bail!("Claude Code no está instalado: no encuentro \"{}\"", self.program)
            }
            other => other.context("No se pudo abrir Claude Code")?,
        };
        #[cfg(windows)]
        let job = match cage(&child) {
            Ok(job) => job,
            Err(e) => {
                let _ = child.kill();
                return Err(e);
            }
        };
        let (tx, lines) = channel();
        let output = child.stdout.take().context("Claude sin salida")?;
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        let (tx, errors) = channel();
        let output = child.stderr.take().context("Claude sin salida de errores")?;
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = output.take(4096).read_to_end(&mut text);
            let _ = tx.send(String::from_utf8_lossy(&text).trim().to_string());
        });
        Ok(Process {
            child,
            lines,
            errors,
            #[cfg(windows)]
            _job: job,
        })
    }
}

/// Claude en marcha. Al soltarlo se muere, con todo lo que haya abierto.
struct Process {
    child: Child,
    lines: Receiver<String>,
    errors: Receiver<String>,
    #[cfg(windows)]
    _job: Job,
}

impl Process {
    /// Lo que haya dicho por la salida de errores.
    fn complaint(&self) -> String {
        match self.errors.recv_timeout(Duration::from_millis(500)) {
            Ok(text) if !text.is_empty() => format!(": {text}"),
            _ => String::new(),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Mete a Claude en un grupo que Windows mata entero al soltarlo, aunque Mikoshi se cierre de golpe.
#[cfg(windows)]
fn cage(child: &Child) -> Result<Job> {
    use std::os::windows::io::AsRawHandle;
    let job = Job::create()?;
    let mut limits = job.query_extended_limit_info()?;
    limits.limit_kill_on_job_close();
    job.set_extended_limit_info(&limits)?;
    job.assign_process(child.as_raw_handle() as isize)?;
    Ok(job)
}

/// En una sola línea: los saltos dan problemas en la línea de comandos de Windows.
fn instructions(personality: &str) -> String {
    let personality = personality.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "Contestas a través de un asistente de voz, en español de España. La primera línea de tu respuesta final \
         empieza por {SUMMARY} y lleva una o dos frases cortas que se leerán en voz alta: la conclusión, sin markdown, \
         código ni enlaces, y con la forma de hablar de este personaje: {personality} Después, tras una línea en blanco, \
         la respuesta completa para leer en pantalla, con tono normal. No puedes escribir archivos ni ejecutar nada: si \
         hace falta, da el contenido en la respuesta."
    )
}

fn request(question: &str, memory: &[Message]) -> String {
    if memory.is_empty() {
        return question.to_string();
    }
    let mut text = String::from("Lo que se ha hablado antes, por si hace falta:\n");
    for message in memory {
        let who = if message.role == "user" { "Usuario" } else { "Asistente" };
        text += &format!("{who}: {}\n", message.content);
    }
    text + "\nLa pregunta: " + question
}

enum Progress {
    Nothing,
    Summary(String),
    Done(Answer),
}

/// Entiende la salida `stream-json`: un JSON por línea.
#[derive(Default)]
struct Reader {
    /// El mensaje en curso. Antes del último puede haber otros, entre herramienta y herramienta.
    message: String,
    summarized: bool,
}

impl Reader {
    fn read(&mut self, line: &str) -> Result<Progress> {
        // Lo que no sea JSON es ruido, como los avisos de actualización.
        let Ok(event) = serde_json::from_str::<Value>(line) else { return Ok(Progress::Nothing) };
        match event["type"].as_str() {
            Some("stream_event") => {
                let event = &event["event"];
                if event["type"] == "message_start" {
                    self.message.clear();
                } else if let Some(text) = event["delta"]["text"].as_str() {
                    self.message += text;
                    if let (false, Some((summary, _))) = (self.summarized, split(&self.message)) {
                        self.summarized = true;
                        return Ok(Progress::Summary(summary));
                    }
                }
                Ok(Progress::Nothing)
            }
            Some("result") => {
                let text = event["result"].as_str().unwrap_or_default().trim();
                if event["is_error"] == true || event["subtype"] != "success" {
                    let why = if text.is_empty() { event["subtype"].as_str().unwrap_or("error desconocido") } else { text };
                    bail!("Claude: {why}");
                }
                ensure!(!text.is_empty(), "Claude ha contestado en blanco");
                // El último resumen puede no acabar en salto de línea si no hay nada más.
                let (summary, full) = split(&format!("{text}\n")).unwrap_or_else(|| (first_phrases(text), text.to_string()));
                let full = if full.is_empty() { summary.clone() } else { full };
                Ok(Progress::Done(Answer { summary, full }))
            }
            _ => Ok(Progress::Nothing),
        }
    }
}

/// Separa la línea del resumen, si ya está entera, y el resto.
fn split(text: &str) -> Option<(String, String)> {
    let rest = text.trim_start().trim_start_matches(['*', '#', ' ']).strip_prefix(SUMMARY)?;
    // "**RESUMEN:** ..." también vale.
    let (line, rest) = rest.trim_start_matches(['*', ' ']).split_once('\n')?;
    let summary = speakable(line);
    (!summary.is_empty()).then(|| (summary, rest.trim().to_string()))
}

/// Si no ha dado resumen, el principio.
fn first_phrases(text: &str) -> String {
    let mut phrases = Phrases::default();
    let mut all = phrases.push(text);
    all.extend(phrases.finish());
    all.truncate(2);
    all.join(" ")
}

fn speakable(line: &str) -> String {
    let mut phrases = Phrases::default();
    let mut all = phrases.push(line);
    all.extend(phrases.finish());
    all.join(" ")
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Un `claude` de mentira: un .cmd que hace lo que digan `lines`. No gasta cuota.
    fn fake(name: &str, script: &str, output: &str) -> Claude {
        let folder = std::env::temp_dir().join(format!("mikoshi-claude-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("salida.jsonl"), output).unwrap();
        let program = folder.join("claude.cmd");
        std::fs::write(&program, format!("@echo off\r\n{script}\r\n")).unwrap();
        Claude::new(program.to_str().unwrap(), "sonnet", &folder)
    }

    const PRINT: &str = "type \"%~dp0salida.jsonl\"";
    const PIECES: &str = r#"Aviso que no es JSON
{"type":"system","subtype":"init","tools":["Read"]}
{"type":"stream_event","event":{"type":"message_start"}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Voy a buscarlo."}}}
{"type":"stream_event","event":{"type":"message_start"}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"RESUMEN: Mañana "}}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"llueve, choom.\n\n## Madrid"}}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"\n- 12 grados"}}}
{"type":"result","subtype":"success","is_error":false,"result":"RESUMEN: Mañana llueve, choom.\n\n## Madrid\n- 12 grados"}
"#;

    #[test]
    fn da_el_resumen_y_luego_todo() {
        let mut summaries = Vec::new();
        let answer = fake("bien", PRINT, PIECES).ask("¿Lloverá?", &[], "Eres\nfrío.", |s| summaries.push(s.to_string()), || false);
        assert_eq!(summaries, ["Mañana llueve, choom."]);
        let answer = answer.unwrap().unwrap();
        assert_eq!((answer.summary.as_str(), answer.full.as_str()), ("Mañana llueve, choom.", "## Madrid\n- 12 grados"));
    }

    #[test]
    fn sin_resumen_vale_el_principio() {
        let line = r#"{"type":"result","subtype":"success","is_error":false,"result":"**Uno.** Dos. Tres."}"#;
        let mut summaries = Vec::new();
        let answer = fake("sin", PRINT, line).ask("x", &[], "", |s| summaries.push(s.to_string()), || false).unwrap().unwrap();
        assert_eq!((answer.summary.as_str(), answer.full.as_str()), ("Uno. Dos.", "**Uno.** Dos. Tres."));
        assert_eq!(summaries, ["Uno. Dos."]);
    }

    #[test]
    fn dice_lo_que_falla() {
        let fail = |claude: Claude| claude.ask("x", &[], "", |_| {}, || false).unwrap_err().to_string();
        let limit = r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your limit"}"#;
        assert_eq!(fail(fake("cuota", PRINT, limit)), "Claude: You've hit your limit");
        assert_eq!(fail(fake("muere", "echo sin sesion 1>&2", "")), "Claude se ha cerrado sin contestar: sin sesion");
        assert!(fail(Claude::new("claude-que-no-existe", "x", &std::env::temp_dir())).contains("no está instalado"));
        let mut slow = fake("lento", "ping -n 30 127.0.0.1 >nul", "");
        slow.patience = Duration::from_millis(300);
        assert!(fail(slow).contains("no contesta"));
    }

    #[test]
    fn al_pararlo_muere_con_sus_hijos() {
        // Si algo sobrevive, a los 2 s deja un rastro.
        let claude = fake("parar", "cmd /c \"ping -n 3 127.0.0.1 >nul & echo vivo >rastro.txt\"", "");
        let start = Instant::now();
        let answer = claude.ask("x", &[], "", |_| {}, || start.elapsed() > Duration::from_millis(400));
        assert_eq!(answer.unwrap(), None);
        assert!(start.elapsed() < Duration::from_millis(1500));
        std::thread::sleep(Duration::from_secs(3));
        assert!(!claude.folder.join("rastro.txt").exists());
    }

    #[test]
    fn manda_la_conversacion_con_la_pregunta() {
        assert_eq!(request("¿Qué?", &[]), "¿Qué?");
        let memory = [Message::new("user", "Hola"), Message::new("assistant", "Di.")];
        assert!(request("¿Qué?", &memory).ends_with("Usuario: Hola\nAsistente: Di.\n\nLa pregunta: ¿Qué?"));
    }
}
