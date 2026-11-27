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

`install` respalda config.toml, copia su binario, registra MCP y copia las skills workflow, monitor, loop y code-review; conserva
comentarios/entradas ajenas y rechaza colisiones o archivos propios editados.
No reutiliza codex-dynamic-workflows. Reinicia Codex para cargar la instalación.
`doctor` no ejecuta modelos ni comprueba la renovación del token de login.
Config seleccionada: CODEX_HOME o home Codex del sistema. Estado: CODEX_WF_HOME
o ~/.codex-wf. Las pruebas usan siempre homes temporales. No compartas auth/config
entre Windows y WSL; cada sistema necesita Codex nativo y login propios.

## Primer workflow sin cuota

El ejemplo no lanza agentes ni llama a Codex. Muestra el preview y arranca
directamente, sin leer stdin ni pedir confirmación. Devuelve runId sin esperar
al final. El array JSON evita las comillas
interiores problemáticas de Windows PowerShell 5.

```powershell
$id = & $wf run .\examples\primer-workflow.js --args '[1,2,3]'
& $wf status $id
& $wf list
& $wf watch $id
```

```bash
id=$("$wf" run ./examples/primer-workflow.js --args '[1,2,3]')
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
y sin presupuesto de tokens». Se escribe JS, workflow_prepare devuelve preview
y workflow_start ejecuta directamente la petición, sin elicitation ni segunda
confirmación. El token de un solo uso sigue validando inputs, caller y sandbox.

Los agentes consumen cuota. El presupuesto está desactivado salvo límite explícito
del usuario. Cuando se pide, budget cuenta tokens conocidos, no dinero: detiene
agentes nuevos al alcanzar el tope; los activos pueden superarlo. Uso ausente
significa total/restante desconocidos. El script no tiene red, archivos, procesos,
imports ni temporizadores; el backend hace las operaciones bajo el sandbox aprobado.
Read-only es el techo por defecto; las escrituras requieren autorización y pueden
aislarse en worktrees, que se conservan si tienen cambios y no se fusionan solos.

Si falla el panel, se devuelve un comando manual. En Codex directo la skill
recibe el resultado en el turno mediante workflow_wait (45s por llamada, hasta
20 esperas); una espera agotada no detiene el runner. Avisos a una sesión
inactiva requieren codex-wf session. workflow_result también permite consultar
el informe: incluye fallos, límites, uso y worktrees conservados; por encima de
64 KiB usa resultPath durable. Esta versión
entrega avisos automáticos si se usa codex-wf session. En Codex directo,
`workflow_start` devuelve `notification.automatic: false` y `workflow_wait`
recibe la terminación en el turno actual:45 segundos por llamada, máximo50.
Un timeout devuelve estado activo sin detener el runner; el asistente puede
esperar hasta20 llamadas antes de informar del límite. Pausa o prepared se
devuelven de inmediato. Esto permite informar sin otra pregunta del usuario,
pero no crea avisos en reposo después de cerrar el turno.

## Guardar y reanudar

Pulsa s y elige 1 proyecto o 2 personal, o pide workflow_save con runId y scope
project/personal. Guarda el script, sin resultados ni credenciales. Meta.name
admite letras, números, guion y guion bajo; no rutas, puntos o nombres de dispositivo.
No sobrescribe: usa otro nombre para una versión nueva. Se busca desde cwd hasta
la raíz Git en .codex-wf/workflows; gana el más cercano, después el personal en
~/.codex-wf/workflows y finalmente los incluidos en el binario. En otra sesión workflow_prepare con name/cwd/args vuelve a
pedir confirmación adicional. examples/revision.js requiere args.scope y consume dos agentes:
revisa contenido/coste antes de autorizarlo.

Para el run completado del ejemplo (force permite este caso, sin confirmación adicional):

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
los workflows; `workflow_wait` recibe su terminación en el turno actual y
`workflow_result` permite consultar el sobre en cualquier momento.

Dentro de la sesión, `$monitor` prepara un comando con timeout y `$loop 5m
<prompt>` un intervalo. `$loop <prompt>` es autoajustable; también admite cron
local y recordatorios de una vez. Cada alta muestra el comando o prompt exacto,
entorno, calendario y límites, y exige el formulario de aprobación. Los tokens
duran 15 minutos, se consumen una vez y están ligados al hilo que los preparó.

El monitor usa `codex sandbox -P :read-only` por defecto. Un fallo no ejecuta el
comando fuera del sandbox. Si ese entorno carece de soporte, solo otra vista
previa aprobada con `outside_sandbox=true` autoriza permisos normales del usuario.
Windows está probado con sandbox; el estado nativo de WSL figura en la verificación final.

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

## Actividad, modelo y navegación del panel

En Fases, flechas recorren filas de fase y agente. Enter abre la fase o el
detalle del agente; Esc vuelve a la misma identidad aunque hayan llegado filas.
En una fila de agente, x para sin confirmación y r reinicia si está activo.
En una fase, x conserva la confirmación de parada completa. Sin runner vivo,
el panel solo consulta y no envía órdenes.

La lista muestra modelo/esfuerzo pedidos por el script o su tipo. Sin ellos,
muestra por defecto. El detalle distingue «Modelo pedido» de «configuración,
sin confirmar»: leer config.toml no demuestra qué modelo eligió Codex para
ese proyecto. Si esa información no existe, se indica no disponible.

Un agente en curso tiene una segunda línea con su última actividad/herramienta.
El detalle conserva 200 entradas recientes, cuenta descartes y muestra las
últimas 20, con hasta320 caracteres por entrada al contraer. Enter expande;
j/k desplazan. Si ya estabas al final, sigue eventos nuevos; si subes, conserva
la posición. Terminar elimina la vista previa de la lista. Una ejecución vieja
o reutilizada sin actividad lo dice expresamente.

Las herramientas muestran estado, código de salida y primeras rutas con +N;
la cola de salida solo aparece expandida. events.jsonl ahora conserva fragmentos
de mensajes, razonamiento que Codex publique y salida de comandos: hasta4KiB
por texto o cola y50 rutas, con truncado visible. No es streaming carácter a
carácter. La traza completa queda en agents/<id>.jsonl y puede contener más
datos que el panel; la interfaz escapa secuencias de control.

## Tipos reutilizables y workflows hijos

`agentType: 'explore'` selecciona un rol. Se busca sin distinguir mayúsculas en
`.codex-wf/agents/` más cercano al cwd hasta raíz Git, después en
`~/.codex-wf/agents/` y finalmente entre los incluidos. El nombre usa letras,
números, guion o guion bajo, sin rutas. Cada archivo tiene como máximo256KiB:

```toml
description = "Revisión del proyecto"
instructions = "Inspecciona el alcance indicado y aporta evidencia local. No edites."
effort = "high"
sandbox = "read-only"
```

`model` también es opcional. No se admiten otros campos, perfiles de Codex ni
listas de herramientas. Los incluidos son general-purpose (sin instrucciones
ni sandbox propio), explore, plan y code-reviewer (estos tres read-only).
Modelo/esfuerzo: script, luego tipo, luego Codex. Sandbox: opción explícita,
luego tipo, luego read-only, sin superar techo del tipo ni del workflow.
Las instrucciones van antes del prompt por stdin. `resolvedType` solo lo pone
el host; el detalle muestra tipo/origen e instrucciones solo al expandir.

`workflow('nombre', args)` usa la búsqueda de workflows guardados, con prioridad
proyecto/personal/incluido. `workflow({scriptPath:'scripts/child.js'}, args)` usa
una ruta dentro del cwd, sin enlaces. El hijo tiene runtime y prototipos propios;
solo cruzan JSON. Sus fases llevan prefijo y no cambian la fase del padre.
Comparte presupuesto, contador de agentes, concurrencia y cancelación. Solo se
admite un nivel y hasta ocho hijos activos; los demás esperan con aviso. Nunca
supera su propio sandbox ni el aprobado para el padre. El texto que devuelva sí
puede influir en prompts si el padre decide utilizarlo.

Al primer uso se guardan las definiciones de tipos en agent-types/ y los hijos
por digest en workflows/, dentro del run. La reanudación usa esas copias aunque
edites los originales. Para adoptar cambios, prepara un run nuevo. La vista
previa muestra orígenes; avisa de sustituciones, referencias dinámicas y nombres
que no existan. Es orientativa: el techo aprobado sigue siendo la garantía.
Consulta examples/agent-types.js y examples/sub-workflow.js antes de aprobarlos.

## Revisión incluida

`$code-review low` prepara el workflow incluido por nombre y lo arranca directamente.
Sin nivel usa medium. Desde CLI, `codex-wf run --name code-review` usa también
medium; para argumentos JSON complejos en PowerShell antiguo prefiere MCP.
El argumento opcional `target` acepta una revisión local, un rango `a..b` o
`a...b` o una ruta relativa. Usa `./` si una ruta coincide con un nombre de
revisión. Sin `target` revisa los cambios frente a HEAD, incluidos los archivos
sin seguir. `focus` orienta a los revisores y `exclude` omite archivos o
directorios concretos. La revisión se realiza en local y en modo de solo lectura.

| Nivel | Esfuerzo | Revisores | Verificadores por hallazgo |
|---|---|---|---|
| low | low | 1 general, hasta 5 hallazgos claros | 0 |
| medium | medium | 3 enfoques | 1 |
| high | high | 3 enfoques | 3 |
| xhigh | xhigh | 5 enfoques y 1 crítico de omisiones | 3 |
| max | xhigh | 5 por ronda, hasta 2 rondas sin hallazgos nuevos o 5 rondas | 5 |

Git calcula el alcance antes de iniciar revisores. Si el alcance está vacío o
falla la lectura, el informe se genera sin agentes. Los hallazgos del mismo
archivo se agrupan por símbolo o por proximidad de hasta cinco líneas. Cada
grupo se verifica una vez. En `high`, `xhigh` y `max` los verificadores
emplean estrategias distintas. El resultado conserva el voto, el motivo y
el identificador de cada verificador.

La mayoría se calcula sobre todos los verificadores previstos. Sin votos válidos
queda `UNVERIFIED`. Una mayoría de apoyos con tres o más verificadores da
`CONFIRMED`. Una mayoría que refuta descarta el hallazgo, salvo en `max` si
hay algún apoyo. Los demás hallazgos conservados quedan `PLAUSIBLE`.
Consulta `coverage.failures` para ver motivos como timeout, presupuesto,
sandbox o validación del esquema. Los fallos y los límites se reflejan en el
estado `incomplete`.

Un workflow de proyecto/personal puede sustituir a code-review. El preview
indica origen y sandbox y avisa; la skill los comunica sin pedir una segunda
confirmación. Su activación implícita está deshabilitada. La instalación conserva
skills ajenas o editadas y puede rechazar una colisión; no las sobrescribe.

## Catálogo de workflows incluidos

Usa `codex-wf run --name <nombre> --args <JSON>` o `workflow_run` con
`name` y `args`. La vista previa muestra el esquema, el origen y el sandbox.

| Workflow | Argumentos | Resultado |
|---|---|---|
| `code-review` | `target?`, `level?`, `focus?`, `exclude?` | Hallazgos sobre los cambios Git y votos de verificación. |
| `bug-hunt` | `paths`, `focus?`, `depth?` | Auditoría de corrección y fiabilidad sobre archivos o directorios locales. Divide el alcance por subsistema y somete los hallazgos al examen de un segundo agente de solo lectura. `depth` acepta `quick`, `standard` y `deep`. |
| `refactor-worktrees` | `goal`, `groups`, `verifyCommand?` | Cada grupo `{"name":"parser","paths":["src/parser"]}` usa un worktree independiente. Las rutas son relativas a la raíz Git. El informe conserva los worktrees y registra archivos compartidos y conflictos de integración. |
| `test-coverage` | `paths`, `framework?` | Localiza comportamientos sin pruebas, genera tests en worktrees y contrasta las aserciones con un revisor de solo lectura. |
| `deep-research` | `question`, `areas?` | Responde sobre el repositorio con citas `archivo:línea` comprobadas mediante lectura local. Sin `areas`, explora los directorios principales detectados. |

En `bug-hunt`, `test-coverage` y `deep-research`, las rutas de entrada son
relativas al directorio de ejecución. Los fallos, límites de descubrimiento y
parches truncados se reflejan en `coverage` y en el estado `incomplete`.
Para comprobar si un parche conservado se puede aplicar, usa
`codex-wf apply <runId> <agentId> --check`. La aplicación se hace con
`codex-wf apply <runId> <agentId>`.

## Dashboard local en navegador

`codex-wf ui [runId] --port 0` sirve el dashboard de un run en
`127.0.0.1` y devuelve en la terminal la URL con el token de acceso. La
página muestra agentes, actividad, aprobaciones y resultado. Cierra la terminal
del servidor con Ctrl+C cuando acabes. La preferencia `panel.preferred = "web"`
hace que el lanzador ofrezca el comando del dashboard.

WezTerm y Kitty usan `panel.split_size`. Kitty requiere un socket de control
remoto y el layout `splits`. Zellij aplica el tamaño de su panel en mosaico.
En Ghostty y los terminales integrados de VS Code o Cursor se ofrece el comando
manual del panel.

## Higiene del repositorio de desarrollo

Revisa artefactos al cerrar hitos, builds y sesiones largas. Tras comprobar CI,
limpia compilaciones de Cargo y duplicados de homes/extracciones de pruebas que
ya no se necesiten. Verifica rutas dentro del repo y procesos propios antes de
borrar; conserva código y cambios sin seguir, historial, ZIP vigente y evidencias.
`codex-wf clean` limpia runs elegibles, no el target de desarrollo; `cargo clean`
limpia este último. No recompiles inmediatamente después sin una razón nueva.
No hay una tarea programada de borrado. Los tamaños lógicos no equivalen a
compactar el VHD de Dev Drive/WSL.
