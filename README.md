# MIKOSHI

La cámara de IAs: cada modelo es un "alma" que Mikoshi despierta cuando la necesita y que vuelve a dormir después.

Asistente de voz 24/7 para Windows, tipo Alexa, que orquesta IAs locales y en la nube (gratis): LLM local con Ollama, Claude Code y, más adelante, Antigravity.

Núcleo en **Rust** (ligero y siempre encendido) + servicios en **Python** para lo pesado.

## Estado

- [x] Fase 0: workspace de Cargo
- [x] Fase 1: captura de micro + wake word "Mikoshi" (rustpotter)
- [x] Fase 2: conversación en tiempo real (Whisper + Piper + voz robótica) — falta probarla con voz real
- [ ] Fase 3: router híbrido (Ollama → Claude Code CLI) — hecho por escrito (`mikoshi preguntar`); falta la voz
- [ ] Fase 4: herramientas y permisos
- [ ] Fase 5: interfaz Tauri (bandeja, burbuja, panel)
- [ ] Fase 6: doblaje IA, recordatorios, Aules
- [ ] Móvil: servidor para usar un Android de terminal (`mikoshi servidor`) — hecho; falta probarlo desde el móvil y el launcher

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

5. Whisper (574 MB) y Silero VAD (2 MB):

```powershell
New-Item -ItemType Directory -Force modelos\whisper, modelos\silero | Out-Null
curl.exe -L "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin" -o "modelos\whisper\ggml-large-v3-turbo-q5_0.bin"
curl.exe -L "https://raw.githubusercontent.com/snakers4/silero-vad/v6.3/src/silero_vad/data/silero_vad.onnx" -o "modelos\silero\silero_vad.onnx"
```

6. Para compilar Whisper: **CUDA Toolkit 13** y **LLVM** (`winget install Nvidia.CUDA LLVM.LLVM`). CMake y Ninja vienen con las Build Tools.
   `.cargo/config.toml` los busca en `.herramientas/` (copia local, fuera de git); si los instalas en el sistema, define `CUDA_PATH`, `CUDACXX` y `LIBCLANG_PATH` o edita ese archivo.
   Sin gráfica NVIDIA: `cargo build --release --no-default-features`.

La primera compilación con CUDA tarda unos 10 minutos. Las siguientes, menos de uno.

## Uso

```powershell
cargo build --release
.\target\release\mikoshi micros                    # lista los micros
.\target\release\mikoshi personajes                # quién hay y qué le falta a cada uno
.\target\release\mikoshi grabar -n 10              # graba 10 veces "Mikoshi"
.\target\release\mikoshi entrenar                  # crea modelos/mikoshi.rpw
.\target\release\mikoshi grabar --palabra johnny   # lo mismo con otro wake word
.\target\release\mikoshi entrenar --palabra johnny
.\target\release\mikoshi entrenar --temporal       # todos, provisionales, con voz sintética (*-temp.rpw)
.\target\release\mikoshi escuchar                  # se queda escuchando 24/7
.\target\release\mikoshi escuchar -u 0.45 -d       # mismo umbral para todos + nivel de audio
.\target\release\mikoshi probar clip.wav           # pasa un WAV por el detector
.\target\release\mikoshi decir "Hola"              # lo dice en voz alta
.\target\release\mikoshi decir "Hola" -p johnny    # lo dice Johnny
.\target\release\mikoshi decir "Hola" -r fuerte    # con otro preset robótico
.\target\release\mikoshi transcribir clip.wav      # pasa un WAV a texto (sin WAV, el micro en directo)
.\target\release\mikoshi robot clip.wav            # pasa un WAV por el filtro robótico
.\target\release\mikoshi servidor                  # atiende al móvil por Tailscale
```

### Conversación

Dilo todo de un tirón: "Mikoshi, ¿qué tiempo hará en un rato?". Suena un bip y te contesta; no se pierde nada mientras carga.
Si dices solo "Mikoshi" y te callas 1 s, saluda y espera. De momento repite lo que oye: el cerebro ya contesta por escrito, pero aún no está conectado a la voz.
El silencio que cierra la conversación, la espera del saludo y las palabras de salida están en `config/mikoshi.toml`.

- `mikoshi escuchar -d` muestra tiempos y latencias.
- `mikoshi escuchar --simular clip.wav` usa un WAV en vez del micro. Con `--eco cascos` o `--eco altavoces`, ese micro oye también lo que dice Mikoshi, sin que suene nada.
- `$env:MIKOSHI_MUDO = 1` hace que ningún comando abra la salida de audio.

Son dos procesos: el residente (micro y wake word, unos 15 MB) y el de conversación (Whisper, Piper y VAD), que se abre al oír un wake word y termina tras 15 minutos sin uso para devolver toda la memoria.

Puedes interrumpirle hablando. Su propia voz se resta del micro (cancelación de eco, `docs/AEC.md`), así que no se corta solo.
Con `interrupcion = "nombre"` en `config/mikoshi.toml`, mientras habla solo se calla si dices su wake word.

Si Whisper escribe mal un nombre, añádelo a `vocabulario` en `config/mikoshi.toml`.

### Cerebro (por escrito)

