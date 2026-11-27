# M9: Endurecimiento y corrección de bugs

**Estado:** completado · **Rama:** `main` · **Requiere:** M8 · **Diseño:** [`01-diseno-v2.md`](01-diseno-v2.md) §5

**Objetivo:** corregir con pruebas de regresión RED→GREEN todos los defectos de seguridad, fiabilidad, concurrencia, portabilidad Windows/Linux y empaquetado identificados en la auditoría profunda de v0.1.0, dejando una base limpia antes de los rediseños de M10–M13.

**Orden:** las tareas 1 a 8 son mayormente independientes por crate, salvo Tarea 3 (`ProcessTree` y `git_path` compartidos) que conviene ejecutar antes que Tarea 4 y Tarea 6. Aplica «Cómo trabajar» de `specs/README.md`: un test RED que reproduzca el fallo antes de cada fix, implementación mínima, `cargo xtask ci` al cierre del hito.

---

## Tarea 1: Sandbox QuickJS, watchdog y cota de `stallMs`

**Progreso:** correcciones implementadas en `a629ded`. La primera ejecución de las regresiones del motor dio siete fallos esperados. Pasaron `cargo xtask check` y `cargo test --workspace --locked` en Windows. El watchdog acumula el tiempo de trabajo de cada VM y excluye la ejecución de la VM hija, que tiene su propio reloj. El padre y sus hijos comparten el tope de mensajes.

**Bugs cubiertos:** C1 (`Reflect.construct`), C2 (bypass de watchdog + spam), C3 (panic por `stallMs`), H1 (mutación de `JSON.stringify`/prototipos), H7 (`scan_refs` alias/spread), M1 (strict vs sloppy mode), M9 (logs/fases sin cota).

**Archivos:** modifica `crates/wf-engine/src/prelude.js`, `crates/wf-engine/src/runtime.rs`, `crates/wf-engine/src/scheduler.rs`, `crates/wf-engine/src/refs.rs`, `crates/wf-engine/src/meta.rs`.

**Comportamiento:**
- **`prelude.js`:**
  - Capturar dentro del IIFE, antes de cualquier código de usuario, todas las primitivas intrínsecas usadas por el host: `Reflect.construct`, `JSON.stringify`, `JSON.parse`, `Array.isArray`, `Number.isFinite`, `Math.max`, `String`, `TypeError`, `RangeError`, `Object.defineProperty`. No usar `Array.prototype.includes` sobre literales mutables (`t === 'function' || t === 'symbol' || t === 'bigint'`).
  - Mover la serialización del resultado final (tanto de padre como de hijo) dentro del cierre de `prelude.js`, devolviendo un wrapper capturado al runtime para que redefinir `JSON.stringify` o `Array.prototype.includes` no pueda falsificar ni saltarse la validación JSON.
  - Validar/normalizar `reference` en `workflow(reference, args)` antes de serializar (`undefined`/función/símbolo produce el error legible `workflow requires a name or {scriptPath}`).
- **Modo estricto y semántica coherente (`runtime.rs` y `meta.rs`):**
  - Ejecutar el cuerpo con `"use strict";` y dentro de `(async function(){\n{body}\n})()` para coincidir exactamente con `meta.rs` (`Module::declare` en modo estricto y función regular).
  - Rechazar `Expression::ImportExpression` (`import(...)` dinámico) en `meta.rs` ya en fase de parseo.
- **Watchdog real de script (`runtime.rs`):**
  - Sustituir `mark_progress()` incondicional por un contador `in_flight_host_ops: AtomicUsize` (o pausar el temporizador de CPU solo mientras hay un agente/hijo realmente en espera externa) y llevar presupuesto acumulado de errores de host por ejecución (p.ej. máximo 256 errores consecutivos sin agente iniciado) para que `while (true) { try { await workflow("missing"); } catch {} }` o `await agent("x", { agentType: "missing" })` sean detenidos por el watchdog y no inunden `events.jsonl`.
- **Cota segura de `stall_ms` (`runtime.rs`, `scheduler.rs`):**
  - Validar y acotar `spec.stall_ms` a `1_000..=86_400_000` ms (1 s a 24 h); fuera de rango rechazar con error claro.
  - Usar `tokio::time::Instant::now().checked_add(stall)` en `scheduler.rs:397`, nunca `+` sin comprobación.
- **Límite de tamaño de `log()` y `phase()` (`runtime.rs`, `scheduler.rs`):**
  - Acotar `log()` a 8 KiB (truncando en frontera UTF-8 con sufijo `[truncated]`) y `phase()` a 256 bytes, y limitar la tasa/cantidad de mensajes de log por ejecución (p.ej. 10.000 mensajes con aviso explícito en `RunEvent::Limit`).
- **Análisis estático `scan_refs` (`refs.rs`):**
  - Visitar `IdentifierReference` para `"workflow"` y `"agent"`: cualquier referencia fuera de la posición callee de un `CallExpression` resuelto, o cualquier `CallExpression` con `SpreadElement` en los argumentos, marca `refs.dynamic = true`.

**Tests:**
- `date_proxy_cannot_leak_original_constructor_via_reflect_construct`.
- `mutated_json_stringify_cannot_bypass_child_or_parent_return_validation`.
- `catchable_host_error_loop_triggers_stall_watchdog_without_log_spam`.
- `huge_or_zero_stall_ms_is_rejected_without_panic`.
- `script_runs_in_strict_mode_matching_parse_script` y `dynamic_import_rejected_at_parse`.
- `scan_refs_marks_dynamic_on_aliased_or_spread_calls`.
- `oversized_log_and_phase_are_bounded`.

