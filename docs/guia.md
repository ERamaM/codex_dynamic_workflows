# Guía de uso

## Panel con F8

Ejecuta `codex-wf shell` desde el directorio de trabajo. Para continuar una
conversación usa `codex-wf shell --resume <UUID>`. Requiere una compilación
que incluya este comando y Python 3.11 o posterior. En Linux usa `python3`.
En Windows prepara el entorno una vez en PowerShell (ajusta la ruta si
usas otro `CODEX_WF_HOME`).

```powershell
python -m venv "$HOME\.codex-wf\shell-env"
& "$HOME\.codex-wf\shell-env\Scripts\python.exe" -m pip install --only-binary=:all: pywinpty==3.1.2
```

Puedes indicar otro intérprete con `shell --python <ruta-absoluta>`.
F8 abre `watch --project` en la misma terminal. Incluye ejecuciones directas
de otras conversaciones del mismo directorio y perfil de Codex. Usa las
flechas y Enter para inspeccionar. Esc o ← retroceden un nivel y, en la
pantalla inicial, cierran el panel y vuelven al borrador. Con una sola
ejecución la pantalla inicial es la de progreso. Con varias es la lista.
También puedes usar q para salir directamente desde una vista de navegación.
Cerrar el panel deja los workflows en marcha.

Por ejemplo, `Review 1/3 · ✓ 0  ● 1  ✗ 1  ◷ 1 · 6.06K + ? tok`
indica que terminó uno de tres agentes. Uno falló, otro trabaja y otro
espera en cola. ✓ cuenta los éxitos y ○ los detenidos. El consumo efectivo
suma la entrada sin caché y la salida de los agentes de esa fase, excluyendo
resultados reutilizados. `+ ?` indica que falta telemetría.

El lanzador ejecuta Codex en una pseudoterminal y reserva F8 y Ctrl+]
fuera del pegado delimitado. El terminal debe entregar la tecla al proceso.
Mientras el panel está abierto, la salida de Codex se acumula en una cola
limitada que puede bloquear la escritura hasta volver. El lanzador no cambia
la configuración, ni se puede adjuntar a un Codex que ya esté abierto.
La barra de estado es opcional e independiente.

## Barra de estado de Codex CLI

