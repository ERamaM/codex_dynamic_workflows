# codex-wf: dynamic workflows para Codex

| | |
|---|---|
| **Estado** | Aprobado para implementación; lo pueden ajustar los resultados de M0 |
| **Fecha** | 2026-11-05 |
| **Base probada** | Codex CLI 0.166.0, Rust 1.99.0, Windows 11, Ubuntu 24.04 en WSL 2 |

## 1. Intención

Queremos en Codex lo que dynamic workflows ofrece en Claude Code: el modelo escribe un script, un runtime lo ejecuta en segundo plano y reparte el trabajo entre muchos agentes, y el usuario sigue el progreso sin que los resultados intermedios llenen la conversación.

El control de flujo lo decide el código, no el modelo. Eso hace que el reparto sea repetible, que escale más allá de un contexto y que se pueda reanudar sin repetir el trabajo ya hecho.

**Éxito significa** que, desde Codex en PowerShell o en WSL bash, una sola petición lanza el workflow, abre el panel al lado sin más pasos y devuelve a la sesión un informe integrado. Si se interrumpe, se puede continuar sin repetir lo ya hecho.

### Veredicto de aceptación v0.1.0

M0–M7 están implementados. El criterio compuesto anterior tiene **cumplimiento
parcial**, con evidencia y pasos pendientes en `verificacion-final.md`:

| Criterio | Evidencia / límite |
|---|---|
| Preparar y ejecutar una petición desde Codex | La petición explícita autoriza el arranque directo; sin segunda confirmación (cambio solicitado el 2026-11-09) |
| Agentes, esquema y reanudación sin repetir resultados válidos | E2E Windows y tests de motor/IPC en ambos sistemas; E2E Linux requiere login válido |
| Panel al lado y foco conservado | Órdenes/fallback, PTY y renderizado a 60/120 columnas probados; inspección visual Windows Terminal pendiente |
| Informe que vuelve a la sesión | Aviso nativo y respuesta posterior medidos en `codex-wf session`; Codex directo usa consulta `workflow_result` |
| Supervivencia al cierre del host | Se advierte si Windows deniega breakaway; no se garantiza supervivencia al cierre de cualquier host/última ventana WSL; `resume` conserva el journal |
| Instalación autocontenida | ZIP MSVC crt-static/musl; install/doctor/QuickJS/uninstall pasan en ambos sistemas, smoke completo Windows; agente Linux bloqueado por refresh del token |

Instalación de usuario: extraer todo el ZIP y ejecutar `install.cmd` o
`sh install.sh`. El ejecutable Windows no está firmado y puede producir aviso.
No se instala en la configuración real como parte de las pruebas. La distribución
nativa completa de Codex aporta sus propios helpers de sandbox; codex-wf no
añade dependencias de desarrollo ni runtimes al ZIP.

## 2. Alcance

### Objetivos
- Ejecutar scripts JavaScript con `agent`, `parallel`, `pipeline`, `phase`, `log`, `args` y `budget`.
- Dar salida estructurada validada con JSON Schema por agente.
- Reanudar ejecuciones desde un journal.
- Ofrecer un panel TUI con navegación por ejecución, fase, agente y detalle.
- Lanzar desde Codex con una skill y un servidor MCP, abriendo el panel automáticamente.
- Funcionar igual en PowerShell y en WSL bash.
- Guardar y reutilizar workflows.
- Despertar una sesión con eventos externos y temporizadores: Monitor y `/loop` (§16).
- Instalar de una vez, sin dependencias salvo Codex (§15).

### Fuera de alcance en v1
- Integrar el panel dentro de la TUI de Codex (requiere fork).
- Aprobar permisos de agentes desde el panel (requiere `app-server`; ver §7).
- La app de escritorio de Codex como entorno soportado. Si funciona, será por el fallback de ventana aparte.
- macOS y Linux fuera de WSL. No se bloquean a propósito, pero no se prueban.
- Workflows anidados de más de un nivel (§17).

### Antiobjetivos
Sería un fracaso aunque técnicamente funcione:
- Mantener un fork de Codex.
- Usar `--dangerously-bypass-approvals-and-sandbox` en cualquier camino.
- Lanzar un workflow sin petición explícita del usuario.
- Recortar cobertura en silencio: todo límite aplicado debe aparecer en el log y en el informe.
- Reutilizar `~/.codex/skills/codex-dynamic-workflows`. El usuario la descartó; solo dirige al modelo y no aporta un runner.
- Copiar código de Claude Code. Se implementa desde cero a partir del comportamiento público documentado.

## 3. Decisiones

| Decisión | Elección | Quién decide |
|---|---|---|
| Entornos | PowerShell y WSL bash | Usuario |
| Panel | TUI en un split de la terminal, abierto automáticamente | Usuario |
| Skill anterior | No se reutiliza | Usuario |
| Calidad | Análisis estático y linting en el repo | Usuario |
| Lenguaje | Rust con cargo; sin Node ni nvm | Propuesta aceptada |
| Lenguaje de los scripts | JavaScript, ejecutado en QuickJS embebido | Propuesta aceptada |
| Backend de agentes v1 | `codex exec --json` | Propuesta aceptada |
| Reanudación | Reutilizar por contenido; regla más estricta para agentes que escriben (§8) | Propuesta aceptada |
| Permisos | `meta.sandbox` como techo; `read-only` por defecto; sin `danger-full-access` (§6) | Propuesta aceptada |
| Autorización | Petición explícita; arranque directo con vista previa y token de integridad de un solo uso, también al reanudar (§9) | Cambio del usuario 2026-11-09 |
| Informe | El modelo de la sesión lo redacta a partir de un sobre estructurado (§9) | Propuesta aceptada |
| Worktrees | El script recibe su ruta; v1 no fusiona automáticamente (§6) | Propuesta aceptada |
| Distribución v1 | Zip autocontenido con binarios estáticos; sin dependencias salvo Codex | Usuario |
| Monitor y loop | En v1, si M0 confirma que se puede despertar una sesión | Usuario |
| Ejecución | Todo en un bloque, sin supervisión | Usuario |

