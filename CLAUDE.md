# CLAUDE.md — Mikoshi

Proyecto personal de Ismael (1º DAW). Asistente de voz 24/7 para Windows. Antes se llamaba Ultron. Lee `docs/PLAN.md` antes de empezar.

## Identidad
- Mikoshi es la cámara de IAs: cada modelo (Whisper, Piper, LLM local, Claude Code) es un "alma" que despierta cuando la necesita.
- Personalidad fría y precisa, frases cortas. Se aplica a los textos de consola y a lo que diga en voz alta. Nada de "¿qué necesitas?" ni entusiasmo falso. Sus frases están en `config/personajes.toml`.
- Hay más personajes (Johnny), cada uno con sus wake words, voz, frases y personalidad en `config/personajes.toml`. La frialdad es de Mikoshi: a los demás se les aplica la suya. Nada de diálogos copiados del juego.
- Las voces privadas van en `modelos/privado/` y no se suben nunca.

## Reglas
- Responde y comenta en español.
- Todo gratis: nada de APIs de pago. Claude se usa vía `claude -p`, con la suscripción, y se avisa antes de gastar cuota. Gemini CLI ya no es gratis (desde el 18-06-2026): no se usa. Su sustituto, Antigravity CLI, más adelante.
- El núcleo es Rust (workspace en `crates/`). Lo que solo exista en Python va en `services/` y se comunica por WebSocket en localhost.
- El proceso residente tiene que ser ligero: nada de cargar modelos pesados hasta que salte el wake word.
- No instales programas, modelos ni dependencias de sistema sin preguntar. Añadir crates al Cargo.toml sí está permitido.
- Cada fase termina compilando en `--release` sin warnings y con el README actualizado.
- Commits pequeños y en español.
- Hardware: Ryzen 5 3600, 16 GB RAM, RTX 3060 12 GB, micro HyperX SoloCast, cascos Logitech G522.

## Notas técnicas
- `half` está fijado a 2.4.1 en Cargo.lock porque `candle-core 0.2.2` (dependencia de rustpotter) no compila con versiones más nuevas. No hagas `cargo update` a lo bruto.