Con `codex-wf` ya registrado como servidor MCP directo, ejecuta desde el repositorio
`python scripts/install-statusline.py` (en WSL, `python3 scripts/install-statusline.py`).
Requiere Python 3.11 o posterior y una CLI compatible con
[proveedores de estado](https://github.com/openai/codex/blob/rust-v0.178.0/codex-rs/skills/src/assets/samples/create-statusline/SKILL.md).
La instalación es opcional e independiente del ZIP. Respeta `CODEX_HOME` y
`CODEX_WF_HOME`. Guarda una copia de la configuración antes de seleccionar
`Codex Workflows`. Reinicia Codex CLI para cargar el servidor.

La barra se actualiza en la propia terminal. Por ejemplo, en
`WF 2/3 Revisar · ●1 ✓1 · 12.5K tok · [✓●]` trabaja un agente y otro ha
terminado bien en la segunda de tres fases. Los tokens efectivos de esa fase
suman la entrada sin caché y la salida. El signo `~` indica datos provisionales
o parciales y `—` indica consumo desconocido. El total de agentes puede crecer. Hasta
ocho agentes se muestra un símbolo por cada uno en orden de inicio. Un signo
`!` indica fallo y `×` indica parada. Cuando termina el workflow se recupera el
pie habitual en la siguiente actualización. En Codex CLI 0.178.0 el pie solo
muestra una fila. Pide en la conversación el desglose por fases de una ejecución
para consultar sus contadores y tokens con `phase_report`, incluso tras el cierre.
Se da prioridad a la ejecución directa más reciente en marcha del hilo visible.
La barra es de lectura. Para evitar una ventana adicional, usa
`surface = "auto"` y `auto_open = false` en la sección `[panel]` de la configuración
de codex-wf.

Escribe `$workflow` sin argumentos para pedir a Codex que ofrezca las ejecuciones
del hilo y las plantillas disponibles. La skill utiliza una pregunta de selección
si el cliente lo permite o una lista numerada en el chat. Elegir un elemento
permite inspeccionarlo. Pide explícitamente ejecutar, pausar, continuar o parar
para realizar la acción. La selección no cambia el hilo ni fija la barra.
Para seguir una ejecución específica pide «fija esta ejecución en la barra».
El proveedor ofrece `focus_run` con el identificador de `workflow_list` y valida
el hilo y perfil. Pide «vuelve al seguimiento automático» para usar `auto`.
La preferencia dura hasta que termina la ejecución o se reinicia el proveedor.
Solo se pueden fijar ejecuciones activas o pausadas.
Repite el comando de instalación para actualizar el proveedor. Se conserva
el script sustituido y se rechazan cambios locales en la instalación anterior.

El proveedor sustituye el pie predeterminado. Los tokens usan el formato
compacto de Codex, por ejemplo `42.2K used · 1.23M in · 7.65K out`. El uso
acumulado suma entrada sin caché y salida. Reproduce los indicadores
compatibles de modelo, directorio, rama en repositorios con directorio .git,
aprobación, límites y uso según los datos disponibles y el ancho de la terminal.
No envía datos a la red. Lee archivos locales de ejecución y recibe de Codex
el estado del hilo. No incluye prompts ni respuestas de los agentes en la barra.

Para volver al pie original, elige el proveedor predeterminado en `/statusline`.
Para desinstalarlo por completo, quita también la sección
`[mcp_servers.codex-wf-status]` de `config.toml` y el archivo
`statusline-<hash>.py` indicado en sus argumentos. Conserva el servidor principal.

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

`install` respalda config.toml, copia su binario, registra MCP y copia las skills workflow, ultracode, monitor, loop y code-review; conserva
comentarios/entradas ajenas y rechaza colisiones o archivos propios editados.
No reutiliza codex-dynamic-workflows. Para generar un paquete de plugin local
sin tocar `config.toml`, indícalo con una ruta explícita:
`codex-wf install --plugin <DIR>` (alias `--plugin-dir`). Crea
`.codex-plugin/plugin.json` con referencias a `./skills/` y `./.mcp.json`, y
`.mcp.json` con `mcpServers.codex-wf` usando el comando nativo absoluto instalado
y `"args": ["mcp"]`. La escritura es atómica con rollback, rechaza enlaces y
colisiones con archivos editados, instalar dos veces es idempotente y no
duplica registros; `uninstall` solo retira archivos propios sin cambios y
conserva TOML y archivos ajenos. Instalación directa y plugin son excluyentes en
el mismo estado: desinstala una antes de cambiar. Es un paquete local: no
publica ni activa un plugin alojado, y su carga depende del soporte del cliente
Codex. Reinicia o recarga Codex tras instalar para cargar el servidor MCP; los
procesos anteriores no se matan. `doctor` detecta un servidor anterior activo y
explica la recarga sin terminarlo. `doctor` no ejecuta modelos ni comprueba la
renovación del token de login.
`codex-wf doctor --integration-json` emite un inventario offline con
`schemaVersion`, `buildId`, protocolo local, herramientas declaradas, estado
instalado y observación, sin rutas ni variables de entorno. Añade
`--integration-input <archivo>` para importar y comparar un `tools/list`
sintético acotado; reconoce `legacy`, `v2`, `mixed`, `incomplete` y, si falta
observación, `unknown`. No modifica configuración ni ejecuta Codex.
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

`watch` requiere una terminal interactiva. Un run archivado puede consultarse,
guardarse y reanudarse desde un agente fallido o detenido.

| Teclas | Acción |
|---|---|
| Flechas, Enter, Esc | Navegar y volver. Enter expande o pliega el detalle y el resultado. |
| `j` / `k`, PgUp / PgDn, `g` / `G` | Desplazar, paginar e ir al inicio o al final. En la traza, PgUp y PgDn cambian de página al llegar a un extremo. |
| `f`, Espacio | Filtrar por estado y plegar o desplegar un workflow hijo. |
| `l`, `o`, `t` | Abrir logs, resultado o, desde el detalle, la traza del agente. |
| `/`, `n` / `N` | Buscar y saltar a la coincidencia siguiente o anterior. |
| `c` / `C` | Copiar el contenido visible, o el prompt del agente con `C`. |
| `a` / `A` / `d` | Revisar o aprobar una vez, aprobar para el agente si se ofrece, o denegar. Las acciones requieren una aprobación visible. |
| `p`, `x`, `r`, `R` | Pausar o continuar, detener, reintentar y ajustar modelo o esfuerzo para el reintento. Las acciones de parada y reanudación muestran confirmación cuando procede. |
| `s`, `1` / `2`, `q` | Guardar en proyecto o personal y cerrar el panel. El runner sigue activo al cerrar. |

Las acciones por agente usan `agent_id` estable y `generation`; la vista muestra
solo los controles disponibles y su motivo (`canSteer` y `reason`).

## Agentes desde Codex

Pide explícitamente `$workflow` con alcance y criterio de terminación. Ejemplo:
«$workflow revisa el módulo X en solo lectura y contrasta omisiones con dos
agentes y sin presupuesto de tokens». Consulta primero `workflow_capabilities`
para negociar versión del contrato, operaciones, superficies y progreso. En v2,
`workflow_run` valida las entradas, el caller y el sandbox y arranca con la
autorización de la petición. Usa `dry_run: true` para inspeccionar origen,
referencias y permisos sin arrancar. Si solo existen herramientas legacy, la
skill usa `workflow_prepare` y `workflow_start` vinculados a la misma vista
previa, sin doble lanzamiento. La superficie integrada por defecto es texto;
`workflow_open`, `codex-wf watch` y `codex-wf ui` siguen siendo explícitos y
ninguna vista externa se abre por error.

Los agentes consumen cuota. El presupuesto está desactivado salvo límite explícito
del usuario. Cuando se pide, budget cuenta tokens conocidos, no dinero: detiene
agentes nuevos al alcanzar el tope; los activos pueden superarlo. Uso ausente
significa total/restante desconocidos. El script no tiene red, archivos, procesos,
imports ni temporizadores; el backend hace las operaciones bajo el sandbox aprobado.
Read-only es el techo por defecto; las escrituras requieren autorización y pueden
aislarse en worktrees, que se conservan si tienen cambios y no se fusionan solos.

El lanzamiento devuelve un comando manual si el panel queda cerrado.
`workflow_control` usa el `runId` y conserva `pause`, `continue` y `stop`.
Para agentes vivos añade `inspect_agent`, `stop_agent`, `restart_agent` y
`steer_agent`, siempre con `agent_id` estable y `generation` (empieza en 1 y
sube en cada reintento o reinicio). `inspect_agent` devuelve estado, fase,
último tipo de actividad, `canSteer` y `reason` para mostrar qué controles hay
y por qué; `steer_agent` acepta un mensaje de 1 a 8192 bytes UTF-8 y devuelve
`accepted`, `unsupported`, `uncertain` o `rejected` (no reenvíes `uncertain`).
Solo `restart_agent` admite `model_override` y `effort_override` explícitos y
validados. Estas acciones exigen una ejecución viva del llamante propietario;
las aprobaciones siguen limitadas al propietario interactivo con petición
vigente y nunca se aprueban por chat ni por el planificador.

También se puede operar desde la CLI con el `runId` explícito:

```powershell
& $wf inspect-agent $id agent-1 1
& $wf stop-agent $id agent-1 1
& $wf restart-agent $id agent-1 1 --model-override gpt-6-luna --effort-override high
& $wf steer-agent $id agent-1 1 "Revisa solo el borde de error"
```

```bash
"$wf" inspect-agent "$id" agent-1 1
"$wf" stop-agent "$id" agent-1 1
"$wf" restart-agent "$id" agent-1 1 --model-override gpt-6-luna --effort-override high
"$wf" steer-agent "$id" agent-1 1 "Revisa solo el borde de error"
```

En Codex directo, `workflow_wait` recibe el resultado en el turno actual.
Cada espera dura 45 segundos por defecto. La skill informa tras 20 esperas
agotadas, y el runner sigue. `codex-wf session` permite avisos a una sesión
inactiva. `workflow_result` devuelve el informe con fallos, límites, consumo
y worktrees. Para resultados de más de 64 KiB devuelve `resultPath`.

El `config.toml` global vive en `~/.codex-wf/` y el del proyecto en
`.codex-wf/`. El del proyecto ajusta el global dentro de los techos de seguridad.
Admite `limits`, `defaults`, `backend`, `budget`, `approvals`, `panel` y
`retention`. Los parámetros explícitos de la llamada o la CLI tienen prioridad
cuando se admiten. `doctor` muestra la configuración efectiva.

## Guardar y reanudar

Pulsa s y elige 1 proyecto o 2 personal, o pide workflow_save con runId y scope
project/personal. Guarda el script, sin resultados ni credenciales. Meta.name
admite letras, números, guion y guion bajo; no rutas, puntos o nombres de dispositivo.
No sobrescribe: usa otro nombre para una versión nueva. Se busca desde cwd hasta
la raíz Git en .codex-wf/workflows; gana el más cercano, después el personal en
`~/.codex-wf/workflows` y finalmente el catálogo `builtin`. En otra sesión usa
`workflow_run` con `name`, `cwd` y `args`. `examples/revision.js` requiere
`args.scope` y lanza dos agentes.

Para el run completado del ejemplo (force permite este caso, sin confirmación adicional):

```powershell
& $wf resume $id --force
```

```bash
"$wf" resume "$id" --force
```

Para un run interrumpido basta `resume` con su ID o `workflow_run` con
`resume_from`. La vista previa indica cuántos agentes podrían reutilizarse.
Si falta el archivo original, avisa y usa la copia guardada. Una fuente inline
reemplaza la ruta previa. Selecciona `--rerun agent-2` (`rerun_agents`) o
`--from-phase Review` (`from_phase`) para invalidar desde ese punto.
`--invalidate-repo` (`invalidate_repo`) vuelve a leer el repositorio.
`workflow_control` con `continue` reanuda una pausa del runner vivo.
Cambios en prompts, opciones o dependencias invalidan las claves afectadas.
Las escrituras compartidas y los worktrees modificados restringen la reutilización.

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

`workflow('nombre', args)` busca en proyecto, personal y catálogo `builtin`.
`workflow({scriptPath:'scripts/child.js'}, args)` usa
una ruta dentro del cwd, sin enlaces. El hijo tiene runtime y prototipos propios;
solo cruzan JSON. Sus fases llevan prefijo y no cambian la fase del padre.
Comparte presupuesto, contador de agentes, concurrencia y cancelación. Admite
hasta cuatro niveles, con límites de concurrencia por profundidad y detección
de ciclos. Respeta su propio sandbox y el aprobado para el padre. El texto que devuelva
puede influir en prompts si el padre decide utilizarlo.

Al primer uso se guardan las definiciones de tipos en agent-types/ y los hijos
por digest en workflows/, dentro del run. La reanudación usa esas copias aunque
edites los originales. Para adoptar cambios, prepara un run nuevo. La vista
previa muestra orígenes; avisa de sustituciones, referencias dinámicas y nombres
que no existan. Es orientativa: el techo aprobado sigue siendo la garantía.
Consulta examples/agent-types.js y examples/sub-workflow.js antes de aprobarlos.

## Revisión incluida

`$code-review low` arranca el workflow `code-review` del catálogo por nombre.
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

## Catálogo integrado de workflows

Usa `codex-wf run --name <nombre> --args <JSON>` o `workflow_run` con
`name` y `args`. La vista previa muestra el esquema, el origen y el sandbox.

| Workflow | Argumentos | Resultado |
|---|---|---|
| `code-review` | `target?`, `level?`, `focus?`, `exclude?` | Hallazgos sobre los cambios Git y votos de verificación. |
| `bug-hunt` | `paths`, `focus?`, `depth?` | Auditoría de corrección y fiabilidad sobre archivos o directorios locales. Divide el alcance por subsistema y somete los hallazgos al examen de un segundo agente de solo lectura. `depth` acepta `quick`, `standard` y `deep`. |
| `refactor-worktrees` | `goal`, `groups`, `verifyCommand?` | Cada grupo `{"name":"parser","paths":["src/parser"]}` usa un worktree independiente. Las rutas de entrada son relativas a `cwd`. El informe conserva los worktrees y registra archivos compartidos y conflictos de integración. |
| `test-coverage` | `paths`, `framework?` | Localiza comportamientos sin pruebas, genera tests en worktrees y contrasta las aserciones con un revisor de solo lectura. |
| `deep-research` | `question`, `areas?` | Responde sobre el repositorio con citas `archivo:línea` comprobadas mediante lectura local. Sin `areas`, explora los directorios principales detectados. |

En `bug-hunt`, `test-coverage` y `deep-research`, las rutas de entrada son
relativas al directorio de ejecución. Los fallos, límites de descubrimiento y
parches truncados se reflejan en `coverage` y en el estado `incomplete`.
Para comprobar si un parche conservado se puede aplicar, usa
`codex-wf apply <runId> <agentId> --check`. La aplicación se hace con
`codex-wf apply <runId> <agentId>`.

## Planificación adaptativa: ultracode (M18)

La skill `ultracode` solo actúa cuando el usuario la pide explícitamente
(`$ultracode` o «ejecuta el workflow ultracode»). Explicaciones, preguntas como
«explica ultracode», ejemplos citados, nombres de archivo, hooks o conversación
ordinaria no lanzan nada. El workflow integrado se invoca con `workflow_run`,
`name: "ultracode"`, `cwd` absoluto y `args` como objeto JSON real; consulta
antes `workflow_capabilities` y, si solo hay herramientas legacy, usa
`workflow_prepare` y `workflow_start` con la misma vista previa.

Los argumentos admitidos son exactamente `goal` (texto), `scope` (lista no vacía
de rutas relativas al repositorio, archivos o directorios, incluido `.`),
`constraints` (lista de textos), `acceptance` (lista no vacía), `mode` (`review`
o `implement`) y, opcionalmente, `distribution`
(`{"workers":1..16,"parallelism":1..16}` con `parallelism <= workers`) y `model`.
Omite `model` salvo elección del usuario y no añadas `budget` salvo que pida un
límite explícito de tokens; por defecto queda desactivado.

El workflow declara `workspace-write` y el host lo reduce a `read-only` en
`mode: "review"`. En `mode: "implement"`, las escrituras se aíslan en worktrees y
nunca se aplican solas: para integrar cambios verificados usa
`codex-wf team-stage <runId>` o `codex-wf apply <runId> <agentId>` de forma
explícita. El informe final incluye `verdict` (`complete` o `incomplete`),
`coverage`, `findings` con archivo, líneas, huella, escenario y evidencia,
`attempts`, `omissions`, `cost` (desconocido no es cero), `testsPassed`,
muestreo y `planHistory` con revisiones y motivos. Un test fallido, una
contradicción sin resolver o el muestreo impiden `complete`.

Durante la ejecución puedes usar los controles M16 con `workflow_control`:
`inspect_agent` muestra `canSteer`, `reason`, `agent_id` y `generation`;
`steer_agent` envía 1..8192 bytes UTF-8 y devuelve `accepted`, `unsupported`,
`uncertain` o `rejected` (no reenvíes `uncertain`); `stop_agent` y
`restart_agent` se comportan como en la sección anterior.

Los ejemplos son argumentos JSON reales, no scripts: `docs/ultracode-audit.json`
(auditoría en solo lectura) y `docs/ultracode-implement.json` (implementación
con pruebas primero y revisión). Desde PowerShell o WSL:

```powershell
$json = Get-Content .\docs\ultracode-audit.json -Raw -Encoding UTF8
$id = & $wf run --name ultracode --args $json
& $wf watch $id
```

```bash
id=$("$wf" run --name ultracode --args "$(cat docs/ultracode-audit.json)")
"$wf" watch "$id"
```

Cambia `ultracode-audit.json` por `ultracode-implement.json` para el ejemplo de
implementación con test previo. En MCP pasa el contenido como objeto JSON en
`workflow_run`.

### Guardar una plantilla (opcional)

Usa `codex-wf ultracode-template [--implement] [--output FILE]` solo por petición
expresa. Exporta argumentos de ejemplo sin ejecutar el flujo ni copiar datos
de un run. `workflow_save` guarda scripts y no se usa para estos argumentos.

## Equipos (M17)

`codex-wf status <runId>`, `workflow_status` y `GET /summary` del dashboard
incluyen el campo `team` con el último tablero público del equipo si el run
tiene journal. La carga es perezosa: sin journal el campo es `null`. El
tablero muestra miembros, tareas, estados, dependencias, propietario, intento y
recuentos de mensajes pendientes; nunca publica el cuerpo de mensajes ni datos
privados. El dashboard muestra ese tablero en la sección «Team» cuando existe.

Para integrar cambios de tareas verificadas sin tocar el árbol de trabajo del
usuario, ejecuta explícitamente:

```
codex-wf team-stage <runId>
```

La orden toma solo tareas `done` de escritura del tablero y sus worktrees
propios del run. Antes de preparar nada valida que cada tarea tenga un
propietario miembro del equipo, que el worktree pertenezca al directorio de
worktrees del run y a una rama `codex-wf/<runId>/...`, que la base registrada
sea un commit exacto común, que los cambios estén dentro de los `paths`
declarados (incluidas mayúsculas y alias de ruta) y que no haya enlaces. Ordena
las tareas topológicamente respetando dependencias y prioridad estable y aplica
sus parches en un área temporal privada
`<run>/team-stage/<id>/checkout`. El manifiesto de recuperación se guarda
en el mismo directorio (`manifest.json`) con las validaciones explícitas, los
resultados de tests (no se ejecutan comandos de test desde datos de agentes), el
orden y los conflictos. Si hay validación inválida o conflicto, se detiene y
devuelve error indicando el manifiesto, sin mutar el árbol del usuario. La
aplicación posterior al trabajo del usuario sigue siendo una acción explícita
aparte; `team-stage` nunca modifica el árbol principal.

## Dashboard local en navegador

`codex-wf ui [runId] --port 0` sirve el dashboard de un run en
`127.0.0.1` y devuelve en la terminal la URL con el token de acceso. La
página muestra agentes, actividad, aprobaciones y resultados guardados de
hasta 2 MiB. Para resultados mayores indica que se abra `result.json`.
La página retira el token de la barra al cargar. Usa la URL original del
lanzador para volver a abrirla. Detén el servidor con Ctrl+C cuando acabes.
`panel.preferred = "web"` hace que el lanzador ofrezca el comando del dashboard.
El token nunca se envía al modelo: la URL visible para una integración no lo
incluye y el lanzador lo imprime solo en la terminal local. Si un cliente no
negocia un renderer MCP Apps o no demuestra apertura, interacción y cierre, la
vista integrada queda como texto de reserva mediante `workflow_status`,
`workflow_control` y `workflow_result`; el navegador sigue siendo una apertura
manual explícita.

El panel abre splits en tmux, Windows Terminal, WezTerm, Kitty y Zellij.
También puede abrir una consola nativa separada en Windows. WezTerm y Kitty
usan `panel.split_size`. Kitty requiere un socket de control remoto y el
layout `splits`. Zellij aplica su tamaño de panel en mosaico. En Ghostty,
VS Code y Cursor se ofrece el comando manual.

Windows Terminal abre el split con `-w 0` en su ventana más reciente. El
identificador `WT_SESSION` corresponde a la sesión de una pestaña o panel.
Con varias ventanas abiertas, ejecuta el comando manual en la ventana que
quieras usar. [Opciones de Windows Terminal](https://learn.microsoft.com/en-us/windows/terminal/command-line-arguments)

## Higiene del repositorio de desarrollo

Revisa artefactos al cerrar hitos, builds y sesiones largas. Tras comprobar CI,
limpia compilaciones de Cargo y duplicados de homes/extracciones de pruebas que
ya no se necesiten. Verifica rutas dentro del repo y procesos propios antes de
borrar; conserva código y cambios sin seguir, historial, ZIP vigente y evidencias.
`codex-wf clean` limpia runs elegibles, no el target de desarrollo; `cargo clean`
limpia este último. No recompiles inmediatamente después sin una razón nueva.
No hay una tarea programada de borrado. Los tamaños lógicos no equivalen a
compactar el VHD de Dev Drive/WSL.
