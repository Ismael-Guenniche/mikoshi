# Plan de Mikoshi

Todo gratis: sin APIs de pago.

## Identidad
Mikoshi es la cámara de IAs: cada modelo es un "alma" que despierta cuando la necesita. Personalidad fría y precisa, frases cortas.

## Decisiones
- Núcleo Rust + servicios Python (WebSocket en localhost).
- Router híbrido: LLM local pequeño (Ollama, 4-8B) decide y responde lo simple; lo complejo va a Claude Code (`claude -p`, con la suscripción), avisando antes de gastar cuota. Gemini CLI ya no es gratis desde el 18-06-2026; Antigravity CLI, más adelante.
- Voz local rápida (Kokoro o Piper en español) + filtro robótico en Rust.
- Tiempo real: respuesta en ~1-2 s (streaming), interrupción (barge-in, sin eco porque usa cascos) y modo conversación continua (sin repetir "Mikoshi" hasta 10-15 s de silencio o "para").
- Permisos: hace sin preguntar todo lo que ya existe en el PC (abrir programas, archivos, código, proyectos). Pregunta por voz antes de instalar programas, librerías o modelos nuevos; antes, investiga cuál usar. Recomendado: confirmar también borrados permanentes y envío de mensajes.
- Interfaz: pregunta corta = solo voz; tarea compleja = panel tipo Claude Code; minimizado = burbuja/onda roja tipo Siri.
- Presupuesto de VRAM (RTX 3060 12 GB): Whisper ~1 GB + LLM ~4 GB + TTS ~0,5 GB. Al lanzar algo pesado (doblaje XTTS) se descarga el LLM.

## Fases
0. Base del proyecto ✅
1. Oído 24/7: cpal + rustpotter, wake word entrenado con la voz del usuario. Objetivo: <30 MB RAM, <1 % CPU en reposo ✅ (falta medir en el PC)
2. Conversación: whisper-rs (CUDA, streaming) + TTS + filtro robótico + barge-in + modo conversación.
3. Cerebro: cliente de Ollama con tool calling, clasificador de intención, adaptador CLI de Claude Code. Detalle en `docs/FASE3.md`.
4. Herramientas: registro de herramientas, sistema de permisos (libre / pedir confirmación), log de acciones.
5. Interfaz Tauri: bandeja, burbuja mínima, panel completo.
6. Extras: doblaje IA (services/), recordatorios, calendario, Aules.
