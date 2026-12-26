# Cambios

## 2.5.0

### Nuevo
- **Tú decides cuántas veces puede pedir continuar el piloto.** Con − y + o escribiendo el número, al iniciar y también
  en vivo, en cada sesión. Antes eran 12 fijas. Al subirlo, un piloto que se había detenido por el máximo sigue solo.
- **Las sesiones sobreviven a un reinicio o una actualización de Relevo:** siguen en la lista con su piloto y su cuenta.

### Corregido
- **El piloto le escribía a Claude mientras esperaba sus propias pruebas o tareas en segundo plano**, sin que hubiera
  preguntado nada. Ahora espera en silencio, y no gasta continuaciones.
- Pausar y reactivar el piloto ya no pone la cuenta en cero.
- Una sesión abierta hace más de 6 horas desaparecía de Inicio aunque siguiera trabajando.

## 2.4.0

### Nuevo
- **Chats recientes en Inicio.** Tus últimos cuatro chats, para retomarlos con un toque, y «Ver todos» para ir a la lista.

## 2.3.0

### Corregido
- **La pantalla del celular se movía, se acercaba y se alejaba sola**, y la cabecera desaparecía. Ahora es fija: sin zoom
  ni desplazamiento lateral, con cualquier ancho y con la letra grande del sistema.
- Cada 15 segundos se redibujaba todo aunque nada hubiera cambiado. Ahora solo cambia lo que cambió.
- La comparación con GitHub ya no empuja la lista de proyectos hacia abajo.
- El botón «Ver más» de Proyectos salía como una barra blanca vacía.
- **Relevo podía cerrarse solo en la PC** al abrir u ocultar el panel de la bandeja mientras el equipo estaba ocupado.
- Un archivo adjunto ya no aparece como último mensaje de una conversación.

### Nuevo
- **Pestañas abajo: Inicio, Chats y Proyectos.** Cada una recuerda por dónde ibas, y un punto rojo en Inicio avisa cuando
  Claude espera algo de ti. El botón Atrás de Android vuelve a Inicio.

## 2.2.1

### Corregido
- **El celular seguía mostrando la interfaz anterior** después de actualizar Relevo en la PC, si la app se había quedado
  abierta de fondo. Ahora detecta el cambio de versión y se recarga sola.
- App Android: el botón Atrás cierra cualquier hoja abierta, también la del QR.

### Nuevo
- La cabecera muestra la versión de Relevo que estás usando.
- La app Android lleva desde ahora el mismo número de versión que la de la PC.

## 2.2.0

### Nuevo
- **Las conversaciones se llaman igual que en Orca y en `claude --resume`** (antes salía el primer mensaje) y muestran
  debajo tu último mensaje.
- **Todos los perfiles.** Se leen `~/.claude`, las carpetas `~/.claude-*` y los perfiles de Orca, enlazados o no. Si una
  conversación vive solo en otro perfil, se copia al de la cuenta elegida; el original no se toca y nunca se pisa una
  versión con mensajes propios.
- **Abrir solo en la PC**: una terminal normal con `claude --resume`, sin Remote Control ni piloto.
- **Dónde está guardada**: carpeta, ID, archivo, tamaño y botón para copiar el comando.
- El buscador acepta varias palabras y busca también en el último mensaje, la ruta y el ID.
- Marca **abierta** la conversación que tiene un Claude Code en marcha, aunque lleve rato sin actividad, y avisa antes
  de abrirla dos veces.

### Corregido
- Los resúmenes automáticos acumulados podían dejar fuera de la lista las conversaciones antiguas.
- Faltaban conversaciones sin un primer mensaje reconocible (por ejemplo, las ramificadas) y las empezadas por un script
  y seguidas a mano.

## 2.1.0

### Corregido
- **Retomar con otra cuenta se quedaba en «Abrir»** y terminaba en «No apareció el enlace de Remote Control». Claude Code
  cambió la opción que viene marcada en el aviso «This session belongs to another account»: antes era copiar y ahora es
  salir. Relevo ya no supone cuál viene marcada: se mueve hasta la opción correcta mirando la pantalla y solo entonces
  confirma. Lo mismo con el aviso de confianza de la carpeta.
- **Reintentar** cierra la consola que quedó detenida en la pregunta, que seguía ocupando memoria, y ocupa su lugar en la
  lista en vez de añadir otra tarjeta.
