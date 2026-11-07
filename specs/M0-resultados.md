# M0: resultados y límites de la evidencia

## Extensión M8 T1: captura de actividad (2026-11-07)

Una sola ejecución Windows por `AgentBackend`, con CODEX_HOME privado temporal,
workspace-write solicitado, modelo configurado gpt-6.1-sol y esfuerzo xhigh.
El capturador ignorado se ejecutó con CODEX_WF_E2E=1 y terminó en25,15 s.
La aceptación de xhigh significa que CLI no lo rechazó; no se afirma esfuerzo
efectivo porque no hay ese campo en los eventos.

La captura real `fixtures/windows/exec-activity.jsonl` tiene cinco registros:
thread.started, turn.started, dos mensajes de agente y turn.completed.
`thread.started` solo contiene type/thread_id. Los mensajes contienen id/type/text.
`turn.completed.usage` incluye input_tokens, cached_input_tokens,
cache_write_input_tokens, output_tokens y reasoning_output_tokens. Este último
es un contador, **no texto de razonamiento** ni confirmación de modelo.

**D8-actividad:** la política rechazó lectura y ambos comandos; apply_patch fue
rechazado por sandbox de solo lectura, pese a workspace-write solicitado. No hay
eventos de esas herramientas en stdout y created.txt no existe. No se deduce
que esos campos no existan en el protocolo, ni se fabrica una captura positiva.
No se usa bypass, se ignoran reglas ni se repite el turno para forzar cobertura.
Auth temporal retirada en finally; reportes/diagnósticos bajo
`.test-homes/m8-activity-windows/`, y recibo saneado en specs/evidence.

