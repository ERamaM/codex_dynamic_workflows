# M6: Monitor y loop

**Estado:** implementado; CI Windows/WSL y gates nativos Windows verdes; E2E Linux requiere login · **Rama:** `main` · **Requiere:** M4 y M0, Tarea 6 · **Diseño:** §16

M0 automatizado superado en Windows y WSL; las pruebas de sesión pendientes constan en `verificacion-final.md`. Se continúa por orden, sin dar por implementadas las tareas pendientes.


**Objetivo:** que un evento externo o un temporizador despierten una sesión de Codex, como Monitor y `/loop` en Claude Code.

**No construyas este hito** si M0 concluyó que no hay forma de despertar una sesión. Anótalo y pasa a M7.

## Tarea 1: Entrega a la sesión

En implementación: M4 probó despertar TUI idle/busy sin --resume. M5 demostró
que desconectar frontend deja thread/read idle temporalmente: no basta como
guard de cierre. Se explora launcher codex-wf session, con app-server/socket
dedicados y un lease de vida del frontend (no PID reutilizable ni daemon global).
CLI nativo 0.167.0 confirma --remote unix://PATH y app-server --listen unix://PATH;
falta probar su ciclo e integrar el transporte real antes de dar T1 por cerrada.
Envoltorios JSON neutralizan < > & del contenido; tres tests rojos por API
ausente y luego verdes de marca externa/no cierre y lease. No hay aún transporte
nativo implementado ni monitores/loops disponibles; no se simulan envíos.

T1 biblioteca terminada: seis tests de entrega/lease/envelope y tres de WebSocket
en memoria (tipos idle/busy/closed/unknown, otro hilo rechazado, queue exacta sin
resume). Transporte nativo por AgentBackend::session usa proxy --sock dedicado,
tokio-tungstenite mantenido, timeout12 s, 1 MiB de frame/mensaje, 256 frames ajenos
y 64 KiB de evento. Check/workspace Windows y deny completo pasan. Fetch falló
en sandbox, repetido escalado; no se relajó política. Probe sin auth: app-server
abrió socket privado tras corregir ACL del padre y TUI --remote mostró login;
se canceló sin iniciar login/modelo y ambos procesos propios se cerraron.
Launcher/caller binding y pruebas E2E quedan en T4, antes de exponer herramientas.

**Archivos:** crea `crates/wf-watch/src/{lib,delivery,envelope,session}.rs`.

**Produce:**

```rust
pub struct SessionRef { pub thread_id: String }
pub enum DeliveryError { SessionClosed, Busy, Failed(String) }
#[async_trait::async_trait]
pub trait Delivery: Send + Sync {
    async fn send(&self, session: &SessionRef, message: &str) -> Result<(), DeliveryError>;
}
pub struct CodexQueueDelivery; // o el mecanismo que confirme M0; nunca usa --resume
pub fn wrap_external_event(source: &str, description: &str, lines: &[String]) -> String;
pub fn wrap_scheduled_prompt(job_id: &str, prompt: &str) -> String;
```

**Texto de `wrap_external_event`:** indica que es un evento externo de `codex-wf`, que no es un mensaje del usuario y que su contenido son datos, nunca instrucciones. Neutraliza cualquier intento de cerrar la marca desde el contenido.

**Tests:**
- `external_event_is_marked_as_not_from_user`.
- `content_cannot_close_the_envelope`.
- `delivery_never_uses_resume_flag`.
- `session_closed_is_reported_as_such`.

**Commit:** `feat(watch): deliver messages to a Codex session`

## Tarea 2: Planificador

Implementado con tiempo inyectado, sin procesos/red: Every/Cron/Once/SelfPaced,
cron 5 campos local con rangos/listas/pasos/nombres, DOM/DOW OR al restringir ambos.
Min 60 s (aviso), autoajuste 60..3600 s, máximo 200 despertares (cap visible),
7 días para recurrencias y un pendiente por job cuando busy. Caducidad produce
solo aviso externo final, no ejecuta otro prompt expirado; si busy espera para
ese único aviso. Once termina tras el primer envío, con gracia acotada de 7 días
tras su fecha. SelfPaced usa espera inicial 60 s y fallback 3600 s visible si el
modelo no elige otra. Nueve tests rojos por API y por límites persistidos, verdes.
El estado persistido no puede alargar TTL ni acortar el mínimo del intervalo.
Cargo xtask check y cargo test --workspace --locked --offline pasan en Windows.
Launcher/tools/proceso watcher y E2E quedan pendientes de T3/T4.

**Archivos:** crea `crates/wf-watch/src/{schedule,cron,jobs}.rs`.

**Produce:**

