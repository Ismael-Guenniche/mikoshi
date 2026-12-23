//! Los mensajes entre el móvil y el servidor: un JSON por trama de texto. Se explican en docs/MOVIL.md.

use serde::{Deserialize, Serialize};

/// Solo cambia si un cliente anterior dejaría de entenderse con el servidor. Añadir mensajes,
/// campos o estados no la cambia.
pub const VERSION: u32 = 1;

/// Lo que manda el móvil. Sin `Debug`, para que el token no acabe impreso.
#[derive(Deserialize)]
#[serde(tag = "tipo")]
pub enum Client {
    /// El primer mensaje. Hasta que se acepta no se atiende nada más.
    #[serde(rename = "hola")]
    Hello {
        version: u32,
        token: String,
        #[serde(rename = "personaje")]
        character: Option<String>,
    },
    #[serde(rename = "pregunta")]
    Ask {
        id: u64,
        #[serde(rename = "texto")]
        text: String,
    },
    /// La contestación a `confirmar`. Solo un `true` gasta cuota.
    #[serde(rename = "permiso")]
    Permission {
        id: u64,
        #[serde(rename = "concedido")]
        granted: bool,
    },
    #[serde(rename = "cancelar")]
    Cancel { id: u64 },
    /// De un cliente más nuevo.
    #[serde(other)]
    Unknown,
}

