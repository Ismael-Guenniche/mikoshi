use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::ops::ControlFlow;
use std::time::Duration;
use ureq::Agent;

/// Contexto del modelo. De sobra para una conversación hablada; más ocuparía VRAM.
const CONTEXT: usize = 4096;
/// Tope de una respuesta, por si se enrolla.
const MAX_TOKENS: usize = 300;
/// Poca: las respuestas tienen que ser fiables antes que originales.
const TEMPERATURE: f32 = 0.3;
/// Cargar el modelo en frío ha llegado a pasar de un minuto.
const LOADING: Duration = Duration::from_secs(180);
/// Preguntarle si está en marcha es inmediato.
const CHECKING: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Message {
    pub role: &'static str,
    pub content: String,
    /// Las herramientas que pidió el modelo en este mensaje, tal como las dio.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
}

impl Message {
    pub fn new(role: &'static str, content: impl Into<String>) -> Self {
        Self { role, content: content.into(), tool_calls: Vec::new() }
    }
}

/// Una herramienta que el modelo quiere usar.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Call {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// Cliente de Ollama, que corre en este PC.
pub struct Ollama {
    agent: Agent,
    url: String,
    model: String,
    keep_alive: String,
}

#[derive(Deserialize)]
struct Piece {
    #[serde(default)]
    message: Reply,
    #[serde(default)]
    done: bool,
    error: Option<String>,
}

#[derive(Default, Deserialize)]
struct Reply {
    #[serde(default)]
    content: String,
    #[serde(default)]
    tool_calls: Vec<ToolCall>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub function: Call,
}

/// Los modelos que Ollama tiene en memoria.
#[derive(Deserialize)]
struct Loaded {
    #[serde(default)]
    models: Vec<LoadedModel>,
}

#[derive(Deserialize)]
struct LoadedModel {
    name: String,
}

impl Ollama {
    /// `keep`: cuánto se queda el modelo cargado sin usarse.
    pub fn new(url: &str, model: &str, keep: Duration) -> Self {
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(3)))
            .timeout_recv_response(Some(LOADING))
            .build()
            .into();
        Self {
            agent,
            url: url.trim_end_matches('/').to_string(),
            model: model.to_string(),
            keep_alive: format!("{}s", keep.as_secs()),
        }
    }

    /// Manda la conversación y va dando el texto según se genera. Si `on_text` devuelve `Break`
    /// se cierra la conexión, y con eso Ollama deja de generar.
    pub fn chat(
        &self,
        messages: &[Message],
        tools: &Value,
        mut on_text: impl FnMut(&str) -> ControlFlow<()>,
    ) -> Result<Vec<Call>> {
        let body = json!({
            "model": self.model,
            "messages": messages,
            "tools": tools,
            "stream": true,
            "think": false,
            "keep_alive": self.keep_alive,
            "options": { "num_ctx": CONTEXT, "num_predict": MAX_TOKENS, "temperature": TEMPERATURE },
        });
        let mut response = self
            .agent
            .post(format!("{}/api/chat", self.url))
            .header("Content-Type", "application/json")
            .send(body.to_string())
            .map_err(|e| self.unreachable(e))?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.body_mut().read_to_string().unwrap_or_default();
            if status.as_u16() == 404 {
                bail!("Ollama no tiene el modelo \"{}\". Se descarga con: ollama pull {}", self.model, self.model);
            }
            bail!("Ollama responde {status}: {text}");
        }
        read_stream(BufReader::new(response.body_mut().as_reader()), &mut on_text)
    }

    /// Si el modelo está ya en memoria. Falla si Ollama no está en marcha.
    pub fn is_loaded(&self) -> Result<bool> {
        let request = self.agent.get(format!("{}/api/ps", self.url));
        let mut response = request
            .config()
            .timeout_global(Some(CHECKING))
            .build()
            .call()
            .map_err(|e| anyhow!("Ollama no está en marcha en {} ({e})", self.url))?;
        ensure!(response.status().is_success(), "Ollama responde {}", response.status());
        let text = response.body_mut().read_to_string()?;
        let loaded: Loaded = serde_json::from_str(&text).context("Respuesta de Ollama ilegible")?;
        // Sin etiqueta es ":latest".
        Ok(loaded.models.iter().any(|m| m.name == self.model || m.name.strip_suffix(":latest") == Some(&self.model)))
    }

    /// Lo carga en memoria sin preguntarle nada: con la conversación vacía, Ollama solo hace eso.
    pub fn load(&self) -> Result<()> {
        self.chat(&[], &json!([]), |_| ControlFlow::Continue(())).map(|_| ())
    }

    fn unreachable(&self, error: ureq::Error) -> anyhow::Error {
        match error {
            ureq::Error::Timeout(ureq::Timeout::RecvResponse) => {
                anyhow!("Ollama no contesta en {} s", LOADING.as_secs())
            }
            e => anyhow!("Ollama no está en marcha en {} ({e})", self.url),
        }
    }
}