### Por qué Rust y no Node

El rendimiento no es el motivo principal: casi todo el tiempo se pasa esperando al modelo. Los motivos son estos:

| Criterio | Rust + QuickJS | Node |
|---|---|---|
| **Aislamiento del script** | Por defecto no hay `require`, `process` ni `fetch`; el host solo expone lo que decide | `node:vm` no es una frontera de seguridad; haría falta otra capa |
| **Límites del script** | Memoria e interrupción integradas | Requiere proceso aparte o `worker_threads` |
| **Instalación** | Binario estático, sin dependencias | Hay que instalar Node, también en WSL, donde hoy no existe |
| **Procesos residentes** | Runner, MCP y panel consumen poco | Un proceso Node por cada uno |
| **Coste de desarrollo** | Mayor; compilar C en cada plataforma | Menor |

Se acepta el mayor coste de desarrollo. Codex en WSL tampoco necesita nvm: las versiones publicadas incluyen un binario `x86_64-unknown-linux-musl`.

## 4. Evidencia

Los registros M0 siguientes son históricos. El estado vigente y los gates
M1–M7 están en `verificacion-final.md`; sus antiguos pendientes de toolchain,
M6 y paquete no describen el cierre actual.

### Actualización M0 (2026-11-06)

Ver `M0-resultados.md` y `verificacion-final.md`: Windows verificado con Codex 0.166.0
(versión mínima comprobada). La toolchain Linux ya está resuelta sin sudo y M1 pasa CI
en ambos entornos; M2 está en implementación. Los gates interactivos siguen pendientes.
Se mantienen exec y el presupuesto en tokens: se observaron eventos finales y uso real.
`--worktree` no admite `--ephemeral` y no informa su ruta en JSONL: M2 gestionará árboles
propios con Git y `-C`. La desactivación `mcp_servers.<nombre>.enabled=false` está probada.
La TUI Windows mostró un formulario elicitation real y Esc devolvió cancel, sin turno
de modelo. Falta probar accept e inicio autorizado; M4 conserva elicitation como vía
preferida. No se autoaprueban herramientas. env_vars transmite las cuatro variables
de terminal en el probe Windows.
SessionEnd sí entrega el id real de la TUI tras confiar el hook por el flujo normal;
SessionStart sin turno no se observó. Las variables CODEX_THREAD_ID/CODEX_SESSION_ID
heredadas pueden pertenecer a otro hilo y no vinculan de forma segura al llamante.
En el probe MCP Windows, el fallback sin breakaway murió al cerrar Codex; los hijos
abiertos por Windows Terminal sobrevivieron. No se extrapola al runner Rust: M4
debe probar ese ciclo y exponer la degradación si no puede garantizar desacoplamiento.
queue/add despierta un hilo app-server, pero la entrega a una TUI y la asociación de sesión
no se han verificado: M6 conserva su gate y M4 su alternativa de consulta del resultado.
Actualización de cierre M4 (2026-11-07): Codex Windows 0.167.0 sí entrega
`threadId`/`sessionId` del llamante en `_meta` de tools/call y queue sin --resume
despierta la TUI inactiva. `app-server proxy` permite consultar thread/read por
WebSocket; `notLoaded` significa que no se debe enviar ni reabrir. Queue exit 0
en un hilo cerrado no produjo entrega. M6 queda habilitado con detección de
estado y metadatos por llamada; no se usan ids heredados ni hooks para inferirlo.
M4 conserva consulta explícita hasta integrar ese transporte en M6. Véanse las
evidencias y límites de plataforma en M0-resultados y verificacion-final.
El spike rmcp/QuickJS enlaza estático en Windows y musl; no se extrapola al futuro producto.

### Comprobado
- **QuickJS en Rust** (`rquickjs` 0.14, prueba desechable en Windows):
  - Un módulo ES con `await` de nivel superior ejecutó 3 llamadas asíncronas al host de 300 ms en 303 ms, es decir, en concurrencia real.
  - `require`, `process`, `fetch`, `Deno`, `std`, `os` y `setTimeout` son `undefined`.
  - Se pudo bloquear `Date.now`.
  - El manejador de interrupción detuvo `while (true) {}` y el límite de memoria detuvo una asignación sin fin.
  - El macro `async_with!` está obsoleto en 0.14; hay que usar su sustituto.
