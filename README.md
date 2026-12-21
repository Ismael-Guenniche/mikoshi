# MIKOSHI

La cámara de IAs: cada modelo es un "alma" que Mikoshi despierta cuando la necesita y que vuelve a dormir después.

Asistente de voz 24/7 para Windows, tipo Alexa, que orquesta IAs locales y en la nube (gratis): LLM local con Ollama, Gemini CLI y Claude Code.

Núcleo en **Rust** (ligero y siempre encendido) + servicios en **Python** para lo pesado.

## Estado

- [x] Fase 0: workspace de Cargo
- [x] Fase 1: captura de micro + wake word "Mikoshi" (rustpotter)
- [ ] Fase 2: conversación en tiempo real (Whisper + Piper + voz robótica) — en curso, pasos 1 a 3 de 8 hechos
- [ ] Fase 3: router híbrido (Ollama → Gemini CLI / Claude Code CLI)
- [ ] Fase 4: herramientas y permisos
- [ ] Fase 5: interfaz Tauri (bandeja, burbuja, panel)
- [ ] Fase 6: doblaje IA, recordatorios, Aules

## Requisitos (Windows)

1. Rust: https://rustup.rs (con las *Visual Studio Build Tools*, carga "Desarrollo para el escritorio con C++").
2. Un micro (probado pensando en un HyperX SoloCast).
3. espeak-ng, para la voz: `winget install eSpeak-NG.eSpeak-NG`
4. La voz de Piper (~60 MB):

```powershell
$url = "https://huggingface.co/rhasspy/piper-voices/resolve/main/es/es_ES/davefx/medium"
New-Item -ItemType Directory -Force modelos\piper | Out-Null
foreach ($f in "es_ES-davefx-medium.onnx", "es_ES-davefx-medium.onnx.json") {
    curl.exe -L "$url/$f" -o "modelos\piper\$f"
}
```

ONNX Runtime se descarga solo al compilar.

## Uso

```powershell
cargo build --release
.\target\release\mikoshi micros                    # lista los micros
.\target\release\mikoshi grabar -n 10              # graba 10 veces "Mikoshi"
.\target\release\mikoshi entrenar                  # crea modelos/mikoshi.rpw
.\target\release\mikoshi escuchar                  # se queda escuchando 24/7
.\target\release\mikoshi escuchar -u 0.45 -d       # umbral más sensible + nivel de audio
.\target\release\mikoshi probar clip.wav           # pasa un WAV por el detector
.\target\release\mikoshi decir "Hola"              # lo dice en voz alta
.\target\release\mikoshi decir "Hola" -r fuerte    # con otro preset robótico
.\target\release\mikoshi robot clip.wav            # pasa un WAV por el filtro robótico
```

### Micro automático

Sin `-m`, Mikoshi elige el micro por orden de preferencia: **HyperX SoloCast > G522 Lightspeed (inalámbrico) > G522 (USB) > micro por defecto de Windows**.
Si el micro se desconecta, cambia solo al siguiente. Cada 30 s mira si ha vuelto uno mejor y se pasa a él.
Puedes poner tu propio orden: `-m "solocast,wireless,usb"`.

Si salta solo sin decir "Mikoshi", sube el umbral (`-u 0.6`). Si no te oye, bájalo (`-u 0.4`) o graba más muestras.

### Salida de audio

`mikoshi decir` usa los **G522 (inalámbrico > USB)** y, si no están, la salida por defecto de Windows. Para elegir otra: `-s "altavoces"`.
Habla con Piper (`es_ES-davefx-medium`), en local. Si falta el modelo, usa la voz española que trae Windows.

### Voz robótica

Presets `mikoshi` (por defecto), `suave`, `media` y `fuerte` en `config/robot.toml`: puedes ajustarlos o crear otros sin recompilar. `-r no` deja la voz sin filtro.
`mikoshi robot clip.wav -p fuerte -g salida.wav` guarda el resultado en vez de reproducirlo.

Si lee mal una palabra, añádela a `[pronunciacion]` en `config/mikoshi.toml`.

## Estructura

```
crates/
  mikoshi-audio/   micro (cpal), grabación, wake word (rustpotter)
  mikoshi-voz/     reproducción (cpal), voz y filtro robótico
  mikoshi-core/    binario `mikoshi` y bucle principal
config/           ajustes (mikoshi.toml) y presets de voz (robot.toml)
services/         servicios Python (fases siguientes)
docs/PLAN.md      plan completo
```
