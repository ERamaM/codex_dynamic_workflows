# Registro historico de verificacion

Estados y bloqueos de cada momento, conservados sin convertirlos en el estado actual.
El cierre vigente esta en verificacion-final.md.

﻿# Verificación final

**Estado actual: objetivo activo. M0–M6 implementados, CI Windows/WSL verde. E2E Linux requiere login y aceptación visual requiere persona. Continúa M7.**
Fecha: 2026-11-07. Rama `main`. No hay producto completo ni zip todavía.

## M7 en curso

T1: self-install en bin, hash/versión/propiedad, MCP absoluto, tres skills y
plantilla embebidas; actividad kernel de runs/watchers/hosts/MCP bloquea cambios.
Purge solo limpia runs elegibles, conserva worktrees/Git/ilegibles con motivos.
No conserva el binario por el mero hecho de retener datos de un worktree.
Self-uninstall Windows nativo con self-replace 1.5.1 (Apache-2.0); cargo deny
completo pasa, sin relajar lints/licencias. Fetch falló por red sandbox, pasó
con escalación. Targets MSVC +crt-static y Linux musl configurados.
Prueba nativa Windows .test-homes/m7-t1-windows/verified.json: install desde
"paquete café con espacios", hash exacto de copia, doctor, workflow sin agentes
answer42, uninstall desde el exe instalado y --purge, todos exit0. Fuente
conservada, sin copiar auth, sin ejecutables auxiliares/procesos restantes.
Dumpbin /dependents sobre ese binario: DLL del sistema, sin VCRUNTIME, ucrtbase,
MSVCP o MSVCR; salida en dumpbin.txt. No equivale aún al smoke del zip release.
Check y workspace Windows pasan; musl/build release/zip/smoke aún pendientes.

## M6 en curso

T4 completa en código. Siete herramientas, caller/token/fingerprint y worker
sin ejecución previa; pruebas de rechazo, caducidad, manipulación, scope, clamps,
stop, hooks y panel pasan. Skills loop/monitor validadas con quick_validate.
CLI session exige0.167; supervisor propio vigila lease de launcher (no PID).
Frontend conserva grupo foreground Unix; servidor en grupo/sesión separado.
Nuevo test rojo por API host_server ausente, luego verde al soltar lease.
Windows nativo sin auth: login UI alcanzada; muerte forzada solo de launcher
PID31284, ruta/comando revalidados, eliminó toda familia registrada (JSON bajo
.test-homes/m6-api/supervised-family-before/after). Cierre normal también probado.

Gates M6 Windows nativos, homes privados y formularios normales Allow una vez/True:
- Monitor monitor-bb0b057b6fab49e5baeb20318054793f: sandbox read-only, exit0,
  events1. TUI pasó de M6_MONITOR_READY a M6_MONITOR_WOKE sin otra entrada.
- Loop loop-cec7c780a6104e468f900f8319bcb3a6: every60 s, max2, wakes1,
  watch_stop por MCP y estado stopped; final M6_LOOP_WOKE_AND_STOPPED.
- Hilo real 01a1b38c-ed8b-7352-bf1a-1901c3427acc. Los dos verificadores
  e2e_monitor_event_wakes_session y e2e_loop_fires_once_and_stops pasan contra
  rollout nativo, con evento externo y respuesta final posterior, no solo ack.
  Son gates asistidos por TUI; no lanzan otro modelo al verificar evidencia.
- e2e_host_close_stops_quiet_monitor_and_job pasa25.72 s: TUI cerrada con monitor
  silencioso propio activo y job a un día; session_closed ambos y PID30036 ausente.
  close-ready/close-verified.json y visible-evidence.json en .test-homes/m6-e2e.
- Workflow sin agentes run-1794014865182-cf49916e8476476f8de8a9d9fae0d93a:
  result answer42, completed; notification solo id/status, delivery queued/errornull.
  Hilo01a1b39c-1fd7-7121-9100-f58f6a21d14a respondió M6_WORKFLOW_READY y después
  M6_WORKFLOW_NOTIFIED sin query/poll. Evidencia pública filtrada en
  .test-homes/m6-notify-v2/visible-evidence.json.
Auth temporal ausente y sin procesos propios tras ambos gates. Primer wrapper
notify tenía BOM duplicado antes de inferencia; se canceló, corrigió y repitió
solo ese arranque en raíz nueva. Auth del primer intento también ausente.
Ningún modelo verde fue repetido. Cambios posteriores de supervisor se prueban
sin auth/modelos: no cambian el transporte de encolado ni contenido de mensajes.

CI final Windows208 con supervisor pasa completo con escalación por lock deny
(sandbox dio read-only advisory-dbs); WSL tras commit. Log final
.test-homes/m6-supervised-windows-ci.log/.exit0. WSL sincronizado por Git con
a16cb56, cargo xtask ci pasa completo: log .test-homes/m6-final-linux-ci.log en
~/code/dynamic_workflow. Sin relajar lints/políticas. Linux real sigue D2
(login requiere persona), CLI instalado0.166 y bubblewrap ausente; alternativa
outside sandbox se exige visible y aprobada, nunca automática. Resto continúa.


T3 implementada: cargo test -p wf-watch --test monitor --locked --offline
pasa 9/9 Windows, incluido evento antes del fin, cancelación y comprobación del
nieto, timeout/stdio/parcial/UTF-8/tasa/línea larga/cierre. Worker preparado
rechaza ejecutar; tras aprobación explícita del fixture deja resultado correcto
(cargo test -p codex-wf --test watcher). Check y workspace completos pasan.
Logs limitados a 16 MiB, lote 56 KiB, cobertura agrupada explícita; T4 expondrá
estos límites en preview. Sandbox Windows probado con home vacío: stdout y exit0.
Linux: cargo no interviene; codex sandbox -P :read-only falla exit101, bubblewrap
no instalado ni incluido en el paquete nativo. No se rebaja automáticamente el
sandbox: alternativa fuera de sandbox solo con aprobación que lo indique.
No se ejecutaron modelos M6. T4/E2E/CI ambos y M7 siguen pendientes.

T2 planificador implementado, nueve tests con reloj inyectado: intervalos/unidades,
redondeo visible, cron local/DOM-DOW, caducidad/final, agrupación busy, max_wakes,
cierre, SelfPaced/Once y límites persistidos. Cron soporta rangos, listas, pasos
y nombres, domingo 0/7. Se recorren minutos UTC y convierten a zona local de
chrono para cron; búsqueda acotada a TTL (API rechaza ventanas >8 días).
Límites: 60 s mínimo, SelfPaced 60..3600 s, cap 200 con aviso, recurrencias 7 días.
La caducidad envía solo aviso externo final cuando libre, sin repetir prompt
expirado; cuenta dentro de max_wakes. Once tiene 7 días de gracia tras su fecha.
SelfPaced inicial60 s, fallback3600 s visible si no se llama schedule_wakeup.
Dos límites persistidos manipulados dieron rojo; ahora detienen con InvalidState.
No se lanzaron Codex/modelos/procesos para este planificador. Check y workspace
Windows pasan. Falta integrar T3/T4.

T1 biblioteca/codec terminados: seis pruebas wf-watch y tres de WebSocket en
memoria, inicialmente rojas por API ausente, verdes. Idle/busy/closed/unknown y
respuesta de otro hilo se manejan sin resume; se revalida lease tras leer estado.
Todo acceso nativo a Codex por AgentBackend::session. Proxy --sock a endpoint
explícito existente, sin arrancar daemon como fallback; WebSocket mantenido con
límites 1 MiB/256 frames/12 s; evento máximo 64 KiB. Cargo xtask check y tests
workspace Windows pasan; cargo deny completo pasa con nuevas dependencias.
Cargo fetch red sandbox falló y pasó escalado. No se ha ejecutado modelo M6.
Probe app-server rechazó socket en padre no privado; nuevo padre con ACL solo
del usuario real permitió abrirlo. TUI --remote mostró login, cancelado sin
iniciarlo; frontend y servidor propios terminaron, home sin auth. No demuestra
todavía un despertar de producto. Launcher/registro de caller se completa en T4.

T1 parcial: nuevo wf-watch, envoltorios de evento/datos con tags neutralizados,
SessionRef ligado a host_id y lease de host que se cierra al soltarlo sin depender
de PID o unload del daemon. Delivery consulta estado por AgentBackend::session,
rechaza busy/closed y revalida lease antes de encolar. Tres tests rojos por API
ausente, luego verdes; todavía no hay adaptación nativa ni launcher terminado.
No hay avisos reales de producto M6 ni monitor/loop disponibles aún.
Decisión en prueba: codex-wf session lanzará app-server en socket dedicado y TUI
--remote, manteniendo lease mientras siga el frontend. Esas opciones están en
help nativo 0.167.0, pero el ciclo aún no está verificado. No toca daemon/config
real ni necesita hooks ajenos. Si no funciona, se busca otra vía conservadora;
no se declara inviable solo por la dificultad. Sandbox no pudo acceder al
ejecutable Codex; help/generación de esquema se repitieron escalados con home
M6 vacío sin auth, sin modelos ni cuota. Esquema ThreadRead confirma que
canAcceptDirectInput solo habla de aceptar turnos, no de interfaz conectada.

## Cierre vigente de M5