- Una conversación que menciona esos avisos en su texto ya no se confunde con el aviso.

### Nuevo
- **Proyectos.** Sección con dos pestañas: *En esta PC* (repos git de Documentos con su rama, cambios
  sin guardar, commits sin subir y commits nuevos en GitHub) y *En GitHub* (tus repos, marcando los
  que ya tienes). Botones para **Nuevo chat** en el proyecto, **Actualizar** (`git pull --ff-only`,
  solo si es seguro) y **Clonar** en Documentos. Cualquier proyecto se puede **ocultar** y volver a
  mostrar.
- La comparación con GitHub (`git fetch`) corre en segundo plano y en paralelo; la lista responde al
  instante y se actualiza sola al terminar.
- «Nuevo chat» ahora acepta cualquier carpeta de Documentos, no solo las que ya tenían conversaciones.

## 2.0.0

### Nuevo
- **Todo el lado de la PC en Rust.** Un solo ejecutable con la bandeja nativa de Win32, el panel
  (WebView2 vía wry) y el servidor (axum + tokio). Ya no hace falta .NET. El medidor del statusLine
  también es Rust (`Relevo.Medidor.exe`).
- **Cola de tareas por cuenta.** Las tareas se ejecutan una tras otra, cada una en su propia rama y
  worktree, solo cuando la cuenta tiene margen. Opción para empezar después del próximo reinicio.
- **Ritmo de consumo.** Pronóstico del consumo semanal y de 5 horas al reinicio, con presupuesto por día
  u hora, y aviso cuando vas camino de agotar la semana.
- **Verificación automática al terminar cada tarea.**
  - Ejecuta los comandos reales del proyecto, tomados de `.relevo.json`, de las secciones de pruebas de
    la documentación o de los manifiestos. Nunca inventa comandos.
  - Si fallan, le envía los errores a Claude en la misma sesión, con un tope de correcciones.
  - Estados visibles: En ejecución, Ejecutando pruebas, Corrigiendo errores, Verificada, Requiere
    revisión y Fallida.
  - Detalle por comando: salida, código de salida, duración, archivos cambiados y cada ronda.
  - Registros en `%LOCALAPPDATA%\Relevo\verify\`.
  - Botón **Verificar de nuevo**.
- **El piloto espera tus decisiones.**
  - Si Claude te pide una decisión, el piloto no responde por ti: un menú de opciones o una pregunta
    técnica, de costos, de borrar, publicar, producción, credenciales y similares.
  - Marca la sesión como «Espera tu decisión», te avisa y retoma cuando contestas.
  - **Contestas desde Relevo**: las opciones del menú aparecen como botones, o escribes la respuesta,
    y Relevo la escribe en la sesión de la PC sin abrir la app de Claude. Antes de enviar comprueba que
    el menú en pantalla sea el mismo.
  - Lo trivial sí lo responde desde la primera vez: si Claude ofrece algo extra, le dice que no hace
    falta, y si pregunta si sigue con lo pedido, le dice que sí.

### Cambiado
- El piloto ya no elige la opción recomendada en los menús: eso es una decisión del usuario.
- El tope de «continúa» baja de 40 a 12, y el piloto se detiene en cuanto Claude repite la misma
  respuesta. Antes podía insistir decenas de veces y gastar uso sin avanzar.
- Retomar una conversación:
  - si Relevo ya la tiene abierta, no la abre otra vez;
  - si tuvo actividad en los últimos 2 minutos, solo la abre si lo confirmas, para no meterse en una
    conversación que alguien está usando.
- Las teclas de control se envían de a una, y el aviso de confianza de carpeta se reintenta si sigue en
  pantalla.
- Las pruebas automáticas ya no escriben en la carpeta de datos real (`%LOCALAPPDATA%\Relevo`).
- Los comandos de verificación corren dentro de un contenedor de procesos de Windows (Job Object). Al
  vencer el tiempo límite se cierra exactamente ese árbol de procesos. Antes se usaba `taskkill /T`, que
  podía alcanzar procesos ajenos.

### Seguridad
- Relevo no hace commit, merge, push, deploy ni publica nada por su cuenta. Las verificaciones solo
  leen git.
- Sigue sin cambiar de cuenta de forma automática al llegar al límite.
