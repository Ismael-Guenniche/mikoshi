# Noche del 21-12-2026

La Fase 2 está completa en código. Todo probado con **voz sintética y audio simulado**: falta probarlo con tu voz y tu micro.

## Antes de nada: el ruido
Mandé las pruebas a "CABLE Input" creyendo que no se oía, y sí se oía. Fallo mío.
Desde tu mensaje no se ha abierto ninguna salida de audio: todo se hizo con el modo mudo nuevo (`MIKOSHI_MUDO=1`).

## Qué funciona
- **Voz:** preset `mikoshi` (vocoder), por defecto. Muestras en `pruebas/`.
- **Personalidad:** frases frías al azar en `config/mikoshi.toml`.
- **`mikoshi transcribir`:** Whisper en la gráfica, con WAV o con el micro en directo (texto provisional mientras hablas).
- **`mikoshi escuchar`:** wake word → escuchar → transcribir → responder "Recibido. ..." → hablar.
- **Interrupción:** si hablas mientras habla, se calla y te escucha.
- **Conversación:** se cierra a los 12 s de silencio o con una palabra de salida ("para", "gracias", "eso es todo"...). "¿Para qué sirve?" no la cierra.
- 27 pruebas automáticas; `--release` sin warnings.

## Números
Reposo medido con un WAV en silencio, no con tu micro.

- **Reposo:** 14,7 MB de RAM, 0,3 % de un núcleo (0,03 % del total). Objetivo: < 30 MB y < 1 %. Se mantiene también después de conversar.
- **Latencia (fin de frase → voz):** media 1,04 s; de 0,93 a 1,09 s en 7 frases. Objetivo: 1-2 s. No incluye el búfer de la tarjeta de sonido ni el retardo de los cascos inalámbricos.
- **Interrupción:** 78-113 ms en 5 casos. Objetivo: < 150 ms.
- **Conversando:** ~0,9 GB de VRAM y ~580 MB de RAM (2 GB reservados). Al dormirse se devuelve todo.
- **Despertar:** el saludo suena al momento (está en caché). Whisper tarda ~1,1 s y Piper ~1,6 s en cargar, mientras tú hablas.
- **Whisper:** ~200-400 ms por frase.

## La voz "rara"
- La fonemización era correcta: 0 diferencias con la API de espeak-ng que usa Piper, en 12 frases con diptongos.
- Sí había dos fallos: "Mikoshi" se decía "mikosi" (`[pronunciacion]` lo arregla) y el cambio de frecuencia metía un siseo metálico (ahora usa un filtro sinc).
- El resto es la propia voz davefx: el vocoder la tapa.
- He medido que se entiende, pero no la he oído: eso lo juzgas tú.

## Qué decidí yo
- **CUDA no está instalado en Windows.** El UAC se canceló y no lo volví a lanzar. Como ya habías autorizado CUDA y el instalador estaba descargado, extraje en `.herramientas/` (1 GB, fuera de git) lo necesario para compilar, sin permisos de administrador. LLVM sí se instaló. Si no te convence, borra `.herramientas/` y usa `cargo build --release --no-default-features` (Whisper por CPU).
- **Dos procesos:** el residente solo oye; el de conversación muere al dormirse. Sin esto, el reposo se quedaba en 448 MB después de la primera charla.
- **Whisper compila solo para la RTX 3060** (`CMAKE_CUDA_ARCHITECTURES` en `.cargo/config.toml`). Con otra gráfica hay que cambiarlo.
- `decir` usa el filtro robótico siempre; `-r no` lo quita.
- Fin de frase: 600 ms de silencio.
- Puse `core.safecrlf=false` en este repo, para callar avisos de saltos de línea.
- Probé `qwen3.5:4b` en Ollama para el plan de la Fase 3. No descargué nada.

## Qué falta
- **Tu wake word.** El temporal (`modelos/mikoshi-temp.rpw`) está hecho con la voz de Piper: seguramente no te reconozca a ti. Detecta "Mikoshi" suelto, pero no dentro de una frase ("oye, Mikoshi").
- **RAM y CPU con tu micro**, cuando tengas tu modelo.
- **Interrupción con cascos reales:** respirar fuerte, toser o el teclado podrían cortarle.
- **Fase 3:** `docs/FASE3.md` tiene 8 dudas. Ojo: Gemini CLI gratis ya no existe.

## Qué tienes que probar
1. Elige voz: escucha `pruebas/suave.wav`, `media.wav`, `fuerte.wav` y `mikoshi.wav` (`no.wav` es sin filtro). Se cambia en `por_defecto`, en `config/robot.toml`.
2. Prueba el oído sin wake word: `.\target\release\mikoshi transcribir`
3. Graba y entrena:
   ```powershell
   .\target\release\mikoshi grabar -n 10
   .\target\release\mikoshi entrenar
   ```
4. Habla con él: `.\target\release\mikoshi escuchar -d`. Interrúmpele a mitad de frase y despídete con "gracias".
5. Avísame y mido RAM y CPU con tu micro.
6. Contesta a las dudas de `docs/FASE3.md`.
