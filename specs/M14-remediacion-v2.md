# M14: Remediación de auditoría v2

**Estado:** verificado · **Rama:** `main` · **Requiere:** M13 · **Diseño:** [`01-diseno-v2.md`](01-diseno-v2.md) §4–§5

**Objetivo:** cerrar con pruebas RED→GREEN el bug crítico de `code-review.js` y todos los hallazgos altos y medios detectados en la revisión adversarial de la implementación M9–M13, dejando v2 consistente, seguro en Windows y WSL, y con documentación y skills alineadas al código real.

**Orden:** seguir las tareas 1 a 7 en orden. La Tarea 3 centraliza el helper de enlaces para Windows antes de reutilizarlo en los demás módulos si conviene, o se puede aplicar junto a T4/T5. Mantener vigilancia de espacio libre en `C:` (`cargo clean` si baja de 10 GB; parar si baja de 5 GB). No ejecutar tests E2E de cuota ni hacer push.

---

## Tarea 1: Workflows built-in — Schema estricto de `code-review.js` y normalización de rutas

**Hallazgos cubiertos:** `[Crítico]` `findingSchema` sin `'symbol'` en `required`; `[Alto]` severidad ordenada lexicográficamente en `code-review.js`; `[Alto]` rutas sin normalizar en `bug-hunt`, `test-coverage`, `deep-research`, `refactor-worktrees`; `[Medio]` veredicto `PLAUSIBLE` con solo refutaciones, `dry` afectado por fusión transitiva, verificación secuencial, `prefix` de subdirectorio en `refactor-worktrees`, solapamiento de `testPath` en `test-coverage`, `areas` y comas en `localPath`.

**Archivos:** modifica `assets/workflows/{code-review.js,bug-hunt.js,refactor-worktrees.js,test-coverage.js,deep-research.js}`, `crates/codex-wf/tests/{code_review.rs,builtin_workflows.rs}`.

**Comportamiento:**
- **Strict Structured Output en todos los workflows built-in:**
  - En `code-review.js`, añadir `'symbol'` a `findingSchema.required` y restringir `severity` a `enum: ['critical', 'high', 'medium', 'low', 'info']`.
  - Añadir una aserción de test automatizada que inspeccione **todos** los esquemas JSON de todos los workflows built-in (`code-review`, `bug-hunt`, `refactor-worktrees`, `test-coverage`, `deep-research`) verificando recursivamente que todo objeto con `additionalProperties: false` incluya el 100 % de las claves de `properties` en `required`.
- **Correcciones en `code-review.js`:**
  - Ordenar severidad por rango explícito `['critical', 'high', 'medium', 'low', 'info']` (conservando la más severa al agrupar), nunca alfabéticamente.
  - En `verify()`: si `votes.notRefuted === 0 && votes.refuted > 0 && votes.failed > 0`, marcar como `'UNVERIFIED'` (nunca `'PLAUSIBLE'` sin al menos un voto que no refute).
  - Contar rondas `dry` en `max` comparando hallazgos individuales nuevos vistos antes de la fusión transitiva de grupos (no `findings.length <= before`).
  - Paralelizar la verificación de hallazgos en `code-review.js` usando `parallel` (respetando la concurrencia del scheduler) en vez de un `for ... await` secuencial.