**Commit:** `fix(engine): harden QuickJS sandbox, stall watchdog, stallMs and static ref scan`

---

## Tarea 2: Integridad fail-closed del Scheduler, Store y Snapshots

**Progreso:** las siete primeras regresiones dieron los fallos esperados. Pasaron `cargo xtask check` y `cargo test --workspace --locked --quiet` en Windows. El scheduler cancela y drena el intento anterior antes de volver a usar su identificador, con una gracia de cinco segundos. Los snapshots nuevos de roles se escriben en un solo archivo y se siguen leyendo los pares legados completos. Se conserva la reutilización de lecturas de v1 hasta definir su invalidación en M11.

**Bugs cubiertos:** C4 (errores de `EventSink` capturables por JS), C5 (`SourceIdentity` mixed-case), C6 (snapshot `agentType` en 2 archivos), H2 (`WorkflowRef::Path` sin normalizar), H3 (`Workflows::find` symlinks), H4 (eventos `Tokens` perdidos y drop abrupto en `attempt`), H5 (retries/restart saltan `budget`), H6 (fallos en `WorkspaceWrite` sin barrera), M2 (`refuse_links` Windows `0x400` y rutas relativas), M3 (Unicode case y orden de `Workflows::scan`), M4 (NUL-byte crash tail), M5 (`Journal` locking y FD en `repair_tail`), M6 (`reserve` antes de budget/cancel), M7 (reuso `ReadOnly` tras mutación compartida), M8 (`AgentKey` portable 32/64-bit), L1/L2/L4/L5/L6/L7.

**Archivos:** modifica `crates/wf-core/src/key.rs`, `crates/wf-core/src/types.rs`, `crates/wf-store/src/{agent_types.rs,events.rs,journal.rs,lock.rs,paths.rs,sink.rs,workflows.rs}`, `crates/wf-engine/src/{child_sources.rs,children.rs,reuse.rs,scheduler.rs}`.

**Comportamiento:**
- **Fail-closed en persistencia (`scheduler.rs`):**
  - Todo fallo de `self.record(...)` dentro de `Scheduler` (incluidos `agent`, `reserve`, `observe`, `run_attempts`) invoca `self.fail(error.clone())` antes de devolver `Err`, de modo que `try/catch`, `parallel` o `pipeline` nunca puedan tragar una pérdida de journal/eventos y devolver `Completed`.
- **Drenado y cierre ordenado en `Scheduler::attempt` (`scheduler.rs`):**
  - Al dispararse `cancel`, `AgentDirective::Stop`/`Restart` o `timeout`, cancelar `child_token`, drenar `rx` y esperar al `future` del backend con timeout de gracia (p.ej. 5 s) antes de retornar y permitir un reintento con el mismo `agent_id`.
  - Respetar `directive.changed()` durante la espera de backoff entre reintentos (L5).
  - Re-comprobar `budget` antes de lanzar reintentos (schema, retryable y `Restart`) y comprobar `budget`/cancelación antes de incrementar `occurrences`/`next_id` definitivamente (H5, M6).
  - Serializar `paused.send_replace` y `record(RunEvent::Paused)` bajo lock para eliminar carreras de orden (L4).
  - Eliminar la doble resolución de `agentType` en `ChildHost::start_agent` (L1).
- **Normalización de identidades y snapshots atómicos (`child_sources.rs`, `agent_types.rs`, `workflows.rs`):**
  - Normalizar `WorkflowRef::Name` (lowercase uniforme) y `WorkflowRef::Path` (ruta relativa canónica con `/` portátil) en `with_expectations`, `verify`, caché y `manifest.json`.
  - Normalizar claves de `AgentTypes::with_expectations` a minúsculas.
  - Guardar snapshot de `agentType` en un único archivo atómico (`.snapshot.json` con `{ origin, toml }` o reemplazo tolerante de `.origin` huérfano) con permisos `0o700` en Unix (C6, L7).
  - Llamar `refuse_links(cwd)?` antes de `cwd.canonicalize()` en `Workflows::find` y comprobar `is_file()` antes de leer scripts en `WorkflowSourceRef::read_text` y `child_sources::read` (H3, L2).
  - Hacer determinista `Workflows::scan` (error ante duplicado por mayúsculas en el mismo directorio, extensión `.js` case-insensitive y validación ASCII o `.to_lowercase()` consistente) (M3).
- **Portabilidad de `refuse_links` y `RunDir` (`workflows.rs`, `paths.rs`, `lock.rs`):**
  - En Windows, inspeccionar el reparse tag real (rechazar `IO_REPARSE_TAG_SYMLINK` `0xA000000C` y `IO_REPARSE_TAG_MOUNT_POINT` `0xA0000003`, permitiendo tags de OneDrive Files On-Demand / Dev Drive / ProjFS).
  - Resolver rutas relativas contra `current_dir()` antes de recorrer ancestros en `refuse_links`.
  - Rechazar nombres reservados de dispositivo de Windows (`CON`, `NUL`, `COM1`…) en `RunDir::open`; comprobar `refuse_links` en `agents_dir()` y `runner.lock`.