- **`codex exec`** (ayuda de 0.166.0): tiene `--json`, `--output-schema`, `-o`, `--sandbox`, `--worktree`, `--ephemeral`, `-C`, `-m` y `-c`. Lee el prompt de stdin.
- **`app-server`** (esquema de 0.166.0): tiene `thread/start`, `turn/start` con `outputSchema`, `turn/interrupt`, `item/*` y `thread/tokenUsage/updated`. `dynamicTools` solo aparece en el esquema experimental.
- **`codex queue`** existe: "Queue a message for an existing session".
- **Dependencias**: `ratatui` 0.30, `crossterm` 0.29 y `rmcp` 3.9 están publicadas.
- **WSL de este equipo**: Ubuntu 24.04. No tiene `cargo`, `gcc` ni Node; `codex` apunta al shim de npm de Windows y `codex --version` no devolvió nada. Tiene `tmux`, `git` y `wt.exe` en el PATH. Existe `~/.codex/auth.json`, sin validez comprobada.

### Sin comprobar (lo resuelve M0)
1. Formato exacto de los eventos de `codex exec --json` y si incluye tokens y llamadas a herramientas.
2. Si `$workflow` invoca una skill en la TUI de Codex 0.166.0.
3. Si una herramienta MCP puede pedir aprobación al usuario mediante elicitation.
4. Si `codex queue` entrega el aviso a una sesión abierta y cómo se conoce el id de esa sesión desde el MCP.
5. Si `WT_SESSION` llega a WSL y al servidor MCP mediante `env_vars`.
6. Si `wt.exe -w 0 split-pane` funciona desde un proceso MCP y desde WSL, y si `move-focus` devuelve el foco.
7. Si el sandbox de Codex afecta a los procesos que lanza el servidor MCP.
8. Qué reglas de límite de la API aparecen con 6 y con 16 agentes simultáneos.
9. Qué hace `--worktree`: dónde crea el árbol, si los eventos informan de la ruta, quién lo limpia y qué ocurre fuera de un repo Git.
10. Si el runner sobrevive de verdad al cierre de Codex (en Windows, posibles Job Objects del padre) y al cierre de la última ventana de WSL. Si WSL lo detiene, se acepta el estado `interrupted`.

**Criterio para cambiar a `app-server`:** solo si `exec --json` no permite saber que un agente sigue vivo o cómo terminó. Si faltan tokens o llamadas a herramientas, el panel muestra esos datos como no disponibles y `budget.total` queda en `null`; el límite de coste deja de existir y debe indicarse.

## 5. Arquitectura

```text
Sesión de Codex
   │  $workflow → skill escribe el script
   ▼
codex-wf mcp (stdio) ── workflow_start ──► arranque directo solicitado
   │ lanza desacoplado                │
   ▼                                  ▼
codex-wf runner <runId>         wt / tmux split
   ├─ QuickJS (script)                │
   ├─ planificador y límites          ▼
   ├─ journal + eventos ──lee──► codex-wf watch <runId>
   ├─ canal de control ◄─órdenes──────┘
   └─ N × codex exec --json
```

Un único binario, `codex-wf`:

| Subcomando | Función |
|---|---|
| `mcp` | Servidor MCP por stdio que Codex lanza |
| `runner <runId>` | Proceso desacoplado que ejecuta una ejecución |
| `watch [runId]` | Panel TUI |
| `run <script>` | Muestra la vista previa y ejecuta directamente, sin leer confirmación; `--yes` solo es compatibilidad y no cambia el comportamiento |
| `list`, `status`, `stop`, `pause`, `continue`, `resume` | Control sin TUI. `continue` quita la pausa; `resume` reanuda desde el journal |
| `install`, `uninstall` | Registra MCP y skill en el entorno actual |
| `doctor` | Diagnostica Codex, terminal, permisos y rutas |
| `clean` | Borra a petición ejecuciones antiguas; nunca activas ni worktrees con cambios |

**Regla central: cada entorno es independiente.** Un Codex en PowerShell usa el binario, la configuración y el estado de Windows; uno en WSL usa los de Linux. No se invocan binarios ni se comparte estado entre ambos. El único cruce permitido es `wt.exe` desde WSL para abrir el panel.

La división en crates queda a criterio de quien implemente, con una condición: el motor debe poder probarse sin lanzar procesos ni usar la red, mediante un backend falso.

## 6. API de scripts

```js
export const meta = {
  name: 'audit-endpoints',
  description: 'Audita endpoints',
  sandbox: 'read-only',
  phases: [{ title: 'Scan' }, { title: 'Review' }],
};

phase('Scan');
const { files } = await agent('Lista los archivos de rutas', {
  schema: FILES_SCHEMA,
});
const reviews = await pipeline(
  files,
  (file) => agent(`Revisa ${file}`, { phase: 'Review', label: file, schema: FINDINGS }),
);
return reviews.filter(Boolean);
```

- **`agent(prompt, opts?)`**. Opciones: `label`, `phase`, `schema`, `model`, `effort`, `isolation: 'worktree'`, `sandbox`, `stallMs` y `agentType` (§17).
  - Sin `schema` devuelve texto; con `schema`, el objeto validado.
  - Devuelve `null` si el agente se detiene o falla de forma irrecuperable.
  - Con `isolation: 'worktree'` devuelve `{ result, worktree: { path, branch, changed } }`, para que un agente posterior pueda revisar o integrar ese trabajo. v1 no fusiona automáticamente: integrar es tarea de un agente del script o del usuario. Sin M0 favorable, `isolation` se retira de v1.
  - `sandbox` admite `read-only` o `workspace-write` y no puede superar `meta.sandbox`; si lo supera, `agent()` lanza un error. Con `isolation`, `meta.sandbox` debe ser `workspace-write`.