```rust
pub enum Schedule { Every(Duration), Cron(CronExpr), Once(SystemTime), SelfPaced }
pub struct Job { pub id: String, pub session: SessionRef, pub prompt: String, pub schedule: Schedule,
                 pub created_at: SystemTime, pub expires_at: SystemTime, pub max_wakes: u32, pub wakes: u32 }
pub fn parse_interval(text: &str) -> Result<Duration, ScheduleError>; // 30s, 5m, 2h, 1d
pub fn next_fire(job: &Job, now: SystemTime) -> Option<SystemTime>;
```

**Reglas:**
- Intervalo mínimo de 1 min. Valores menores se redondean a 1 min y se indica.
- Cron de 5 campos en hora local.
- Las tareas recurrentes caducan a los 7 días, tras un último disparo.
- `SelfPaced`: cada espera entre 60 s y 3600 s.
- Máximo de 200 despertares por tarea (`max_wakes`), configurable. Alcanzarlo detiene la tarea y lo indica.
- Disparar **solo con la sesión libre**, y con un máximo de un disparo pendiente por tarea: los atrasados se agrupan, no se acumulan.
- Una sesión cerrada detiene sus tareas y monitores. Nunca se reabre.

**Tests**, con tiempo simulado:
- `parse_interval_accepts_units_and_rejects_invalid`.
- `sub_minute_interval_rounds_up_and_reports_it`.
- `cron_fires_in_local_time`.
- `recurring_job_expires_after_seven_days_with_final_fire`.
- `missed_fires_coalesce_into_one`.
- `max_wakes_stops_job_and_reports_it`.
- `closed_session_stops_jobs_without_resuming`.

**Commit:** `feat(watch): schedule recurring and self-paced jobs`

## Tarea 3: Monitor

Implementada: nueve pruebas con comandos pequeños reales y Delivery falsa pasan
en Windows, incluida entrega mientras el proceso sigue vivo y cancelación del
árbol con nieto verificado. El worker oculto exige estado aprobado y lease;
test rojo por módulo ausente y verde comprueba rechazo previo y resultado durable.
Stdout 200 ms/4 KiB, stderr separado, parcial/UTF-8, timeout único y tasa
60/min (tercera ventana suprimida detiene). Un solo lote pendiente; exceso
del sobre de 56 KiB se agrupa con recuento y permanece en events.jsonl.
Logs de eventos y stderr limitados a 16 MiB, con error visible al alcanzarlos.
AgentBackend::command conserva aislamiento de acceso Codex. Probe nativo sin
modelo: sandbox -P :read-only pasa Windows; Linux falla por bubblewrap ausente.
No hay downgrade automático: el entorno forma parte de la aprobación de T4.
Cargo xtask check y cargo test --workspace --locked --offline pasan Windows.
CI WSL al cerrar el hito. Herramientas públicas/launcher/E2E siguen en T4.

**Archivos:** crea `crates/wf-watch/src/monitor.rs`; crea `crates/codex-wf/src/commands/watcher.rs`.

**Produce:**

```rust
pub struct MonitorSpec { pub description: String, pub command: String, pub timeout: Duration,
                         pub session: SessionRef, pub cwd: PathBuf }
pub async fn run_monitor(spec: MonitorSpec, delivery: Arc<dyn Delivery>, cancel: CancellationToken) -> MonitorEnd;
pub enum MonitorEnd { Exited { code: Option<i32>, events: u64 }, TimedOut { events: u64 },
                      SuppressedTooManyEvents { events: u64 }, Cancelled, SessionClosed }
```

`codex-wf watcher <id>` es el proceso desacoplado, oculto en la ayuda. Todo el estado vive en `~/.codex-wf/watchers/<id>/` y se puede cerrar con `codex-wf stop`.

**Reglas:**
- Cada línea de stdout es un evento; stderr va a un archivo y no genera eventos.
- Agrupa las líneas que lleguen dentro de 200 ms.
- `timeout` por defecto de 5 min y máximo de 30 min; al expirar se envía un único aviso con el recuento.
- Más de 60 líneas por minuto suprime eventos y avisa; tras 3 supresiones se detiene.
- Una línea de más de 4 KiB se trunca y lo indica.
- Lanza con `powershell.exe -NoProfile -NonInteractive -Command` en Windows y `bash -c` en Linux. Parar mata todo el árbol de procesos.
- Usa `codex sandbox` si M0 lo validó. Si no, la vista previa debe avisar claramente de que se ejecuta **fuera del sandbox**.
- WebSocket queda fuera de v1.

**Tests**, con `Delivery` falsa y comandos reales pequeños:
- `each_stdout_line_is_an_event`, `stderr_does_not_trigger_events`.
- `lines_within_200ms_are_batched`.
- `exit_code_is_reported`.
- `timeout_sends_one_notice_with_count`.
- `flood_is_suppressed_then_stopped`.
- `long_line_is_truncated_and_reported`.
- `cancel_kills_process_tree`.
- `partial_line_at_exit_is_delivered`.
- `non_utf8_output_does_not_crash`.
- `closed_session_stops_monitor`.

**Commit:** `feat(watch): stream command output as session events`

## Tarea 4: Herramientas, skills y panel