- **Crash recovery, locking y claves (`journal.rs`, `sink.rs`, `reuse.rs`, `key.rs`):**
  - En `decode_lines`, tolerar una última línea incompleta (sin `\n`) compuesta por bytes `\0` (o JSON parcial seguido de `\0`) como cola de crash reparable (M4).
  - En `Journal::repair_tail`, leer desde el descriptor abierto `self.file` en lugar de `fs::read(&self.path)` y coordinar con `lock()`/`lock_shared()` como `events.rs` (M5).
  - En `recover_outcomes`, detectar duplicados contradictorios para el mismo `agent_id` en `events.jsonl` (L6).
  - En `ReusePolicy`, activar la barrera de escritura compartida (`writing_started = true`) también cuando un agente `WorkspaceWrite` no aislado termina en `Failed` o `Stopped` (H6). Documentar/evaluar invalidación de `ReadOnly` posteriores a una escritura no cacheada (M7, con flag o regla clara en M11).
  - En `wf-core/src/key.rs:35`, usar `(text.len() as u64).to_le_bytes()` para portabilidad 32/64-bit manteniendo los hashes de 64-bit idénticos (M8).

**Tests:**
- `sink_failure_cannot_be_caught_by_script_or_parallel`.
- `attempt_drains_tokens_and_waits_for_backend_cleanup_on_restart_and_timeout`.
- `schema_and_retryable_retries_respect_exhausted_budget`.
- `mixed_case_and_relative_child_refs_enforce_source_identity`.
- `orphaned_agent_type_origin_does_not_brick_resume`.
- `failed_shared_write_agent_trips_reuse_write_barrier`.
- `journal_repairs_nul_byte_crash_tail`.
- `workflows_find_rejects_symlinked_cwd_and_case_collision`.
- `agent_key_uses_u64_length_prefix_preserving_existing_digest`.

**Commit:** `fix(store,engine): enforce fail-closed persistence, normalize refs and fix reuse/recovery bugs`

---

## Tarea 3: `wf-codex` — Procesos, stdin `BrokenPipe`, `worktree.rs`, `command.rs` y `session_rpc.rs`

**Progreso:** tres regresiones iniciales fallaron en Windows por el cruce de identificadores RPC, el perfil activo y la información de herramientas MCP. La suite dirigida con `test-process`, `cargo xtask check` y `cargo test --workspace --locked --quiet` pasaron en Windows. Los repositorios Git anidados se preservan y quedan fuera de la caché cuando sus contenidos no se pueden verificar con la captura del worktree principal.

**Bugs cubiertos:** C1 (`BrokenPipe` en stdin + reaping), C2 (`ESRCH` en `ProcessGroupChild::kill`), C3 (8 defectos en `worktree.rs`), C4 (5 defectos en `command.rs`), C5 (`host.rs` readiness/supervisor/permisos/SIGTERM), C6 (`session_rpc.rs` id collision, 256 frames, wrapping, Close), C7 (`agent_id == ""`, `mcp_tool_call` error, límite en `ToolCall.name`, `retryable`, `CODEX_HOME=""`, `admin.rs`).

**Archivos:** modifica `crates/wf-codex/src/{process.rs,backend.rs,worktree.rs,command.rs,events.rs,host.rs,host/server.rs,session_rpc.rs,defaults.rs,admin.rs,monitor.rs}`.

**Comportamiento:**
- **Utilidad `ProcessTree` segura (`process.rs`):**
  - Centralizar spawn con `CREATE_NO_WINDOW` + `JobObject` (Windows) y `ProcessGroup` (Unix), aplicándola también a `admin.rs` y `session_rpc.rs`.
  - Implementar `terminate_and_reap(&mut self, grace: Duration)`: comprobar `try_wait()` antes de matar, en Unix enviar `SIGTERM` con gracia breve antes de `SIGKILL`, ignorar `ESRCH`/`NotFound` si el líder ya salió, y esperar siempre `wait().await` para evitar zombis y carreras de PGID.
- **Pipes de `CodexBackend::execute` (`backend.rs`):**
  - Ignorar `ErrorKind::BrokenPipe` en el escritor de stdin (cerrando el pipe) y usar `tokio::join!` en lugar de `try_join!` para no perder `turn.failed` ni `stderr` cuando Codex sale antes de consumir un prompt grande.
  - Rechazar `agent_id` vacío (`id.is_empty()`).
  - En error de stream, matar y hacer `wait().await` explícito del árbol antes de retornar a `run_isolated`.
- **Endurecimiento de `worktree.rs`:**
  - En `GitChild::drop`, matar **y** hacer `wait()` (evita zombis permanentes en Unix y locks sobre el tempdir de `hooks` en Windows).
  - Acotar también el tamaño de `stderr` a 64 MiB y decodificarlo con `String::from_utf8_lossy` (nunca `read_to_string` tras `.take()`).
  - Pasar `git_path()` y `--` antes de `path` en `git worktree add` y `git worktree remove`, más `-c gc.auto=0`.
  - Manejar entradas de directorio en `snapshot()` (sub-repositorios Git no seguidos) sin crashear ni descartar un `AgentOutcome::Completed`/`Stopped`; en `run_isolated`, evaluar `outcome` antes de permitir que un fallo de inspección oculte una parada o fallo reintentable.
  - Ejecutar `Worktree::create` y `Worktree::finish` vía `tokio::task::spawn_blocking` para no bloquear el executor Tokio.
  - Arreglar semántica de reutilización de worktrees sin cambios (`!changed`): si el worktree se eliminó por no tener cambios, permitir reutilizar su resultado (validando que `HEAD` del repo no cambió o marcando `WorktreeInfo { removed_clean: true }` explícitamente) en vez de gastar 4 comandos `git` en un snapshot inútil que siempre falla al reanudar.
