# Cancelación de eco

El micro de los cascos oye lo que sale por ellos, y Mikoshi se interrumpía a sí mismo. La cancelación de eco (AEC) le resta al micro lo que está sonando.

## Elección: AEC3 de WebRTC, con el crate `sonora`
Es la que usan Chrome y Meet, reescrita en Rust. No hay que instalar nada: ni C++, ni DLL.

## Comparación
Seis casos sin conexión, con la voz de Mikoshi y la de Johnny pasadas por una habitación simulada y tu voz (tus muestras del wake word) encima. "Deriva" son relojes distintos en micro y altavoz, lo normal entre dos aparatos USB.

- **AEC3 (`sonora`)** ← elegida. Quita 29-30 dB con cascos y 21-45 con altavoces, también con deriva. ~40 µs por cada 10 ms de audio.
- **AEC3 (`aec3`, otro port).** Casi igual: 21-29 dB, 57 µs. Su API va por grafos y su autor avisa de que cambiará.
- **AEC3 (`webrtc-audio-processing`, el original en C++).** No la he medido: en Windows necesita Meson y pkg-config, que no tienes.
- **DSP de voz de Windows (Voice Capture DSP).** 33-38 dB con cascos y 20-32 con altavoces, 19 µs. Con deriva se queda en 1 dB. Probado en modo filtro, dándole yo el audio; en su otro modo abre él los dispositivos, solo saca 16 kHz y no se puede probar con audio simulado.
- **Captura en modo Communications.** No la he medido: solo actúa con dispositivos reales sonando, y depende de lo que traiga el controlador de cada micro.
- **SpeexDSP (`aec-rs`).** 5-13 dB, 14 con su filtro extra. Unos 100 µs. Necesita CMake y LLVM para compilar.

## Cómo está montado
- Solo vive en el proceso de conversación. El residente no carga nada.
- La salida de audio guarda copia de lo que suena, con su hora. El micro llega con la suya, puesta al capturar. Con las dos se casan; si se separan más de 30 ms, se realinea.
- Son dos AEC3 a la vez. Una desconfía hasta conocer la habitación, y sin eco que aprender (cascos y SoloCast) taparía tu voz. La otra no la tapa, pero al principio se le escapa el eco. Se usa la primera hasta que las dos coinciden durante 3 s de voz.
- **Guardia.** Mientras suena su voz, para interrumpirle hacen falta casi 300 ms de voz dentro de 400, y por encima de -45 dB. Durante los primeros 1,5 s, además, el cancelador tiene que haber dejado al menos la mitad de la energía del micro: los relojes del micro y de la salida se separan y, al arrancar una frase, se escapa un poco de eco.
- **Su propia voz.** Si lo transcrito coincide en un 70 % con lo que estaba diciendo, se descarta. Solo si empezó mientras sonaba, y nunca si es una palabra de salida.
- **`interrupcion = "nombre"`** en `config/mikoshi.toml`: mientras habla solo se calla si oye el wake word del personaje activo.

## Resultado con la conversación entera
Micro simulado, `--eco cascos` y `--eco altavoces`, con los dos personajes. Sin juego abierto, salvo donde se dice.

- **Autointerrupciones en una conversación de 42 s sin que nadie le corte.** Antes (con un juego abierto): 4 por conversación con cascos y 9 con altavoces, con las mismas frases inventadas que veías ("¿Quieres?"). Ahora: 0 en las 4, con juego y sin él.
- **Interrumpirle hablando, dos tandas.** Cascos: 4 de 4, entre 0,5 y 0,75 s. Altavoces: Johnny 2 de 2, a los 1,3-1,4 s; Mikoshi 0 de 2: te oyó, pero sin callarse antes.
- **`interrupcion = "nombre"`, con los 8 wake words.** Cascos: 2 de 2, a los 0,6 y 1,5 s. Altavoces: mal. Johnny tardó 5 s y Mikoshi se cortó solo una vez antes de que nadie hablara.

## Con el cerebro conectado
Las respuestas largas dieron autocortes que antes no salían. La causa: 0,1 ms de deriva por segundo entre los dos relojes. De ahí la regla de los primeros 1,5 s.

- **Banco sin conexión**, 36 conversaciones de 100 s con deriva, los dos personajes. Sin la regla, 20 autocortes en 313 frases. Con ella, 3: 1 en 208 con cascos y 2 en 105 con altavoces.
- **Interrupciones en ese banco.** Cascos: 97 de 98. Altavoces: 56 de 60. Mediana de unos 0,35 s desde que empiezas a hablar.
- **Conversación entera**, 6 con cascos: 24 de 24 preguntas oídas, 15 interrupciones entre 0,29 y 1,38 s, y 1 autocorte.
- Si lo que se cuela hace que Whisper repita su pista ("Oye, Night City."), se descarta.

## Límites
- No está probado con tu micro ni tus cascos: todo es audio simulado y en silencio.
- Con altavoces y el eco más fuerte que tu voz, la primera palabra de una respuesta aún puede colarse: pasó en 1 de 12 conversaciones, con el PC cargado por un juego.
- Con altavoces a ese volumen, interrumpirle suele costar entre 1 y 2,5 s en vez de 0,4, y alguna vez no se entera.
- El modo "nombre" con altavoces no es fiable. Con cascos, sí.
- En modo "nombre", si su propia respuesta contiene su nombre, puede callarse solo.

## Repetir la prueba
```powershell
.\target\release\mikoshi escuchar -d --simular clip.wav --eco cascos      # o altavoces
```
No abre la salida de audio. Con `cancelar_eco = false` en `config/mikoshi.toml` se oye el fallo original en los mensajes ("— interrumpido").