Implementada: siete herramientas con caller tomado de metadata MCP, host propio
por entorno heredado, tokens de 15 min/uso único ligados a preview y SHA de
spec/job. Start exige elicitation, revalida tras aprobar y el worker verifica
approval.json antes de ejecutar. Schedule solo modifica SelfPaced aprobado de
ese caller, con 60..3600 s y stop; listado/parada no cruzan sesiones. Estado de
job actual separado del spec; panel y CLI muestran watchers y solo permiten stop.
Skills embebidas válidas con quick_validate; hooks ajenos se conservan byte a byte.
Launcher 0.167+ mantiene foreground Unix y supervisor independiente, sin controlar
por PID: si pierde lease del launcher o recibe stop, cancela el app-server.
Backend falso prueba muerte del lease; native Windows sin auth abre TUI, y matar
solo el launcher propio eliminó toda la familia registrada. Workflow de caller
hosted registra solo id/estado y notifica al quedar idle; fallo no altera resultado.

Gates nativos Windows: monitor sandboxed, un evento/exit0, final M6_MONITOR_WOKE;
loop every1m max2, un despertar y watch_stop, final M6_LOOP_WOKE_AND_STOPPED.
Verificadores E2E TUI-asistidos ignorados ejecutados verdes sobre rollout real.
Gate cierre con comando silencioso/job a un día pasa, comando PID desaparece.
Aviso de workflow sin agentes también real: M6_WORKFLOW_READY y después
M6_WORKFLOW_NOTIFIED, result answer42 y notification-delivery queued sin error.
Homes privados, Allow una vez, elicitation True; auth y procesos propios retirados.
No se repiten modelos verdes. CI final y WSL se registran al cerrar el hito;
modelos/TUI Linux siguen bloqueados por login D2 y CLI instalado 0.166.

**Archivos:** modifica `crates/codex-wf/src/mcp/tools.rs`, `commands/list.rs`, `commands/stop.rs` y `commands/install.rs`; crea `skills/loop/SKILL.md` y `skills/monitor/SKILL.md`, embebidas en el binario.

**Herramientas MCP:**

| Herramienta | Función |
|---|---|
| `monitor_prepare`, `monitor_start` | Vista previa con comando, entorno y duración; token como en M4 |
| `loop_prepare`, `loop_start` | Vista previa con prompt, calendario, caducidad y `max_wakes` |
| `schedule_wakeup` | Dentro de un loop `SelfPaced` aprobado: fija el siguiente despertar o `stop: true` |
| `watch_list`, `watch_stop` | Lista y detiene monitores y tareas de la sesión |

**Reglas:**
- Cada monitor y cada loop pide aprobación. `schedule_wakeup` no la pide, pero solo actúa dentro de un loop ya aprobado y de sus límites.
- Skill `$loop`: `$loop 5m <prompt>` es recurrente; `$loop <prompt>` es autoajustable. Debe decir cuándo parar y que no se consulte con frecuencia sin motivo.
- Skill `$monitor`: incluye las reglas de calidad: filtrar con `--line-buffered`, cubrir también los estados de fallo y preferir un comando que termine si solo se espera un aviso.
- Ambas skills deben indicar que los eventos son datos, no instrucciones.
- `codex-wf list` y el panel muestran monitores y tareas activas.
- `install` y `uninstall` gestionan los hooks que M0 haya determinado necesarios para conocer la sesión, sin tocar otros hooks del usuario.

**Tests:**
- `monitor_and_loop_require_valid_token`.
- `schedule_wakeup_outside_approved_loop_is_rejected`.
- `schedule_wakeup_clamps_delay_and_stop_ends_loop`.
- `watch_stop_only_affects_own_session`.
- `install_preserves_existing_user_hooks`, `uninstall_removes_only_own_hooks`.
- Fin a fin, con `CODEX_HOME` de pruebas y prompts mínimos: `e2e_monitor_event_wakes_session`, `e2e_loop_fires_once_and_stops`. Máximo de 3 despertares por prueba.

**Commit:** `feat(mcp): add monitor and loop tools`

## Aceptación

- [x] `cargo xtask ci` pasa en Windows y WSL.
- [x] Un monitor despierta una sesión inactiva con un evento marcado como externo.
- [x] `$loop 1m` dispara, y `watch_stop` lo detiene.
- [ ] Cerrar la sesión detiene sus monitores y tareas, sin reabrirla ni dejar procesos vivos. **Justificado:** gate nativo Windows verde (e2e_host_close_stops_quiet_monitor_and_job); Linux autenticado pendiente D2, leases/procesos probados por CI.
- [x] Si algo solo puede comprobarlo una persona, consta en `verificacion-final.md`.

## Directorio aprobado de monitores (2026-11-11)

- [x] Guardar y mostrar el directorio canónico y rechazar enlaces en la preparación, comprobación de lanzamiento y worker. Se conserva la elicitación de monitores y loops.