- **Resolución y comandos (`command.rs`, `defaults.rs`, `events.rs`):**
  - En `resolve_codex`: filtrar `CODEX_WF_CODEX=""`; continuar recorriendo `PATH` cuando un candidato falla `native()` (conservando el primer error para el mensaje final); añadir el layout hoisted `<parent>/node_modules/@openai/codex-win32-{platform}/vendor/{triple}/bin/codex.exe`; canonicalizar antes de comprobar `/mnt` en WSL y comprobar bit ejecutable en Unix.
  - Formatear `model_reasoning_effort` con `toml_edit::Value::from(...)`; pasar `--model=<valor>` o rechazar valores que empiecen por `-`.
  - En `defaults.rs`, ignorar `CODEX_HOME=""` y resolver `[profiles.<name>]` si hay `profile` activo.
  - En `events.rs`, poblar `ToolDetail` con `error.message` en `mcp_tool_call`, acotar `ToolCall.name` a 1 KiB (UTF-8 safe), capturar `query` en `web_search` y ampliar `retryable()` con `contains("rate limit")`, `"too many requests"` y `"overloaded"`.
- **Host y RPC (`host.rs`, `host/server.rs`, `session_rpc.rs`):**
  - En `host.rs::ready()`, verificar conectividad real del socket en vez de solo `try_exists()`; si el shutdown del supervisor excede 5 s, matarlo y cosecharlo antes de devolver error; restringir permisos de logs de sesión (`0o600`/`0o700` en Unix).
  - En `session_rpc.rs`, exigir `value.get("method").is_none()` al emparejar respuestas JSON-RPC; sustituir el tope fijo de 256 frames por el timeout de 12 s (o tope alto de 10.000 frames); manejar `Message::Close` limpiamente y enviar `ws.close(None)` al terminar; capturar stderr acotado en caso de error.

**Tests:**
- `broken_pipe_on_early_exit_preserves_turn_failed_and_stderr`.
- `cancel_after_leader_exit_does_not_fail_with_esrch`.
- `worktree_handles_non_utf8_stderr_nested_git_dir_and_verbatim_paths`.
- `clean_removed_worktree_supports_consistent_reuse_semantics`.
- `resolve_codex_continues_path_after_wsl_mnt_or_bad_shim_and_finds_hoisted_npm`.
- `session_rpc_ignores_server_requests_with_same_id_and_handles_busy_stream`.
- `events_captures_mcp_error_detail_and_caps_command_name`.

**Commit:** `fix(codex): harden process tree reaping, worktrees, command discovery and session RPC`

---

## Tarea 4: `wf-watch` — Cron, sesiones, entrega y monitor

**Progreso:** siete regresiones fallaron antes de las correcciones. Pasaron `cargo xtask check` y `cargo test --workspace --locked --quiet` en Windows. El monitor sigue leyendo el proceso mientras entrega al hilo y limita la entrega final a 30 segundos. Un fallo al consultar el estado del hilo puede reintentarse, mientras que un error de encolado con resultado ambiguo se conserva como fallo.

**Bugs cubiertos:** W1 (`cron.rs` `1/2`, `mon-sun`, clock jump, `expires_at`, `+1`), W2 (`is_alive` lock exclusivo, claim no atómico, reparse `0x400`, TOCTOU `SessionClosed`), W3 (`MissedTickBehavior::Burst`, envío inline bloqueante/sin tope, avisos descartados y spam O(N²), UTF-8 truncado falso, cancelación sobrescrita, PowerShell OEM encoding, fallback `/bin/sh`), W4 (`Schedule::Once` sin límite, `valid_bounds`, `schedule_wakeup`, `parse_interval_report`).

**Archivos:** modifica `crates/wf-watch/src/{cron.rs,session.rs,delivery.rs,jobs.rs,schedule.rs,monitor.rs}` y `crates/wf-watch/src/monitor/{batch.rs,lines.rs,process.rs,state.rs}`.

**Comportamiento:**
- **`cron.rs`** (conservando la semántica documentada Vixie/Cronie para `*/N` verificada en `docs/bug-audit-2026-11-09.md`):
  - En `weekday`: normalizar paso sobre `0..=6` (mapeando `7` explícito a `0`), y permitir `sun` como límite superior `7` en rangos (`mon-sun`, `sat-sun`).
  - Rechazar signos `+` en números de cron (exigir dígitos ASCII puros).
  - En `next_in_timezone`, usar `candidate < end` (exclusivo de `expires_at`) y acotar el salto hacia atrás de reloj en `jobs.rs` usando `after.max(self.created_at)` para no matar jobs por ajuste NTP.
- **`session.rs` y `delivery.rs`:**
  - Cambiar `SessionHost::is_alive` a apertura read-only + `try_lock_shared()` para que sondas concurrentes nunca se bloqueen ni devuelvan falsos `true`.
  - Escribir `endpoint.json` atómicamente (temp+rename) antes de tomar/exponer `host.lock` y aplicar permisos `0o700`/`0o600` en Unix.
  - Usar la verificación de reparse tags de Windows compartida (no `0x400` crudo).
  - En `delivery.rs`, distinguir errores transitorios (`DeliveryError::Transient`) de fallos permanentes; si falla `backend.session()`, re-comprobar `self.alive(session)` y mapear a `SessionClosed` cuando la sesión ya cerró.