- **`meta.sandbox`**. Techo de permisos que aprueba el usuario. Por defecto, `read-only`. `danger-full-access` se rechaza antes de arrancar.
- **`pipeline(items, ...stages)`**. Cada elemento avanza sin esperar a los demás. Cada etapa recibe `(prev, item, index)`. Si una etapa lanza un error, ese elemento pasa a `null` y omite el resto.
- **`parallel(thunks)`**. Espera a todos. Un fallo pasa a `null`; la llamada nunca rechaza.
- **`phase(title)`, `log(message)`, `args`**. Agrupan agentes, informan al usuario y reciben la entrada.
- **`workflow(nombre | { scriptPath }, args?)`**. Ejecuta otro workflow como parte de este y devuelve su resultado (§17).
- **`budget`**. `total`, `spent()` y `remaining()`, en tokens. `total` viene del parámetro `budget` de `workflow_start`; sin él, es `null` y no hay límite. Lo gastado se acumula entre reanudaciones. Superar `total` hace que el siguiente `agent()` lance un error; los agentes activos pueden excederlo al terminar.
- **`return`** en el nivel superior es el resultado de la ejecución. Como un módulo ES no admite `return`, el host debe envolver el cuerpo para permitirlo.

### Restricciones del entorno de scripts
- Solo JavaScript, sin `import` ni acceso a archivos, red o procesos; todo eso lo hacen los agentes.
- `Date.now()`, `Math.random()` y `new Date()` sin argumentos lanzan un error, porque romperían la reanudación.
- Sin temporizadores.
- `meta` debe ser un literal puro y leerse sin ejecutar el script.
- Límites por defecto: 64 MiB de memoria y detención de bucles que no ceden el control.

### Límites

| Límite | Por defecto | Configurable |
|---|---|---|
| Agentes simultáneos | `max(1, min(6, CPUs - 2))` | Hasta 16 |
| Agentes por ejecución | 1000 (fijo) | No |
| Elementos en `parallel` o `pipeline` | 4096; más es un error | No |
| Aviso de ejecución grande | Más de 25 agentes; informa en log, panel e informe, sin bloquear | Sí |
| Parada por inactividad | 10 min sin eventos; hasta 2 reintentos | Con `stallMs` |

El valor de 6 es la opción conservadora; M0 lo contrasta con los límites de la API. Los valores configurables viven en `~/.codex-wf/config.toml`.

## 7. Ejecución de agentes

Todo acceso a Codex pasa por una interfaz `AgentBackend` con eventos normalizados, para poder añadir `app-server` sin tocar el motor.

```text
codex exec --json --sandbox <modo> -C <cwd> [--output-schema <archivo>]
           [--worktree] [-m <modelo>] [-c model_reasoning_effort=...]
           -c mcp_servers.codex-wf.enabled=false
```

- **Prompt por stdin**, nunca como argumento, para evitar problemas de comillas y de longitud en Windows.
- **Sin recursión:** los agentes se lanzan con el MCP de `codex-wf` desactivado.
- **Permisos:** `sandbox` es `read-only` por defecto y `workspace-write` si se pide. Una acción no permitida hace fallar al agente y el motivo se muestra en el panel.
- **Esquemas:** validación local del JSON. Si no es válido, hasta 3 reintentos con el error en el prompt.
- **Windows:** el `codex` de npm es un shim `.cmd`; hay que lanzarlo correctamente sin pasar el prompt por el shell. Para parar un árbol de procesos se usan Job Objects.
- **Linux:** grupos de procesos con `setsid`.
- **Entorno:** `doctor` e `install` deben rechazar un `codex` de WSL que apunte a `/mnt/c/...`.

`app-server` queda fuera de v1 porque es experimental. Se adoptaría para aprobar permisos desde el panel o si se cumple el criterio de §4.

## 8. Persistencia y reanudación

```text
~/.codex-wf/
├── config.toml
├── runs/<runId>/
│   ├── script.js      meta.json     args.json
│   ├── journal.jsonl  events.jsonl  result.json
│   └── agents/<agentId>.jsonl
└── workflows/<name>.js        (personales)
<repo>/.codex-wf/workflows/    (de proyecto; tienen prioridad)
```

### Semántica
- Cada `agent()` tiene como clave un hash de su prompt y sus opciones normalizadas, más su número de aparición entre llamadas con el mismo hash.
- El journal registra el inicio y el final de cada agente. Se escribe con `fsync` al terminar un agente y tolera una última línea truncada.
- Journal y eventos no forman una transacción de dos archivos: el journal es
  write-ahead. Si falla el append del evento, se informa el error. Al adquirir de
  nuevo la lease de RunSink se recuperan los finales ausentes desde el journal,
  una sola vez; resultados incompatibles fallan por corrupción. Hasta recuperar
  la lease el log puede estar incompleto y no acredita el estado de los agentes.
- Al reanudar, los finales del journal conservan su total de tokens; para inicios
  sin final se suma el uso conocido de events.jsonl, sin contar dos veces finales.
  Solo se recupera uso efectivamente registrado, nunca uso desconocido tras una muerte.
