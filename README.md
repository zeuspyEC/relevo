<div align="center">

# Relevo

**Retoma cualquiera de tus conversaciones de Claude Code desde el celular, estés donde estés.**
Una app de bandeja para Windows que vigila el consumo de tus cuentas, y una app Android que abre
la conversación que elijas en tu PC con **Remote Control** activado. Desde casa o desde otra ciudad.

![Portada](docs/portada.png)

![Rust](https://img.shields.io/badge/hecho%20en-Rust-CE422B?logo=rust)
![Tamaño](https://img.shields.io/badge/ejecutable-3%20MB%2C%20sin%20runtime-38E1FF)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?logo=windows)
![Tailscale](https://img.shields.io/badge/acceso%20remoto-Tailscale-242424?logo=tailscale)
![Licencia MIT](https://img.shields.io/badge/licencia-MIT-green)

</div>

---

## ¿Para qué sirve?

Claude Code tiene **Remote Control**: una sesión que corre en tu PC se puede seguir desde la app de Claude
en el celular. El problema es que hay que **iniciarla en la PC**. Si estás fuera de casa y quieres
continuar otro proyecto, o tu cuenta llegó al límite y quieres seguir con otra, necesitas estar frente al
teclado.

**Relevo** resuelve eso:

1. Desde el celular ves tus cuentas, su consumo y **todas tus conversaciones**.
2. Tocas una, eliges con qué cuenta seguir y pulsas **Iniciar en la PC**.
3. La PC abre `claude --resume <sesión> --remote-control`, responde sola los avisos que tú autorizaste
   y te devuelve el enlace. Pulsas **Abrir en Claude** y sigues trabajando.

<div align="center">
<img src="docs/demo-movil.gif" width="300" alt="Demo en el celular">
</div>

## Funciones

| | |
|---|---|
| **Consumo en vivo** | Uso de 5 horas y semanal de cada cuenta, con hora de reinicio. Ícono de bandeja con anillo de progreso. |
| **Avisos** | Notificación al llegar a un umbral (85 % por defecto) y al alcanzar el límite. |
| **Varias cuentas** | Lee las cuentas de [Orca](https://github.com/stablyai/orca) y cambia la cuenta en uso con un clic, desde la PC o el celular. |
| **Todas tus conversaciones** | Lista las conversaciones interactivas de `~/.claude/projects` con su título, carpeta y la cuenta que las creó. |
| **Retomar con Remote Control** | Abre la conversación en una consola visible de la PC y obtiene el enlace de Remote Control. |
| **Entre cuentas** | Si la conversación es de otra cuenta, confirma el aviso oficial de Claude Code «Copy to … and continue» (solo si lo autorizas). |
| **Nuevo chat** | Crea un chat desde el celular: carpeta (o una nueva con git), rama en un worktree aparte, cuenta, modelo y primer mensaje. |
| **Piloto automático** | Lleva la sesión hasta el final sin ti: elige la opción recomendada cuando Claude pregunta, le pide continuar cuando se detiene y, si la cuenta llega al límite, espera su reinicio y retoma. |
| **Fuera de casa** | El celular se conecta por **Tailscale**: cifrado, sin abrir puertos en el router, desde cualquier red. |
| **Siempre lista** | Arranca con Windows y evita que la PC se suspenda mientras el acceso del celular está activo. |
| **Modo demo** | `Relevo.exe --demo` oculta correos, títulos, nombre del equipo e IP para hacer capturas públicas. |

<div align="center">
<img src="docs/panel-escritorio.png" width="330" alt="Panel de la bandeja">
<img src="docs/movil-conversaciones.png" width="270" alt="Conversaciones en el celular">
<img src="docs/movil-retomar.png" width="270" alt="Retomar en el celular">
</div>

## Cómo funciona

```mermaid
flowchart LR
    subgraph PC["Tu PC (Windows)"]
        CC["Claude Code<br/>(cada cuenta)"] -- "statusLine (JSON con rate_limits)" --> M["Medidor<br/>Relevo.Medidor.exe"]
        M -- "reenvía igual" --> O["statusLine anterior<br/>(p. ej. el de Orca)"]
        M -- "usage/*.json" --> B["Bandeja<br/>Relevo.exe"]
        P["~/.claude/projects/*.jsonl"] --> B
        B -- "orca account list/select" --> OR["Orca CLI"]
        B -- "claude --resume … --remote-control" --> K["Consola con Claude Code"]
        B -. "lee la consola y responde<br/>solo los avisos autorizados" .-> K
    end
    Phone["Celular<br/>(app web)"] -- "HTTP + clave · Tailscale" --> B
    K -- "Remote Control" --> Claude["App de Claude<br/>en el celular"]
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
- **Servidor para el celular.** Kestrel escucha **solo** en `127.0.0.1` y en la IP de Tailscale. Cada
  petición a `/api` exige la clave de emparejamiento (comparación en tiempo constante, bloqueo tras 8
  intentos fallidos). La carpeta y el ID que se abren salen del disco, nunca del celular.

## Un proyecto de inicio a fin, desde el celular

**+ Nuevo** abre un chat de Claude Code en tu PC sin tocarla:

1. **Carpeta**: una de tus conversaciones o una nueva en Documentos (con `git init` si quieres).
2. **Rama**: opcional; Relevo crea un `git worktree` en `<repo>.worktrees/<rama>`, así tu carpeta de trabajo no cambia.
3. **Cuenta** y **modelo** (Fable, Opus, Sonnet, Haiku o el predeterminado).
4. **Primer mensaje** y, si quieres, **piloto automático** hasta terminar.

Relevo abre Claude Code con Remote Control, escribe tu mensaje y te da el enlace para seguir en la app de Claude.

<div align="center"><img src="docs/movil-nuevo.png" width="300" alt="Nuevo chat"></div>

## Piloto automático

Al retomar una conversación desde el celular, activa **Piloto automático**. Relevo abre Claude Code con
el modo de permisos oficial `--permission-mode auto` y vigila la consola:

| Lo que ve en la consola | Lo que hace el piloto |
|---|---|
| Claude trabajando (`esc to interrupt`, compactando) | Espera. |
| Una pregunta de opciones | Elige la opción marcada (la recomendada). |
| Claude terminó su turno pero no el trabajo | Le pide continuar, hasta 40 veces, y se detiene si no avanza 3 veces seguidas. |
| La cuenta llegó al límite | Espera a que **esa misma cuenta** se reinicie y retoma. |
| Un permiso que el modo auto considera delicado | **No lo aprueba**: te avisa para que decidas desde la app de Claude o la PC. |
| Claude responde `[[FIN]]` | Da el trabajo por terminado y te avisa. |

Puedes pausarlo o reactivarlo en cualquier momento desde la tarjeta de la sesión en el celular.
El piloto nunca cambia de cuenta por su cuenta.

## Requisitos

- Windows 10 u 11 con [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/) (viene con Windows 11 y Edge).
- Para compilar: [Rust](https://rustup.rs) estable. Sin Visual Studio sirve [llvm-mingw](https://github.com/mstorsjo/llvm-mingw)
  con el destino `x86_64-pc-windows-gnullvm` (define `$env:LLVM_MINGW`); `build.ps1` lo detecta solo.
- [Claude Code](https://code.claude.com) con un plan que incluya Remote Control (Pro, Max, Team o Enterprise).
- [Orca](https://github.com/stablyai/orca), si usas más de una cuenta (es de donde se leen las cuentas).
- [Tailscale](https://tailscale.com) en la PC y en el celular, con la misma cuenta, para usarlo fuera de casa.

## Instalación

```powershell
git clone https://github.com/<tu-usuario>/relevo.git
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

## Lo que hace y lo que no

- **No cambia de cuenta por sí sola** cuando llegas al límite: te avisa y tú decides, desde la PC o
  desde el celular. Revisa las [condiciones de uso de Anthropic](https://www.anthropic.com/legal/consumer-terms)
  y su [política de uso](https://www.anthropic.com/legal/aup) para tu caso.
- Retomar con otra cuenta usa la función oficial de Claude Code que **copia** la conversación; el
  original queda en su cuenta. Remote Control no muestra en el celular los mensajes anteriores a la
  copia, aunque Claude sí los tiene.
- La PC tiene que estar encendida y con sesión iniciada: la consola corre en tu escritorio.
- Si una conversación sigue abierta en otra ventana, retomarla abre un segundo proceso. La app te
  avisa cuando una conversación tuvo actividad en los últimos 2 minutos.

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
├─ pilot.rs        Piloto automático
├─ console.rs      Lee y escribe en consolas de Windows (AttachConsole)
├─ chats.rs        Catálogo de conversaciones
├─ orca.rs         Cuentas de Orca (CLI)
├─ meter.rs        Conecta el medidor al statusLine de cada cuenta
├─ usage.rs · settings.rs · paths.rs · system.rs · util.rs · demo.rs
└─ bin/relevo-medidor.rs   Medidor que se engancha al statusLine
web/               Interfaz (HTML/CSS/JS sin dependencias), incluida en el ejecutable
android/           App Android (escáner QR + WebView)
```

---

Proyecto independiente: **no está afiliado ni respaldado por Anthropic**. Claude y Claude Code son
marcas de Anthropic.