/// Lo que manda el servidor.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "tipo")]
pub enum Server {
    #[serde(rename = "bienvenida")]
    Welcome {
        version: u32,
        #[serde(rename = "personaje")]
        character: String,
        #[serde(rename = "personajes")]
        characters: Vec<String>,
        /// Lo que sabe hacer este servidor.
        #[serde(rename = "capacidades")]
        abilities: Vec<&'static str>,
    },
    #[serde(rename = "estado")]
    Status {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        #[serde(rename = "estado")]
        state: State,
    },
    /// Para decirla en voz alta.
    #[serde(rename = "frase")]
    Phrase {
        id: u64,
        #[serde(rename = "texto")]
        text: String,
    },
    /// Para leerlo en pantalla. Solo lo da Claude.
    #[serde(rename = "texto")]
    Text {
        id: u64,
        #[serde(rename = "texto")]
        text: String,
    },
    /// Pide permiso para gastar cuota.
    #[serde(rename = "confirmar")]
    Confirm {
        id: u64,
        #[serde(rename = "texto")]
        text: String,
        #[serde(rename = "pregunta")]
        question: String,
    },
    /// Cada pregunta acaba con uno, y solo uno.
    #[serde(rename = "fin")]
    End {
        id: u64,
        #[serde(rename = "motivo")]
        reason: Reason,
    },
    #[serde(rename = "error")]
    Error {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        #[serde(rename = "codigo")]
        code: Code,
        #[serde(rename = "mensaje")]
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum State {
    /// Ollama está en marcha.
    #[serde(rename = "listo")]
    Ready,
    #[serde(rename = "sin_ollama")]
    NoOllama,
    /// Ollama está cargando el modelo en memoria: tarda.
    #[serde(rename = "cargando")]
    Loading,
    #[serde(rename = "pensando")]
    Thinking,
    /// Claude está con la pregunta.
    #[serde(rename = "claude")]
    Claude,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum Reason {
    #[serde(rename = "completa")]
    Complete,
    #[serde(rename = "cancelada")]
    Cancelled,
    #[serde(rename = "sin_permiso")]
    Denied,
    #[serde(rename = "error")]
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub enum Code {
    #[serde(rename = "token")]
    Token,
    #[serde(rename = "version")]
    Version,
    #[serde(rename = "personaje")]
    Character,
    /// El mensaje no se entiende o no toca.
    #[serde(rename = "mensaje")]
    Message,
    /// Un `tipo` que este servidor no conoce.
    #[serde(rename = "tipo_desconocido")]
    Unknown,
    /// Una trama binaria: reservadas para el audio.
    #[serde(rename = "no_admitido")]
    Unsupported,
    /// Un `permiso` que nadie ha pedido, o que ya se usó.
    #[serde(rename = "sin_permiso_pendiente")]
    NothingToAllow,
    #[serde(rename = "sin_ollama")]
    NoOllama,
    #[serde(rename = "ollama")]
    Ollama,
    #[serde(rename = "claude")]
    Claude,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn read(value: Value) -> Option<Client> {
        serde_json::from_value(value).ok()
    }

    #[test]
    fn entiende_los_mensajes_del_movil() {
        assert!(matches!(
            read(json!({"tipo": "hola", "version": 1, "token": "x"})),
            Some(Client::Hello { version: 1, token, character: None }) if token == "x"
        ));
        assert!(matches!(
            read(json!({"tipo": "hola", "version": 1, "token": "x", "personaje": "Johnny"})),
            Some(Client::Hello { character: Some(who), .. }) if who == "Johnny"
        ));
        assert!(matches!(
            read(json!({"tipo": "pregunta", "id": 7, "texto": "¿Qué?"})),
            Some(Client::Ask { id: 7, text }) if text == "¿Qué?"
        ));
        assert!(matches!(read(json!({"tipo": "cancelar", "id": 7})), Some(Client::Cancel { id: 7 })));
    }

    #[test]
    fn aguanta_clientes_mas_nuevos() {
        assert!(matches!(read(json!({"tipo": "audio", "id": 1, "hz": 16000})), Some(Client::Unknown)));
        assert!(matches!(
            read(json!({"tipo": "cancelar", "id": 7, "por": "aburrimiento"})),
            Some(Client::Cancel { id: 7 })
        ));
    }

    #[test]
    fn el_permiso_solo_es_un_booleano() {
        assert!(matches!(
            read(json!({"tipo": "permiso", "id": 1, "concedido": true})),
            Some(Client::Permission { id: 1, granted: true })
        ));
        for vague in [json!("sí"), json!("true"), json!(1), json!(null), json!([true])] {
            assert!(read(json!({"tipo": "permiso", "id": 1, "concedido": vague})).is_none());
        }
        assert!(read(json!({"tipo": "permiso", "id": 1})).is_none());
        assert!(read(json!({"tipo": "permiso", "concedido": true})).is_none());
    }

    /// Si esto falla, los clientes que ya existan dejan de entender al servidor.
    #[test]
    fn el_formato_no_cambia() {
        let same = |message: Server, expected: Value| assert_eq!(serde_json::to_value(message).unwrap(), expected);
        same(
            Server::Welcome {
                version: VERSION,
                character: "Mikoshi".into(),
                characters: vec!["Mikoshi".into(), "Johnny".into()],
                abilities: vec!["texto"],
            },
            json!({"tipo": "bienvenida", "version": 1, "personaje": "Mikoshi",
                "personajes": ["Mikoshi", "Johnny"], "capacidades": ["texto"]}),
        );
        same(Server::Status { id: None, state: State::NoOllama }, json!({"tipo": "estado", "estado": "sin_ollama"}));
        same(Server::Status { id: Some(1), state: State::Loading }, json!({"tipo": "estado", "id": 1, "estado": "cargando"}));
        same(Server::Phrase { id: 1, text: "Sí.".into() }, json!({"tipo": "frase", "id": 1, "texto": "Sí."}));
        same(Server::Text { id: 1, text: "# Sí".into() }, json!({"tipo": "texto", "id": 1, "texto": "# Sí"}));
        same(
            Server::Confirm { id: 1, text: "¿Lo pregunto?".into(), question: "¿Qué?".into() },
            json!({"tipo": "confirmar", "id": 1, "texto": "¿Lo pregunto?", "pregunta": "¿Qué?"}),
        );
        same(Server::End { id: 1, reason: Reason::Denied }, json!({"tipo": "fin", "id": 1, "motivo": "sin_permiso"}));
        same(
            Server::Error { id: None, code: Code::Token, message: "No.".into() },
            json!({"tipo": "error", "codigo": "token", "mensaje": "No."}),
        );
    }
}
