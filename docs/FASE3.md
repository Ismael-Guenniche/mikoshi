# Plan Fase 3 — El router

**Estado:** hechos los pasos 1 a 4 y 6 a 8. El 5 (Antigravity), más adelante. Los pasos 6 a 8 están solo en la rama `cerebro-voz`, sin mezclar hasta que Ismael pruebe el eco con sus cascos.

## Decidido por Ismael
- P1 D: local y Claude; Antigravity, más adelante.
- P2 A: `qwen3.5:4b`.
- P3 A: una sola llamada, contesta o delega.
- P4 A: el modelo, cargado mientras dure la conversación (15 min).
- P5 C: el router decide, pero avisa antes de gastar cuota de Claude.
- P6 B: resumen por voz y texto completo en consola.
- P7 C: silencio de fin de frase configurable.
- P8 A: sin memoria entre conversaciones.

## Claude Code (paso 4)
- Va con la suscripción. Se le quitan las variables `ANTHROPIC_*`: con una clave de API en el entorno, cobraría por uso.
- Solo tiene `Read`, `Glob`, `Grep` y `WebSearch`, y solo lee `carpeta_claude`. Sin tus ajustes, plugins, hooks ni servidores MCP.
- La primera línea de su respuesta es el resumen hablado, con el tono del personaje. El resto va a la consola.
- Al pararlo muere el proceso y todo lo que haya abierto, también si Mikoshi se cierra de golpe.
- Llega la pregunta literal y lo hablado antes, no la versión del modelo local, que la deformaba.

## Por voz (pasos 6 a 8)
- Un hilo propio (`brain.rs`) piensa. La voz y el oído no esperan por él. Cada respuesta lleva un número: en cuanto cambia, se deja de generar y se mata a Claude.
- El modelo se carga al oír el wake word, a la vez que Whisper y Piper.
- Frase de espera a los 1,5 s de callarte. Con Claude, enseguida, y otra cada 15 s.
- Si sigues hablando antes de que conteste, junta las dos partes de la pregunta. Si era un ruido, contesta a lo que ya tenía.
- Con Claude en marcha y en silencio, un ruido no lo para: espera a saber si has dicho algo, porque repetir cuesta cuota.
- El permiso solo vale para la frase siguiente. Si hablas de otra cosa, la pregunta a Claude se olvida.
- Los avisos de fallo (Ollama o Claude) son frases fijas del personaje, guardadas en audio.

### Medido con audio simulado y eco de cascos
- De callarte a oír la respuesta, con una sola conversación: 1,2-2,4 s, mediana 1,9 s (8 respuestas). La frase de espera, a los 1,5 s.
- Con el modelo descargado de memoria, 8,9 s en cargarse. Si sueltas la pregunta de un tirón, lo notarás.
- VRAM: hasta 5,4 GB de más con todo cargado (Ollama, 3,1-3,8; el resto, Whisper).
- Con Claude falso: permiso sí, permiso no, pararlo a medias (muere el proceso), que falle, y Ollama apagado. Los cinco bien.

## Resultado del router
Batería de 40 preguntas (`crates/mikoshi-core/pruebas/router.toml`), dos vueltas por personaje: **39 y 40 de 40, los dos**. El prompt se ajustó con esas mismas preguntas, así que con otras saldrá algo peor.
- **Con 20 preguntas nuevas**, sin ajustar el prompt con ellas (`router_nuevas.toml`): 118 aciertos de 120 en tres vueltas por los dos personajes (98 %).
- Con el modelo cargado, la primera frase sale en 0,2-0,9 s. Cargarlo en frío tardó casi 2 min la primera vez.
- Ocupa 3,1 GB de VRAM.
- Si nombras a Claude, va a Claude sin preguntar al modelo. Si el modelo dice "pregúntale a Claude" sin usar la herramienta, también cuenta.
- La batería mide el reparto, no si la respuesta es cierta. Fallaba cuentas (15 % de 80 = "ocho"), y ahora las hace el código: herramientas `calcular` y `calcular_fecha`. Si el modelo cambia el número al decirlo, se dice la frase del código.

Mikoshi deja de repetir y empieza a pensar: un modelo local decide quién contesta y despierta a esa alma.