/// Lee la respuesta: un JSON por línea.
fn read_stream(stream: impl BufRead, on_text: &mut dyn FnMut(&str) -> ControlFlow<()>) -> Result<Vec<Call>> {
    let mut calls = Vec::new();
    for line in stream.lines() {
        let line = line.context("Ollama ha cortado la respuesta")?;
        if line.trim().is_empty() {
            continue;
        }
        let piece: Piece = serde_json::from_str(&line).context("Respuesta de Ollama ilegible")?;
        if let Some(error) = piece.error {
            bail!("Ollama: {error}");
        }
        calls.extend(piece.message.tool_calls.into_iter().map(|c| c.function));
        if !piece.message.content.is_empty() && on_text(&piece.message.content).is_break() {
            return Ok(calls);
        }
        if piece.done {
            return Ok(calls);
        }
    }
    bail!("Ollama ha cortado la respuesta")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str, stop_after: usize) -> (Result<Vec<Call>>, String) {
        let (mut heard, mut pieces) = (String::new(), 0);
        let calls = read_stream(text.as_bytes(), &mut |t| {
            heard.push_str(t);
            pieces += 1;
            if pieces == stop_after { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        });
        (calls, heard)
    }

    const TEXT: &str = r#"{"message":{"role":"assistant","content":"Son "},"done":false}
{"message":{"role":"assistant","content":"las tres."},"done":false}
{"message":{"role":"assistant","content":""},"done":true}
"#;

    #[test]
    fn junta_el_texto_y_se_puede_cortar() {
        let (calls, heard) = read(TEXT, usize::MAX);
        assert!(calls.unwrap().is_empty());
        assert_eq!(heard, "Son las tres.");
        assert_eq!(read(TEXT, 1).1, "Son ");
    }

    #[test]
    fn lee_las_herramientas() {
        let line = r#"{"message":{"content":"","tool_calls":[{"function":{"name":"x","arguments":{"a":"b"}}}]},"done":true}"#;
        let calls = read(line, usize::MAX).0.unwrap();
        assert_eq!(calls, [Call { name: "x".into(), arguments: json!({"a": "b"}) }]);
    }

    #[test]
    fn avisa_si_falla_o_se_corta() {
        assert!(read(r#"{"error":"sin memoria"}"#, 9).0.unwrap_err().to_string().contains("sin memoria"));
        assert!(read(TEXT.lines().next().unwrap(), 9).0.is_err());
        assert!(read("<html>", 9).0.is_err());
    }

    #[test]
    fn dice_que_ollama_no_esta() {
        // Puerto 9 (discard): nadie escucha ahí.
        let ollama = Ollama::new("http://127.0.0.1:9", "x", Duration::from_secs(1));
        let error = ollama.chat(&[], &json!([]), |_| ControlFlow::Continue(())).unwrap_err();
        assert!(error.to_string().contains("no está en marcha"), "{error}");
        let error = ollama.is_loaded().unwrap_err();
        assert!(error.to_string().contains("no está en marcha"), "{error}");
    }
}
