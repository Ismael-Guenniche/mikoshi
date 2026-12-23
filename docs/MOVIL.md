# Mikoshi en el móvil

Un Android (Oppo Find X5 Lite) será el terminal de escritorio de Mikoshi. La IA sigue en este PC y el móvil se conecta por Tailscale.

**Estado:** hecha la fase 0, el servidor. Falta probarla desde el móvil.

## Fases
0. Servidor en el PC, con el protocolo de abajo y una página de prueba.
1. Más adelante, un launcher en Java en `android/`: estética azul y rojo con glitch, botón para hablar, voz en el móvil y cara VRM.

## El servidor

```powershell
.\target\release\mikoshi servidor
```

- **Dónde escucha:** en `127.0.0.1` y en la IP de Tailscale (`100.64.0.0/10`), puerto 7780. Nunca en `0.0.0.0`: el código se niega a abrir cualquier otra dirección. Tampoco atiende a quien no venga de ahí.
- **Sin Tailscale**, avisa, atiende solo en este PC y lo busca cada 15 s. Con `mikoshi servidor --local` ni lo busca: es para pruebas.
- **Token:** se crea la primera vez en `%LOCALAPPDATA%\Mikoshi\token-movil.txt`, fuera del repositorio. Son 128 bits aleatorios. No sale por la consola. Para cambiarlo, borra el archivo y reinicia el servidor.
- **Cifrado:** lo pone Tailscale. El WebSocket va sin TLS (`ws://`), así que un launcher tendrá que permitir tráfico sin cifrar hacia esa IP en su `network_security_config`.
- **Consola:** dice quién se conecta y cuándo se usa Claude. No escribe las preguntas, las respuestas ni el token.
- El puerto se cambia en `[servidor]`, en `config/mikoshi.toml`.

### Claude
- Antes de cada pregunta a Claude se pide permiso. Solo vale `"concedido": true`, para esa pregunta y una vez. Callarse, desconectarse, cancelar o preguntar otra cosa es un no.
- Es el mismo Claude que el de `mikoshi preguntar`: `Read`, `Glob`, `Grep` y `WebSearch`, y solo lee `carpeta_claude`. Nada de lo que mande el móvil cambia sus permisos, su modelo ni su carpeta.
- Al cancelar o desconectarse, muere su proceso.

## Protocolo, versión 1

WebSocket en `ws://<ip>:7780/ws`. Cada mensaje es un JSON en una trama de texto, con su `tipo`.

Una conexión es una conversación: recuerda lo hablado hasta que se cierra, y al reconectar se empieza de cero. Hay una sola pregunta en marcha por conexión; una nueva cancela la anterior.

### Del móvil al servidor

| `tipo` | Campos | Qué hace |
|---|---|---|
| `hola` | `version`, `token`, `personaje` (opcional) | Tiene que ser el primero y llegar en 10 s |
| `pregunta` | `id`, `texto` (hasta 4000 letras) | Pregunta algo. `id` es un entero positivo, distinto en cada pregunta |
| `permiso` | `id`, `concedido` (`true` o `false`) | Contesta a `confirmar` |
| `cancelar` | `id` | Para esa respuesta. Si ya había acabado, no pasa nada |

### Del servidor al móvil

| `tipo` | Campos | Qué significa |
|---|---|---|
| `bienvenida` | `version`, `personaje`, `personajes`, `capacidades` | Token aceptado. `capacidades` es lo que sabe hacer el servidor: hoy, `["texto"]` |
| `estado` | `estado`, `id` (si es de una pregunta) | Qué está haciendo |
| `frase` | `id`, `texto` | Una frase, en cuanto está. Sin markdown: es para decirla en voz alta |
| `confirmar` | `id`, `texto`, `pregunta` | Pide permiso para gastar cuota. `pregunta` es lo que se le mandaría a Claude |
| `texto` | `id`, `texto` | La respuesta completa de Claude, para leerla. Lleva markdown |
| `error` | `codigo`, `mensaje`, `id` (si es de una pregunta) | `mensaje` es para la persona; `codigo`, para el programa |
| `fin` | `id`, `motivo` | Cada pregunta acaba con uno, y solo uno. Después no llega nada más con ese `id` |

- **`estado`:** `listo` y `sin_ollama`, al conectar. `cargando` (Ollama está cargando el modelo: de unos segundos a un par de minutos), `pensando` y `claude`, durante una pregunta.
- **`motivo`:** `completa`, `cancelada`, `sin_permiso` o `error`.
- **`codigo`:** `token`, `version` y `personaje` cierran la conexión, igual que un primer mensaje que no sea `hola`. Los demás no: `mensaje` (no se entiende o no toca), `tipo_desconocido`, `no_admitido` (trama binaria), `sin_permiso_pendiente`, `sin_ollama`, `ollama` y `claude`.

### Ejemplo

```
→ {"tipo":"hola","version":1,"token":"…"}
← {"tipo":"bienvenida","version":1,"personaje":"Mikoshi","personajes":["Mikoshi","Johnny"],"capacidades":["texto"]}
← {"tipo":"estado","estado":"listo"}
→ {"tipo":"pregunta","id":1,"texto":"¿Qué tiempo hará mañana en Madrid?"}
← {"tipo":"estado","id":1,"estado":"cargando"}
← {"tipo":"estado","id":1,"estado":"pensando"}
← {"tipo":"confirmar","id":1,"texto":"Esto es para Claude y gasta cuota de tu suscripción. ¿Se lo pregunto?","pregunta":"¿Qué tiempo hará mañana en Madrid?"}
→ {"tipo":"permiso","id":1,"concedido":true}
← {"tipo":"estado","id":1,"estado":"claude"}
← {"tipo":"frase","id":1,"texto":"Lluvia por la tarde. Doce grados."}
← {"tipo":"texto","id":1,"texto":"## Madrid\n- …"}
← {"tipo":"fin","id":1,"motivo":"completa"}
```

### Conexión
- El servidor manda un ping cada 20 s y, tras 60 s sin señales, da al móvil por perdido. Los navegadores y las librerías de WebSocket contestan solos.
- Un mensaje del móvil no puede pasar de 64 KB. Hay sitio para 16 conexiones a la vez.

### Cómo crecerá
- **Añadir** mensajes, campos, estados o códigos no cambia la versión. El cliente ignora los que no conozca; el servidor contesta `tipo_desconocido` y sigue. Solo sube la versión si un cliente anterior dejaría de entenderse.
- **Audio:** las tramas binarias están reservadas para él. Hoy se rechazan con `no_admitido`. Cuando exista, saldrá en `capacidades`, y un mensaje de texto con el formato anunciará las tramas que lleguen detrás.
- **Estado:** la cara del launcher puede moverse con `estado`, `frase` y `fin`. Si hace falta más detalle, se añaden valores a `estado`.

## Página de prueba
La sirve el propio servidor en `http://<ip>:7780/`. Pide el token una vez y lo guarda en ese navegador. No carga nada de internet.

## Límites conocidos
- Si se corta la conexión, por ejemplo al apagar la pantalla, se pierden la conversación y la respuesta a medias. Si estaba Claude, la cuota ya está gastada.
- Al cancelar, el móvil recibe el `fin` al momento, pero el modelo local acaba la frase que tenía a medias.
- Todas las conexiones comparten Ollama: dos preguntas a la vez se hacen cola.
