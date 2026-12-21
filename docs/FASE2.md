# Plan Fase 2 — Conversación en tiempo real (aprobado el 21-12-2026)

## Requisitos
- Rust 1.100.1 y VS 2022 Build Tools ya instalados; Fases 0-1 compilan en `--release` sin warnings.
- Para la Fase 2 faltan además: CUDA Toolkit (nvcc) y LLVM/clang (whisper-rs los necesita para compilar con CUDA). CMake ya viene con las Build Tools. Tienes driver 621.01 + RTX 3060, Python 3.11 y Ollama.

## Arquitectura propuesta
- Nuevo crate `mikoshi-voz`: STT (whisper-rs), TTS, filtro robótico y reproducción (salida cpal).
- `mikoshi-core` pasa a ser una máquina de estados: Reposo → Escuchando → Pensando → Hablando → Conversación → Reposo.
- En reposo solo están cargados rustpotter y el micro; Whisper y TTS se cargan al detectar el wake word y se descargan tras 15 min sin uso.
- Fase 2 no tiene cerebro todavía: la respuesta es un eco o una frase fija (el router llega en la Fase 3).

## Pasos
1. Crate `mikoshi-voz` + reproducción de audio con cpal (salida a los G522) y comando `mikoshi decir "texto"`. ✅
   - La voz es-ES de Windows queda como reserva si falta Piper; ambas implementan el trait `Tts`.
2. Filtro robótico en Rust (modulador en anillo + comb/flanger + ligero bitcrush + pitch), con presets ajustables en un TOML. Comando `mikoshi robot entrada.wav`. ✅
3. TTS local en español con Piper (voz es_ES) en Rust mediante `ort`, con generación por frases para empezar a hablar antes de terminar. ✅
   - Medido: el modelo carga en ~1,4 s (una vez) y cada frase corta sale en ~110 ms.
4. STT con whisper-rs + CUDA (large-v3-turbo q5): Silero VAD para cortar frases, ventana deslizante y texto parcial en consola. Comando `mikoshi transcribir`. ✅
   - Medido en la RTX 3060: Whisper carga en ~0,6 s y transcribe 5,7 s de voz en ~350 ms.
5. Bucle completo: wake word → escuchar → transcribir → responder (eco) → hablar. ✅
   - Dos procesos: el residente solo oye el wake word; el de conversación carga las almas y muere al dormirse. CUDA y ONNX Runtime no devuelven la memoria de otra forma (se quedaban 448 MB).
6. Barge-in: VAD sobre el micro mientras habla; si detecta voz, corta la reproducción en <150 ms y vuelve a escuchar. ✅ (78-113 ms en simulación)
   - **Condición:** asume cascos (G522, o SoloCast como micro con el audio en los cascos). Con altavoces, el micro oiría a Mikoshi y se interrumpiría solo: haría falta cancelación de eco (AEC), que queda fuera de la Fase 2.
7. Modo conversación: sin repetir "Mikoshi" hasta 12 s de silencio (configurable) o al decir una palabra de salida (lista configurable). ✅
8. Medir latencia (fin de frase → primer audio, objetivo 1-2 s), VRAM y RAM en reposo; release sin warnings, README y commits. ✅ Números en `docs/NOCHE.md`; falta repetirlos con el micro y la voz reales.

## Decisiones (21-12-2026)
- **P1 · Motor TTS:** B) Piper, con voces es_ES.
- **P2 · Dónde corre el TTS:** A) en Rust con `ort` (ONNX Runtime), sin Python.
- **P3 · Modelo Whisper:** A) large-v3-turbo q5 (~1 GB de VRAM).
- **P4 · Silencio que cierra la conversación:** C) configurable, 12 s por defecto.
- **P5 · Palabras para salir:** C) lista configurable.
- **P6 · Intensidad robótica:** D) ajustable con presets.
- **P7 · Descarga de la VRAM:** B) tras 15 min sin uso.
- **P8 · VAD:** A) Silero VAD (ONNX).
- **P9 · Instalaciones:** A) pedir permiso al llegar al paso, antes de instalar cualquier programa (CUDA Toolkit, CMake, LLVM, espeak-ng) o descargar cualquier modelo.
