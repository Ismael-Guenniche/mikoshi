# CLAUDE.md — Ultron

Proyecto personal de Ismael (1º DAW). Asistente de voz 24/7 para Windows. Lee `docs/PLAN.md` antes de empezar.

## Reglas
- Responde y comenta en español.
- Todo gratis: nada de APIs de pago. Claude se usa vía `claude -p`; Gemini vía Gemini CLI con cuenta personal.
- El núcleo es Rust (workspace en `crates/`). Lo que solo exista en Python va en `services/` y se comunica por WebSocket en localhost.
- El proceso residente tiene que ser ligero: nada de cargar modelos pesados hasta que salte el wake word.
- No instales programas, modelos ni dependencias de sistema sin preguntar. Añadir crates al Cargo.toml sí está permitido.
- Cada fase termina compilando en `--release` sin warnings y con el README actualizado.
- Commits pequeños y en español.
- Hardware: Ryzen 5 3600, 16 GB RAM, RTX 3060 12 GB, micro HyperX SoloCast, cascos Logitech G522.

## Notas técnicas
- `half` está fijado a 2.4.1 en Cargo.lock porque `candle-core 0.2.2` (dependencia de rustpotter) no compila con versiones más nuevas. No hagas `cargo update` a lo bruto.