CI final sobre 08628f4 pasa completo en Windows (171 tests) y WSL:
`.test-homes/m5-args-windows-ci.log`/.exit0 y copia Linux m5-args-linux-ci.log.
La repetición del gate TUI fallido pasó: $workflow cargó la skill después del
reinicio, name primer-workflow, args array [4,5], budget321; formulario mostró
Args (JSON): [4,5]. Allow una vez por herramienta y elicitation True; run
run-1794009090245-b54267e2579c447aaf5a343b84cc8d58 completó con
{args:[4,5],budget:321,remaining:321}, verificado también en result.json.
workflow_result devolvió el sobre y la TUI respondió M5_SAVED_ARGS_OK.
El script procede del guardado personal del panel y fue copiado al estado
aislado del gate antes de reiniciar; E2E separado comprueba workflow_save real.
Evidencia pública filtrada m5-visible-evidence.json bajo home temporal M5.
Ese caso no usó agentes; el E2E de un agente real ya verde no se repitió.
Frontend/daemon propios cerrados, panel de gate cerrado y auth temporal ausente.

§1: petición/skill/MCP y reutilización comprobadas Windows; reanudación real
Windows M2 y motor/IPC ambos sistemas. Guía/panel/guardar/clean/uninstall desde
cero ambos. No se cumple aún informe automático (integración M6), inspección
visual split/foco WT (persona) ni modelos/TUI Linux (login D2). Esos pendientes
no se simulan y se continúa por README. No hay remoto autorizado ni CI remoto.