- **`monitor.rs` y submódulos:**
  - Configurar `ticker.set_missed_tick_behavior(MissedTickBehavior::Skip)` y situar `ticker.tick()` después de `receiver.recv()` y `&mut operation` en el `select!`.
  - Acotar el reintento final de entrega tras la salida/timeout del hijo (p.ej. máximo 30 s si la sesión sigue `Busy`) para que el monitor nunca quede colgado indefinidamente.
  - Reservar margen en `Batch` (o reemplazar la última línea normal) para avisos terminales de parada/timeout, calcular tamaño incremental en O(1), y evitar escribir `RunEvent::Limit` repetidos por líneas suprimidas por rate-limit.
  - En `lines.rs`, recortar secuencias UTF-8 incompletas al final cuando `truncated == true` antes de marcar `invalid_utf8`.
  - En Windows, prefijar `[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false);` al invocar PowerShell y propagar `$LASTEXITCODE`; en Unix usar `bash` con fallback a `/bin/sh`.
  - Verificar `delivery.is_alive()` antes de crear `stderr`/`events.jsonl`; usar `spawn_blocking` para `sync_all()`; preservar `Cancelled`/`SessionClosed` frente a errores de cleanup del proceso.
- **`jobs.rs` y `schedule.rs`:**
  - Acotar `Schedule::Once(at)` a `now + LIFETIME` (7 días).
  - Validar `id`, `prompt` (no vacío, ≤16 KiB) y `session` dentro de `valid_bounds()`.
  - En `schedule_wakeup`, rechazar cuando `wakes >= max_wakes` y limpiar `final_notice = false`.
  - En `parse_interval_report`, validar también el límite máximo de 7 días.

**Tests:**
- `cron_weekday_step_does_not_hit_sunday_and_allows_mon_sun`.
- `cron_rejects_plus_sign_and_survives_backward_clock_jump`.
- `concurrent_is_alive_probes_return_false_when_host_dead`.
- `delivery_maps_closed_race_to_session_closed_not_failed`.
- `monitor_truncating_multibyte_utf8_at_4096_does_not_flag_invalid_utf8`.
- `monitor_preserves_terminal_notice_when_batch_full_and_bounds_busy_exit`.
- `once_schedule_respects_max_horizon_and_valid_bounds_checks_prompt`.

**Commit:** `fix(watch): fix cron weekday/clock edge cases, shared lock probes and monitor stability`

---

## Tarea 5: IPC, Control y Runner (`codex-wf`)

**Progreso:** las regresiones iniciales reprodujeron la reescritura del estado en `Status` y el resultado de más de 64 KiB incrustado en eventos. En Windows pasaron `cargo xtask check`, `cargo test --workspace --locked --quiet` y `cargo deny --locked check licenses`. El resultado durable incluye su revisión para reconciliar una interrupción entre la escritura y `RunFinished`. El diseño v2 registra la elección del wrapper de IPC y la licencia descartada.

**Bugs cubiertos:** 1.1 (`accept()` aborta workflow), 1.2 (Windows named pipe DACL TOCTOU + `pipe.disconnect()`), 1.3 (`GetUserNameW` en `private_socket_dir`), 1.4 (`SUN_PATH` > 108 bytes), 1.5 (permisos `ipc/` y sockets huérfanos), 1.6 (`fsync` en `Status` sobre Tokio `current_thread`), 2.5 (`result.json` después de `RunFinished` y payload gigante en `events.jsonl`), 3.8 (`process_env::prepare()` rompe `session`), 3.10 (zombis Unix en `mcp`), 3.15 (`runner::status` altera mtime).

**Archivos:** modifica `crates/codex-wf/src/{control.rs,control_transport.rs,runner.rs,process_env.rs,cli.rs}`, `crates/codex-wf/src/commands/{session.rs,run.rs,watcher/process.rs,clean.rs}`, `crates/codex-wf/src/mcp/result.rs`.

**Comportamiento:**
- **`control.rs` y `runner.rs`:**
  - Reintentar errores transitorios de `listener.accept()` en `control::serve` (con backoff breve en `EMFILE`/`ENFILE`) en lugar de abortar el workflow; nunca sobrescribir un `RunStatus::Completed` ya alcanzado.
  - Omitir `state.save()` en comandos sin cambio de estado (`Status`, `StopAgent`, `RestartAgent`) y descargar escrituras de estado a `spawn_blocking`.
  - Escribir `result.json` **antes** de emitir `RunEvent::RunFinished`; cuando el resultado serializado supere 64 KiB, omitirlo en `RunFinished` (dejando `result: None` y referencia a `result.json`), eliminando el brickeo ante crash entre ambos pasos y reduciendo el tamaño de `events.jsonl`.
- **`control_transport.rs` y `session.rs`:**
  - En Windows, obtener el SID exacto del token del proceso (`OpenProcessToken` + `GetTokenInformation(TokenUser)`) mediante crate seguro sin `unsafe` (o wrapper aislado si fuera necesario, documentando en `01-diseno-v2.md` si requiere crate dedicado) tanto para la named pipe como para `private_socket_dir`; crear la primera instancia del pipe ya con DACL restrictivo sin llamar a `pipe.disconnect()` en instancias posteriores.
  - Validar `endpoint.as_bytes().len() < 100` en todos los sockets Unix/AF_UNIX (`bind_temporary` y `session::run`), con fallback a `/tmp` en Unix.
  - Crear `<root>/ipc` con `safe_dir` (`0o700` atómico y sin symlinks).
- **Ciclo de vida de procesos (`process_env.rs`, `run.rs`, `watcher/process.rs`):**
  - Omitir `process_env::prepare()` en `Command::Session` y tolerar handles no modificables (`ERROR_INVALID_HANDLE`/`ERROR_INVALID_PARAMETER`).
  - Reapear hijos desacoplados en Unix (`spawn_blocking(move || { let _ = child.wait(); })` o doble fork) para evitar procesos `<defunct>` dentro de `codex-wf mcp`.