- **Agentes `read-only`:** al reanudar, se reutiliza cualquier resultado correcto con la misma clave, sin importar el orden. Los fallidos, interrumpidos o sin coincidencia se ejecutan. Como los resultados previos forman parte de los prompts siguientes, un cambio se propaga solo a los agentes que dependen de él.
- **Agentes `workspace-write` sin worktree:** comparten el árbol de trabajo, así que su resultado depende de lo ocurrido antes. Tras la primera ejecución real de uno de ellos, ningún agente de este tipo iniciado después reutiliza resultados.
- **Agentes con worktree:** se reutilizan por clave si su worktree sigue existiendo y sin cambios desde el resultado guardado.
- Un agente interrumpido a medias con `workspace-write` puede dejar ediciones parciales. Antes de reanudar, la vista previa debe avisar si el árbol tiene cambios sin confirmar.
  Si el journal conserva un inicio sin final de una escritura compartida, se invalida conservadoramente la reutilización de escrituras compartidas desde el principio, incluso si el script nuevo omite esa llamada. Así no se reutilizan resultados anteriores sobre un árbol posiblemente alterado.
- Un mismo script con los mismos `args` y sin fallos debe dar un 100 % de aciertos.
- Si no hay journal, el error es `nothing to resume`.

**Identidad:** reanudar conserva el `runId` y añade al mismo journal y a `events.jsonl`. Un bloqueo impide dos runners sobre una misma ejecución; si no se puede obtener, el error lo indica. Un script editado se guarda como nueva revisión junto al anterior, y se aplican las mismas reglas de reutilización.

**El runner está pensado para sobrevivir al cierre de Codex**, a confirmar en M0. Si el proceso muere, por ejemplo al apagarse WSL, la ejecución queda como `interrupted` y se reanuda desde el journal.

Límite v1 medido al cerrar M7: SIGKILL sobre el runner Linux conserva el journal
y permite reutilizar el agente terminado, pero puede dejar vivo el hijo que
estaba en curso. Se comprobaron y terminaron solo los auxiliares propios del
probe. Tras una muerte forzada externa se requiere revisar los hijos de esa
ejecución antes de reanudar; no se usa un PID histórico para matar procesos.
La cancelación normal mediante stop sí termina el árbol. No se presenta este
fixture sin modelos como un E2E Codex Linux autenticado.

Una ejecución `completed` solo se reanuda con `--force`, o `force: true` por MCP. Los worktrees de agentes sin cambios se eliminan; los que tengan cambios se conservan y se indican en el informe.

Decisión M2 basada en ejecución real: Windows puede denegar `CREATE_BREAKAWAY_FROM_JOB`
incluso fuera del sandbox. En ese caso se arranca con `DETACHED_PROCESS` y grupo propio,
sin solicitar breakaway; queda un aviso persistente en eventos y resultado de que el job
del anfitrión puede interrumpirlo. No se promete supervivencia al cierre de ese anfitrión.
El runner se reanuda desde el journal. Los worktrees propios usan HEAD separado, sin crear
ramas; conservan también commits aunque el árbol quede limpio. Su reutilización compara
HEAD, diferencias de índice/árbol y contenido de archivos no seguidos, con snapshot persistido.
Incluye archivos ignorados y los conserva si son el único cambio. Las operaciones
Git internas usan un directorio privado vacío para core.hooksPath y desactivan
core.fsmonitor. La inspección posterior usa el gitdir registrado al crear el worktree
y conserva el árbol si cambia su gitfile. Los demás helpers y filtros configurados
siguen siendo parte de la configuración confiada del host.

## 9. Integración con Codex

**Skill `$workflow`**: indica cómo escribir scripts, recoge los patrones de calidad (verificación adversarial, bucle hasta agotar, crítico de completitud) y exige petición explícita del usuario. No ejecuta nada por sí misma.

**Herramientas MCP**:

| Herramienta | Función |
|---|---|
| `workflow_prepare` | Recibe `script`, `script_path` o `name`, más `args`, `cwd`, `budget` y `resume_from`. Valida y guarda el script, y devuelve la vista previa y un token de un solo uso |
| `workflow_start` | Recibe el token y la vista previa exacta. Arranca directamente y devuelve `runId`, sin elicitation |
| `workflow_status`, `workflow_result` | Estado y sobre de resultado |
| `workflow_stop`, `workflow_pause`, `workflow_continue` | Control. `workflow_continue` solo quita la pausa |
| `workflow_open` | Vuelve a abrir el panel |
| `workflow_list`, `workflow_save` | Ejecuciones y guardado |

**Arranque directo solicitado (2026-11-09):** la petición explícita del usuario es
la autorización. No existe un modo alternativo ni una segunda confirmación humana
para workflows. Preparar muestra nombre, descripción, fases, techo de sandbox,
ruta y reutilización; start valida caller, token de un solo uso, caducidad y
huella exacta. No se usa elicitation para workflows, ni se modifican políticas
reales de Codex. La CLI y resume funcionan igualmente sin entrada estándar.
Los presupuestos de tokens están desactivados por defecto; solo se añaden ante
un límite explícito del usuario. Los formularios de monitor/loop son independientes.

Las operaciones MCP por id y el listado comprueban la propiedad de la ejecución.
En sesión alojada se usa el host y el hilo verificados. En modo directo se usa
la conexión más el hilo cuando el cliente lo proporciona. Guardar requiere una
ejecución propia ya arrancada. La CLI local permite acceder al estado persistido
después de que cierre una conexión MCP directa.

**Resultado**: `workflow_result` devuelve un sobre con `result` (el valor del script), `status`, agentes por estado, límites aplicados, fallos, worktrees conservados, tokens y rutas. Por encima de 64 KiB, `result` se sustituye por su ruta en disco. El informe integrado lo redacta el modelo de la sesión a partir del sobre, siguiendo la skill, y debe mencionar siempre límites y fallos.

