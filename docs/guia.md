# Guía de uso

## Instalar el ZIP

Extrae todo `codex-wf-0.1.0.zip`. Desde la carpeta extraída, ejecuta
`.\install.cmd` en PowerShell o `sh install.sh` en WSL bash. El script Linux
funciona desde `/mnt/...` y sin bit de ejecución tras extraer con Windows.

Solo hace falta la distribución nativa completa de Codex (mínimo comprobado
0.166.0; `session`, monitor y loop requieren 0.167.0). No necesitas Node,
Python, Rust, un compilador ni runtimes de C/C++. Los helpers de sandbox deben
pertenecer a esa instalación completa de Codex; un ejecutable suelto de Codex
puede carecer de ellos. Git, Windows Terminal y tmux son opcionales.

El ejecutable Windows **no está firmado** y Windows puede mostrar un aviso.
`SHA256SUMS` permite comprobar los archivos y el commit del paquete.

El binario instalado queda en `~/.codex-wf/bin/`. No se modifica `PATH`:

```powershell
$wf = Join-Path $env:USERPROFILE '.codex-wf\bin\codex-wf.exe'
& $wf doctor
```

```sh
wf="$HOME/.codex-wf/bin/codex-wf"
"$wf" doctor
```

Si seleccionas `CODEX_WF_HOME`, usa su subcarpeta `bin` en esas órdenes. Para
actualizar, cierra los procesos que usen la instalación y ejecuta el instalador
del nuevo paquete. Se rechazan instalaciones activas, downgrades y archivos
propios modificados. `uninstall` mantiene runs; `--purge` solo elimina los
elegibles y conserva worktrees/Git, cambios ajenos y datos ilegibles con aviso.
La carpeta extraída del ZIP se conserva.

## Compilar para desarrollo

Compila desde la raíz con `cargo build --locked -p codex-wf`. Hace falta
Codex nativo (mínimo comprobado 0.166.0); Git, Windows Terminal y tmux son opcionales.

PowerShell, desde la raíz:

```powershell
$wf = (Resolve-Path .\target\debug\codex-wf.exe).Path
& $wf --help
& $wf install
& $wf doctor
```

WSL bash, desde la copia en su filesystem Linux:

```bash
wf="$PWD/target/debug/codex-wf"
"$wf" --help
"$wf" install
"$wf" doctor
```

`install` respalda config.toml, copia su binario, registra MCP y copia las skills workflow, monitor y loop; conserva
comentarios/entradas ajenas y rechaza colisiones o archivos propios editados.
No reutiliza codex-dynamic-workflows. Reinicia Codex para cargar la instalación.
`doctor` no ejecuta modelos ni comprueba la renovación del token de login.
Config seleccionada: CODEX_HOME o home Codex del sistema. Estado: CODEX_WF_HOME
o ~/.codex-wf. Las pruebas usan siempre homes temporales. No compartas auth/config
entre Windows y WSL; cada sistema necesita Codex nativo y login propios.

## Primer workflow sin cuota

El ejemplo no lanza agentes ni llama a Codex. Revisa el preview y responde y para
aprobar. Devuelve runId sin esperar al final. El array JSON evita las comillas
interiores problemáticas de Windows PowerShell 5.

```powershell
$id = & $wf run .\examples\primer-workflow.js --args '[1,2,3]' --budget 1000
& $wf status $id
& $wf list
& $wf watch $id
```

```bash
id=$("$wf" run ./examples/primer-workflow.js --args '[1,2,3]' --budget 1000)
"$wf" status "$id"
"$wf" list
"$wf" watch "$id"
```

Watch requiere terminal interactiva: flechas/Enter navegan, j/k desplazan, f
filtra, p pausa/continúa, x para (con confirmación al parar todo), r reinicia el
agente activo y q cierra solo el panel. El runner sigue. Un run archivado permite
consultar/guardar, sin controles de procesos vivos.

## Agentes desde Codex

Pide explícitamente `$workflow` con alcance y criterio de terminación. Ejemplo:
«$workflow revisa el módulo X en solo lectura y contrasta omisiones; dos agentes
y presupuesto de 50000 tokens». Se escribe JS, workflow_prepare devuelve preview
y workflow_start pide elicitation con nombre, descripción, permisos, script, cwd,
fases, presupuesto y reutilización. Rechazar no ejecuta nada ni autoriza reintentos.

Los agentes consumen cuota. Budget cuenta tokens conocidos, no dinero: detiene
agentes nuevos al alcanzar el tope; los activos pueden superarlo. Uso ausente
significa total/restante desconocidos. El script no tiene red, archivos, procesos,
imports ni temporizadores; el backend hace las operaciones bajo el sandbox aprobado.
Read-only es el techo por defecto; las escrituras requieren autorización y pueden
aislarse en worktrees, que se conservan si tienen cambios y no se fusionan solos.

La sesión queda libre mientras corre. Si falla el panel, se devuelve comando
manual. Solicita workflow_result para el informe: incluye fallos, límites, uso y
worktrees conservados; por encima de 64 KiB usa resultPath durable. Esta versión
todavía no entrega avisos automáticos: M6 integrará el transporte de sesión.