- **Preservación de antigüedad para `clean` (`clean.rs`, `runner.rs`):**
  - Calcular antigüedad en `clean.rs` usando el máximo entre `events.jsonl`, `journal.jsonl`, `result.json` y un campo `updated_at` en `state.json`, evitando que `runner::status()` resetee la elegibilidad de borrado.

**Tests:**
- `transient_control_accept_error_does_not_abort_running_workflow`.
- `control_status_does_not_rewrite_state_file`.
- `result_json_is_written_before_run_finished_and_large_payload_omitted_from_events`.
- `unix_socket_path_enforces_sun_path_byte_limit`.
- `detached_runner_does_not_leave_zombie_in_parent`.

**Commit:** `fix(ipc,runner): harden control server, Windows pipe/SID, result ordering and child reaping`

---

## Tarea 6: CLI, Instalador, `clean`, `terminal.rs` y Watchers (`codex-wf`)

**Progreso:** implementadas las correcciones y reproducidas las regresiones de leases, TOML, tombstones y reanudación.
La instalación conserva un manifiesto pendiente para reconocer sus escrituras parciales. La reanudación incluye los
eventos en la huella y restaura los archivos si falla el arranque antes de que se publique una ejecución nueva.
La validación cruzada del hito se registra al final de este documento.


**Bugs cubiertos:** 2.2 (carrera 1 s `start`/`wait`), 2.3 (leaks `prepared` en resume y en `watch.rs`), 2.4 (mutación no atómica en resume y `events.jsonl` fuera de fingerprint), 2.6 (`CODEX_WF_SESSION_HOST=""`), 2.8 (resume borra `source_path`), 2.9 (`schedule_wakeup` desincronizado), 3.1 (`clean --apply` tombstone brickea todo), 3.2 (`toml_edit` panic + `InlineTable` + decor), 3.3 (fallo parcial de `install` brickea upgrades + bloqueo de binario Windows), 3.4 (`watcher::status` TOCTOU), 3.5 (`loops.rs` emite `Completed` al parar), 3.6 (`\\?\` en Windows), 3.7 (`wt.exe ;` injection y `-w 0`), 3.9 (`ActivityLease` lock exclusivo y leak de `.lock`), 3.11 (`watch` crashea tras `clean`), 3.12 (`print_control` y symlinks OS), 3.13 (`notify` sin límite), 3.14 (`doctor` incompleto).

**Archivos:** modifica `crates/codex-wf/src/{cli.rs,terminal.rs,notify.rs}`, `crates/codex-wf/src/commands/{clean.rs,install.rs,install/binary.rs,uninstall.rs,doctor.rs,activity.rs,status.rs,run.rs,watcher.rs,watcher/loops.rs,watch.rs,watch/watches.rs}`, `crates/codex-wf/src/mcp/{caller.rs,preview.rs,tokens.rs,watch.rs,completion.rs}`.

**Comportamiento:**
- **`clean.rs` y `status.rs`:**
  - Mover tombstones fuera de `runs/` a `<state_root>/trash/cleaning-<uuid>`, ignorar `cleaning-*` en `list_runs`, reintentar el borrado de `trash/` en cada `clean --apply`, y registrar errores por ejecución en `report.skipped` en vez de abortar el bucle con `?`.
  - Limpiar también sockets huérfanos en `ipc/`, locks obsoletos en `processes/`, y watchers/sesiones terminados en `clean --apply` / `uninstall --purge`.
- **`install.rs`, `install/binary.rs`, `uninstall.rs`, `activity.rs`, `doctor.rs`:**
  - Eliminar todos los `IndexMut` (`doc["..."]`) de `toml_edit` sustituyéndolos por `get_mut`/`as_table_like_mut` con errores claros; comparar tablas TOML por valor semántico sin decor.
  - Hacer `install` recuperable ante fallo parcial (actualizar `install.json` atómicamente o revertir pasos previos) y usar `self_replace` / rename-aside en Windows al sustituir `codex-wf.exe`.
  - En `ActivityLease::claim`, usar `try_lock_shared()` sobre `install.lock`, borrar el `.lock` propio en `Drop`, y podar `.lock` huérfanos desbloqueados en `has_active()`.
  - Ampliar `doctor` para verificar las 6 entradas de skills, `env.CODEX_HOME`/`CODEX_WF_HOME`, y rechazar `codex_home` enlazado.
- **Rutas Windows `\\?\` y `terminal.rs`:**
  - Crear `canonicalize_display(path)` que elimine el prefijo `\\?\` para unidades normales en Windows antes de persistir `cwd`/`source_path` o pasarlo a procesos externos (`wt.exe`, `powershell.exe`, `conhost.exe`, `codex`, `git`).
  - Escapar `;` como `\;` en todos los argumentos pasados a `wt.exe`; combinar `split-pane` y retorno de foco en una sola invocación (`;` `move-focus` `previous`) evitando la carrera entre dos procesos `wt.exe`.
  - En `cli.rs::print_control`, usar `.is_ok_and(...)` como `print_status` y limitar la prohibición de enlaces a descendientes bajo el `root` canonicalizado (sin rechazar enlaces del SO sobre `/tmp` o `/var`).
- **Watchers, `notify` y MCP resume/start:**
  - Arreglar TOCTOU de `watcher::status` (re-leer `state.json` bajo `watcher.lock`), orden de `request_stop` (`stop_marker()` primero), y emitir `RunStatus::Stopped` en `loops.rs` para `Stopped`/`SessionClosed`.
  - Filtrar `CODEX_WF_SESSION_HOST=""` en `mcp/caller.rs`.
  - Limpiar `self.candidate` al terminar un resume exitoso (y mediante guard RAII en errores de `prepare`), escribir `script.js` atómicamente, incluir `events.jsonl` en `resume_fingerprint`, preservar `source_path` en `resume` (con fallback a `dir.script_path()`), y comprobar el tope de 256 tokens **antes** de crear directorios en `mcp/watch.rs`.
  - Ampliar el margen de arranque en `launch_with_program` / distinguir estado `"starting"` para eliminar la carrera de 1 s con `workflow_wait`; devolver `timedOut: false` cuando `timeout_seconds == 0`.
  - Acotar reintentos de `notify::deliver` (p.ej. TTL de 15 min con backoff) para no bloquear `codex-wf.exe` indefinidamente en Windows.
  - Hacer `codex-wf watch` tolerante a `NotFound` cuando se borra un run mientras está abierto y detener el polling de runs terminales (re-descubrimiento cada 1 s).

**Tests:**
- `interrupted_clean_tombstone_does_not_block_install_uninstall_or_retry_clean`.
- `install_handles_inline_mcp_servers_without_panic_and_ignores_trailing_comments`.
- `concurrent_activity_leases_succeed_and_clean_up_on_drop`.
- `wt_command_escapes_semicolons_and_strips_windows_verbatim_prefix`.
- `watcher_status_re_reads_under_lock_and_stopped_loop_emits_stopped`.
- `resume_cleans_staging_dir_and_preserves_source_path`.
- `watch_survives_external_clean_without_exiting`.

**Commit:** `fix(cli,mcp): fix clean tombstones, install safety, terminal escaping and watcher/resume races`

---

## Tarea 7: `wf-tui` — Lector de eventos, renderizado Unicode/Windows y UX básica

**Progreso:** seis regresiones RED→GREEN cubren el lector, historial, Unicode, teclas y renderizado del panel.
El lector confirma el offset por líneas completas. El panel conserva hasta 500 mensajes por historial y el
texto de salida de las últimas 50 herramientas. Los avisos se muestran sin duplicados y el error queda visible.


**Bugs cubiertos:** TUI #1 (`EventReader` crash-tail corruption), #2 (retención de memoria `pending` y colecciones sin cota), #3 (`\r\n` literal y Bidi), #4 (`Progress` oculta `Error:` y duplica límites), #5 (footer en `height <= 5` y ancho CJK en `ConfirmStop`), #6 (filtro invisible en `Runs` y `Agents` vacío), #7 (vista inicial 1 workflow + 1 watcher + `elapsed` de watchers), #8 (`current_phase` en resume), #9 (panic hook, `KeyEventKind::Release`, burst redraws), #10 (`Detail` `.take(height)`, `clipped()` sin asignaciones por char), #11 (texto watcher, CapsLock/Ctrl+Shift+C).

**Archivos:** modifica `crates/wf-tui/src/{reader.rs,model.rs,theme.rs,terminal.rs,app.rs,input.rs}` y `crates/wf-tui/src/views/{mod.rs,progress.rs,detail.rs,runs.rs,agents.rs}`.

**Comportamiento:**
- **`reader.rs`:** avanzar `self.offset` únicamente por `consumed` (hasta el último `\n` parseado con éxito), no retener un `Vec` con alta marca de agua permanente entre polls, y manejar de forma atómica un fallo en la línea `k` sin desincronizar `offset`/`line`.
- **`model.rs`:** reiniciar `self.current_phase = None` en `RunStarted`; acotar `logs`, `limits`, `diagnostics` (p.ej. 500 entradas con contador de descartes) y retener `ToolDetail::output_tail` solo para las últimas 50 herramientas manteniendo `tools_total`.
- **`theme.rs`:** normalizar `\r\n` → `\n` antes de escapar caracteres de control, escapar controles Unicode Bidi (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`, `U+061C`), y reescribir `clipped()` sin asignar `String`/`Span` por carácter respetando anchos Unicode.
- **Vistas (`progress.rs`, `mod.rs`, `runs.rs`, `agents.rs`, `detail.rs`):**
  - Deduplicar mensajes entre `logs`, `limits` y `result_limits()`; alinear el cuadro de logs al final (o recortar por línea) garantizando que `Error:` sea siempre visible y que la lista de fases conserve al menos 3 filas.
  - Pasar `compact = width < 60 || footer_height == 1` a `footer()` y recortar el nombre en `ConfirmStop` por ancho de pantalla.
  - Mostrar el filtro activo en el título de `Runs`, mostrar estado vacío explícito en `Agents`, y pasar `.take(usize::from(inner.height))` en `detail.rs`.
