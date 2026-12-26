<div align="center">

<img src="docs/portada.png" alt="Relevo: Claude Code trabaja, Relevo lo comprueba" width="100%">

<br>

**Retoma, encola y verifica tus sesiones de Claude Code desde el celular, estés donde estés.**

[![Rust](https://img.shields.io/badge/hecho%20en-Rust-CE422B?logo=rust&logoColor=white)](#estructura)
[![Tamaño](https://img.shields.io/badge/ejecutable-3%20MB%2C%20sin%20runtime-38E1FF)](#instalación)
[![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-2E6BFF?logo=windows&logoColor=white)](#requisitos)
[![Android](https://img.shields.io/badge/Android-APK-3DDC97?logo=android&logoColor=white)](#app-android)
[![Licencia MIT](https://img.shields.io/badge/licencia-MIT-8FA6C4)](LICENSE)

[Qué hace](#qué-hace) · [Verificación](#verificación-automática) · [Piloto](#piloto-automático) · [Instalación](#instalación) · [Seguridad](#seguridad-y-privacidad) · [Cambios](CHANGELOG.md)

</div>

---

## Qué hace

Claude Code tiene **Remote Control**: una sesión que corre en tu PC se sigue desde la app de Claude en el
celular. Pero hay que **iniciarla en la PC**, y nadie comprueba que lo que Claude da por «terminado»
funcione de verdad. **Relevo** cubre las dos cosas:

- **Desde el celular** ves tus cuentas, su consumo y todas tus conversaciones; abres cualquiera en la PC
  con Remote Control, o creas un chat nuevo con carpeta, rama, cuenta y modelo.
- **Encolas tareas** y Relevo las ejecuta una tras otra, cada una en su rama, solo cuando la cuenta tiene margen.
- **Al terminar cada tarea ejecuta las pruebas reales del proyecto.** Si fallan, le devuelve los errores a
  Claude en la misma sesión; si siguen fallando, la deja para tu revisión con los errores concretos.
- **No decide por ti.** Si Claude pregunta algo que te toca decidir, Relevo se detiene y te avisa.

<table>
<tr>
<td width="33%" align="center"><img src="docs/demo-verificacion.gif" alt="Una tarea pasa de en ejecución a verificada" width="100%"><br><sub><b>Prueba, corrige y verifica</b></sub></td>
<td width="33%" align="center"><img src="docs/movil-decision.png" alt="Tarea que espera tu decisión" width="100%"><br><sub><b>Espera tu decisión</b></sub></td>
<td width="33%" align="center"><img src="docs/movil-cuentas.png" alt="Cuentas con consumo y ritmo" width="100%"><br><sub><b>Consumo y ritmo</b></sub></td>
</tr>
</table>

## Funciones

| | |
|---|---|
| **Consumo en vivo** | Uso de 5 horas y semanal de cada cuenta, con hora de reinicio. Ícono de bandeja con anillo de progreso. |
| **Avisos** | Notificación al llegar a un umbral (85 % por defecto) y al alcanzar el límite. |
| **Varias cuentas** | Lee las cuentas de [Orca](https://github.com/stablyai/orca) y cambia la cuenta en uso con un clic, desde la PC o el celular. |
| **Todas tus conversaciones** | Lista las conversaciones interactivas de `~/.claude` y de los perfiles de Orca con el mismo nombre que `claude --resume`, tu último mensaje, la carpeta y la cuenta que las creó. Búscalas por cualquier dato o ábrelas en una terminal normal de la PC. |
| **Retomar con Remote Control** | Abre la conversación en una consola visible de la PC y obtiene el enlace de Remote Control. |
| **Entre cuentas** | Si la conversación es de otra cuenta, confirma el aviso oficial de Claude Code «Copy to … and continue» (solo si lo autorizas). |
| **Proyectos** | Tus repos git de Documentos y tus repos de GitHub, vinculados: rama, cambios sin guardar, commits sin subir o nuevos en GitHub. **Actualizar** trae lo nuevo solo si es seguro; **Clonar** descarga en Documentos un repo que aún no tienes; **Nuevo chat** abre Claude en ese proyecto. Puedes ocultar los que no quieras ver. |
| **Nuevo chat** | Crea un chat desde el celular: carpeta (o una nueva con git), rama en un worktree aparte, cuenta, modelo y primer mensaje. |
| **Piloto automático** | Lleva la sesión hasta el final sin ti: le pide continuar cuando se detiene, responde lo trivial y **se detiene a esperarte** cuando hay una decisión tuya. Si la cuenta llega al límite, espera su reinicio y retoma. |
| **Cola de tareas** | Pon varias tareas en cola por cuenta: se ejecutan una tras otra, cada una en su propia rama, solo cuando hay margen de uso. |
| **Ritmo de consumo** | Pronostica si llegarás al límite semanal antes del reinicio y cuánto puedes gastar por día. |
| **Verificación automática** | Al terminar una tarea ejecuta las pruebas reales del proyecto; si fallan, le devuelve los errores a Claude en la misma sesión, con un tope de intentos. |
| **Fuera de casa** | El celular se conecta por **Tailscale**: cifrado, sin abrir puertos en el router, desde cualquier red. |
| **Siempre lista** | Arranca con Windows y evita que la PC se suspenda mientras el acceso del celular está activo. |
| **Modo demo** | `Relevo.exe --demo` oculta correos, títulos, nombre del equipo e IP para hacer capturas públicas. |

## Cómo funciona

```mermaid
flowchart TB
    Phone["📱 Celular<br/>app Relevo"] -- "Tailscale · clave" --> B
    subgraph PC["Tu PC con Windows"]
        B["Relevo.exe<br/>bandeja · panel · servidor"]
        B -- "abre y vigila" --> K["Claude Code<br/>--remote-control"]
        B -- "al terminar" --> V["Pruebas del proyecto<br/>npm · cargo · pytest…"]
        V -. "si fallan, los errores" .-> K
        K -- "statusLine" --> M["Relevo.Medidor.exe"] -- "consumo" --> B
    end
    K -- "Remote Control" --> Claude["App de Claude"]
```

- **Medidor de consumo.** Claude Code envía a su `statusLine` un JSON con `rate_limits` (uso de 5 h y
  semanal). El medidor guarda una copia por cuenta y reenvía exactamente lo mismo al `statusLine` que ya
  tenías, así que nada deja de funcionar. Al conectarlo se guarda una copia de seguridad de `settings.json`,
  y «Desconectar medidor» deja todo como estaba.
- **Conversaciones.** Cada archivo `.jsonl` empieza con un registro `session-owner` que indica la cuenta
  que lo creó. Se descartan las sesiones de scripts (`sdk-*`).
- **Lanzador.** Abre la conversación en una consola visible y lee su texto (`AttachConsole` +
  `ReadConsoleOutputCharacter`) para detectar el enlace `claude.ai/code/session_…` y los avisos de
  Claude Code. Solo escribe en la consola si tú lo autorizaste en esa petición.
- **Servidor para el celular.** axum escucha **solo** en `127.0.0.1` y en la IP de Tailscale. Cada
  petición a `/api` exige la clave de emparejamiento (comparación en tiempo constante, bloqueo tras 8
  intentos fallidos). La carpeta y el ID que se abren salen del disco, nunca del celular.

## Retomar desde el celular

<p align="center">
<img src="docs/movil-conversaciones.png" width="31%" alt="Todas tus conversaciones">
<img src="docs/movil-retomar.png" width="31%" alt="Retomar una conversación en la PC con la cuenta que elijas">
<img src="docs/movil-proyectos.png" width="31%" alt="Proyectos de la PC y de GitHub">
</p>

Tocas una conversación, eliges con qué cuenta seguir y pulsas **Iniciar en la PC**. La PC abre
`claude --resume <sesión> --remote-control`, responde sola los avisos que autorizaste y te devuelve el
enlace para seguir en la app de Claude.

## Un proyecto de inicio a fin, desde el celular

**+ Nuevo** abre un chat de Claude Code en tu PC sin tocarla:

1. **Carpeta**: una de tus conversaciones o una nueva en Documentos (con `git init` si quieres).
2. **Rama**: opcional; Relevo crea un `git worktree` en `<repo>.worktrees/<rama>`, así tu carpeta de trabajo no cambia.
3. **Cuenta** y **modelo** (Fable, Opus, Sonnet, Haiku o el predeterminado).
4. **Primer mensaje** y, si quieres, **piloto automático** hasta terminar.

Relevo abre Claude Code con Remote Control, escribe tu mensaje y te da el enlace para seguir en la app de Claude.

## Piloto automático

Al retomar una conversación desde el celular, activa **Piloto automático**. Relevo abre Claude Code con
el modo de permisos oficial `--permission-mode auto` y vigila la consola:

| Lo que ve en la consola | Lo que hace el piloto |
|---|---|
| Claude trabajando (`esc to interrupt`, compactando) | Espera. |
| Claude terminó su turno pero no el trabajo | Le pide continuar, hasta el máximo de esa sesión (12 si no lo cambias). Si responde lo mismo que la vez anterior, se detiene (no insiste). |
| Claude terminó su turno y espera sus tareas en segundo plano (`4 background tasks`), sin preguntar nada | **No escribe.** Claude retoma solo cuando terminan. Si pasa más de una hora, te avisa. |
| Claude ofrece algo extra («¿quieres que también…?») | Le responde que no hace falta y que termine lo pedido. |
| Claude pregunta si sigue con lo pedido, sin nada delicado | Le responde que sí. |
| **Una decisión tuya**: un menú de opciones, o una pregunta técnica, de costos, de borrar, publicar, producción, credenciales… | **No responde nada.** Marca la sesión «Espera tu decisión», te avisa y sigue cuando contestas. |
| Un permiso que el modo auto considera delicado | **No lo aprueba.** Te muestra las opciones para que decidas tú. |
| La cuenta llegó al límite | Espera a que **esa misma cuenta** se reinicie y retoma. |
| Claude responde `[[FIN]]` | Da el trabajo por terminado y te avisa. |

**Contesta desde Relevo.** La tarjeta muestra la pregunta de Claude con sus opciones como botones (o un
campo para escribir, con «Sí, adelante» y «No, déjalo así» a mano). Tu respuesta se escribe en la sesión
de la PC, sin abrir la app de Claude. Antes de enviarla, Relevo vuelve a leer la pantalla: si el menú
cambió, no elige nada y te pide actualizar.

Ante la duda, el piloto trata la pregunta como una decisión tuya. Solo actúa en las sesiones que Relevo
abrió con el piloto activado: no lee ni escribe en otras consolas o conversaciones.

Puedes pausarlo o reactivarlo en cualquier momento desde la tarjeta de la sesión en el celular.

**Cuántas veces puede pedir continuar** lo decides tú: con − y + (o escribiendo el número, hasta 999) al iniciar la
sesión y también en vivo, con el piloto activo o en pausa. La cuenta se conserva al pausar y reactivar; si se detuvo
por llegar al máximo, al subirlo sigue solo.

Si Relevo se cierra o se actualiza, al volver retoma las sesiones que siguen abiertas en la PC, con su piloto y su cuenta.

El piloto nunca cambia de cuenta por su cuenta.

## Cola de tareas y ritmo

Desde **Nuevo chat → Poner en cola**, cada tarea queda en la cola de su cuenta. Relevo empieza la siguiente
cuando la anterior terminó y la cuenta tiene margen (menos de 90 % en 5 horas y 97 % en la semana). Con
**Empezar después del próximo reinicio**, espera al reinicio de esa misma cuenta. Cada tarea trabaja en su
propia rama, en un worktree aparte, así que nunca toca tu rama actual.

En cada cuenta, la fila de **ritmo** proyecta el consumo semanal al reinicio y te dice cuánto puedes
gastar por día para no quedarte sin uso.

## Verificación automática

Cuando Claude da por terminada una tarea de la cola, Relevo no se fía de su palabra: ejecuta las pruebas
del proyecto en el worktree de la tarea.

| Estado | Significa |
|---|---|
| En ejecución | Claude está trabajando. |
| Ejecutando pruebas | Relevo corre las pruebas del proyecto. |
| Corrigiendo errores | Las pruebas fallaron: Relevo le envió los errores a Claude en la misma sesión. |
| Verificada | Todas las pruebas pasaron y hay cambios reales. |
| Requiere revisión | Siguen fallando tras el tope de correcciones, no hay pruebas, no hubo cambios o Claude espera una decisión tuya. |
| Fallida | La sesión se cerró o hubo un error al abrirla. |

<p align="center">
<img src="docs/movil-cola.png" width="31%" alt="Cola con sus estados">
<img src="docs/movil-verificacion.png" width="31%" alt="Detalle de cada comprobación">
<img src="docs/movil-nuevo.png" width="31%" alt="Nuevo chat o tarea en cola">
</p>

En la tarjeta de cada tarea ves qué comandos se ejecutaron, cuáles pasaron, cuáles fallaron, su salida,
los archivos cambiados y cada ronda. Los registros completos quedan en `%LOCALAPPDATA%\Relevo\verify\`.

**De dónde salen los comandos** (nunca se inventan), en este orden:

1. `.relevo.json` en la raíz del proyecto:
   ```json
   { "verify": ["npm test", { "name": "qa", "command": "node scripts/qa.js" }],
     "maxFixes": 2, "timeoutMinutes": 15 }
   ```
2. Las secciones de pruebas, compilación o lint de `AGENTS.md`, `CLAUDE.md`, `README.md`, `CONTRIBUTING.md`
   o `TESTING.md` (solo comandos reconocibles; nada de instalar, publicar ni encadenar comandos).
3. Los manifiestos: scripts `typecheck`/`lint`/`build`/`test` de `package.json` (con el gestor del lockfile),
   `cargo test`, `go build/vet/test`, `pytest`/`ruff`/`mypy`, `make test`, Gradle, Maven o `dotnet`.

**Protecciones:** las pruebas son de solo lectura para git (Relevo no hace commit, merge, push, deploy ni
publica nada); cada comando corre con tiempo límite dentro de un contenedor de procesos que se cierra al
terminar; las correcciones se envían solo si la cuenta tiene margen, con un tope (2 por defecto, máximo 5);
si una tarea ya pasó las pruebas no se gasta nada más en ella. **Verificar de nuevo** repite las pruebas a mano.

## Requisitos

- Windows 10 u 11 con [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) (viene con Windows 11 y Edge).
- Para compilar: [Rust](https://rustup.rs) estable. Sin Visual Studio sirve [llvm-mingw](https://github.com/mstorsjo/llvm-mingw)
  con el destino `x86_64-pc-windows-gnullvm` (define `$env:LLVM_MINGW`); `build.ps1` lo detecta solo.
- [Claude Code](https://code.claude.com) con un plan que incluya Remote Control (Pro, Max, Team o Enterprise).
- [Orca](https://github.com/stablyai/orca), si usas más de una cuenta (es de donde se leen las cuentas).
- [Tailscale](https://tailscale.com) en la PC y en el celular, con la misma cuenta, para usarlo fuera de casa.

## Instalación

**Sin compilar:** baja `Relevo-<versión>-windows-x64.zip` de la [última versión](https://github.com/zeuspyEC/relevo/releases/latest),
descomprímelo y abre `Relevo.exe`. La app Android está en la misma página (`.apk`), con `SHA256SUMS.txt` para comprobar las descargas.

**Desde el código:**

```powershell
git clone https://github.com/zeuspyEC/relevo.git
cd relevo
powershell -ExecutionPolicy Bypass -File build.ps1 -Test   # pruebas + compilación en modo release
.\dist\Relevo.exe
```

El resultado son dos ejecutables nativos, sin instalar ningún runtime: `Relevo.exe` (bandeja, panel y
servidor) y `Relevo.Medidor.exe` (medidor), más el cargador `WebView2Loader.dll` de Microsoft.

1. Haz clic en el ícono de la bandeja: se abre el panel. Al final, en **Esta PC**, pulsa **Conectar** en
   el medidor de consumo.
2. Activa **Iniciar con Windows**.
3. Activa **Acceso desde el celular** y pulsa **Mostrar QR**.
4. En el celular (con Tailscale conectado), escanea el QR con la cámara y toca **Instalar** para bajar
   la app Android desde tu propia PC. Ábrela, pulsa **Escanear QR de la PC** y listo: queda emparejada.

### App Android

La APK es una envoltura nativa mínima (`android/`): escáner de QR de Google Play services, pantalla
completa, aviso «No llego a tu PC» con acceso directo a Tailscale, y los enlaces de Remote Control se
abren en la app de Claude. La interfaz la sirve tu PC, así que se actualiza sola con la app de escritorio.

```powershell
cd android
gradle assembleRelease      # JDK 17 + Android SDK 34
cd ..
.\build.ps1                 # copia la APK a dist\relevo.apk y la PC la ofrece en /relevo.apk
```

### Fuera de casa

El celular llega a la PC por **Tailscale** (WireGuard), con datos móviles o cualquier Wi‑Fi, sin abrir
puertos. Solo hace falta que la PC esté encendida con sesión iniciada (Relevo arranca con Windows y
evita la suspensión) y que Tailscale esté activo en ambos.

La primera vez, Windows puede pedir permiso de firewall para que el celular llegue a la PC por Tailscale.

## Seguridad y privacidad

- Nada sale de tus dispositivos: no hay servidores de terceros. El celular habla directamente con tu PC
  por la red privada de Tailscale.
- La clave de emparejamiento se guarda en `%LOCALAPPDATA%\Relevo\settings.json`. **Nueva clave**
  invalida al instante todos los celulares emparejados.
- La app no lee ni guarda credenciales de Claude. Usa el binario oficial de Claude Code y su inicio de
  sesión, sin modificarlos.
- Registro de actividad en `%LOCALAPPDATA%\Relevo\bandeja.log`.
- **Proyectos** usa `git` en solo lectura (`status`, `log`, `fetch`) y, para GitHub, tu sesión de
  [GitHub CLI](https://cli.github.com) (`gh auth login`), que nunca sale de la PC. **Actualizar** es
  `git pull --ff-only` y se niega si tienes cambios sin guardar o commits sin subir; **Clonar** solo
  acepta repos de tu propia lista de GitHub.

## Lo que hace y lo que no

- **No cambia de cuenta por sí sola** cuando llegas al límite: te avisa y tú decides, desde la PC o
  desde el celular. Revisa las [condiciones de uso de Anthropic](https://www.anthropic.com/legal/consumer-terms)
  y su [política de uso](https://www.anthropic.com/legal/aup) para tu caso.
- Retomar con otra cuenta usa la función oficial de Claude Code que **copia** la conversación; el
  original queda en su cuenta. Remote Control no muestra en el celular los mensajes anteriores a la
  copia, aunque Claude sí los tiene.
- La PC tiene que estar encendida y con sesión iniciada: la consola corre en tu escritorio.
- Relevo no abre dos veces una conversación que ya maneja, y si una conversación tuvo actividad en los
  últimos 2 minutos (alguien puede estar usándola) solo la abre si lo confirmas.

## Estructura

Todo el lado de la PC está escrito en **Rust**: un solo proceso con la bandeja nativa de Win32, el
panel (WebView2 con [wry](https://github.com/tauri-apps/wry)) y el servidor HTTP
([axum](https://github.com/tokio-rs/axum) + tokio). La interfaz web es la misma para la PC y el celular.

```
src/
├─ main.rs         Arranque: una sola instancia, --show / --quiet / --demo
├─ tray.rs         Ícono de la bandeja, menú, avisos y panel (WebView2)
├─ icon.rs         Dibuja el ícono: anillo de consumo + logo, con suavizado
├─ server.rs       API para el celular y el panel (axum); clave, límites de intentos, cabeceras
├─ state.rs        Estado global, vigilancia cada 15 s, avisos de consumo
├─ launcher.rs     Abre y vigila la consola de Claude Code; worktrees de git
├─ pilot.rs        Piloto automático (y cuándo esperar tu decisión)
├─ projects.rs     Proyectos: repos de Documentos, estado frente a GitHub, clonar y actualizar
├─ queue.rs        Cola de tareas por cuenta, con su ciclo de verificación
├─ verify.rs       Detecta y ejecuta las pruebas del proyecto; arma el informe
├─ pace.rs         Pronóstico del ritmo de consumo
├─ console.rs      Lee y escribe en consolas de Windows (AttachConsole)
├─ chats.rs        Catálogo de conversaciones
├─ orca.rs         Cuentas de Orca (CLI)
├─ meter.rs        Conecta el medidor al statusLine de cada cuenta
├─ usage.rs · settings.rs · paths.rs · system.rs · util.rs · demo.rs
└─ bin/relevo-medidor.rs   Medidor que se engancha al statusLine
web/               Interfaz (HTML/CSS/JS sin dependencias), incluida en el ejecutable
android/           App Android (escáner QR + WebView)
```

## Licencia

[MIT](LICENSE) © zeuspyEC. Las fuentes de `web/fonts` (JetBrains Mono y Space Grotesk) son de sus autores, con licencia OFL; las
bibliotecas de Rust y Android conservan las suyas.

---

Proyecto independiente: **no está afiliado ni respaldado por Anthropic**. Claude y Claude Code son
marcas de Anthropic.