**Aviso al terminar**: el canal de sesión alojada de M6 encola id/estado cuando
el hilo queda idle y sigue vivo. En Codex directo no hay canal comprobado para
despertar un hilo en reposo. Corrección2026-11-08: prepare/start exponen esa
diferencia y `workflow_wait` recibe el resultado en el turno actual, hasta50s
por llamada. La skill mantiene esa recepción hasta20 esperas, salvo pausa,
prepared, interrupción o detach explícito. El timeout/cancelación de la espera
no afecta al runner. No se confunde retorno de herramienta con aviso push;
§1 sigue parcial para notificaciones de Codex directo tras terminar el turno.

`doctor` avisa si sigue instalada la skill anterior `codex-dynamic-workflows`, ya que podría competir con `$workflow`.

## 10. Apertura del panel

El servidor MCP, no el modelo, decide y lanza el panel:

| Situación | Acción |
|---|---|
| tmux activo (`TMUX`) | `tmux split-window -h codex-wf watch <runId>` |
| WSL en Windows Terminal | `wt.exe -w 0 split-pane -V --size 0.45 wsl.exe -d <distro> --cd <cwd> -- codex-wf watch <runId>` |
| PowerShell en Windows Terminal | `wt.exe -w 0 split-pane -V --size 0.45 -d <cwd> codex-wf watch <runId>` |
| PowerShell sin Windows Terminal | Nueva ventana |
| WSL sin Windows Terminal ni tmux | Sin ventana: se devuelve el comando para abrir el panel a mano |
| Nada de lo anterior funciona | El workflow continúa y se devuelve ese mismo comando |

Tras el split, el foco debe volver a Codex (`move-focus`). No abrir el panel nunca hace fallar la ejecución. `install` añade `WT_SESSION`, `WSL_DISTRO_NAME`, `TMUX` y `TMUX_PANE` a `env_vars` del servidor MCP.

## 11. Panel TUI

```text
┌ audit-endpoints ────────── ● running  02:41  84k tokens  6/9 ┐
│ ✓ Scan     1/1                                               │
│ ▶ Review   3/8                                               │
│   ✓ auth.ts                                                  │
│   ● users.ts     2 tools   12k                               │
│   ● admin.ts     5 tools   20k                               │
│   ✗ legacy.ts    failed: sandbox denied write                │
│ ○ Verify   0/?                                               │
├──────────────────────────────────────────────────────────────┤
│ ↑↓ mover  Enter entrar  Esc atrás  f filtro  p pausa  x parar│
└──────────────────────────────────────────────────────────────┘
```

**Vistas**: lista de ejecuciones (se omite si solo hay una), progreso por fases, agentes de una fase y detalle (modelo pedido, prompt, actividad reciente, herramientas con su resultado, resultado final, tokens). Los agentes se pueden seleccionar directamente en la vista de fases (§17).

| Tecla | Acción |
|---|---|
| `↑` `↓` | Seleccionar |
| `Enter` `→` | Entrar; en el detalle, expandir |
| `Esc` `←` | Atrás |
| `j` `k` | Desplazar el detalle |
| `f` | Filtrar por estado |
| `p` | Pausar o reanudar: deja de lanzar agentes; los activos terminan |
| `x` | Parar el agente o la ejecución; pide confirmación para la ejecución |
| `r` | Reiniciar el agente activo |
| `s` | Guardar como workflow de proyecto o personal |
| `q` | Cerrar el panel; la ejecución sigue |

**Comportamiento**:
- El panel lee `events.jsonl` y envía órdenes por el canal de control (named pipe en Windows, socket Unix en Linux).
- Cerrarlo no afecta a la ejecución, y reabrirlo reconstruye el estado por completo desde los archivos.
- Sin runner vivo, funciona en solo lectura.
- Debe verse bien en un split de 60 columnas y no depender solo del color para indicar estados.

## 12. Calidad y buenas prácticas

Una sola orden, igual en PowerShell y bash, y por eso en Rust: `cargo xtask`.

| Orden | Contenido | Cuándo |
|---|---|---|
| `cargo xtask check` | `fmt --check` y `clippy -D warnings` | Hook pre-commit |
| `cargo xtask ci` | Lo anterior, tests, `doc -D warnings` y `cargo deny` | Antes de integrar y en CI |

**Reglas** (ya configuradas en este repo):
- `unsafe_code = "forbid"` en todo el workspace, que no se puede relajar por módulo. Para Job Objects se prefiere un crate externo que lo encapsule. Si no sirve, se crea un crate propio mínimo que repita los demás lints.
- Clippy con `all` en error y `pedantic` en aviso. `unwrap`, `expect`, `panic`, `todo` y `dbg!` están prohibidos fuera de tests.
- `cargo deny` para licencias, vulnerabilidades, crates duplicados y orígenes.
- Toolchain fijada en `rust-toolchain.toml`, `Cargo.lock` versionado y `--locked` en CI.
- CI en Windows y Ubuntu.

