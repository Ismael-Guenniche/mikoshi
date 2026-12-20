# ULTRON 🗿

Asistente de voz 24/7 para Windows, tipo Alexa, que orquesta IAs locales y en la nube (gratis): LLM local con Ollama, Gemini CLI y Claude Code.

Núcleo en **Rust** (ligero y siempre encendido) + servicios en **Python** para lo pesado.

## Estado

- [x] Fase 0: workspace de Cargo
- [x] Fase 1: captura de micro + wake word "Ultron" (rustpotter)
- [ ] Fase 2: conversación en tiempo real (Whisper + Kokoro/Piper + voz robótica)
- [ ] Fase 3: router híbrido (Ollama → Gemini CLI / Claude Code CLI)
- [ ] Fase 4: herramientas y permisos
- [ ] Fase 5: interfaz Tauri (bandeja, burbuja, panel)
- [ ] Fase 6: doblaje IA, recordatorios, Aules

## Requisitos (Windows)

1. Rust: https://rustup.rs (con las *Visual Studio Build Tools*, carga "Desarrollo para el escritorio con C++").
2. Un micro (probado pensando en un HyperX SoloCast).

## Uso

```powershell
cargo build --release
.\target\release\ultron micros                    # lista los micros
.\target\release\ultron grabar -n 10              # graba 10 veces "Ultron"
.\target\release\ultron entrenar                  # crea modelos/ultron.rpw
.\target\release\ultron escuchar                  # se queda escuchando 24/7
.\target\release\ultron escuchar -u 0.45 -d       # umbral más sensible + nivel de audio
.\target\release\ultron probar clip.wav           # pasa un WAV por el detector
```

### Micro automático

Sin `-m`, Ultron elige el micro por orden de preferencia: **HyperX SoloCast > G522 Lightspeed (inalámbrico) > G522 (USB) > micro por defecto de Windows**.
Si el micro se desconecta, cambia solo al siguiente. Cada 30 s mira si ha vuelto uno mejor y se pasa a él.
Puedes poner tu propio orden: `-m "solocast,wireless,usb"`.

Si salta solo sin decir "Ultron", sube el umbral (`-u 0.6`). Si no te oye, bájalo (`-u 0.4`) o graba más muestras.

## Estructura

```
crates/
  ultron-audio/   micro (cpal), grabación, wake word (rustpotter)
  ultron-core/    binario `ultron` y bucle principal
services/         servicios Python (fases siguientes)
docs/PLAN.md      plan completo
```