Para implementar el parser sin inventar valores se contrastó el
[esquema oficial de exec0.167.0](https://raw.githubusercontent.com/openai/codex/rust-v0.167.0/codex-rs/exec/src/exec_events.rs):
command_execution declara command, aggregated_output, exit_code y status;
file_change declara changes (path/kind) y status; reasoning declara text;
todo_list declara items (text/completed). Estos datos se mostrarán **solo cuando
un evento los traiga**. Los tests sintéticos se identificarán como tales y no
se presentarán como otra ejecución real.

Decisiones: Activity Message procede de los dos mensajes reales; Reasoning/Plan
y detalles de herramientas son capacidades opcionales del protocolo, cuya
aceptación nativa queda limitada por D8. Modelo heredado permanece sin confirmar.
Linux: auth real tiene mtime2026-04-23, anterior al smoke de refresh rechazado;
no se gasta otra ejecución intentando superar D2.

Fecha: 2026-11-05/06. Codex Windows `0.166.0`; Rust `1.99.0`.
M0 **verificado automáticamente**, con pasos interactivos pendientes documentados.
El bloqueo inicial de toolchain WSL se resolvió con instalación local sin sudo.

## Reanudación (2026-11-06, evidencia posterior al registro inicial)

Rust 1.99.0, GCC y musl funcionan en WSL desde el sysroot del usuario. CI completo
sobre 9f28bc1 pasa en Linux; el spike musl release es estático según ldd y ejecuta QuickJS.
Codex Linux 0.166.0 y cargo-deny 0.20.2 se descargaron de releases oficiales verificando
sus SHA-256. Las capturas Linux reales muestran autenticación caducada: login status no
garantiza que exec funcione. Se requiere login para E2E, no para el motor sin procesos/red.
Scripts y fixtures están versionados por separado por entorno. El bloqueo técnico de M0
queda superado; las secciones siguientes conservan la evidencia inicial y sus limitaciones.

Los comandos y salidas revisadas están en `spikes/m0/evidence.json`.
Las capturas JSONL reales están en `crates/wf-codex/tests/fixtures/windows/`.
`spikes/m0/private/` contiene las capturas de diagnóstico locales excluidas de Git.
Todas las llamadas usan un CODEX_HOME aislado. Se copió auth.json sin imprimir su contenido;
no se editó la configuración original ni se instalaron skills en ella.

## T1: entornos

- Windows: ejecutable nativo encontrado bajo la instalación npm, evitando el shim.
  `codex --version`: `codex-cli 0.166.0`. `codex login status` en home aislado: `Logged in using ChatGPT`.
- WSL: `wsl.exe -d Ubuntu -e bash -lc 'command -v cargo; command -v musl-gcc; command -v codex; codex --version; codex login status; df -h /'`.
  En sandbox: `Wsl/Service/E_ACCESSDENIED`; con escalación: no cargo ni musl-gcc;
  codex apunta a `/mnt/c/.../npm/codex`, falla `exec: node: not found`.
- No existen los ejecutables comprobados en `~/.cargo/bin/cargo`, `~/.local/bin/codex`,
  `/usr/bin/gcc` ni `/usr/bin/musl-gcc`. Falta la preparación que M0 atribuye al usuario.
- Clone local prescrito creado en `~/code/dynamic_workflow`. El origin local que crea
  `git clone` es el del comando prescrito, no se añadió ningún remoto de red.
- `cd ~/code/dynamic_workflow && cargo xtask ci`: ejecutado con escalación,
  `bash: cargo: command not found`. No se invocó ningún binario Windows para sustituirlo.

## T2: exec y eventos

Base ejecutada: `codex exec --json --sandbox read-only --ephemeral --skip-git-repo-check -C <SCRATCH> -`.
Prompts por stdin. Variantes, tiempos y códigos exactos en `evidence.json`.

| Prueba | Resultado observado |
|---|---|
| `Responde OK` | exit 0; thread.started, turn.started, item.completed/agent_message, turn.completed |
| `--output-schema <schema.json>` | exit 0; texto final `{"ok":true}` |
| Herramienta de shell | Bloqueada por política; solo mensajes del agente. No prueba ejecución de la herramienta |
| Escritura read-only | Bloqueada por política; el agente informa `blocked by policy`. No confundir con éxito de escritura |
| `-m wf-m0-invalid-model` | exit 1; error y turn.failed: modelo no soportado con cuenta ChatGPT |
| terminate tras 2 segundos | exit 1; thread.started/turn.started sin final. El consumidor debe tratarlo como interrumpido |
| MCP ping | item.started/completed de tipo mcp_tool_call con server, tool, arguments, status y error; denegado por aprobación |

Tokens: `turn.completed.usage.input_tokens`, `cached_input_tokens`, `output_tokens`
y otros campos observados en la fixture. El presupuesto en tokens sigue siendo viable.
La ausencia de eventos de herramienta de shell en estas pruebas no demuestra ausencia en el protocolo.

Decisión: mantener `exec --json`. El proceso es observable por el host y el éxito/fallo
se distingue por eventos finales y código de salida. No hay motivo demostrado para cambiar a app-server.
Fixtures revisadas: JSON válido, sin autenticación ni credenciales; rutas sustituidas cuando aparecen.
Linux: no comprobado por T1.

## T3: worktrees

Primer intento reveló incompatibilidad real: `--worktree` y `--ephemeral` no se combinan.
Se corrigió el recolector y se repitió sin `--ephemeral` en un repo temporal con commit vacío.

- Fuera de Git: exit 1, stderr `fatal: not a git repository`; no JSONL.
- Dentro de Git: exit 0. `git worktree list --porcelain` encuentra un árbol bajo
  `<CODEX_HOME>/worktrees/<id>/<repo>` con HEAD detached. El JSONL no expone ruta ni rama.
- Se eliminó únicamente el árbol temporal registrado con `git worktree remove`.
- Edición mínima dentro del árbol: **no comprobada** por la política que bloquea herramientas.

Decisión prevista para M2: crear y gestionar worktrees propios con Git y `-C`,
en lugar de depender de rutas que exec no informa. No integrar ni eliminar árboles con cambios.
Linux y reutilización con cambios: pendientes de T1 y M2 respectivamente.

## T4: MCP, skill y aprobación

Spike Rust real con rmcp 3.9.0 en `spikes/m0/mcp` (workspace y lints sin relajar).
Se registró con `codex mcp add m0-probe -- <probe.exe>` en el home aislado.

- Cliente stdio de prueba: initialize, tools/list y tools/call ping devuelven `pong`.
- Desde exec, ping y approve se deniegan: `MCP tool call requires approval, but approval policy is never`.
  No se autoaprobó ni se relajó la política para continuar. Elicitation en la TUI sigue **no comprobada**.
- `-c mcp_servers.m0-probe.enabled=false`: probado instrumentalmente con archivo de arranque.
  Habilitado: servidor arrancado; deshabilitado: no arrancado. Ambos exec exit 0.
  M2 debe aplicar la misma clave al nombre real del MCP instalado.
- Entorno del servidor por stdio: WT_SESSION, WSL_DISTRO_NAME, TMUX y TMUX_PANE ausentes.
  Con cuatro valores centinela no secretos en el padre de Codex, sin env_vars los cuatro
  están ausentes y con env_vars los cuatro están presentes. Ambos exec exit 0.
  La herencia de valores reales desde una terminal WSL sigue pendiente de T1.
- `$nombre`, contenido visual del aviso normal y aprobación/rechazo de elicitation:
  pasos manuales en TUI, no se deducen del ping ni de la ayuda.

Decisión conservadora provisional: conservar la alternativa de aprobación normal de §9;
no afirmar que elicitation esté descartada. Sin aprobación interactiva no validar paneles lanzados por herramienta.

## T5: panel y vida de procesos

**No comprobado**: panel lanzado desde MCP, move-focus, supervivencia al cierre de Codex,
CREATE_BREAKAWAY_FROM_JOB y cierre de la última ventana WSL. Las llamadas MCP del exec
de prueba requieren aprobación y la TUI interactiva no se operó; WSL además está bloqueado por T1.
No se equipara matar el app-server del probe con cerrar una TUI real.
Queda aceptación manual; no se infiere viabilidad del runner desacoplado de estas pruebas.

## T6: aviso y monitor

`codex queue --help` confirma `--thread`, `--message` y `--resume` opcional.
No se usó `--resume`. Ayuda no equivale a prueba de despertar una TUI.

Se ejecutó la aproximación permitida por el plan, `codex app-server`, con CODEX_HOME aislado:

1. initialize con experimentalApi, thread/start en read-only y approvalPolicy never.
2. thread/queue/start en vacío: error -32600 `queue is empty`.
3. thread/queue/add con un mensaje `Responde OK`: emite turn/started por sí solo.
4. thread/queue/list muestra cola vacía y turn/completed confirma la finalización real.

El primer assert esperaba cola no vacía; falló y se corrigió a partir de los eventos reales.
Prueba final termina con exit 0. No demuestra entrega a una TUI ajena, ocupada o cerrada.
Hooks SessionStart/UserPromptSubmit, asociación MCP→sesión y detección de cierre:
**no comprobados**, pendientes de la sesión interactiva y entorno Linux.
`codex sandbox powershell.exe -NoProfile -NonInteractive -Command '1..3 | ForEach-Object { Write-Output tick; Start-Sleep -Seconds 1 }'`:
exit 0, tres líneas `tick` durante tres segundos. Esto prueba stdout en Windows,
no el límite de 30 minutos ni cancelación de árboles completos.

Decisión: M6 no queda habilitado por esta aproximación. No se concluye que sea inviable:
su gate técnico y manual sigue pendiente. M4 debe mantener consulta mediante workflow_result
hasta verificar el aviso real. El criterio §1 sigue sin cumplir.

## T7: concurrencia

6/6 y 16/16 procesos reales terminaron exit 0. No se observó 429.
Rango individual con 6: 4.046–7.422 s. Con 16: 54.234–56.687 s.
No se inventa una fixture de rate limit. Mantener el valor conservador del diseño.
No se lanzaron más de 16 simultáneos. Linux: no comprobado por T1.

## T8: enlace estático y dependencias

- Tests en rojo: faltaban quickjs_probe y Ping (E0425/E0433).
- Implementación mínima; `cargo xtask check` y `cargo test --workspace --locked`: pasan, cuatro tests.
- `RUSTFLAGS='-C target-feature=+crt-static' cargo build -p m0-probe --release --locked --target x86_64-pc-windows-msvc`: pasa.
- `dumpbin /dependents target/x86_64-pc-windows-msvc/release/m0-probe.exe`: bcryptprimitives,
  api-ms-win-core-synch, kernel32 y ntdll; sin VCRUNTIME ni ucrtbase.
- Ese ejecutable con `--quickjs`: `undefined,undefined,undefined` (process, fetch, require).
- `cargo xtask ci`: Windows pasa (escalación por el lock de cargo-deny). Avisos de syn duplicado
  y licencias permitidas no usadas, sin cambiar deny.toml ni lints.
- Linux musl y ldd: no ejecutables sin toolchain/gcc/musl-gcc de T1.
- Solo se verificaron rquickjs, rmcp y sus dependencias; no se afirma haber compilado las futuras
  dependencias de M1–M7 ni un producto estático terminado.

## Actualización posterior: toolchain y sesión (2026-11-06)

Las limitaciones de toolchain citadas arriba son históricas: se resolvieron con
Rust y sysroot locales, y CI de M0/M1 pasó en Windows y WSL. El spike también enlazó
en musl. Véase el registro vigente en `verificacion-final.md`.

Pruebas posteriores sin turno de modelo en TUI Windows nativa y home temporal:

- `ui-evidence.json`: MCP real, WT new-tab/split/focus exit 0; sin inspección visual.
- Hijo heartbeat con breakaway denegado/fallback murió al cerrar la TUI; hijos
  abiertos mediante WT siguieron vivos y después se cerraron con su marcador.
- Elicitation form/url anunciado y formulario mostrado. Esc devolvió cancel real,
  guardado en `elicitation-cancel.json`. Accept e inicio de workflow no probados.
- SessionEnd produjo tres payloads con el id correcto tras confianza normal de
  hooks. SessionStart sin turno no observado; UserPromptSubmit pendiente.
- Variables de id heredadas apuntaban al hilo exterior; quitándolas eran null.
  tools/list solo llevó progressToken, no se inspeccionó tools/call.
- TUI Linux detenida en login; tmux privado cerrado y copia temporal auth eliminada.
- El revisor automático denegó enviar un prompt en M0 porque consumiría cuota fuera
  de los gates E2E. No se reintentó por queue ni se simuló entrega.

Estos scripts Python son probes de desarrollo, no el MCP/panel de producto.
La aceptación visual, el despertar de sesión y Linux autenticado siguen pendientes.

## Gate TUI de cierre M4 (2026-11-07)

Codex Windows 0.167.0 nativo, `CODEX_HOME` privado desechable, configuración
real intacta. Una sesión real mostró permisos MCP de una sola llamada y el
formulario elicitation completo; aceptar True lanzó el runner y devolvió runId
sin esperar al agente. Este workflow usa deliberadamente `wf-runner-test`
como agente auxiliar de 60 s: no se presenta como agente Codex real. El E2E MCP
separado sí ejecutó un agente Codex real y está registrado en verificacion-final.

`tools/call` lleva `_meta.threadId` y `_meta.sessionId`, iguales al UUID mostrado
por `/status`. `tools/list` no los lleva; las variables heredadas siguen siendo
inseguras. Se puede vincular el llamante desde los metadatos de cada llamada,
sin inferir el hilo más reciente ni instalar hooks de identidad.

`codex queue --thread <id observado> --message <sentinel>`, sin `--resume`,
despertó la TUI inactiva y produjo la respuesta final `M4_QUEUE_IDLE`.
Tras cerrar ese frontend, `thread/read` informó `notLoaded`; queue devolvió 0
pero no abrió el hilo ni produjo otro turno. Por tanto, exit 0 de queue no
demuestra entrega y nunca debe usarse para reabrir una sesión cerrada.

La lectura autoritativa de estado funciona con `codex app-server proxy`:
transporta bytes WebSocket tras HTTP Upgrade, no JSONL. Inicializar y llamar
`thread/read` con `includeTurns=false` devuelve `idle`, `active` (incluyendo
`waitingOnApproval`) o `notLoaded`. M6 debe usar transporte mantenido y límites,
comprobar el estado, agrupar pendientes al estar ocupado y detenerse al cerrar.
El gate de despertar ya no justifica retirar M6 por inviabilidad en Windows.
Linux autenticado sigue bloqueado por refresh inválido; no se extrapola la prueba.

Segundo gate TUI: mientras elicitation seguía pendiente, thread/read dio active
con waitingOnApproval y queue aceptó un único sentinel sin producir otro turno.
Se rechazó el formulario con False: workflow_start devolvió que no había
aprobación, no existía events.jsonl y no arrancó runner. La TUI terminó primero
con `M4_DECLINED`, y después procesó la cola con `M4_QUEUE_BUSY`. Esta prueba
confirma también la entrega diferida al concluir el turno ocupado; usa un script
sin agentes. Los hooks no se confiaron en esta segunda sesión.

Evidencia privada: `.test-homes/m4-e2e/codex-home/m4-mcp-meta.jsonl`,
`m4-queue.jsonl`, `m4-thread-status.jsonl` y `m4-tui-evidence*.json`.
Hooks auxiliares fallaron con exit 1 en el primer probe; no se declara su
funcionamiento ni se tocan otros hooks. El transporte anterior hace innecesarios
esos hooks para identidad/estado. No se ha probado cerrar el host con runner activo.

## Aceptación histórica de la primera ejecución

Cada incógnita tiene evidencia o motivo de no comprobación. No está cerrado M0:
CI Linux es un requisito técnico y falta la aceptación interactiva.
La matriz completa de tareas M1–M7 diferidas y los pasos manuales están en `verificacion-final.md`.