Necesita Ollama en marcha con el modelo de `[cerebro]` en `config/mikoshi.toml` (`qwen3.5:4b`). La primera pregunta tarda: carga el modelo.

- `mikoshi preguntar "¿Cuál es la capital de Francia?"` contesta una vez.
- `mikoshi preguntar -p johnny` conversa: una pregunta por línea, y recuerda lo anterior. Línea vacía para salir.

El modelo local contesta lo fácil y lo difícil se lo pasa a Claude Code, que tiene que estar instalado y con tu sesión. Antes pregunta: gasta cuota de tu suscripción.
Claude puede buscar en internet y leer `carpeta_claude` (en `config/mikoshi.toml`). No puede escribir archivos ni ejecutar nada.
Las cuentas y las fechas las hace el código: el modelo solo elige la operación.
La batería del router está en `crates/mikoshi-core/pruebas/router.toml`: `cargo test --release -p mikoshi-core reparte -- --ignored --nocapture`.

### Móvil

`mikoshi servidor` deja hablar por escrito con Mikoshi desde el móvil. La IA sigue en este PC; el móvil se conecta por Tailscale, que tiene que estar en los dos con la misma cuenta.

1. Arranca el servidor. Escribe la dirección de Tailscale, `http://100.x.y.z:7780`, y dónde ha guardado el token.
2. Mira el token: `Get-Content $env:LOCALAPPDATA\Mikoshi\token-movil.txt`
3. Abre esa dirección en el navegador del móvil y pega el token. Solo lo pide la primera vez.

- Solo escucha en este PC y en Tailscale. Sin el token no se entra: no lo compartas ni lo subas.
- Contesta frase a frase y se puede parar. Recuerda lo hablado hasta que se corta la conexión.
- Avisa si Ollama no está en marcha o si está cargando el modelo.
- Antes de gastar cuota de Claude pregunta en el móvil. Claude tiene los mismos permisos que con `mikoshi preguntar`.
- Tailscale ya deja entrar al móvil. Si aun así Windows saca su aviso del firewall, permítelo solo en redes privadas: si lo cancelas, puede bloquear a Mikoshi.

El protocolo, para escribir otros clientes, está en `docs/MOVIL.md`. Sus pruebas: `cargo test --release -p mikoshi-servidor`.

### Personajes

Están en `config/personajes.toml`: nombre, wake words, umbral, voz (Piper + preset robótico), saludos, despedidas y personalidad (las instrucciones para el modelo de lenguaje).

- **Mikoshi** ("Mikoshi", "oye Mikoshi", "ey Mikoshi"): frío y preciso.
- **Johnny** ("Johnny", "oye Johnny", "ey Johnny", "Silverhand", "Johnny Silverhand"): rockero, sarcástico y anticorporaciones.

El que oye su nombre abre la conversación. Cada wake word tiene su modelo y se entrena por separado; mientras falte el tuyo se usa el temporal, si existe.
Los umbrales están ajustados con voz sintética: al grabar los tuyos, revísalos.

`rvc = "archivo.pth"` reserva una voz RVC privada en `modelos/privado/`, carpeta que git ignora. Todavía no hay motor que la use.

### Micro automático

Sin `-m`, Mikoshi elige el micro por orden de preferencia: **HyperX SoloCast > G522 Lightspeed (inalámbrico) > G522 (USB) > micro por defecto de Windows**.
Si el micro se desconecta, cambia solo al siguiente. Cada 30 s mira si ha vuelto uno mejor y se pasa a él.
Puedes poner tu propio orden: `-m "solocast,wireless,usb"`.

Si salta solo sin decir "Mikoshi", sube el `umbral` de ese personaje. Si no te oye, bájalo o graba más muestras.

### Salida de audio

`mikoshi decir` usa los **G522 (inalámbrico > USB)** y, si no están, la salida por defecto de Windows. Para elegir otra: `-s "altavoces"`.
Habla con Piper (`es_ES-davefx-medium`), en local. Si falta el modelo, usa la voz española que trae Windows.

### Voz robótica

Presets `mikoshi`, `johnny` (grave y rasgado, sin vocoder), `suave`, `media` y `fuerte` en `config/robot.toml`: puedes ajustarlos o crear otros sin recompilar. `-r no` deja la voz sin filtro.
`mikoshi robot clip.wav -p fuerte -g salida.wav` guarda el resultado en vez de reproducirlo.

Si lee mal una palabra, añádela a `[pronunciacion]` en `config/mikoshi.toml`.

## Estructura

```
crates/
  mikoshi-audio/   micro (cpal), grabación, wake word (rustpotter)
  mikoshi-voz/     oído (cancelación de eco, Silero VAD, Whisper), voz (Piper), filtro robótico y reproducción
  mikoshi-cerebro/ clientes de Ollama y Claude Code, router, cuentas y personalidad: texto que entra, frases que salen
  mikoshi-servidor/ WebSocket para el móvil: protocolo, token y página de prueba
  mikoshi-core/    binario `mikoshi`: proceso residente y proceso de conversación
config/           ajustes (mikoshi.toml), personajes (personajes.toml) y presets de voz (robot.toml)
services/         servicios Python (fases siguientes)
docs/PLAN.md      plan completo
docs/MOVIL.md     servidor y protocolo del móvil
```