- **Entrada y terminal (`terminal.rs`, `input.rs`, `app.rs`, `commands/watch.rs`):**
  - Instalar panic hook en `Session` que restaure el modo raw/pantalla alternativa antes de imprimir el panic.
  - Ignorar `KeyEventKind::Release` y coalescer eventos `Resize` dentro del timeout de `next_key()`; aceptar letras mayúsculas (CapsLock) y `Ctrl+Shift+C`.
  - Agrupar workflows + watchers en una sola llamada `extend_runs`, reconciliar selección después de `poll_watches`, mostrar `elapsed` de watchers, y corregir el aviso de watcher (`"monitors/loops"`).

**Tests:**
- `event_reader_recovers_cleanly_after_crash_tail_truncation_shorter_or_longer`.
- `safe_normalizes_crlf_and_escapes_bidi_controls`.
- `progress_error_remains_visible_when_prior_log_wraps_and_limits_are_deduped`.
- `confirm_stop_and_footer_fit_short_and_cjk_terminals`.
- `runs_view_shows_active_filter_and_single_workflow_plus_watcher_opens_runs`.
- `run_started_on_resume_clears_current_phase`.
- `next_key_ignores_windows_release_events`.

**Commit:** `fix(tui): fix EventReader truncation, CRLF/Bidi rendering, layout clipping and input bugs`