- **Correcciones en los 4 workflows nuevos:**
  - Normalizar `\` → `/` y eliminar prefijo `./` en todas las rutas devueltas por los agentes (`finding.file`, `citation.file`, `conflict.file`) antes de validar pertenencia al alcance en `bug-hunt.js`, `test-coverage.js`, `deep-research.js` y `refactor-worktrees.js`.
  - En `refactor-worktrees.js`, resolver `within()` respecto a `repo.gitStatus().prefix` cuando `cwd` es un subdirectorio del repositorio Git.
  - En `test-coverage.js`, detectar colisiones de `testPath` entre `jobs` **antes** de lanzar worktrees en paralelo.
  - En `deep-research.js`, normalizar `localPath(input)` antes de deduplicar `args.areas`; en `bug-hunt.js`, `test-coverage.js` y `deep-research.js`, rechazar o escapar comas (`,`) en `localPath` para no romper el glob con llaves `{path,path/**}`.

**Tests:**
- `all_builtin_workflow_schemas_satisfy_openai_strict_required_properties`.
- `code_review_keeps_highest_severity_on_merge_and_does_not_mark_only_refuted_plausible`.
- `code_review_max_transitive_merge_does_not_count_productive_round_as_dry`.
- `code_review_verifies_multiple_findings_in_parallel`.
- `builtin_workflows_normalize_windows_and_dot_slash_agent_paths`.
- `test_coverage_rejects_duplicate_test_path_before_spawning_worktrees`.
- `refactor_worktrees_accepts_paths_from_subdirectory_cwd`.

**Progreso:** implementada. La prueba de esquema inspecciona los esquemas de salida enviados a agentes en las cinco rutas del catálogo. Los esquemas de entrada conservan sus argumentos opcionales. Las regresiones cubren votos solo de refutación, nuevas evidencias que unen grupos, verificación concurrente, rutas devueltas por agentes y colisiones previas al lanzamiento de worktrees. `refactor-worktrees` interpreta las rutas de entrada desde `cwd` y las convierte a rutas relativas a la raíz Git antes de editar.

**Commit:** `fix(workflows): fix strict findingSchema required fields, severity rank and Windows path normalization`

---

## Tarea 2: `AppServerBackend` — Seguridad de socket, estabilidad de canal y paridad

**Hallazgos cubiertos:** `[Alto]` socket sin ACLs Windows ni chequeo `SUN_PATH` Unix; `[Alto]` límite 1 MiB mata todos los agentes paralelos; `[Alto]` buffer 128 frames + `try_send` mata turnos en streaming/aprobación; `[Alto]` `additionalPermissions` y `networkAccess`/`writableRoots` sin validar + igualdad rígida de `approvalPolicy`; `[Medio]` `retryable`/5xx/`serverOverloaded`/`retry_after_ms` perdidos, errores de `unsubscribe` enmascaran resultados/worktrees/rechazos, `events.rs::tool` `exitCode != 0` / `webSearch.query` / `mcpToolCall` server prefix, leak de `TempDir` en early-return de `runner.rs`, `Worktree::drop` bloqueante en `start_session`, `open_thread`/`turn/start` sin `cancel`.

**Archivos:** modifica `crates/wf-codex/src/app_server/{native.rs,client.rs,approvals.rs,mod.rs,session.rs,events.rs}`, `crates/wf-codex/src/session_rpc.rs`, `crates/wf-codex/src/events.rs`, `crates/codex-wf/src/runner.rs`.

**Comportamiento:**
- **Socket privado endurecido (`app_server/native.rs`):**
  - En Windows, crear el directorio del socket con DACL exclusivamente para el SID del proceso actual (reutilizando `windows_identity` / `windows_acl` sin `unsafe`, igual que `commands/session.rs`).
  - En Unix y Windows AF_UNIX, validar longitud de ruta `< 100` bytes (con fallback a `/tmp` en Unix).
- **Resiliencia del WebSocket compartido (`app_server/client.rs`):**
  - Configurar `AppServerBackend` con `max_frame_size` / `max_message_size` de **8 MiB** (en paridad con `ExecBackend`), manteniendo 1 MiB solo si se desea para el proxy simple de `session_rpc`.
  - En `Client::drive`, ignorar con diagnóstico las líneas no JSON individuales en lugar de abortar toda la conexión compartida.
  - Elevar el buffer por hilo a al menos `2048` frames y **desacoplar la espera de `approvals::review()`** del bucle de drenado de `subscription.messages` usando `tokio::select!` (drenando notificaciones/deltas mientras espera la decisión humana de 120 s) para que nunca se evicte un hilo activo.
- **Defensa en profundidad de sandbox y aprobaciones (`approvals.rs`, `mod.rs`):**
  - Rechazar siempre cualquier petición de aprobación que incluya `params["additionalPermissions"]` no nulo/no vacío.
  - En `open_thread`, validar `opened["sandbox"]["type"]`, comprobar `opened["sandbox"]["networkAccess"] != true` (rechazar acceso a red no autorizado) y verificar `opened["sandbox"]["writableRoots"]` cuando `sandbox == WorkspaceWrite`.
  - Validar `opened["approvalPolicy"]` tanto en modo interactivo como no interactivo usando comprobación estructural de campos esperados (tolerando campos adicionales futuros de Codex ≥ 0.168) en lugar de igualdad JSON exacta.
- **Errores, reintentos, cancelación y paridad (`mod.rs`, `session.rs`, `events.rs`, `runner.rs`):**
  - Reutilizar `crate::events::retryable(...)` y `failure_kind(...)` en `completed()` para preservar reintentos en 5xx, `serverOverloaded`, timeouts y variantes objeto de `codexErrorInfo`, extrayendo `retry_after_ms` si está presente; ampliar `events.rs::retryable` para `status_code` y cadenas numéricas.
  - En `run_agent`, `Session::finish` y `open_thread`, registrar fallos de `unsubscribe` solo como diagnóstico sin sobrescribir un `AgentOutcome::Completed`/rechazo de seguridad ni descartar un `WorktreeInfo` conservado.
  - Envolver `open_thread` y `turn/start` con `tokio::select!` sobre `cancel.cancelled()`.
  - En `runner.rs`, garantizar `backend.shutdown().await` mediante guard o bloque de cierre incluso si fallan pasos intermedios tras `backend.activate(...)`.
  - En `start_session`, mover el cleanup de `Worktree` si `open_thread` falla a `tokio::task::spawn_blocking`.
  - En `app_server/events.rs::tool`, marcar `ToolStatus::Failed` cuando `item["exitCode"] != 0` o `status == "cancelled"`, incluir `item["query"]` en `webSearch` y formatear `server.tool` en `mcpToolCall`.

**Tests:**
- `app_server_socket_enforces_sun_path_and_private_permissions`.
- `app_server_handles_4mib_frame_without_dropping_parallel_agents`.
- `app_server_drains_deltas_during_approval_wait_without_evicting_thread`.
- `app_server_rejects_additional_permissions_and_unexpected_network_access`.
- `app_server_accepts_forward_compatible_granular_approval_policy_fields`.
- `app_server_preserves_retryable_5xx_overload_and_completed_outcome_on_unsubscribe_error`.
- `app_server_tool_parser_marks_nonzero_exit_failed_and_keeps_mcp_server_and_search_query`.
- `app_server_real_zero_quota_handshake` (`#[ignore]`, sin cuota: solo `initialize` → `thread/start` → `thread/unsubscribe`).

**Progreso:** implementada. El socket pasa la comprobación de longitud y permisos privados en cada arranque. Los fixtures de protocolo cubren mensajes de 4 MiB, líneas JSON inválidas, 2400 deltas durante una aprobación, política compatible con campos nuevos y rechazo de red, permisos adicionales y escrituras fuera del directorio. El búfer reserva espacio para controles y eventos terminales y registra los deltas que tuvo que omitir. Los fallos de limpieza se registran como diagnósticos. La prueba de handshake nativo queda etiquetada como manual y usa un `CODEX_HOME` temporal.

**Commit:** `fix(codex): harden AppServerBackend socket ACLs, 8MiB/channel stability, approvals and tool parity`

---

## Tarea 3: Eliminar todos los `0x400` residuales en Windows y corregir `wf-watch` / `worktree`

**Hallazgos cubiertos:** `[Alto]` 7 sitios residuales con `file_attributes() & 0x400`; `[Alto]` `monitor::execute` omite reap tras timeout/rate-stop; `[Medio]` wrapper PowerShell oculta fallo de cmdlet tras `$LASTEXITCODE = 0`, `session_rpc` falla tras `Delivered` en cleanup, `host.rs` y `monitor/process.rs` sin tolerancia `ESRCH`/`SIGTERM`, `delivery.rs` `NotFound` TOCTOU, `worktree.rs` `usize` en hash de snapshot.

**Archivos:** modifica `crates/wf-core/src/{lib.rs,session_lease.rs}`, `crates/wf-store/src/workflows.rs`, `crates/wf-codex/src/{worktree.rs,host.rs,session_rpc.rs}`, `crates/wf-watch/src/{monitor.rs,monitor/process.rs,delivery.rs}`, `crates/codex-wf/src/{repo.rs,commands/install.rs,commands/clean.rs,commands/watcher/paths.rs}`, `xtask/src/archive.rs`.

**Comportamiento:**
- **Única primitiva `wf_core::is_symlink_metadata(metadata)`:**
  - Usar `metadata.file_type().is_symlink()` (que en Rust sobre Windows comprueba únicamente `IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT`, permitiendo OneDrive Files On-Demand, Dev Drive y ProjFS) y eliminar todas las comprobaciones crudas de `0x400` en:
    1. `crates/codex-wf/src/repo.rs`
    2. `crates/wf-core/src/session_lease.rs`
    3. `crates/wf-codex/src/worktree.rs`
    4. `crates/codex-wf/src/commands/install.rs`
    5. `crates/codex-wf/src/commands/clean.rs`
    6. `crates/codex-wf/src/commands/watcher/paths.rs`
    7. `xtask/src/archive.rs`
  - En `install.rs` y `clean.rs`, acotar la comprobación de ancestros al directorio raíz esperado sin rechazar symlinks de sistema por encima de la raíz (como `/tmp` o `/var`).
- **Correcciones en `wf-watch` y `wf-codex`:**
  - En `wf-watch/src/monitor.rs`, esperar y reapear `&mut operation` siempre que `!state.exited` (eliminar la condición `&& state.end.is_none()`).
  - En el wrapper PowerShell de `wf-watch/src/monitor.rs`, inicializar `$global:LASTEXITCODE = $null` antes del comando del usuario y evaluar primero `!$wfCommandSucceeded` cuando `$LASTEXITCODE` sea `$null` o `0` para que un cmdlet fallido tras un binario nativo exitoso devuelva salida `1`.
  - En `wf-watch/src/monitor/process.rs` y `wf-codex/src/host.rs`, tolerar `ESRCH`/`NotFound` al matar procesos ya cosechados, aplicar gracia breve `SIGTERM` en Unix, y matar/reapear `server` si falla crear el marcador `stop`.
  - En `wf-codex/src/session_rpc.rs`, si `exchange` devolvió `Ok(SessionResponse::Delivered)`, no sobrescribir el éxito por un error de cleanup del proxy.
  - En `wf-watch/src/delivery.rs`, si `SessionHost::endpoint` falla con `NotFound`, re-comprobar `self.alive(session)` para mapear a `SessionClosed`.
  - En `wf-codex/src/worktree.rs:183`, usar `u64::try_from(name.len())` (`.to_le_bytes()`) en el hash de snapshot para portabilidad 32/64-bit.

**Tests:**
- `no_production_code_uses_raw_0x400_reparse_attribute_mask` (o tests unitarios por módulo + verificación).
- `monitor_reaps_child_when_cancelled_during_timeout_cleanup`.
- `powershell_monitor_wrapper_fails_when_cmdlet_fails_after_native_exit_zero` (Windows).
- `session_rpc_preserves_delivered_outcome_when_proxy_cleanup_errors`.
- `delivery_maps_missing_endpoint_to_session_closed_when_host_dead`.

**Progreso:** implementada. La validación usa el tipo de enlace del sistema y ya no interpreta todo punto de reanálisis de Windows como enlace. Instalación y limpieza comprueban los enlaces desde la raíz de su operación. Los procesos de monitor y del supervisor intentan terminar con gracia y esperan la salida. La entrega conserva la confirmación aunque falle la limpieza del proxy y vuelve a comprobar el lease cuando desaparece el endpoint.

**Commit:** `fix(platform,watch): remove raw 0x400 reparse checks and fix monitor reaping and PowerShell exit status`

---

## Tarea 4: Motor y Store (`wf-engine` / `wf-store`) — Ciclos raíz, `RunSink`, `scan_refs`, `ReusePolicy` y `repo.*`

**Hallazgos cubiertos:** `[Alto]` ciclo con workflow raíz omitido; `[Alto]` `RunSink` bloquea `current_thread` en `fsync`; `[Medio]` `scan_refs` marca `agent.try()`/`agent.session()` como `dynamic: true`; `[Medio]` `ReusePolicy` M7 omite escrituras inciertas de revisiones posteriores; `[Medio]` `worktree.diff` no está en journal y `self.repo.lock().await` serializa `repo.*`; `[Medio]` `parse_js_or_ts` malparsea `Array<number>(3)`; `[Medio]` `repo.read` escanea > 64 MiB pese a `endLine`/`maxBytes`; `[Medio]` `ChildHost` omite `open_resolved_session`; `[Medio]` `StoredWorkflows::load_inner` lee `manifest.json` sin lock; `[Bajo]` `FailureReason`, AIMD colapso en ola, `script_messages`, tests M9 T1 faltantes.

**Archivos:** modifica `crates/wf-store/src/sink.rs`, `crates/wf-engine/src/{runtime.rs,children.rs,child_sources.rs,refs.rs,reuse.rs,scheduler.rs,meta.rs,agent_result.rs,prelude.js}`, `crates/codex-wf/src/{repo.rs,runner.rs}`.

**Comportamiento:**
- **Detección de ciclos incluyendo la raíz (`runtime.rs`, `children.rs`, `runner.rs`):**
  - Pasar la identidad `(origin, digest)` del workflow raíz en `RunInput` e inicializar `ancestry` con ella desde profundidad 0 para rechazar inmediatamente `A -> A` y `A -> B -> A` sin re-ejecutar `A`.
- **Escritor dedicado en `RunSink` (`wf-store/src/sink.rs`):**
  - Sustituir el `Mutex<SinkState>` compartido entre `emit` síncrono y `spawn_blocking` por un hilo escritor dedicado con canal acotado (`mpsc::sync_channel`), donde eventos de journal (`AgentStarted`, `AgentFinished`, `HostRead`, `ScriptRevision`) esperan confirmación por `oneshot` en el camino asíncrono sin bloquear el executor `current_thread` ni bloquear `log`/`phase` síncronos en un `fsync` en curso.
- **`scan_refs` (`refs.rs`):**
  - Reconocer `StaticMemberExpression` `agent.try(...)` y `agent.session(...)` al analizar llamadas estáticas a `agent`, inspeccionando sus opciones (`arg[1]` en `agent.try`, `arg[0]` en `agent.session`) sin marcar `dynamic: true` falsamente.
- **`ReusePolicy` M7 entre revisiones (`reuse.rs`):**
  - Invalidar entradas `ReadOnly` cuando exista **cualquier** escritura incierta en revisión `>= cached.started.revision` (si es en la misma revisión, cuando `uncertain_seq < cached.started.seq`; si es en una revisión posterior, siempre).
- **`repo.*` paralelo, `worktree.diff` en journal y `repo.read` acotado (`scheduler.rs`, `codex-wf/src/repo.rs`):**
  - Persistir `RepoRequest::WorktreeDiff` mediante `JournalEntry::HostRead` como el resto de primitivas `repo.*`.
  - No mantener `self.repo.lock().await` durante la ejecución de `provider.read(request).await`: reservar la clave/ocurrencia bajo lock breve, ejecutar la lectura concurrentemente aprovechando el semáforo de `NativeRepo`, y registrar el resultado al volver.
  - En `codex-wf/src/repo.rs::selected_bytes`, detener el escaneo al superar `endLine` o `maxBytes` (devolviendo `totalLines: null` cuando se detiene temprano en archivos grandes) para que `repo.read("huge.log", { startLine: 1, endLine: 10 })` funcione en archivos > 64 MiB.
- **Otros ajustes de motor:**
  - Implementar `open_resolved_session` en `ChildHost` (`children.rs`) para evitar doble resolución y prefijos duplicados en profundidad ≥ 2.
  - Adquirir `self.manifest` lock al leer `workflows/manifest.json` en `StoredWorkflows::load_inner` (`child_sources.rs`).
  - Añadir `parse_script_with_hint(source, is_typescript)` en `meta.rs` y pasar `is_typescript = path.extension() == Some("ts")` desde `workflows.rs` / `preview.rs` / `cli.rs` para parsear directamente como TS cuando la extensión es `.ts`.
  - En `scheduler.rs`, acotar `retry_after_ms` a un máximo razonable (p.ej. 120 s), coalescer reducciones AIMD por ventana temporal (evitando colapso 4→1 en una sola ola simultánea de 429), y separar el límite de `log()` (`script_messages`) del de `RunEvent::Limit` de host.
  - Añadir `FailureKind::Budget` para evitar falsos positivos por subcadenas en `FailureReason::from_message`.
  - Completar los tests M9 T1 faltantes (`Reflect.construct` mutado antes de `new Date(0)`, retorno de hijo con `JSON.stringify` y `Array.prototype.includes` mutados, bucle `agentType: 'missing'`).

**Tests:**
- `root_workflow_self_and_indirect_cycles_are_rejected_immediately`.
- `run_sink_sync_log_does_not_block_on_concurrent_journal_fsync`.
- `scan_refs_recognizes_static_agent_try_and_agent_session_without_dynamic_flag`.
- `reuse_invalidates_readonly_after_uncertain_write_in_later_revision`.
- `worktree_diff_replays_from_journal_and_parallel_repo_reads_run_concurrently`.
- `repo_read_head_of_large_file_stops_without_scanning_to_eof`.
- `depth_two_child_session_does_not_double_resolve_or_duplicate_phase_prefix`.
- `ts_file_with_single_generic_call_strips_types_cleanly`.
- `date_proxy_cannot_leak_original_constructor_via_reflect_construct` y `child_return_survives_mutated_json_stringify_and_includes`.

**Progreso:** implementada. La identidad raíz cubre el ciclo directo e indirecto. Un escritor dedicado confirma las operaciones durables sin interrumpir el registro síncrono de mensajes. Las lecturas se ejecutan en paralelo y `worktree.diff` se reanuda desde el journal. Las ventanas en archivos grandes pueden devolver `totalLines: null`. La reutilización se invalida por escrituras inciertas en revisiones posteriores y conserva la protección M7 cuando una lectura se solapa con una escritura de su misma revisión.

**Commit:** `fix(engine,store): fix root cycles, RunSink fsync contention, scan_refs, reuse and repo.*`

---

## Tarea 5: CLI, MCP, IPC, `install`, `clean`, `codex-wf ui` y `xtask`

**Hallazgos cubiertos:** `[Alto]` `install::ENV_VARS` omite 6 variables de terminal + `doctor` ignora `panel.preferred`; `[Alto]` `codex-wf ui` descarta >64 KiB, congela runs crasheados, stale state en resume, crashea en `accept()`, agotamiento de 32 conexiones; `[Alto]` `clean.rs` TOCTOU y `.cleaning` bloqueante; `[Alto]` `mcp/preview.rs` resume `source_path` (sin fallback, salta `read_text`, inline conserva path viejo, pre-canonicalize); `[Alto]` `xtask/smoke.rs` lock exclusivo + `state.json` sin reintento + stall 180 s + `smoke/environment.rs` `GetUserNameW`; `[Medio]` `control_transport` Windows `self.next`, `control.rs` `Ok` en terminal, `uninstall` ignora `install.pending.json`, `terminal.rs` `\;` doble escape; `[Bajo]` `commit.rs` leak en launch fail, `result.rs` parseo redundante >64 KiB, `index.html` scrub `?token=`.

**Archivos:** modifica `crates/codex-wf/src/commands/{install.rs,uninstall.rs,doctor.rs,clean.rs,ui.rs}`, `assets/ui/index.html`, `crates/codex-wf/src/mcp/{preview.rs,commit.rs,result.rs}`, `crates/codex-wf/src/{cli.rs,control.rs,control_transport.rs,terminal.rs}`, `xtask/src/{smoke.rs,smoke/environment.rs}`.

**Comportamiento:**
- **Instalador y diagnóstico (`install.rs`, `uninstall.rs`, `doctor.rs`):**
  - Añadir `WEZTERM_PANE`, `KITTY_WINDOW_ID`, `KITTY_LISTEN_ON`, `ZELLIJ`, `TERM_PROGRAM` y `VSCODE_PID` a `install::ENV_VARS`.
  - En `doctor.rs`, cargar `config.toml` y pasarlo a `terminal::plan_panel_with_config` para reflejar `panel.preferred`.
  - En `uninstall.rs`, detectar y limpiar también un `install.pending.json` huérfano tras una primera instalación interrumpida; corregir el branch de `owned_server` en `install.rs` para validar `env` sobre el valor serializado.
- **Dashboard Web (`commands/ui.rs` y `assets/ui/index.html`):**
  - Añadir ruta autenticada `GET /result` que lea y devuelva `result.json` (con tope seguro, p.ej. 2 MiB, e indicador si excede) cuando `RunFinished.result` es `null`.
  - Consultar `runner::status(&dir)` al abrir y periódicamente mientras el run no es terminal para reflejar `"interrupted"`/`"stopped"`/`"failed"` aunque falte `RunFinished`, y detener el polling de 250 ms y los heartbeats `RegisterInteractive` en cuanto el run es terminal.
  - En `index.html`, limpiar `agents` y `requests` en `case "run_started"`, y ejecutar `history.replaceState(null, "", "/")` tras leer `?token=` para no dejar el token en la barra/historial.
  - En `ui.rs`, reintentar errores transitorios de `listener.accept()` (como `control.rs`) en lugar de salir con `break Err(error)`, y separar el cupo de streams SSE (p.ej. máx. 16) del cupo de peticiones cortas `POST /control` / `GET` (p.ej. máx. 16 adicionales) para que pestañas SSE nunca bloqueen `stop` o aprobaciones.
- **`clean.rs`, `resume` y `control`:**
  - En `clean.rs`, hacer que `runner`, `resume` y `commit` rechacen un run que contenga `.cleaning` (ya que `RunLock::acquire` llama a `refuse_cleanup`), y hacer que `drain_tombstones` también recupere y elimine cualquier `runs/<id>` que tenga un `.cleaning` huérfano sin lock activo.
  - En `mcp/preview.rs`, si `previous.source_path` no existe al reanudar sin fuente explícita, hacer fallback a `dir.script_path()` con aviso explícito en preview; leer siempre con `WorkflowSourceRef::read_text()`; si el usuario pasa `request.script` inline, limpiar `config.source_path = None`; comprobar `refuse_links` antes de `canonicalize()` en `preview.rs` y `cli.rs`.
  - En `control_transport.rs` (Windows), al fallar `create_instance(..., false)` tras `connect().await`, desconectar/descartar o servir la conexión ya aceptada antes de reintentar sin quedar en bucle sobre el handle conectado.
  - En `control.rs`, devolver error explícito al enviar `StopAgent`/`RestartAgent`/`RespondApproval` a una ejecución que ya está en estado terminal.
  - En `terminal.rs`, escapar correctamente secuencias `\;` (duplicando `\` antes de `;` o escapando según reglas de `wt.exe`) y evitar `-w 0` donde aplique (o documentar límite si WT no expone targeting por `WT_SESSION`).
  - En `mcp/commit.rs`, mantener el guard de limpieza de `staging` hasta **después** de `launch(candidate)?`; en `mcp/result.rs`, comprobar el tamaño de `result.json` por `metadata().len()` antes de deserializar cuando excede 64 KiB.
- **`xtask/smoke.rs` y `smoke/environment.rs`:**
  - Cambiar `runner_holds_lock` a apertura read-only + `try_lock_shared()`; reintentar brevemente ante `ERROR_ACCESS_DENIED` al leer `state.json`; comprobar si el proceso runner hijo ya salió para fallar rápido sin esperar 180 s si crashea antes de adquirir el lock; reemplazar `current_user()`/`name_to_sid` por obtención directa del SID del token de proceso.

**Tests:**
- `install_forwards_wezterm_kitty_zellij_and_vscode_env_vars`.
- `web_ui_serves_large_result_json_shows_interrupted_state_and_reserves_control_slots`.
- `web_ui_retries_transient_accept_errors_and_clears_state_on_resume`.
- `clean_recovers_orphaned_cleaning_marker_inside_runs`.
- `resume_falls_back_to_saved_script_when_source_deleted_and_clears_path_on_inline_override`.
- `control_rejects_agent_actions_on_terminal_run`.
- `smoke_lock_probe_uses_shared_lock_and_fails_fast_on_pre_lock_crash`.

**Progreso:** implementada. El panel web sirve resultados de hasta 2 MiB y detecta interrupciones a partir del lease. Reserva capacidad para peticiones de control y reduce el sondeo al terminar una ejecución. La limpieza recupera marcadores huérfanos, la reanudación advierte cuando usa la copia guardada y la fuente inline reemplaza la ruta previa. El instalador, el diagnóstico y las comprobaciones de paquetes tienen regresiones con directorios temporales y procesos locales.

**Commit:** `fix(cli,ui,xtask): fix terminal env_vars, web UI large results/state, clean recovery and resume fallback`

---

## Tarea 6: `wf-tui` y `codex-wf watch` — Reintento limpio, modelo confirmado, copia y rendimiento

**Hallazgos cubiertos:** `[Alto]` reintento selectivo deja agente fallido antiguo en `RunModel` y bloquea `watch_loop` 8 s; `[Alto]` `Detail`/`theme` siguen imprimiendo `unconfirmed` con modelo confirmado; `[Alto]` copiar (`c`) roto en `Logs`/`Approval`; `[Alto]` bucle infinito en `actions::trace` por bytes UTF-8 de continuación; `[Alto]` `Logs`/`Result` sin caché de wrapping (20×/s), `stat` 10×/s en runs terminales, error de un run tumba panel multi-run; `[Medio]` `"streaming…"` en deltas históricos + primer delta sin tope 4096, `extended_key` no limpia `notice` ni soporta CapsLock, `d` deniega aprobaciones ocultas en terminales cortos, `stopped` omitido en fase, `clip.exe` sin timeout.

**Archivos:** modifica `crates/wf-tui/src/{model.rs,app.rs,advanced.rs,theme.rs,terminal.rs}` y `crates/wf-tui/src/views/{detail.rs,logs.rs,result.rs,progress.rs,approval.rs,mod.rs}`, `crates/codex-wf/src/commands/{watch.rs,watch/actions.rs}`.

**Comportamiento:**
- **Reintento selectivo limpio (`model.rs`, `watch/actions.rs`):**
  - Al aplicar `RunEvent::RunStarted` sobre un `RunModel` ya iniciado (resume), reiniciar el estado de agentes del intento anterior (o reemplazar agentes invalidados por el nuevo intento) para que `agent-2 (Failed)` no quede eternamente como `✗ 1` tras un reintento exitoso.
  - En `watch/actions.rs::retry`, no bloquear `watch_loop` 8 s en espera síncrona: usar un estado asíncrono/no bloqueante o esperar con redraws/cancelación de `q` y un margen coherente con la gracia del scheduler.
- **Modelo y esfuerzo confirmados (`views/detail.rs`, `theme.rs`):**
  - Cuando `agent.confirmed_model` o `agent.confirmed_effort` estén presentes, mostrarlos directamente como `Model: <model> (confirmed)` / `Effort: <effort> (confirmed)` **sin** la línea `default (configured: ..., unconfirmed)`, y mostrarlos también en `theme::agent_line`.
- **Copia, paginación y entrada (`advanced.rs`, `app.rs`, `watch/actions.rs`, `terminal.rs`):**
  - Habilitar `c` (copiar) en `View::Logs` (copia logs/límites visibles) y `View::Approval` (copia el resumen/comando de la aprobación pendiente).
  - En `actions::trace`, limitar el retroceso sobre bytes de continuación UTF-8 (`0x80..=0xBF`) a un máximo de 3 bytes (y garantizar `length >= 1` si `bytes` no está vacío), eliminando cualquier posibilidad de bucle infinito.
  - En `app.rs::handle_key`, limpiar `self.notice = None` y ejecutar `reconcile_selection()` también en `KeyResult::Handled`; en `advanced.rs`, aceptar letras mayúsculas (CapsLock) para `j`/`k`/`l`/`o`/`t`/`d`, mostrar `"No matches"` durante búsqueda `/`, acotar `self.history` (p.ej. 64 entradas), e impedir `a`/`A`/`d` cuando la aprobación no es visible por altura `< 7`.
  - Añadir timeout (p.ej. 3 s) al subproceso `clip.exe` en `terminal.rs::windows_clipboard`.
- **Rendimiento y robustez (`watch.rs`, `views/*`, `model.rs`):**
  - Añadir caché de líneas envueltas para `View::Logs` y `View::Result` (igual que `DetailCache`) evitando re-formatear JSON y re-envolver texto 20×/s.
  - En `watch.rs`, saltar `stat` de `state.json` en runs ya terminales fuera del ciclo de descubrimiento (1 s), evitar releer `result.json` en bucle cuando no contiene campo `"result"`, y aislar errores de `EventReader` por run mostrando el error en ese run sin cerrar todo el panel multi-run.
  - En `model.rs` y `detail.rs`, acotar también el primer `ActivityDelta` a 4096 bytes con marcador `[truncated]` si se recorta, y mostrar `"· streaming…"` únicamente en la última entrada activa del ítem en curso.
  - En `views/progress.rs`, incluir `○ {stopped}` cuando `counts.stopped > 0` y eliminar el branch muerto de `views/mod.rs:446-450`.

**Tests:**
- `resume_run_started_clears_stale_failed_agents_from_previous_attempt`.
- `detail_and_agent_line_show_confirmed_model_without_unconfirmed_label`.
- `copy_key_works_in_logs_and_approval_views`.
- `trace_pagination_makes_forward_progress_on_invalid_utf8_continuation_bytes`.
- `logs_and_result_views_cache_wrapped_lines_between_idle_ticks`.
- `watch_isolates_corrupt_run_event_log_without_crashing_multi_run_panel`.
- `extended_keys_clear_notice_support_capslock_and_block_hidden_approval_deny`.

**Progreso:** implementada. Las revisiones del panel reconstruyen los agentes visibles sin arrastrar los fallidos de la anterior y conservan el consumo acumulado. El retry espera en segundo plano y se puede cerrar el panel durante la espera. Logs y resultado reutilizan las líneas envueltas, las aprobaciones usan las teclas visibles y un log ilegible se aísla en su propia fila en el panel multi-run.

**Commit:** `fix(tui,watch): fix retry model state, confirmed model display, copy, trace loop and wrap cache`

---

## Tarea 7: Documentación v2, skills actualizadas y cierre del hito

**Hallazgos cubiertos:** `[Alto]` `skills/workflow/references/api.md` sin APIs M11–M13; `[Alto]` `docs/guia.md` con tools v1 eliminadas; `[Bajo]` `skills/code-review/SKILL.md` y `README.md` con textos residuales v1; cambios pendientes en `specs/README.md`.

**Archivos:** modifica `skills/workflow/references/api.md`, `skills/code-review/SKILL.md`, `docs/guia.md`, `README.md`, `specs/README.md`, `specs/verificacion-final.md`, `specs/M14-remediacion-v2.md`.

**Comportamiento:**
- **Actualizar `skills/workflow/references/api.md` (conciso y completo):**
  - Documentar con ejemplos breves y exactos: `agent.try`, `agent.session`, `repo.{glob,listFiles,read,gitStatus,gitDiff,gitLog}`, `worktree.diff`, `parallel(..., {concurrency})`, `parallel.settled`, `pipeline(..., {concurrency, onError})`, `race`, `timeoutMs`, `meta.argsSchema`, `meta.cacheByRepoState`, scripts `.ts`, `budget.usage()` + `budget_mode`, opciones de resume selectivo (`rerun_agents`, `from_phase`, `invalidate_repo`) y los 5 workflows built-in (`code-review`, `bug-hunt`, `refactor-worktrees`, `test-coverage`, `deep-research`).
- **Actualizar `docs/guia.md`, `skills/code-review/SKILL.md` y `README.md`:**
  - Eliminar toda mención a `workflow_prepare`, `workflow_start`, `workflow_continue`, token de un solo uso y origen `incluido` como vigente.
  - Documentar `workflow_run`, `workflow_control`, `config.toml`, `codex-wf apply`, `codex-wf ui`, los terminales soportados, la TUI v2 (todas las teclas nuevas) y los 5 workflows built-in.
- **Verificación de cierre:**
  - Validar las 4 skills con `quick_validate.py` (en WSL o entorno con PyYAML).
  - Ejecutar `cargo xtask ci` en Windows y WSL y `cargo xtask package` final, actualizando `specs/verificacion-final.md` y dejando limpio el árbol de trabajo (sin dejar cambios sueltos en `specs/README.md`).

**Tests:**
- `embedded_skills_match_repo_and_pass_validation` y verificación de que `docs/guia.md`, `skills/` y `README.md` no referencian tools eliminadas (`workflow_prepare`, `workflow_start`, `workflow_continue`).

**Progreso:** documentadas las APIs v2, el catálogo y los controles de ambos paneles. La regresión comprueba las APIs y cruza los nombres MCP publicados con el catálogo que expone el servidor. La validación final se registra en `verificacion-final.md`.

**Commit:** `docs(skills,guia): document v2 script APIs, workflows, web UI and remove stale v1 MCP references`

---

## Aceptación de M14

- [x] Todos los esquemas de los 5 workflows built-in cumplen OpenAI Strict Structured Outputs (100 % de `properties` en `required`).
- [x] `AppServerBackend` protege su socket en Windows/Unix, soporta frames de 8 MiB, no evicta hilos durante aprobaciones/streaming y valida `additionalPermissions`/`networkAccess`.
- [x] Cero usos de `file_attributes() & 0x400` en código de producción del workspace.
- [x] `install::ENV_VARS` incluye las 6 variables de terminales v2; `codex-wf ui` muestra resultados > 64 KiB y estado `interrupted`.
- [x] Ciclos raíz, `RunSink` sin contención de `fsync`, `scan_refs` sobre `agent.try`/`agent.session` y `ReusePolicy` multi-revisión pasan sus regresiones.
- [x] TUI v2 limpia agentes fallidos en reintento, muestra modelo confirmado sin `unconfirmed`, soporta `c` en `Logs`/`Approval`, cachea `Logs`/`Result` y no entra en bucle en `trace`.
- [x] `skills/workflow/references/api.md`, `docs/guia.md` y `README.md` reflejan al 100 % v2 sin tools v1 eliminadas.
- [x] `cargo xtask ci` (Windows y WSL) y `cargo xtask package` pasan en verde, con `specs/verificacion-final.md` actualizado.