**Pruebas exigidas**:
- Motor y journal, con backend falso: orden, fallos, reanudación y escrituras truncadas. Pruebas de propiedades (`proptest`) para la reanudación con distintos órdenes de finalización: ningún agente `read-only` correcto se repite y ningún `workspace-write` reutiliza resultados tras una ejecución real anterior.
- Scripts hostiles: bucle infinito, exceso de memoria, intento de escapar del entorno.
- Adaptador de Codex: fixtures de eventos reales capturados en M0, más una prueba por versión de Codex fijada.
- Panel: `TestBackend` de ratatui con snapshots (`insta`), incluida la anchura de 60 columnas.
- Fin a fin: PowerShell y WSL. Consumen cuota, así que se ejecutan solo al cerrar los hitos indicados en `specs/README.md`.

**Ubicación**: el repo vive en un Dev Drive (`$env:CODEX_WF_REPO`) y, en WSL, en `~/code/dynamic_workflow`. Ni `target/` ni datos de ejecución deben estar en una carpeta sincronizada. `cargo xtask` y `doctor` avisan si detectan OneDrive.

## 13. Hitos

| Hito | Contenido | Aceptación |
|---|---|---|
| **M0: Verificación** | Resolver §4, capturar fixtures y preparar WSL | Cada punto queda confirmado o se decide su alternativa en este documento |
| **M1: Motor** | QuickJS, API, planificador y journal con backend falso | Tests de reanudación y de scripts hostiles en verde en ambos entornos |
| **M2: Agentes** | Backend `codex exec` y `codex-wf run` | Workflow real de 3 agentes con esquema, parada y reanudación en PowerShell y WSL |
| **M3: Panel** | `watch` con todas las vistas y controles | Seguir, pausar y parar una ejecución real; cerrar y reabrir sin perder estado |
| **M4: Integración** | MCP, skill, `install`, `doctor`, split y aviso | Desde Codex en ambos entornos, una petición lanza, abre el panel y devuelve el informe |
| **M5: Acabado** | Workflows guardados, `budget`, documentación | Un workflow guardado se reutiliza con `args` tras reiniciar Codex |
| **M6: Monitor y loop** | Despertar la sesión con eventos y temporizadores | Un evento despierta una sesión inactiva; `$loop` dispara y se detiene |
| **M7: Empaquetado** | Zip con binarios estáticos e instalación única | Instalación limpia sin herramientas de desarrollo, en ambos entornos |

Cada hito se integra con `cargo xtask ci` en verde. El orden permite tener valor real desde M2, sin depender aún de la integración.

## 14. Riesgos

| Riesgo | Mitigación |
|---|---|
| Codex cambia eventos o flags | `AgentBackend`, fixtures, versión mínima comprobada por `doctor` |
| Límites de la API con muchos agentes | Concurrencia conservadora, reintentos con espera, ejecución `paused` si se agota la cuota |
| Consumo elevado de cuota | Aprobación previa, aviso de tamaño, `budget` |
| Sin copia automática fuera de OneDrive | Añadir un remoto Git privado; hoy no existe |
| Poco espacio en `C:`, que aloja el VHDX dinámico | Vigilar el espacio libre, usar `clean` y `cargo clean` |
| Reutilizar un resultado obsoleto de un agente que escribe | Regla estricta de §8, aviso de árbol con cambios y pruebas de propiedades |
| Compilar C de QuickJS en WSL | `build-essential` y `musl-tools`, solo para desarrollar |
| Una sesión despierta gasta cuota sin supervisión | Aprobación, caducidad de 7 días, `max_wakes`, y nunca reabrir una sesión cerrada |
| Inyección de prompts mediante eventos | Marca de evento externo e instrucciones en las skills; reduce el riesgo, no lo elimina |

## 15. A criterio de quien implemente

División en crates, formato interno de eventos y journal, generación de `runId`, algoritmo de hash, biblioteca del canal de control, parser usado para extraer `meta`, valores de reintentos y detalles visuales del panel que respeten §11.

## 15 bis. Autocontenido

El usuario debe poder instalarlo de una vez. Para **usarlo** solo hace falta Codex; Git, Windows Terminal y tmux amplían funciones, pero no son obligatorios. Rust, el compilador de C y `musl-tools` solo se necesitan para desarrollar.

Un único zip incluye binarios estáticos para Windows y Linux, con skills y plantillas embebidas. `install` se copia a `~/.codex-wf/bin/` y registra todo en el entorno actual, sin descargar nada. Ver M7.

## 16. Monitor y loop

**Decisión de implementación M6 (2026-11-07):** Codex 0.167.0 mantiene un hilo
idle después de desconectar su frontend. Para cumplir el cierre sin esperar al
daemon, M6 se limita a sesiones lanzadas con `codex-wf session`: app-server/socket
dedicados y TUI --remote, con lease del launcher mientras viva su frontend.
No se usa el daemon global ni se modifica la configuración real durante pruebas.
Los tools de monitor/loop rechazarán una sesión sin ese host; los workflows normales
siguen disponibles en Codex directo con consulta de resultados. Identidad de hilo
sale de tools/call, host del entorno propio del launcher, nunca de args del modelo.
La entrega consulta thread/read y encola por thread/queue/add, sin thread/resume
ni --resume. Guard liberado, estado cerrado/desconocido o error impiden enviar.
Biblioteca/codec, launcher y herramientas implementados en M6 T4. El frontend
hereda el grupo foreground Unix; un supervisor separado observa el lease del
launcher y detiene el servidor al perderlo. Cierre normal y abrupto del launcher
probados en Windows sin auth; Linux nativo con modelo sigue pendiente de login.
M6 requiere el protocolo verificado 0.167.0; exec/workflows conservan base 0.166.0.