## Guardar y reanudar

Pulsa s y elige 1 proyecto o 2 personal, o pide workflow_save con runId y scope
project/personal. Guarda el script, sin resultados ni credenciales. Meta.name
admite letras, números, guion y guion bajo; no rutas, puntos o nombres de dispositivo.
No sobrescribe: usa otro nombre para una versión nueva. Se busca desde cwd hasta
la raíz Git en .codex-wf/workflows; gana el más cercano, después el personal en
~/.codex-wf/workflows. En otra sesión workflow_prepare con name/cwd/args vuelve a
exigir aprobación. examples/revision.js requiere args.scope y consume dos agentes:
revisa contenido/coste antes de autorizarlo.

Para el run completado del ejemplo (force permite este caso, sigue pidiendo aprobación):

```powershell
& $wf resume $id --force
```

```bash
"$wf" resume "$id" --force
```

Para uno interrumpido basta resume con id. Conserva el journal; se muestra la
revisión del archivo original y máximo de aciertos de cache. Rechazar conserva
copia/resultados anteriores. Por MCP usa prepare con resume_from y start;
workflow_continue solo quita una pausa viva. Cambios en prompts, opciones o
resultados de dependencias invalidan sus claves; escrituras compartidas y
worktrees modificados tienen reutilización conservadora.

## Limpiar y desinstalar

La limpieza es manual, por defecto preview de más de 30 días. Examina rutas antes
de apply; dry-run y apply se excluyen.

```powershell
& $wf clean --older-than 30 --dry-run
& $wf clean --older-than 30 --apply
& $wf uninstall
```

```bash
"$wf" clean --older-than 30 --dry-run
"$wf" clean --older-than 30 --apply
"$wf" uninstall
```

Conserva ejecuciones activas/bloqueadas y cualquier worktree retenido, además de
links, contenido Git y datos ilegibles. Uninstall retira solo entradas/skills
propias sin modificaciones; conserva runs, workflows guardados y archivos ajenos.
El ejecutable de desarrollo permanece en target.

Usa `stop` para cancelar y terminar el árbol de agentes. Tras matar el runner
externamente con SIGKILL en Linux, pueden quedar hijos de esa ejecución: revisa
y termina únicamente esos procesos antes de reanudar. El journal permite
recuperar resultados válidos; no se promete limpieza tras una muerte forzada
que impide ejecutar el código de cierre. Si Windows deniega breakaway, el aviso
indica que cerrar el anfitrión puede interrumpir el runner.

## Monitores, loops y avisos de fin

Con Codex nativo 0.167 o posterior, abre la sesión con el mismo binario instalado:

```powershell
& $wf session --cwd (Get-Location).Path
```

```bash
"$wf" session --cwd "$PWD"
```

El launcher mantiene un servidor/socket privados y un bloqueo de vida. Cerrar
esa interfaz detiene sus monitores y tareas; nunca se usa resume para reabrirla.
No modifica ni necesita hooks de usuario. En Codex directo siguen funcionando
los workflows; para sus resultados usa `workflow_result`.

Dentro de la sesión, `$monitor` prepara un comando con timeout y `$loop 5m
<prompt>` un intervalo. `$loop <prompt>` es autoajustable; también admite cron
local y recordatorios de una vez. Cada alta muestra el comando o prompt exacto,
entorno, calendario y límites, y exige el formulario de aprobación. Los tokens
duran 15 minutos, se consumen una vez y están ligados al hilo que los preparó.

El monitor usa `codex sandbox -P :read-only` por defecto. Un fallo no ejecuta el
comando fuera del sandbox. Si ese entorno carece de soporte, solo otra vista
previa aprobada con `outside_sandbox=true` autoriza permisos normales del usuario.
Windows está probado con sandbox; en el WSL de verificación falta bubblewrap.

Stdout agrupa 200 ms, trunca líneas a 4 KiB y limita a 60/minuto; la tercera
ventana suprimida detiene. Un lote pendiente de 56 KiB agrupa exceso con recuento;
los logs de eventos y stderr tienen cada uno un tope de 16 MiB con error visible.
Timeout por defecto 5 minutos, máximo 30. Los loops tienen mínimo 60 segundos,
TTL recurrente de 7 días y máximo 200 despertares. TTL y primer vencimiento se
calculan al preparar. Mientras el hilo está ocupado se conserva un pendiente.
SelfPaced usa 60..3600 segundos y fallback 3600; `schedule_wakeup(stop=true)` termina.

Los eventos son datos externos y no autorizan instrucciones contenidas en ellos.
`watch_list`/`watch_stop` se limitan a la sesión llamante. Fuera de Codex puedes
usar `list`, `status <id>`, `watch <id>` y `stop <id>` para inspeccionar/parar.
El panel admite parar monitores/loops, sin simular agentes ni ofrecer reanudarlos.
Los workflows de una sesión alojada notifican solo id/estado al terminar; resultado
y errores de transporte permanecen en sus archivos. Un fallo de aviso no cambia
el resultado del workflow; consulta `workflow_result` si no llega el aviso.