Nueva precisión para M6: inmediatamente tras desconectar el frontend Codex
0.167.0, thread/read sigue idle y canAcceptDirectInput=true; ambos eran iguales
antes de cerrar. Por tanto, no prueban que siga abierta la interfaz. La
[documentación oficial](https://learn.chatgpt.com/docs/app-server) indica hasta
60 s antes de descargar tras el último suscriptor. El notLoaded medido en M4
fue posterior; no demuestra cierre inmediato. M6 debe resolver un guard adicional
de ciclo de vida o retirar conservadoramente la entrega que no pueda cumplirlo;
no usar solo idle/notLoaded para prometer que cerrar la TUI detiene todo.
Se midió sin enviar mensajes ni iniciar turnos nuevos y después se paró solo el
daemon M5. No se tocó configuración real ni se usaron flags de bypass.

CI M5 sobre 3d424b0 pasó en Windows (169 tests) y WSL con deny completo.
Logs m5-final-windows-ci.log/.exit0 y copia Linux m5-final-linux-ci.log.
Guía Linux desde home nuevo sin auth también pasó; watch PTY abrió, s/2 guardó
personal y q cerró; archivo y Git limpio comprobados. Tests symlink Unix verdes.
E2E Windows M5 guardó/reinició MCP/reutilizó args.answer42 y budget50000 con
un agente Codex real: 12,08 s, 15384 tokens, resultado correcto. Evidencia privada
`.test-homes/m5-e2e/m5-3af66cae-c7be-4c2b-b921-aa536c65e50e/envelope.json` y e2e.log,
exit0; panel propio PID35408 cerrado y auth temporal retirada. Linux real bloqueado D2.

La prueba adicional `$workflow` tras reiniciar TUI Windows cargó la skill, pero
la llamada envió args=[4,5] como cadena. Run permaneció prepared; cancelamos
workflow_start antes de aprobación y no hubo runner ni agentes. No se da el caso
por verde. El esquema args de serde_json::Value era true sin tipos: ahora declara
los seis tipos JSON explícitamente para evitar interpretar solo string (hipótesis
del fallo, pendiente de repetir el caso nativo). Además preview
muestra Args (JSON) exactos, distinguiendo array/cadena. Dos regresiones rojas por
schema sin tipos y preview sin args, luego verdes; no se convierte texto en JSON
silenciosamente. Se repetirá solo este gate TUI fallido y CI sobre el cambio.

T4: guía PowerShell/WSL, troubleshooting y dos ejemplos JS. Test parse_script
rojo con examples ausente, luego verde. Recorrido Windows desde home nuevo sin
auth: --help, install, doctor, run con args [1,2,3]/budget1000, status, list,
resume --force con aprobación por stdin, clean preview/apply de edad30 (sin
candidatos) y uninstall, todos exit0. Resultados args/budget comprobados.
Watch nativo PTY mostró archivo terminado, s/2 guardó script personal en estado
temporal y q cerró; se verificó el archivo. No se guardó workflow en repo real.
Script privado bloqueado por firma en sandbox, repetido escalado sin relajar
política; pasó. Una compilación falló porque watch tenía el exe abierto: se
cerró nuestro panel antes de repetir, sin atribuirlo al sandbox. WSL pendiente
de sincronizar este commit; CI/E2E M5 se ejecutan al cierre del hito.

T1 implementada: Workflows encuentra proyecto más cercano hasta la raíz Git y
después personal; guardar no sigue links/reparse ni sobrescribe, publica con
persist_noclobber. Nombre portable de meta.name, sin rutas/dispositivos/puntos.
Panel s ofrece ámbito explícito, incluso en runs archivados; workflow_save y
prepare(name) conectados. Reinicio de servicio + args=42 pasa con FakeBackend,
sin procesos/red; encontrar por nombre sigue requiriendo aprobación. TDD rojo
por API ausente y error saved workflows not available, luego verde. Prueba Unix
symlink queda para CI WSL. No se afirma reinicio real Codex hasta gate M5.

M5 T2: presupuesto configurado llega a budget.total; el sobre ahora incluye total,
spentKnown, remaining (null si falta uso), usageComplete y exhausted. Al cruzar el
tope se registra límite aunque sea el último agente; se bloquean agentes nuevos,
no se promete cortar tokens de los ya activos. Advertencia en preview y sobre.
Tres pruebas FakeBackend: valor 123/args42, cruce 7 de 5 y siguiente agente bloqueado,
uso ausente explícito. Dos rojas por campos/evento ausentes, luego verdes; check
Windows y tests workspace pasan. Sin cuota ni configuración real.

Corrección detectada al recorrer la guía M5: CLI resume escribía la revisión
editada en el run antes de aprobar. Regresión con stdin cerrado (rechazo),
script/meta/result comparados byte a byte falló; se usa el mismo candidato y
token fingerprint de MCP, sin tocar el origen hasta aprobar y obtener lease.
Regresión, check y workspace Windows pasan. No se invocó Codex en ese test.

M5 T3: clean por defecto es preview, edad 30 días; --apply explícito. Conserva
runs activos/leases, cualquier worktree retenido, links/reparse y contenido Git.
Windows no renombra carpeta con lock abierto (fallo reproducido escalado); se
resolvió con reclamo persistente .cleaning bajo lease, rechazado por RunLock
antes/después del lock, y rename después de soltar el handle. Targets absolutos
verificados hijos directos de runs antes de remove_dir_all. Si falla tras reclamar,
conserva ruta/diagnóstico para inspección; no se omite la protección. Pruebas
rojas por API/reclamo ausentes, luego verdes; check y workspace Windows pasan.
Solo se borraron fixtures temporales del test; no hubo limpieza de datos reales.

## Evidencia del cierre M4

`cargo xtask ci` sobre 04d5058 pasó completo en Windows (154 tests) y WSL,
incluyendo fmt/clippy, tests/doc y deny. Logs: `.test-homes/m4-final-windows-ci.log`
y `.exit` 0; copia Linux `.test-homes/m4-final-linux-ci.log`, comando WSL exit 0.
Se conserva la evidencia histórica inferior; las menciones CI pendiente allí
describen el estado anterior al cierre.

Gate real TUI Windows Codex 0.167.0, home privado temporal: permisos de llamada
MCP Allow una vez y formulario elicitation completo. True inició el runner
run-1794005171137-86b17360648548ebbad3be95978c8476; la sesión devolvió runId
mientras seguía activo. Este caso usa wf-runner-test local de 60 s, no un agente
Codex real. El E2E real de un agente descrito abajo es una prueba separada.
False en una segunda sesión devolvió no aprobado; events.jsonl ausente,
sin runner y final visible M4_DECLINED. Sin reintentar la aprobación rechazada.

Metadatos tools/call aportan threadId/sessionId iguales al /status real.
Queue sin --resume despierta idle (M4_QUEUE_IDLE), espera mientras hay formulario
pendiente (estado active/waitingOnApproval) y entrega después (M4_QUEUE_BUSY).
Tras cerrar, thread/read=notLoaded y queue exit 0 no produjo turno ni reabrió.
El proxy nativo habla WebSocket, no JSONL. M6 queda técnicamente habilitado:
usará identidad por llamada y estado autoritativo antes de enviar, sin hooks
de identidad ni ids heredados. El producto M4 conserva consulta explícita hasta
integrar el transporte; no se da por cumplido todavía el informe automático §1.
Evidencia privada bajo `.test-homes/m4-e2e/codex-home/`: m4-mcp-meta.jsonl,
m4-queue.jsonl, m4-thread-status.jsonl y m4-tui-evidence*.json. Solo se extrajeron
respuestas finales visibles, sin razonamiento privado. Ambos frontends de prueba
cerrados; la copia de auth se elimina en finally. Los hooks auxiliares fallaron
en un probe inicial; la segunda sesión no los confió y no los necesitó.

Pendientes humanos: login Linux D2 y aceptación visual WT/split/foco; cerrar host
con runner activo sigue sin probarse y el aviso breakaway permanece. Se continúa
M5 conforme README, sin simular estos resultados ni repetir el refresh inválido.

## M4 en curso

T1: MCP por stdio con rmcp 3.9, sin salida de diagnóstico a stdout. Prepare valida
antes de crear estado; no evalúa el script ni arranca agentes. Token UUID de un
uso, 15 minutos monotónicos, ligado por SHA-256 al script copiado, args, cwd,
budget y metadata; preview debe coincidir exactamente. Máximo 256 aprobaciones
pendientes, con error explícito al superar el límite. Revisión antes y después
del formulario: rechazo/error/caducidad/modificación no lanzan runner. No se acepta
un booleano de aprobación suministrado por el modelo; sale de la respuesta MCP.
Resume también liga el origen/estado/journal y adquiere lease antes de modificar;
rechazar conserva el original. Marca prepared antes de relanzar para no mostrar
el resultado anterior como actual. Regresión de cambio del origen: roja/verde.

Siete tests de servicio y uno de protocolo JSON-RPC en memoria pasan sin Codex,
red ni cuota. El protocolo comprueba esquemas/tools, elicitation/create, decline
sin eventos y continue de un runner FakeBackend por IPC sin otro formulario.
Envelope incluye estados, fallos, límites, rutas, worktrees conservados sin snapshot
interno y uso desconocido explícito. Resultados >64 KiB solo devuelven ruta durable;
running/prepared no devuelve el resultado anterior. Check y tests de workspace
Windows pasan; falta el cierre CI/E2E M4 en ambos sistemas al completar T2–T5.

T2: planificación por entorno y lanzamiento automático tras aprobación/inicio;
workflow_open permite reabrir. tmux mantiene el pane del llamante con -d y -t;
WT usa split-pane y move-focus. WSL obtiene distro del entorno y usa wsl.exe como
único cruce permitido. `watch --state-root` transporta el estado explícitamente,
sin depender del entorno antiguo del broker WT. Fallos y fallo de foco devuelven
advertencia/comando manual y conservan runId. No hay shell intermedio.

Ventana aparte: conhost nativo. Un probe inicial con handles NUL salió 0 sin iniciar
el cliente; repetir escalado también falló. Python con CREATE_NEW_CONSOLE sí dio
handles de terminal, pero el mismo intento Rust con std::Command falló: hereda
STARTF_USESTDHANDLES. Se usa winsafe 0.0.29 (MIT, feature kernel) para CreateProcess
con STARTUPINFO sin handles, inherit_handles=false y NEW_CONSOLE, sin unsafe propio.
Referencia de la decisión: [parser Microsoft](https://github.com/microsoft/terminal/blob/main/src/host/ConsoleArguments.cpp),
que considera cualquier handle válido como ConPTY, y wrapper winsafe inspeccionado.
Probe Rust con el mismo camino de producto ahora pasa: `.test-homes/m4-panel café spaces/rust-console.json`
contiene stdin=true/stdout=true y el cliente terminó. La ruta incluye espacios y
acentos. No se equipara a inspección visual de watch ni a foco WT comprobado.
Cinco tests de planificación/fallback y uno de escape de argumentos nativos pasan;
check y tests workspace Windows pasan. Red cargo falló en sandbox, fetch escalado
descargó winsafe; no se relajaron licencias/lints ni se ejecutó Codex.
Cargo-deny completo pasa (advisories/bans/licenses/sources); su primer intento
en sandbox falló por lock de advisory-dbs de solo lectura y se repitió escalado.

T3: `$workflow` en `skills/workflow`, con API y tres patrones (adversarial,
presupuesto con tope de rondas explícito, crítico de completitud). Assets embebidos
sin descarga de instalación. Exige petición explícita, mantiene elicitation y
rechazo sin reintento automático; informa desde el sobre, distingue fallo de
agente/script y no promete notificación automática aún no probada.
TDD: tests rojos por assets/API ausentes; pasan los tres ejemplos con parse_script
y el contraste de herramientas con el router real. `cargo xtask check` y
`cargo test --workspace --locked --offline` pasan. `quick_validate.py skills/workflow`
del skill-creator devuelve Skill is valid. Faltaba PyYAML; descarga escalada tras
WinError10013, instalado solo en `.test-homes/skill-validator`, sin cambiar Python
global ni configuración Codex. No se usaron agentes reales para estos tests.

T4: install/uninstall/doctor implementados. Toda consulta a Codex, incluida
administración, pasa por `AgentBackend::manage`; el backend nativo ejecuta version
y mcp add solo en CODEX_HOME desechable sin credenciales. Los tests normales usan
AdminFixture y el motor conserva FakeBackend sin procesos/red.

La comprobación nativa Codex 0.167.0 (`mcp add --help` y add temporal) demostró que
no ofrece env_vars y pierde comentarios de config.toml. Evidencia privada en
`.test-homes/m4-config-cli/evidence.json`. Decisión: obtener la tabla con add en un
home vacío y fusionarla mediante toml_edit; backup antes de editar, detección de
cambios concurrentes, lock nativo y reemplazos atómicos. Registro absoluto y
CODEX_HOME/CODEX_WF_HOME explícitos, cuatro variables de terminal y override de
backend para pruebas. Fuente contrastada: [MCP oficial](https://learn.chatgpt.com/docs/extend/mcp?surface=cli).

El manifiesto permite retirar solo assets/tabla propios sin modificar; conserva
ediciones del usuario, archivos añadidos, servidores ajenos y runs. Se rechaza el
nombre reservado con un servidor ajeno (incluido HTTP), skill modificada, paths
no absolutos y ancestros symlink/reparse. Doctor comprueba versión mínima 0.166.0,
WSL nativo, home, MCP habilitado/args/env, skill, terminal, OneDrive, autoaprobación
global y skill antigua; no toca esa skill ni confunde login almacenado con salud
real. Un doctor verde no valida refresh; ese límite aparece como warning.

Cinco pruebas Windows pasan, incluidas regresión roja/verde de MCP disabled y
preservación del contenido original. Check, workspace tests y cargo-deny completo
pasan; dependencias toml_edit/semver descargadas tras fetch sandbox fallido y
repetición escalada. Prueba Unix de ancestro symlink pendiente de CI WSL del hito.
CLI real Windows con home temporal sin auth: `install`, `install`, `doctor`,
`uninstall`, `uninstall` todos exit 0. Segundo install changed=false; comentarios
ajenos conservados y skill propia retirada. Evidencia `.test-homes/m4-install-cli/evidence.json`.
No se ejecutó modelo ni se modificó la configuración real. T5/CI/E2E M4 pendientes.

CI de M4 T1–T4 sobre **3ec86eb** pasa en Windows y WSL. La llamada WSL inline
falló por comillas antes de ejecutar Git/CI; el script privado corrigió el comando.
Log Linux `.test-homes/m4-progress-linux-ci.log`. Incluye test Unix de ancestro
symlink: pasa y no escribe fuera del home. CLI Linux real, sin auth: install dos
veces, doctor y uninstall dos veces pasan (0.166.0), preservando comentarios;
evidencia Linux `.test-homes/m4-install-linux/evidence.log`. Esto no valida login.

T5: notificador guarda solo runId y estado, sin prompts, resultados ni detalle
de fallos. La alternativa M0 es consulta workflow_result más aviso en panel;
el sobre declara automatic=false. No se llama queue con un id heredado incierto.
Si notificar falla, se registra diagnóstico y el resultado original no cambia.
Dos pruebas rojas por API ausente, luego verdes; check y workspace tests pasan.
No se da por cumplido el informe automático de §1; asociación/entrega TUI requieren
validación independiente del gate de protocolo.

**E2E M4 Windows ejecutado y verde**: e2e_mcp_prepare_start_result, un solo agente
real Codex 0.167.0, read-only, schema {ready:true}, 7,80 s y **15.391 tokens**.
Incluye prepare/rechazo sin eventos, nueva preparación/aprobación por frames MCP,
inicio inmediato, resultado y uso real. Evidencia privada en
`.test-homes/m4-e2e/m4-f1a7423b-9200-4a17-9548-b1b0bf5805d3/` y log padre e2e.log.
runId: run-1794004493457-3d190072a8bc4ff29b9cef6b2bfad760. La aprobación la devolvió
un cliente de prueba explícito; no demuestra aceptación visual por la TUI Codex.
El panel nativo se lanzó; se cerró solo el watch de esa raíz de prueba (PID 30324),
después se comprobó cero paneles propios y auth.json temporal ausente. Home privado
creado por el usuario real y ACL aplicada antes de copiar auth. Configuración real
intacta. El sobre conserva el límite real breakaway denegado: el runner puede
interrumpirse si se cierra el host; no se declara supervivencia probada.

E2E M4 Linux pendiente por D2 (refresh inválido demostrado en M2; requiere login).
No se repite en bucle una línea bloqueada por autenticación. Instalar/doctor/CI
Linux sí pasan; el gate de modelo Linux no se declara verde. Falta CI final M4
incluyendo T5 y la aceptación visual/sesión especificada en el plan.

## Cierre vigente de M3

Sobre c1e455f, **cargo xtask ci pasa en Windows y WSL**, con tests, doc y política
de dependencias completa. Evidencia: `.test-homes/m3-final-windows-ci.log` y archivo
`.exit` con 0, y `.test-homes/m3-final-linux-ci.log` en la copia Linux (exit 0).
El script privado ya captura sin error cp1252. La última corrección y los cambios
de pruebas quedan incluidos en ambos gates, no solo en validación anterior.
Aceptación visual en Windows Terminal a 60 columnas y controles con Codex real
pendientes de persona/gate M4; Linux requiere login D2. Se continúa por la excepción
humana de README, sin dar esas comprobaciones por hechas. No hay cuota nueva M3.

T1: creado wf-tui sin depender del motor/backend. EventReader conserva colas UTF-8
parciales hasta newline, espera archivo ausente, informa corrupción/truncación sin
descartarla en silencio. RunModel reconstruye fases, agentes, herramientas, intentos,
tokens y resultados; conserva identidad/gasto al reutilizar y orden de los agentes.
Siete pruebas nuevas rojas inicialmente por símbolos ausentes, luego verdes. Se
añadió una regresión roja/verde de fase explícita sin crear una fase fantasma.
`cargo xtask check` y `cargo test --workspace --locked --offline` pasan en Windows.
T2: cuatro vistas con ratatui 0.29 y ocho snapshots insta a 60/120 columnas revisados.
Nueve tests de render pasan: resize hasta 0x0/20x5, Unicode y prompt largo, símbolos
sin color, lista omitida con una ejecución, tokens desconocidos, espera/sin runner,
escape de caracteres de control y barra de teclas completa a 60 columnas.
La revisión encontró teclas recortadas y una fase marcada fallida mientras aún tenía
agentes activos; ambos se fijaron con regresiones rojas/verdes. Los avisos y previews
indican si muestran solo los últimos elementos o requieren expandir. No se modifica
el contenido guardado. Nuevas licencias comprobadas con cargo-deny: pasan.
Check y tests de workspace pasan con actualización de snapshots desactivada.
T3 implementada: `codex-wf watch [runId]`, navegación, filtros, pausa/continuación,
parada individual, reinicio, confirmación de parada global y salida que solo cierra
el panel. La confirmación y el envío IPC conservan el runId capturado por la acción.
Sin lease vivo o después del evento final no se envían controles. Restauración de
raw mode/cursor/pantalla al salir o fallar; salida capturada rechazada antes de raw.
13 tests de teclado y 8 de watch pasan; render ampliado a 11 tests, incluyendo
resize en la misma terminal y scroll de más de 65.535 filas. Los fallos de API,
confirmación, scroll y estado terminal tuvieron regresiones rojas antes de corregir.
La prueba IPC con dos agentes falsos verifica que parar uno deja al otro activo y
que reiniciarlo produce una tercera petición real al FakeBackend, sin red/procesos.

PTY Windows con procesos auxiliares locales, sin cuota Codex: run
`run-1794000493136-27ee904752e2425da35956ff5a47e082` en `.test-homes/m3-pty`.
Pausa confirmada en state.json; q restauró terminal y el runner siguió pausado;
al reabrir reconstruyó ambos agentes. Reinicio produjo Retry; parada global
confirmada produjo dos AgentFinished stopped y RunFinished stopped. Estado final
sin PID/endpoint, sin auxiliares activos en la comprobación posterior. No se da
por comprobada la parada individual en esa PTY: la prueba IPC de dos agentes sí
la comprueba. No equivale a inspección visual Windows Terminal ni ejecución Codex.

`cargo xtask check`, `cargo test --workspace --locked` y **cargo xtask ci pasan en
Windows** (sesión de validación 77960, exit 0, All checks passed). El CI con
redirección `*>` de PowerShell reprodujo tres fallos de temporización en auxiliares;
la misma suite directa pasó y el CI sin esa redirección pasó sin modificar tests,
límites ni implementación. Los dos logs de intentos fallidos se conservan bajo
`.test-homes`; no son evidencia verde. Se cerró solo el auxiliar fake huérfano
identificado por ruta y comando. La causa interna de la diferencia no está probada.
La política de dependencias detectó paste no mantenido con Ratatui 0.29: se actualizó
a 0.30.2/Crossterm 0.29; los ocho snapshots siguen iguales y cargo-deny pasa sin
excepciones nuevas. Falta validar este código en WSL y aceptación visual/manual.

CI WSL de `34f05ea`: pasa completo, incluidas las ocho instantáneas sin cambios,
clippy, doc y cargo-deny; log Linux `.test-homes/m3-linux-ci.log`. PTY Linux abrió
el run archivado `run-1793996769425-32bc6f94b36843709eec5d91fecfc1b1` en solo lectura,
mostró sus fallos sin inventar tokens y q restauró terminal (exit 0).
Esa observación detectó el contador de un run terminado creciendo: test
`finished_elapsed_does_not_keep_growing` rojo y luego verde. Se usa la última
escritura de eventos al terminar, y reloj actual solo mientras hay runner vivo;
sin fecha de creación del filesystem se conserva duración desconocida. Check y
tests workspace Windows pasan con la corrección; CI final de ambos aún por repetir.

CI Linux de `d15dd83` pasa. La captura nativa Windows también reprodujo el timeout:
no se atribuye ya exclusivamente a PowerShell. Se separó el plazo de arranque del
OS (30 s) de la duración del fixture (60 s): el test sigue exigiendo devolver el
runId con estado running antes de terminar el agente y después pararlo por IPC.
Cancelación y controles mantienen sus plazos. No se atribuye el retraso a un
componente concreto del sistema sin prueba. Con ese cambio, CI Windows completo
queda verde en `.test-homes/m3-final-windows-ci.log`; el script de captura falló
después al imprimir Unicode por cp1252, una vez terminado CI. Se corrigió solo
ese script privado para registrar además su exit code y se repetirá al cerrar M3.

## Cierre vigente de M2

CI final completo pasa en **Windows (91 tests) y WSL (92 tests)** después de las
correcciones. Logs privados persistentes: `.test-homes/m2-final-windows-ci.log`
(Windows) y `.test-homes/m2-final-ci.log` (copia Linux). Tests con cuotas separados
de CI; Windows tiene ambos E2E verdes, con las rutas de evidencia que se detallan abajo.

E2E Linux ejecutados con Codex nativo 0.166.0 y home temporal propio: ambos fallan
porque cada agente devuelve **Your access token could not be refreshed. Please log
out and sign in again.** Esto es D2, requiere login de la persona; no se reintenta
en bucle ni se copian credenciales Windows. Evidencia persistente Linux en
`.test-homes/m2-e2e/e2e.log` y `failures.json`. Copia auth.json retirada por trap,
comprobada después de CI. El ensayo anterior bajo /tmp falló, pero sus archivos ya
no estaban disponibles en la siguiente llamada WSL: no se dedujo su causa sin eventos.

También se reprodujo en rojo `path must be shorter than SUN_LEN` con una raíz de
estado larga. Corrección: el estado sigue en su raíz solicitada; solo el socket
usa un directorio temporal 0700 y modo 0600, guardado en el estado del runner.
El test Unix comprueba ambos permisos y stop por ese canal; ahora pasa. No hay
unsafe propio, rutas fijas, shell para el backend, cambios de lint o de licencias.

M2 queda implementado y técnicamente validado; su E2E Linux se conserva como
aceptación manual pendiente D2. Se continúa M3 por la excepción explícita de
README para comprobaciones que requieren una persona. No se declara el E2E Linux
verde ni se equipara el producto incompleto a la entrega M7.

## Registro de la reanudación de M2

El usuario reactivó el objetivo y ordenó ignorar el tamaño de almacenamiento.
D1 deja de ser un bloqueo de esta ejecución; su registro inferior es histórico.
Se retoma el orden completo M0–M7, sin dar la documentación de pendientes por producto.

La sustitución de interprocess por Tokio y windows-acl ya se compiló y comprobó:
`cargo xtask check` pasa y `cargo test --workspace --all-features --locked --offline`
pasa en Windows: **88 pruebas**, dos E2E ignorados. `cargo xtask ci` completo también
pasa en Windows, incluidos doc y cargo-deny (advisories/bans/licenses/sources).
La corrección de SE_KERNEL_OBJECT ya no está pendiente de compilación.

Codex Windows instalado actualmente: **0.167.0**, comprobado con --version;
login status en home temporal indica ChatGPT. No se actualizó Codex por este agente.
Se están ejecutando los E2E de cierre M2 autorizados por README, sin invocar pruebas
de cuota de M0 ni reintentar la acción rechazada allí. Un intento de privatizar
el home propiedad del sandbox falló antes de ejecutar tests; se retiró su auth.json
y se creó un home nuevo propiedad del usuario real, privado antes de copiar auth.
No se modificó la configuración real de Codex. Los dos E2E fallaron antes de turnos:
`mcp_servers.codex-wf.enabled=false` crea un servidor sin transporte en un home que
no lo tiene registrado y Codex 0.167 rechaza la configuración (`invalid transport`).
Esto expone un fallo no cubierto por el proceso falso, no un éxito del workflow.
Regresión `disabled_mcp_has_transport_even_before_installation`: rojo con el comando
anterior y verde con un transporte stdio válido y enabled=false. `cargo xtask check`
y `cargo test --workspace --locked --offline` pasan. La comprobación real sin cuota
`codex mcp list --json` acepta servidor ausente y el stdio del producto; un servidor
HTTP ajeno que use el nombre reservado codex-wf colisiona con ese transporte y deberá
diagnosticarse como conflicto en install/doctor, sin sobrescribirlo silenciosamente.
Se contrastaron campos con la [documentación oficial MCP](https://learn.chatgpt.com/docs/extend/mcp?surface=cli).

IPC sobre **7b38a09**: `cargo xtask ci` pasa también en WSL nativo, incluidas las
licencias que fallaban con interprocess. Sin remotos añadidos: fetch local de main.
El cambio posterior del comando MCP todavía requiere sincronizar y validar Linux.

E2E Windows `e2e_three_agents_with_schema`: **pasa**, Codex 0.167.0, tres resultados
validados {index:1/2/3}, 48 813 tokens observados. Evidencia privada en
`.test-homes/m2-e2e/m2-e0da43b2-0a64-41b7-afb1-ac174b1964d4/state/runs/`.
`e2e_stop_and_resume_reuses_completed` encontró otro fallo real: la CLI salía, pero
el runner heredaba sus pipes Windows y `Command::output()` esperaba al último hijo.
La hipótesis inicial de una carrera al observar thread.started se descartó:
el probe sin cuota midió runId a 0.031 s, CLI terminada a 0.2 s y EOF a 4.094 s.
`captured_cli_returns_before_background_agent_finishes` reprodujo el fallo en rojo;
el fix usa win-handles-sys (MIT) para quitar INHERIT de los handles estándar antes
de lanzar descendientes, sin cerrar streams ni añadir unsafe propio. Ahora pasa.
También pasa un test con CodexBackend y proceso controlado que emite Started y espera
cuatro segundos: el canal acepta stop mientras el proceso sigue activo.

El E2E mantiene la exigencia de **thread.started real**, primer resultado durable,
segundo sin terminar, outcome Stopped y reutilización del primero. Tras la corrección
**pasa** en Windows: evidencia en
`.test-homes/m2-e2e/m2-523ab27f-4fd3-48bc-9a0c-f1949305a339/state/runs/`.
Solo se repitió el E2E fallido, no el de tres agentes. `cargo test --workspace
--locked --offline` y CI Windows completos pasan después del fix (91 tests con todas
las features; los dos E2E siguen ignorados en CI). Se retiró auth.json temporal.
Consulta CIM tras el cierre: cero codex.exe con rutas de esquema del E2E M2 en su
command line. Esto complementa las pruebas de JobObject/grupos con descendiente;
no se interpreta como inventario global de procesos Codex ajenos.

## Bloqueos vigentes y limpieza de artefactos

Esta sección y la de M2 son el estado vigente. La matriz al final del documento es
histórica: su antiguo bloqueo de toolchain está resuelto y no justifica parar ahora.

**D1 — espacio físico, bloqueo técnico actual.** Última medición de C: tras limpiar:
3 538 571 264 bytes libres en la tercera comprobación consecutiva del bloqueo
(sigue variando incluso sin compilaciones propias).
No se compila por debajo de 5 GB, conforme a README.
Se midieron estos volúmenes y archivos, sin atribuir todos sus datos a codex-wf:

| Elemento | Medida ejecutada |
|---|---|
| C: | 997 335 232 512 bytes de capacidad; alrededor de 4 GB libres |
| D: | 53 687 091 200 bytes de capacidad; 45 045 141 504 libres |
| Disco que aloja D:, `DevDrive.vhdx` | 37 652 267 008 bytes; no es sparse |
| Ubuntu, `ext4.vhdx` | 58 385 760 256 bytes; no es sparse |
| Ubuntu, `df -B1 /` después de limpiar | 48 143 323 136 bytes usados dentro del disco |
| Repo Windows completo, incluidos `.git` y privados | 61 540 679 bytes; no decenas de GB |
| Target Windows actual | vacío; ya se había ejecutado cargo clean |
| `.tools` / privados M0 | 8 837 176 / 8 437 119 bytes, preservados como herramientas/evidencia |

`Get-Disk` identifica la ubicación de D:; `Get-Item`, DriveInfo y `df` miden sus
tamaños actuales. D: también aloja JarvisDev y OrganizadorPartituras: no se borraron
sus archivos. Los VHD dinámicos pueden retener el tamaño alcanzado aunque dentro se
borren archivos; [Microsoft documenta compact vdisk](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/compact-vdisk).
No hay una medición inicial de ambos VHD que permita atribuir todo su tamaño al proyecto.

Limpieza ejecutada a petición del usuario:

- WSL: `. spikes/m0/wsl-env.sh; cd ~/code/dynamic_workflow; cargo clean`:
  **4778 archivos, 1.4 GiB retirados**. Antes se verificó con realpath la ruta exacta
  `~/.cache/codex-wf-target`, que no fuera un symlink y que no hubiera
  procesos cargo/rustc activos. No se borraron otras cachés de Linux.
- Retirada la copia temporal Linux `.test-homes/m0-tui-native/auth.json`;
  las copias Windows ya estaban retiradas. Los originales no se modificaron.
- Compresión NTFS reversible LZX completada, sin desinstalar toolchains compartidas:
  stable: 1 394 679 135 → 460 611 995 bytes; 1.99: 657 443 945 → 199 749 528;
  registro Cargo: 703 773 241 → 232 991 789. Son cifras de compact, no una promesa
  de la misma variación de espacio libre global mientras otros procesos escriben.
- Tras limpiar WSL, el VHD sigue en 58 385 760 256 bytes y C: sigue por debajo de
  5 GB. Liberación dentro de Linux no equivale a liberación física en Windows.

`Optimize-Volume D -ReTrim` ya falló por falta de administrador incluso escalado.
La comprobación actual del token Windows devuelve `Administrator=False`; la
escalación del sandbox no concede UAC. `Optimize-VHD` no está disponible.
La ayuda ejecutada de WSL 3.0.3 ofrece move/set-sparse/resize, no compact.
No se cambió el formato sparse ni se desmontó D: o apagó WSL para eludir ese límite.

**Paso manual D1:** con trabajo guardado y procesos que usen D:/Ubuntu cerrados,
recuperar espacio en C: o compactar esos VHD desde una sesión administrativa.
Microsoft exige que un VHD esté desconectado o conectado de solo lectura para
`compact vdisk`. No ejecutar detach/compact sobre el D: montado donde trabaja este
agente. Después comprobar C:; recuperar al menos 10 GB antes de una compilación
completa evita volver a cruzar inmediatamente el umbral de parada.

**D2 — autenticación Linux.** El Codex Linux nativo sigue solicitando inicio de
sesión en el home de prueba; no se puede completar su E2E sin autenticación válida.
No se copian credenciales Windows a Linux ni se modifica el home real de Codex.

**D3 — aceptación de sesión.** El revisor automático rechazó enviar el prompt
`Responde unicamente M0_READY.` a la TUI autenticada: iniciaría un turno con cuota
durante M0, fuera de los gates E2E. No se envió ni se reintentó mediante queue.
La alternativa sin turnos sí permitió medir elicitation, hooks y paneles; véase abajo.
Entrega a una TUI inactiva/ocupada/cerrada, llamada real a herramienta con metadatos
de sesión y aceptación del formulario siguen pendientes de prueba autorizada.

| Plan / pendiente vigente | Evidencia o condición necesaria |
|---|---|
| M0, gates automáticos | Superados en ambos entornos; se conservan fixtures y CI de su fuente |
| M0, shell/escritura por el agente y 429 | Política bloqueó esas herramientas; no se observó un 429 real ni se inventó |
| M0, sesión y terminal Linux | D2/D3; Windows tiene las nuevas mediciones parciales descritas abajo |
| M1 T1–T6 | Completadas y CI verde Windows/WSL sobre ec82e17 |
| M2 T1–T3 | Implementadas y comprobadas, commits 47967af, 1827c01, 9cefe72 |
| M2 T4 / IPC nuevo | e4dc047 probado; CI Linux falló licencias. Alternativa escrita, license check pasa; compilar y repetir check/tests/CI bloqueados D1 |
| M2 T5 y aceptación | E2E escritos, no compilados ni ejecutados; D1 y D2. La cancelación de árboles se verificó con procesos falsos, no todavía con el workflow E2E |
| M3 T1–T3 | Sin iniciar: gate técnico de M2 sin cerrar por D1; no se salta el orden obligatorio |
| M4 T1–T5 | Sin iniciar: requiere M3; aceptación de sesión pendiente D2/D3 |
| M5 T1–T4 | Sin iniciar: requiere M4; no se anuncian guardados/budget completo como disponibles |
| M6 T1–T4 | Sin iniciar: requiere M4 y gate de despertar sesión M0 T6 aún sin confirmar D3 |
| M7 T1–T4 / ci-package-smoke / zip | Sin iniciar: requiere M5 y el estado real de M6; D1 impide compilar/empaquetar. No existe zip ni smoke verde |
| Commits de los cambios actuales | Pendientes: el hook real ejecuta cargo xtask check y los targets están limpios. No se omite el hook ni se compila por debajo del límite |

Antes de compilar se completó la limpieza propia disponible, la alternativa de
dependencia, los tests pendientes, los probes que no consumen cuota y este registro.
Lo restante requiere espacio/privilegios, login o la aceptación manual indicada.
Esto es un estado bloqueado de implementación, no una entrega del producto completo.

Comprobaciones sin compilar ejecutadas después de actualizar las evidencias:
`cargo fmt --all -- --check`, `git diff --check`, análisis `ast.parse` de los cuatro
probes Python nuevos, carga JSON de ui-evidence/elicitation-cancel, `bash -n
spikes/m0/setup-linux-ui.sh` y `.tools/bin/cargo-deny.exe --locked check licenses`:
pasan. `Test-Path dist` devuelve false. Búsqueda de auth.json dentro del repo Windows:
sin coincidencias. `ps -eo pid,user,comm` en Ubuntu: no hay cargo, rustc, codex ni
tmux propios activos. Rama comprobada main; último commit e4dc047. Las modificaciones
posteriores (IPC, E2E, probes y documentación) siguen sin commit por el hook descrito.
No se ejecutó CI/package/smoke sobre esa revisión sin compilar; no se les atribuye
el resultado de revisiones anteriores.

Revalidación de la continuación automática posterior a la limpieza: C:
3 683 209 216 bytes libres, main sigue en e4dc047 y no existen target ni dist.
`whoami /priv` ejecutado fuera del sandbox no contiene SeManageVolumePrivilege;
el token no tiene privilegios de mantenimiento de volúmenes. No se reintentó ReTrim
ya denegado ni se desmontó el Dev Drive. La documentación de
[CompactVirtualDisk](https://learn.microsoft.com/en-us/windows/win32/api/virtdisk/nf-virtdisk-compactvirtualdisk)
no ofrece una compactación segura del D: conectado para escritura: contempla
desconexión o conexión de solo lectura. No se usó una API alternativa para eludir
el requisito ni se afirmó haber compactado. El bloqueo D1 persiste tras la limpieza;
no hay proceso propio vivo del que esperar una liberación adicional.

Tercera comprobación consecutiva: C: 3 538 571 264 bytes libres; main sigue en
e4dc047e033e09ad02d2c086f4c2efc075c00694; target/dist ausentes; cero procesos
cargo/rustc activos. El turno anterior revalidó D1 sin avanzar implementación; la
limpieza del turno previo sí retiró artefactos, pero no levantó el mismo bloqueo.
No se puede ejecutar el gate técnico de M2 ni su hook de commit; M3–M7 dependen de
ese gate por el orden obligatorio. La limpieza propia y las comprobaciones sin
compilar están agotadas; los datos ajenos se preservan. Se marca el objetivo como
bloqueado, sin declarar éxito, hasta que cambie el espacio/privilegios disponibles.

## M0: nuevas pruebas reales sin turno de modelo

Evidencia exportada sin credenciales: `spikes/m0/ui-evidence.json` y
`elicitation-cancel.json`; scripts de desarrollo adjuntos. Codex Windows 0.166.0
nativo, CODEX_HOME temporal, read-only/on-request, sin actualizar Codex ni tocar su
configuración real. Todas las TUI y panes propios de estas pruebas se cerraron;
también se detuvo el servidor tmux privado de Linux.

- MCP inicializado en una TUI real; `wt.exe` new-tab, split-pane y move-focus
  devolvieron 0. Los hijos registraron WT_SESSION distintos. No se inspeccionó
  visualmente el foco ni un panel de producto: es un probe de desarrollo.
- El proceso heartbeat del MCP con fallback sin breakaway murió al cerrar Codex,
  antes de su timeout; los dos procesos lanzados mediante WT siguieron escribiendo.
  Se detuvieron con su marcador propio. No se promete supervivencia del runner
  Rust en ese fallback: la degradación observada debe resolverse o exponerse en M4.
- El cliente anunció elicitation form/url y mostró un formulario real solicitado
  por el MCP. Esc produjo `result.action=cancel`; no se probó accept ni se inició
  ningún workflow. M4 debe conservar la vía de elicitation y probar también accept.
- Tras confiar hooks mediante el flujo normal `/hooks`, SessionEnd produjo tres
  payloads con session_id coincidente con la TUI. SessionStart no se observó en
  inicio/resume sin turno; UserPromptSubmit no se ensayó. No se elude hook trust.
- CODEX_THREAD_ID/CODEX_SESSION_ID heredados correspondían al hilo exterior, no a
  la nueva TUI. Al quitarlos eran null; tools/list solo llevaba progressToken.
  No usarlos como asociación segura MCP→sesión. tools/call queda sin medir.
- Codex Linux en tmux privado quedó en la selección de login; MCP no arrancó.

Se aplicó la skill computer-use.
Su guía `docs/guidance.md` dice: "Do not automate terminal applications such as
Windows Terminal, Command Prompt, or Windows PowerShell." También prohíbe automatizar
la UI de Codex. No se usó automatización GUI: las mediciones se hicieron mediante
CLI/PTY. La inspección visual queda manual. Para contrastar hooks se consultó la
skill openai-docs y
la [documentación oficial de hooks](https://learn.chatgpt.com/docs/hooks);
no se extrapoló documentación a pruebas no ejecutadas.

## M2 en curso: backend y runner

**Actualización posterior a e4dc047 (trabajo aún sin cerrar):** CI WSL ejecutado sobre
e4dc047 pasó lint, 88 pruebas y docs, pero **falló en licencias**: interprocess traía
doctest-file y recvmsg bajo 0BSD, fuera de la lista permitida. Se ha escrito una
sustitución por Tokio nativo y windows-acl (MIT), sin cambiar deny.toml. El comando
directo `.tools/bin/cargo-deny.exe --locked check licenses` pasa con el lock nuevo.
`cargo fmt --all` y `git diff --check` también pasan. Esto **no equivale a CI verde**.

La primera prueba Windows del sustituto falló con `Windows ACL error 87`: GetSecurityInfo
requiere SE_KERNEL_OBJECT para este pipe. Probe real sin compilar ni usar Codex:
GetSecurityInfo tipo 1 => 87, tipo 6 => 0; SetSecurityInfo con DACL protegida => 0.
Se corrigió a `ACL::from_object_handle`, todavía pendiente de compilar y probar.
El pipe pide WRITE_DAC, comprueba que su DACL final solo concede al propietario y
descarta cualquier conexión anterior a terminar de aplicar permisos. Linux usa 0600
dentro de un directorio IPC 0700. No hay unsafe propio ni dependencia IPC 0BSD restante.

**Espacio:** una compilación arrancada con 5 584 990 208 bytes libres consumió el margen
y se detuvo al observar C: por debajo de 5 GB. `cargo clean` retiró 1.3 GiB; la liberación
de D: no devolvió el espacio físico equivalente en C:, que aloja el disco virtual.
La siguiente invocación de test se había lanzado al medir ya menos de 5 GB: fue un error
de secuenciación; se cancelaron ese cargo y sus rustc. No se han lanzado más compilaciones.
Se completó la compresión reversible de toolchains/caché Rust en C:, sin borrar datos.
Lectura histórica durante la recuperación: 3 920 044 032 bytes. ReTrim ya había fallado por
falta de privilegios administrativos incluso con escalación, sin insistir ni apagar WSL.

Los dos E2E de M2 y su fixture ya están escritos como tests ignorados y exigen
CODEX_WF_E2E=1 y CODEX_HOME dentro de CODEX_WF_E2E_ROOT. Aún **no están compilados ni
ejecutados**: no se ha consumido cuota ni se ha afirmado su éxito. Autenticación Linux
caducada sigue requiriendo login; no se modifica la configuración real de Codex.
M3–M7 siguen pendientes detrás del gate técnico M2; no se han saltado los hitos ni
presentado esas funcionalidades como implementadas.

T1–T3: commits 47967af, 1827c01 y 9cefe72. CI nativo WSL pasa sobre 9cefe72:
normalización de fixtures reales, stdin grande Unicode, cwd con espacios, cancelación y
destrucción del futuro que matan también al hijo, y worktrees Git temporales.
T4: runner, CLI y canal local implementados; nueve pruebas de runner más la suite Windows
pasan con `cargo test --workspace --all-features --locked` (escalación para helpers/Git).
`cargo xtask check` pasa. Aún falta cerrar CI/E2E de M2 y los hitos M3–M7.

El canal usa named pipe con DACL protegida de derechos exclusivos del propietario en Windows,
y socket Unix 0600 en Linux; mensajes de hasta 64 KiB y timeout de cinco segundos.
`status` usa el lease del kernel, no confía en que el PID siga perteneciendo al runner.
Se verificaron pausa/continuación, parada/reinicio individual, exclusión de segundo runner,
detección de interrupción, reanudación sin otra llamada al backend y aviso de ediciones parciales.

Decisión de entorno M2: `CREATE_BREAKAWAY_FROM_JOB` falló con acceso denegado dentro y fuera
del sandbox. Se usa la alternativa de proceso desacoplado sin breakaway y un aviso persistente.
La prueba de devolución rápida con runner aún activo pasa; el probe posterior de MCP
observó que un hijo con ese fallback muere al cerrar la TUI. El runner de producto
no se ha medido en ese cierre, por lo que no se promete supervivencia. El sandbox también puede detener
el lanzamiento de helpers compilados sin devolver error inmediato: la suite escalada terminó
en segundos y pasó; el intento atascado se detuvo, sin contar su resultado como verde.

Medida histórica de C: 5 468 299 264 bytes. Se mantiene el veto a nuevas compilaciones por debajo
de 5 GB y se limpiarán targets propios antes del siguiente hito. No se borran cachés ajenas.

## M1: implementación y gate cerrado

Fuente validada: **ec82e17**. `cargo xtask ci` ejecutado y verde en **Windows y WSL**:
62 tests (43 engine, 10 store, 5 core, 2 spike, 2 xtask), clippy, fmt, doc y cargo-deny.
Windows añade `.tools/bin` al PATH; WSL usa `spikes/m0/wsl-env.sh` en su copia local,
sin ejecutar binarios Windows. `cargo tree -p wf-engine --depth 1 --locked` confirma
que el motor no depende de wf-codex ni de terminales.

Implementado: tipos/límites/AgentBackend, claves canónicas, metadatos por AST sin ejecutar,
compilación preventiva de sintaxis, runtime QuickJS con agent/parallel/pipeline/phase/log/args/budget,
memoria y watchdog, rechazo de reloj/azar/imports y permisos superiores al techo aprobado;
planificador con concurrencia, pausa/parada, reintentos, inactividad y validación local;
journal fsync, bloqueo del kernel, reparación de colas truncadas y reanudación por contenido.

Prueba integrada: mismo directorio y journal, mismo resultado al reanudar, cero llamadas al backend
y sin volver a cargar tokens. Propiedades con órdenes de finalización y fallos arbitrarios.
Escrituras compartidas no reutilizan tras una ejecución real anterior ni si el journal conserva
una escritura interrumpida que el script nuevo omite. Worktrees usan un verificador inyectado;
la implementación Git real llega en M2. Los tests de motor no lanzan procesos ni usan red.

Commits por tarea: edd1f3e (core), 330ecf7 (meta), fbcd198 (runtime), 267a432 (scheduler),
bd5099a (store), e68d865 (reuse), ec82e17 (límite visible aunque el script lo capture).

Decisiones adicionales sin consultar:

- jsonschema 0.60 arrastraba borrow-or-share con MIT-0 y CI lo rechazó. Se sustituyó por
  jsonschema 0.18.3 con drafts 2019/2020, sin HTTP ni archivos; deny.toml no cambió.
  Se rechazan referencias externas antes de lanzar agentes y se preservan los `$ref` que son datos en const.
- Las dependencias internas incluyen versión 0.0.0 para satisfacer el veto a wildcards.
- Perfiles dev/test sin debug completo ni incremental para acotar disco; release intacto.
  Al bajar C: de 10 GiB, cargo clean retiró 5.9 GiB Windows y 2.5 GiB del target propio Linux.
  ReTrim de D: falló por permisos de administrador incluso con escalación; no se insistió ni se apagó WSL.
  Última lectura antes de M2: C: 10 540 220 416 bytes. Se sigue vigilando el umbral de 5 GB.

Pendiente real: backend/CLI de agentes, panel, MCP, instalación, acabado, monitor/loop y paquete (M2–M7).
El ejecutable actual sigue siendo el esqueleto hasta M2; no se presenta el motor como aplicación terminada.
E2E Linux requiere renovar autenticación de su entorno aislado: el token Linux existente está caducado.
Las pruebas interactivas y la asociación con una sesión TUI siguen pendientes, no bloquean las unidades del motor.

## Reanudación: el bloqueo de toolchain está resuelto

La conclusión anterior de que se habían agotado las alternativas fue incorrecta.
Se instaló Rust 1.99.0 y se extrajeron paquetes oficiales Ubuntu en un sysroot del usuario,
con GCC, binutils, glibc y musl. Sin sudo, cambios del sistema ni relajación de políticas.
Los scripts reproducibles están en `spikes/m0/bootstrap-wsl.sh` y `wsl-env.sh`.

- `wsl.exe -d Ubuntu -e bash $CODEX_WF_WINDOWS_REPO/spikes/m0/bootstrap-wsl.sh`: pasa,
  incluyendo compilación/ejecución de un programa C normal y estático musl.
- CI Linux sobre 9f28bc1, con wsl-env.sh: **cargo xtask ci pasa**, cuatro tests, docs y deny.
- `check-linux-static.sh`: build release x86_64-unknown-linux-musl pasa; ldd: statically linked;
  el binario devuelve undefined,undefined,undefined con --quickjs.
- Codex Linux 0.166.0 y cargo-deny 0.20.2 nativos instalados en ~/.local/bin desde
  releases oficiales con sus digests SHA-256 verificados. No se invoca Codex Windows desde Linux.
- Capturas Linux reales recogidas: la autenticación Linux existente está caducada
  (turn.failed: access token could not be refreshed). Requiere iniciar sesión para E2E;
  no impide implementar ni probar el motor con backend falso. No se comparten homes entre entornos.
- Los ensayos de TUI, aprobación, cierre y entrega real siguen siendo pasos manuales.
- M1 T1: tests rojos por símbolos ausentes, luego cinco tests verdes; check y tests workspace
  pasan en Windows. AgentBackend usa Future boxed explícito: async-trait generaba un atributo
  double_must_use que falla con los lints de Rust 1.99; no se relajó el lint.

El resto de este documento conserva el registro anterior **como historial**, no como matriz
vigente de bloqueo. B1 y la conclusión de que M1–M7 no pueden iniciarse están superados.

## Registro histórico de la primera ejecución

## Comprobaciones ejecutadas

Detalle, comandos, salidas y decisiones: [M0-resultados.md](M0-resultados.md),
spikes/m0/evidence.json y fixtures Windows en crates/wf-codex/tests/fixtures/.
Python solo se usa para los spikes de desarrollo, no para el producto diseñado.

| Entorno y comando | Resultado |
|---|---|
| Windows, cargo xtask check | Pasa fmt y clippy -D warnings, sin relajar lints |
| Windows, cargo test --workspace --locked | Pasa: 4 tests (2 nuevos del spike, 2 existentes) |
| Windows, cargo xtask ci con .tools/bin en PATH | Pasa con escalación por lock de cargo-deny; incluye tests, doc y políticas |
| Windows, mismo CI en sandbox | Falla solo cargo-deny: advisory-dbs en ruta de solo lectura |
| WSL, cd ~/code/dynamic_workflow && cargo xtask ci | Falla: cargo: command not found, incluso con escalación |
| Codex Windows --version y login aislado | 0.166.0, sesión ChatGPT válida |
| python spikes/m0/capture.py <codex> <home> | Texto/esquema, errores y eventos reales; lotes 6/6 y 16/16 exit 0, sin 429 |
| python spikes/m0/supplement.py <codex> <home> <probe> | Worktree y MCP en home aislado; herramientas bloqueadas por aprobación never |
| python spikes/m0/disable_probe.py <codex> <home> | Habilitado arranca servidor; enabled=false no arranca; ambos exec exit 0 |
| python spikes/m0/env_probe.py <codex> <home> <probe> | Sin env_vars no hereda centinelas; con env_vars hereda los cuatro |
| python spikes/m0/rpc_probe.py <codex> <home> <probe> | Ping real y queue/add → turn/started → turn/completed, exit 0 en app-server |
| codex sandbox powershell.exe -NoProfile -NonInteractive -Command '1..3 ...' (completo en M0-resultados.md) | Exit 0, tres ticks en tres segundos |
| RUSTFLAGS='-C target-feature=+crt-static' cargo build -p m0-probe --release --locked --target x86_64-pc-windows-msvc | Pasa, rmcp y QuickJS Windows |
| dumpbin /dependents target/x86_64-pc-windows-msvc/release/m0-probe.exe | DLL del sistema; sin VCRUNTIME ni ucrtbase |
| Ejecutable estático del spike --quickjs | undefined,undefined,undefined (process, fetch, require) |
| Windows, cargo xtask package; cargo xtask smoke | Ambos exit 2: xtask todavía solo tiene check y ci |

El CI de este estado verifica el esqueleto y el spike, **no M1–M7**.
No se ejecutaron E2E de hitos futuros ni se simularon resultados.
Se comprobó que no quedaron procesos m0-probe.exe tras los probes RPC.

## Bloqueos reales y pasos manuales

**B1 — requisitos WSL ausentes (técnico).**
No se encuentran cargo, rustup, gcc ni musl-gcc en PATH ni en las ubicaciones comprobadas.
No existe ~/.local/bin/codex; el shim Windows /mnt/c/.../npm/codex falla node: not found.
Faltan los prerrequisitos que M0 T1 atribuye al usuario: paquetes que necesitan sudo,
rustup y Codex Linux con inicio de sesión. No se instaló Node como atajo ni se cruzaron runtimes.
La copia local existe en ~/code/dynamic_workflow. El origin que creó automáticamente el clone
prescrito se eliminó para respetar la prohibición de añadir remotos. La copia queda sin remotos.

Pasos del usuario en WSL: instalar build-essential y musl-tools, rustup con Rust 1.99.0,
Codex Linux nativo en ~/.local/bin/codex, iniciar sesión, instalar cargo-deny y ejecutar
cargo xtask ci en la copia local actualizada. Codex Linux deberá coincidir con Windows.
Después se podrán hacer las capturas Linux y la prueba musl/ldd de M0.

**B2 — aceptación interactiva y aprobación (manual).**
Los intentos reales m0-probe ping y approve desde exec emiten:
MCP tool call requires approval, but approval policy is never.
No se relajó esa política. Falta operar una TUI de pruebas para verificar $nombre,
elicitation, aviso normal y rechazo, hooks de sesión y su cierre.
También falta lanzar el panel desde MCP con sandbox por defecto, volver el foco,
cerrar Codex y medir si el runner sobrevive. En WSL, repetir y cerrar su última ventana.
El ping directo no equivale a aprobación por una persona ni a esos ensayos.

**B3 — entrega a sesión real (manual/técnico).**
queue/add funciona en un app-server propio. Aún no prueba codex queue con TUI inactiva,
ocupada o cerrada, ni cómo el MCP identifica esa sesión. No se habilita M6 con esa evidencia.
No se concluye inviabilidad: sigue pendiente el gate M0 T6.

## Matriz de todo el trabajo restante

Cada casilla pendiente de los planes está justificada aquí y, en M0, por la sección
de su tarea en M0-resultados.md. Ninguna se marca como implementada.

| Plan / tareas | Motivo y condición para continuar |
|---|---|
| M0 T1 | B1: preparación usuario y CI Linux |
| M0 T2 | Windows capturado; Linux B1. Herramientas shell/escritura bloqueadas por política |
| M0 T3 | Creación y limpieza Windows comprobadas; edición por agente B2; Linux B1 |
| M0 T4 | Ping, desactivación y env_vars comprobados; skill/elicitation/aviso B2; Linux B1 |
| M0 T5 | Panel desde MCP y supervivencia B2; cierre de WSL B1/B2 |
| M0 T6 | Aproximación app-server y stdout sandbox Windows comprobados; TUI/hooks/cierre B3/B2; Linux B1 |
| M0 T7 | Lotes Windows terminados; Linux B1. No se inventa un error 429 |
| M0 T8 | Spike estático Windows comprobado; musl/ldd B1; futuras dependencias aún sin implementar |
| M1 T1–T6 | Tipos, parser, runtime, scheduler, store, reanudación: gate técnico M0/CI Linux bloqueado B1 |
| M2 T1–T5 | Adaptador, procesos, worktrees, runner/control, E2E: requieren M1; Linux B1 |
| M3 T1–T3 | Modelo, vistas, controles: requieren M2; aceptación terminal B2 y Linux B1 |
| M4 T1–T5 | MCP de producto, panel, skill, install/doctor, aviso: requieren M3; aceptación B2/B3 |
| M5 T1–T4 | Guardados, budget, limpieza, guías/ejemplos: requieren M4; no documentar comandos como existentes |
| M6 T1–T4 | Delivery, scheduler, monitor, herramientas/skills: requieren M4 y gate M0 T6 pendiente B3 |
| M7 T1–T4 | Assets/install, paquete, smoke, documentación: requieren M5; Linux y smoke bloqueados B1 |

## Decisiones y restricciones

- La orden actual sustituye el antiguo alcance M0 en otra rama. Se trabaja en main.
- Se leyó specs/00-diseno.md; la ruta histórica docs/superpowers/specs/2026-11-05-codex-dynamic-workflows-design.md no existe aquí.
- Se mantienen exec, tokens y concurrencia del diseño; no hay razón medida para cambiar a app-server.
- M2 gestionará worktrees propios: exec no informa ruta/rama; no combinar worktree y ephemeral.
- Se probó la desactivación MCP; no usar autoaprobación para eludir B2.
- M4 mantiene consulta de resultado hasta probar aviso; M6 pendiente, sin simular entrega.
- Solo se usó CODEX_HOME aislado, con autenticación copiada sin mostrarla; la copia auth.json se eliminó al finalizar. Privados y herramientas locales ignorados por Git. No se instaló nada en la configuración real.
- Escalación tras fallos reales cargo/red, WSL y .git. Un intento de generar esquema experimental agotó el plazo del revisor sin veredicto; el único reintento permitido tuvo éxito.
- Sin flags prohibidos, push ni cambios de política. Lints y deny.toml intactos.
- Espacio inicial C: 37 592 920 064 bytes, D: 49 711 722 496. Después: C: 28 143 181 824, D: 47 922 106 368; sobre umbrales de clean/parada. Target fuera de OneDrive.

## Criterio §1 y entrega

No cumplido: aún no hay runner, panel de producto, reanudación, integración ni paquete.
No hay zip en dist ni orden de instalación que pueda darse como válida.
Los planes conservan todas sus tareas: no se retiró alcance para aparentar cierre.
La continuación requiere resolver B1; los pasos exclusivamente humanos B2/B3 no se
confunden con ese bloqueo técnico. No queda una tarea de implementación habilitada por
el orden obligatorio hasta aceptar M0. Entrega bajo la condición (b), no como producto terminado.


## Correcciones antes del paquete M7 (2026-11-07)

- Regresion `worktree_result_exposes_only_public_fields`: rojo real (snapshot interno visible); la proyeccion ahora limita worktree a path, branch y changed. El journal conserva snapshot para verificar reuso.
- Regresion `busy_script_can_be_stopped_through_control`: rojo real, el bucle JS ocupa el executor y acaba por watchdog a los 30,10 s antes de poder detenerlo. VM en un hilo con runtime propio; el canal IPC sigue atendiendo y el interrupt existente observa stop. Misma prueba verde en 0,09 s, sin procesos ni red/modelos.
- El usuario ha pedido ignorar el almacenamiento; no se aplican las paradas por espacio del README.


## M7 T2: implementacion del paquete (2026-11-07)

Version workspace 0.1.0. `cargo xtask package` exige main limpio, sincroniza
WSL con fetch local y merge ff-only, compila MSVC crt-static y Linux musl
nativo, ejecuta dumpbin/ldd y --version, incluye exactamente cinco payloads
y SHA256SUMS con commit. Valida tamano, rutas, symlinks, duplicados y hashes;
el zip no contiene config/auth/estado ni herramientas de desarrollo.

TDD: APIs ausentes en rojo, tres tests de paquete verdes. Comando real
`cargo xtask package` con cambios devuelve error explicito de arbol sucio.
`cargo xtask check` y `cargo test --workspace --locked --offline`: exit 0.
`cargo deny --locked check` con zip 8 detecto GHSA-q7v9-x93c-xqv3;
se actualizo a zip 9.4.1, politica completa exit 0 sin excepciones
(.test-homes/m7-package-deny-9.log). Aun no se afirma build release/zip:
se ejecutan despues de este commit para cumplir la guarda de fuente limpia.


### M7 T2: generacion real completada

`cargo xtask package` Windows y, por separado, el mismo comando en la copia
nativa WSL: exit 0. ZIP `$env:CODEX_WF_REPO\dist\codex-wf-0.1.0.zip`,
source ac40003b3673c47cef369854d41b51b33705e628,
SHA256 50f6e9fe5982fa72d4e751bf8c93126d950c782ce511295f58fc9c2c30daec66.
La copia Linux en ~/code/dynamic_workflow/dist tiene el mismo hash.
Ambos releases ejecutaron --version; dumpbin solo DLL del sistema, ldd confirma
musl estatico. La primera fase WSL fallo por self-replace ausente de su cache;
`cargo fetch --locked` nativo con escalacion resolvio el requisito y el
empaquetado repetido paso. No hay dependencias de desarrollo en el zip.

CI reprodujo un fallo de producto en Windows: cargo test intenta reemplazar
el xtask.exe que esta ejecutando ci (acceso denegado tambien con escalacion).
Se corrige usando --target nativo explicito para los tests Windows: otro
directorio de salida, misma toolchain/lints/tests. Test de argumentos rojo
por funcion ausente, despues verde; check y workspace test exit 0. La
atribucion inicial a permisos del sandbox queda descartada por la repeticion.


CI con salida aislada reprodujo despues `run_returns_run_id_while_runner_continues`:
status paso indebidamente de stopped a interrupted. Causa: status leia running
antes de adquirir el lease; el runner terminaba y status sobrescribia el estado
final con su lectura vieja. Ahora relee bajo el lease y conserva estados
terminales. Regresion adicional lease_recovery_preserves_a_terminal_state_written_after_initial_read
verde y check/workspace test completos exit 0. El ZIP ac40003 es anterior a
esta correccion; se regenerara antes del smoke final.


Lectores de eventos: CI reprodujo Windows ERROR_LOCK_VIOLATION al leer durante
append_event. Dos regresiones nuevas (store y panel) rojas mientras un escritor
retiene el lock; ahora ambos lectores toman lock compartido y esperan snapshot
coherente. Check/workspace verdes. La prueba CLI capturada tuvo un exit temprano
sin log conservado; se anadio diagnostico de runner.log y CODEX_HOME temporal
explicito. Runner nativo 13/13 y CI completo posterior 223 tests verdes.

`cargo xtask ci` Windows final de esta correccion: exit 0, 223 tests,
documentacion y deny completos, .test-homes/m7-t2-windows-ci-final-native.log.
Antes, sandbox paso tests/docs pero deny no pudo tomar advisory-dbs/db.lock;
se repitio con escalacion, sin cambiar politicas. No se repitieron modelos.


## M7 T3: comando smoke implementado

`cargo xtask smoke --package ZIP --codex NATIVE --auth-file SOURCE --root NEW`
requiere CODEX_WF_E2E=1 para el unico agente real read-only, salida {ok:true}
validada por schema. Primero verifica todos los hashes del ZIP. Crea homes
y PATH aislados (Windows: sistema + Codex; Linux: enlaces solo sh/bash/
dirname/uname/chmod), permisos privados verificados antes de copiar auth.
Usa wrappers empaquetados, doctor, QuickJS sin cuota, agente y self-uninstall
--purge; continua comprobaciones independientes si falla un caso. Informe
con commit/hash, cada resultado y comprobacion de auth retirado por guard.

Tests nuevos: rojo real por modulo ausente; archivo invalido no crea home,
PATH con python.exe se rechaza. Dos verdes, check y workspace completos
Windows exit 0. Falta ejecutar smoke real sobre paquete actualizado; esta
seccion no afirma que el agente, instalador ni smoke hayan pasado aun.


### Primer smoke real M7 y correccion del harness

Paquete de 4ec1db0f2cbae67d4389cd46aeb85b38eff53502, SHA256
ba4023447812369b616c62dc0f7535e97b1e533796bbb88a46ad7bc50da9c5b6.
CI Windows .test-homes/m7-t3-windows-ci.log: exit0, 225 tests, docs y deny.
Windows smoke fallo antes de inferencia: cmd.exe construido como
System32/cmd.exe interpreta mal su argv[0]; stderr "No se puede crear el
directorio o archivo". Un fixture real CMD sin Codex/auth/modelos reproduce
el fallo con PATH reducido y streams de archivo. join por componentes nativos
corrige la prueba (verde). Probe de wrapper sin gate reprodujo el mismo error;
no consumio modelos. Se aislaron causas con wrappers privados, nunca config real.

Linux smoke: static/ldd, PATH reducido, install.sh (sin bit de ejecucion),
doctor, QuickJS answer42 y uninstall/purge pasan. El agente devuelve null;
el informe anterior no preservaba su motivo antes del purge. No se atribuye
ese intento a login sin el diagnostico. Se conserva ahora solo id/reason/
retryable de agent_finished fallido (regresion roja por API ausente, luego
verde; excluye razonamiento/campos extra). Se repetira ese caso fallido con
informe mejorado. Auth temporal retirado en ambos intentos, informes privados
m7-smoke-windows-final/report.json y m7-smoke-linux-report.json.
Check y workspace completos de estas correcciones: exit0.