Monitor y `/loop` comparten una misma pieza: algo externo despierta la sesión con un mensaje.

- **Monitor:** un comando en segundo plano; cada línea de stdout es un evento. Agrupa en 200 ms, limita el exceso de eventos y expira a los 30 min como máximo, tras lo cual se puede volver a activar.
- **Loop:** `$loop 5m <prompt>` es recurrente y `$loop <prompt>` deja que el modelo elija la siguiente espera. También hay recordatorios y cron de 5 campos.

**Garantías:**
- Solo dispara con la sesión libre, y nunca reabre una sesión cerrada.
- Cada monitor y cada loop pide aprobación.
- Los eventos llegan marcados como externos: son datos, no instrucciones.
- Hay caducidad y límite de despertares, para contener el gasto.

**Viabilidad:** depende de M0, Tarea 6. Si no hay forma de despertar una sesión, M6 no se construye. El plan está en [`M6-monitor-loop.md`](M6-monitor-loop.md).

## 17. Inspección y composición

Añadido el 2026-11-07. Plan: [`M8-inspeccion-y-composicion.md`](M8-inspeccion-y-composicion.md).

**Por qué.** Al usar v0.1.0, el panel no permitía ver qué hacía un agente en curso ni con qué modelo trabajaba, y `Enter` no llegaba directamente a un agente. Además, cada script repetía sus roles y no podía reutilizar otros workflows. La revisión de código, la tarea que más se quiere repetir, tampoco venía incluida.

### Decisiones

| Decisión | Elección | Quién decide |
|---|---|---|
| Alcance | Las cuatro mejoras del panel, `agentType`, `workflow()` y `code-review`, solo como specs; implementa Codex | Usuario |
| Revisión de código | Reimplementada como workflow con niveles `low` a `max`, sin `ultra` | Usuario |
| Roles a portar | Los de Claude Code que tengan sentido: `general-purpose`, `explore`, `plan`, más `code-reviewer` | Usuario, con concreción propuesta |
| Registro de tipos | Propio, en `.codex-wf/agents/`; sin `--profile` | Propuesta |
| Reanudar | Hijos y tipos usan la copia guardada en la ejecución | Propuesta |
| Aislamiento de hijos | Runtime propio y solo JSON entre padre e hijo | Propuesta, tras revisión |
| Votos de verificación | Mayoría sobre N; un fallo nunca descarta un hallazgo | Propuesta, tras revisión |
| Nivel por defecto | `medium` | Propuesta |
| Instrucciones de agentes incluidos | Escritas desde cero | Propuesta |

### Actividad y modelo

- `exec --json` entrega ítems completos, no texto carácter a carácter. La actividad se actualiza por ítem, y no se finge streaming.
- El panel muestra el modelo **pedido**. El heredado se lee de la configuración y se marca como no confirmado, porque el evento `thread.started` no informa del modelo, salvo que M8 Tarea 1 demuestre lo contrario.
- `events.jsonl` guarda fragmentos acotados; la traza completa sigue en `agents/<id>.jsonl`.

### `agentType`

Es un rol con nombre definido en un archivo: instrucciones y, opcionalmente, modelo, esfuerzo y sandbox. Búsqueda: proyecto más cercano, personal e incluidos.

- El tipo nunca supera `meta.sandbox`. Una definición que pida `danger-full-access` falla al cargar.
- Las instrucciones se anteponen al prompt por stdin.
- La definición forma parte de la clave de reanudación; sin tipo, las claves no cambian.
- No limita herramientas: `codex exec` no ofrece una vía comprobada, y el sandbox sigue siendo el control real.

### `workflow()`

Un hijo se ejecuta en su propio runtime de QuickJS, en el mismo hilo, y solo cruza JSON con el padre. Comparte concurrencia, contador de agentes, presupuesto y cancelación. Solo admite un nivel.

- El aislamiento es una frontera, no una comodidad: con un contexto compartido, un hijo podría alterar prototipos y hacer que el padre lanzara agentes con su propio techo. Por eso, un repositorio puede aportar un hijo sin heredar los permisos del padre.
- El techo efectivo de un agente del hijo es el menor entre padre e hijo.
- Lo que el padre haga con el resultado sigue siendo cosa suya: ese texto puede influir en sus prompts, como el de cualquier agente.
- `scriptPath` debe quedar dentro del `cwd`.
- La vista previa anuncia los hijos y tipos estáticos con origen y SHA-256. El
  arranque y la primera resolución rechazan cambios en esas referencias. Las
  referencias dinámicas se resuelven al ejecutar con el techo de sandbox aprobado.
- Esto no contradice "ningún workflow arranca sin aprobación": el hijo forma parte del workflow aprobado, y la vista previa advierte de que puede lanzar otros.

### `code-review`

Es un workflow incluido en el binario y de solo lectura. Uno de proyecto o personal con el mismo nombre lo reemplaza y puede declarar otro sandbox; la vista previa lo advierte con su origen y su sandbox, y esa aprobación es la garantía. Las tablas de niveles y de votos están en M8, Tarea 8. Reimplementa el comportamiento público de `/code-review` sin copiar su contenido, conforme a §2. `ultra` queda fuera porque se ejecuta en la nube de Anthropic.

Un fallo de agente o un límite aplicado nunca se presenta como "sin hallazgos": `status` será `incomplete`.
