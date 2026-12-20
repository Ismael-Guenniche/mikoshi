# Plan Fase 2 — Conversación en tiempo real (pendiente de tu ok)

## Requisitos
- Rust 1.100.1 y VS 2022 Build Tools ya instalados; Fases 0-1 compilan en `--release` sin warnings.
- Para la Fase 2 faltan además: CUDA Toolkit (nvcc), CMake y LLVM/clang (whisper-rs los necesita para compilar con CUDA). Tienes driver 621.01 + RTX 3060, Python 3.11 y Ollama.

## Arquitectura propuesta
- Nuevo crate `ultron-voz`: STT (whisper-rs), TTS, filtro robótico y reproducción (salida cpal).
- `ultron-core` pasa a ser una máquina de estados: Reposo → Escuchando → Pensando → Hablando → Conversación → Reposo.
- En reposo solo están cargados rustpotter y el micro; Whisper y TTS se cargan al detectar el wake word y se descargan tras N min sin uso.
- Fase 2 no tiene cerebro todavía: la respuesta es un eco o una frase fija (el router llega en la Fase 3).

## Pasos
1. Crate `ultron-voz` + reproducción de audio con cpal (salida a los G522) y comando `ultron decir "texto"`.
2. Filtro robótico en Rust (modulador en anillo + comb/flanger + ligero bitcrush + pitch), con parámetros en un TOML. Comando `ultron robot entrada.wav`.
3. TTS local en español (según tu respuesta en P1), con generación por frases para empezar a hablar antes de terminar.
4. STT con whisper-rs + CUDA: VAD para cortar frases, ventana deslizante y texto parcial en consola. Comando `ultron transcribir`.
5. Bucle completo: wake word → escuchar → transcribir → responder (eco) → hablar.
6. Barge-in: VAD sobre el micro mientras habla; si detecta voz, corta la reproducción en <150 ms y vuelve a escuchar.
7. Modo conversación: sin repetir "Ultron" hasta X s de silencio o al decir "para"/"vale, gracias".
8. Medir latencia (fin de frase → primer audio, objetivo 1-2 s), VRAM y RAM en reposo; release sin warnings, README y commits.

## Dudas (tipo test)
P1. Motor TTS: A) Kokoro (más natural; ONNX, necesita espeak-ng) B) Piper (más ligero y rápido, voces es_ES) C) los dos, elegibles en config.
P2. Dónde corre el TTS: A) en Rust con `ort` (ONNX Runtime), sin Python B) servicio Python en `services/` por WebSocket.
P3. Modelo Whisper: A) large-v3-turbo q5 (~1 GB VRAM, mejor) B) small (más rápido, peor) C) medium q5.
P4. Silencio que cierra el modo conversación: A) 10 s B) 15 s C) configurable, 12 s por defecto.
P5. Palabras para salir: A) "para" B) "para" + "gracias, Ultron" C) lista configurable.
P6. Intensidad robótica: A) suave, tipo JARVIS B) media C) fuerte, tipo Ultron de la peli (de forma orientativa) D) ajustable con presets.
P7. Descargar modelos de la VRAM tras: A) 5 min B) 15 min C) nunca (siempre cargados tras el primer uso).
P8. VAD: A) Silero VAD (ONNX, más preciso) B) por energía/webrtc (sin modelo, más ligero).
P9. ¿Te parece bien que pida permiso para instalar CUDA Toolkit, CMake, LLVM y espeak-ng cuando lleguemos al paso? A) sí B) prefiero instalarlo yo ahora.