## ⚠️ Lo que ha cambiado: Gemini CLI ya no es gratis
- Desde el **18-06-2026**, Gemini CLI no admite "Login con Google" para cuentas personales, ni gratis ni AI Pro/Ultra ([Google](https://developers.google.com/gemini-code-assist/resources/faqs)).
- Su sustituto es **Antigravity CLI** (`agy`). Con cuenta gratis da una cuota semanal, sin cifra publicada ([planes](https://antigravity.google/docs/plans)).
- Tiene modo sin interfaz: `agy -p "..." --output-format json` ([docs](https://antigravity.google/docs/cli/headless)).
- Riesgo: hay informes de que `agy -p` se cuelga en Windows si no hay terminal ([issue 318](https://github.com/google-antigravity/antigravity-cli/issues/318)). Habría que probarlo antes que nada.
- `CLAUDE.md` y `docs/PLAN.md` ya están corregidos.

## Lo que ya tienes
- Ollama 0.40.22 con `qwen3.5:4b` (3,3 GB) y `qwen3.5:9b` (6,6 GB). Claude Code 2.1.353. Ni Gemini CLI ni Antigravity CLI.
- `claude -p` gasta de los límites de tu suscripción ([Anthropic](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan)).

## Prueba hecha esta noche
`qwen3.5:4b` como router, con tool calling y sin razonamiento: **6 de 6** frases bien repartidas, **~600 ms** cada una.
La primera tardó 45 s en cargar el modelo (y un intento anterior agotó 60 s). Ocupa ~3,8 GB de VRAM: con Whisper, unos 4,7 GB de los 12.
Es una muestra pequeña: el paso 2 la amplía.

## Arquitectura propuesta
- Crate nuevo `mikoshi-cerebro`, sin audio: recibe texto y devuelve frases según se generan.
- Trait `Alma`: `responder(conversación) -> flujo de texto`, con cancelación. Lo implementan `Ollama`, `ClaudeCode` y `Antigravity`.
- Sustituye a `respond()` en `crates/mikoshi-core/src/talk.rs`. Voz, interrupción y conversación no cambian.
- Vive en el proceso de conversación: al dormirse, se va todo.
- Interrumpir corta la voz **y** cancela a quien esté generando (mata el proceso hijo de la CLI).

## Pasos
1. Cliente de Ollama con streaming y corte por frases. Comando `mikoshi preguntar "texto"`, sin voz.
2. Router: tool calling con `elegir_alma`. Batería de ~40 frases reales con su destino correcto; objetivo ≥ 90 %.
3. Personalidad: la del personaje que haya despertado (`personalidad` en `config/personajes.toml`), en corto (1-2 frases habladas, sin markdown ni emojis) y memoria de la conversación.
4. Adaptador de Claude Code: `claude -p --output-format stream-json`, en una carpeta de trabajo fija y **sin permisos de escritura** hasta la Fase 4.
5. Adaptador de Antigravity (según P1). Primero, comprobar que no se cuelga en Windows.
6. Avisos de espera: si la respuesta tarda más de ~1,5 s, una frase fría ("Consultando a Claude.").
7. Respaldo: si un alma falla, no hay red o se acaba la cuota, contesta la local y lo dice.
8. Integrar con la voz y medir: latencia por alma, VRAM y aciertos del router.

## Latencia esperada
Hoy: ~1,04 s (600 ms de silencio de fin de frase + ~300 de Whisper + ~110 de Piper).
Local: +600 ms de router y +300-500 de primera frase ≈ **2 s**, justo en el límite del objetivo. Dos formas de bajarlo: que el router conteste él mismo si es fácil (P3) o recortar el silencio (P7).

## Dudas (tipo test), ya contestadas
P1. Alma de Google: A) Antigravity CLI con cuenta gratis (hay que instalarla) B) API de Gemini con clave gratuita (contradice tu regla de "nada de APIs", aunque no cobra) C) sin Google: solo local y Claude D) dejarlo para después y empezar con local y Claude (recomendada).
P2. Modelo local: A) `qwen3.5:4b` (recomendada) B) `qwen3.5:9b` (mejor, más lento y 6,6 GB) C) 4b de router y 9b para contestar.
P3. Router y respuesta local: A) en una sola llamada: o contesta o delega (más rápido, recomendada) B) dos llamadas separadas (más fácil de medir).
P4. Mantener el modelo local cargado: A) mientras dure el proceso de conversación, 15 min (recomendada) B) siempre (3,8 GB de VRAM fijos y sin esperas al despertar) C) solo durante la respuesta.
P5. Claude Code: A) solo si lo pides ("pregunta a Claude") B) el router decide C) el router decide, pero avisa antes de gastar cuota (recomendada).
P6. Respuestas largas de Claude: A) leerlas enteras B) resumen de 1-2 frases por voz y el texto completo en consola (recomendada) C) solo avisar de que ha terminado.
P7. Silencio de fin de frase: A) 600 ms, como ahora B) 450 ms (más rápido, corta más si dudas) C) configurable en el TOML (recomendada).
P8. Memoria entre conversaciones: A) ninguna, cada conversación empieza de cero (recomendada por ahora) B) la última conversación C) un resumen guardado en disco.