---

## Tarea 8: `xtask`, empaquetado, `code-review.js`, skills y CI

**Progreso:** cuatro regresiones reprodujeron los errores del checksum y del workflow de revisión. Se separó
la compilación de los tests de xtask con target explícito en Windows. El smoke observa el estado y el lock del
runner. Las acciones de CI quedaron fijadas a commits publicados.


**Bugs cubiertos:** #12 (`xtask package` `.sha256` filename/path), #13 (`smoke` `/bin/dirname`), #14 (`wsl.sh` sin `dist/` y errores silenciosos), #15 (`archive.rs` rutas relativas/TOCTOU), #16 (`smoke` 180 s stall + `sleep(500ms)`), #17 (4 bugs en `code-review.js`), #18 (contradicciones en `SKILL.md`, `api.md`, `LEEME.md`), #19 (doble build Windows CI, `secrets.yml`, `debug = "line-tables-only"`, `clippy.toml`).

**Archivos:** modifica `xtask/src/{package.rs,package/wsl.sh,archive.rs,smoke.rs,smoke/environment.rs,main.rs}`, `assets/workflows/code-review.js`, `skills/workflow/SKILL.md`, `skills/workflow/references/api.md`, `packaging/LEEME.md`, `.github/workflows/{ci.yml,secrets.yml}`, `Cargo.toml`, `clippy.toml`.

**Comportamiento:**
- **`xtask`:**
  - Construir ruta `.sha256` añadiendo `.sha256` al `OsString` y escribir el `file_name()` real del archivo ZIP de forma atómica.
  - Resolver `dirname`/`uname`/`chmod` buscando en `["/usr/bin", "/bin"]`.
  - Crear `output.parent()` antes de invocar `wsl.sh` y emitir errores claros en stderr en `wsl.sh`.
  - Normalizar rutas relativas en `write_archive` y usar `file.metadata()` sobre el descriptor abierto.
  - En `smoke.rs`, comprobar el estado del runner para fallar rápido si crashea y esperar su salida real en lugar de `sleep(500ms)`.
  - Evitar la doble compilación del workspace en `xtask ci` en Windows (ejecutar tests de `xtask` aparte sin forzar `--target` para todo el workspace); comprobar `CARGO_TARGET_DIR` relativo en `target_dir_is_synced` y detectar la raíz por `Cargo.toml`.
  - Validar que la versión en `packaging/LEEME.md` coincida con `CARGO_PKG_VERSION`.
- **`assets/workflows/code-review.js`:**
  - Comprobar `coverage.stoppedBy === 'budget'` **antes** del crítico `xhigh`.
  - Pasar `alreadySeen: Array.from(seen.values())` en rondas `max` con `round > 1`.
  - Normalizar rutas (`\`, `./`) y `category.toLowerCase()` en `key()`.
  - Conservar `reasons` de cada verificador en el hallazgo devuelto y asignar etiquetas descriptivas `verify ${finding.file}:${finding.line} (${i+1}/${n})`.
  - Restringir el rechazo de PR numbers a `#\d+` o enteros cortos `<= 6` dígitos sin colisionar con SHAs cortos de 7+ dígitos.
- **Docs, Skills y CI:**
  - Corregir contradicción `"before requesting approval"` en `skills/workflow/SKILL.md:38` y typo `"review"` → `"revision"` en `api.md:104`.
  - Añadir `Swatinem/rust-cache` y fijar acciones por SHA en `.github/workflows/ci.yml`; cambiar `mkdir` a `mkdir -p` en `secrets.yml`.
  - Cambiar `debug = 0` a `debug = "line-tables-only"` en `[profile.test]` y retirar `allow-dbg-in-tests = true` de `clippy.toml`.

**Tests:**
- `package_sidecar_uses_actual_output_filename_and_handles_extensionless_path`.
- `code_review_xhigh_skips_critic_when_budget_stopped_in_pipeline`.
- `code_review_max_passes_already_seen_on_round_two_and_retains_verifier_reasons`.
- `code_review_dedup_normalizes_paths_and_category_case`.
- `package_verifies_leeme_version_matches_workspace`.

**Commit:** `fix(xtask,workflows,ci): fix packaging sidecar, smoke portability and code-review bugs`

---

## Aceptación de M9

- [x] Todos los tests de regresión RED→GREEN de las Tareas 1–8 existen y pasan.
- [x] Cero fallos en `cargo xtask ci` en Windows y WSL.
- [x] Ningún test de regresión lanza procesos reales de Codex ni consume cuota.
- [x] Escaneo de secretos (`scripts/check-secrets.py`) con 0 hallazgos no justificados.

Verificación sobre `54d0f8b`: `cargo xtask ci` pasó en Windows y WSL, y el escáner
de secretos reportó 0 hallazgos. Las pruebas de cuota siguieron ignoradas.
Véase [verificación final](verificacion-final.md#m9--verificación).