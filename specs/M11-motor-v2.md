# M11: Motor de scripts v2 (`wf-engine`, `wf-core`, `wf-store`)

**Estado:** verificado en Windows y WSL · **Rama:** `main` · **Requiere:** M9, M10 · **Diseño:** [`01-diseno-v2.md`](01-diseno-v2.md) §3

**Objetivo:** multiplicar la expresividad, determinismo y rendimiento del motor de workflows con primitivas deterministas de repositorio (`repo.*`), errores estructurados, control de concurrencia fino, TypeScript + `meta.argsSchema`, backoff adaptativo para 429s, reanudación flexible, worktrees nombrados y `RunSink` no bloqueante.

---

## Tarea 1: DTO separado `ScriptAgentOptions`, errores tipados y control de flujo rico

**Archivos:** modifica `crates/wf-core/src/{types.rs,events.rs}`, `crates/wf-engine/src/{prelude.js,runtime.rs,scheduler.rs,lib.rs}`.

**Produce:**

```rust
// wf-core: DTO exclusivo para deserializar opciones provenientes de QuickJS.
// No tiene campo resolved_type ni agent_id, haciendo imposible su inyección por construcción.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptAgentOptions {
    pub prompt: String,
    pub label: Option<String>,
    pub phase: Option<String>,
    pub schema: Option<Value>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub sandbox: Option<SandboxMode>,
    pub isolation: Option<Isolation>,
    pub stall_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub agent_type: Option<String>,
}

// wf-engine: separación en tiempo de compilación entre errores capturables por JS
// y errores fatales de infraestructura (p.ej. fallo de persistencia).
pub enum HostError {
    Catchable(String),
    Fatal(String),
}
```

```js
// API de scripts v2 (compatible hacia atrás con agent/parallel/pipeline)
const res = await agent.try(prompt, opts?);
// => { ok: true, value, worktree?, agentId, tokens, reused }
//  | { ok: false, error, reason: 'failed'|'stopped'|'timeout'|'schema'|'budget'|'sandbox', agentId }

const settled = await parallel.settled(thunks, { concurrency?: number });
// => [{ ok: true, value } | { ok: false, error }, ...]

const results = await parallel(thunks, { concurrency?: number }); // respeta concurrencia local <= global
const winner  = await race(thunks); // cancela el resto al completarse el primero
```

**Comportamiento:**
- `agent(prompt, opts)` conserva su comportamiento actual (devuelve valor o `null`), mientras `agent.try(prompt, opts)` devuelve el objeto resultado tipado con motivo de fallo, `agentId`, uso de tokens y `reused`.
- `timeoutMs` (límite de pared total del agente, independiente de `stallMs`) se acota a `1_000..=86_400_000` ms y dispara cancelación limpia del intento sin reintento silencioso.
- `parallel(thunks, { concurrency })` y `parallel.settled(thunks, { concurrency })` permiten limitar la concurrencia local de una fase (p.ej. `{ concurrency: 2 }` para agentes pesados) por debajo del límite global del `Scheduler`.
- `pipeline(items, ...stages)` admite un último argumento opcional `{ concurrency?, onError?: (err, item, stageIndex) => fallback }`.
- `race(thunks)` resuelve con el primer thunk exitoso y cancela los demás mediante un `CancellationToken` hijo del grupo.
- `HostError::Fatal` nunca se convierte en excepción capturable de JS: cancela inmediatamente el `Scheduler` y fuerza `RunStatus::Failed`.

**Tests:**
- `script_agent_options_rejects_resolved_type_by_schema`.
- `agent_try_distinguishes_timeout_schema_budget_and_stopped`.
- `parallel_local_concurrency_caps_inflight_below_global_limit`.
- `parallel_settled_preserves_error_details_without_collapsing_to_null`.
- `race_returns_first_winner_and_cancels_losers`.
- `agent_wall_timeout_ms_stops_active_agent_despite_heartbeats`.

**Progreso:** implementada y probada con agentes simulados. QuickJS no propaga el contexto de una rama por un `await` arbitrario. Para conservar la cancelaci?n tras una suspensi?n, la rama usa el `agent` o `workflow` que recibe, por ejemplo `async ({ agent }) => { await preparar(); return agent(prompt); }`. El agente global captura el contexto durante la invocaci?n inicial de la rama.

**Commit:** `feat(engine): add typed ScriptAgentOptions, agent.try, parallel.settled, race and timeoutMs`

---

## Tarea 2: Namespace determinista `repo.*` con grabación en journal

**Archivos:** crea `crates/wf-engine/src/repo.rs`; modifica `crates/wf-core/src/{events.rs,types.rs}`, `crates/wf-store/src/journal.rs`, `crates/wf-engine/src/{prelude.js,runtime.rs,scheduler.rs,reuse.rs}`, `crates/codex-wf/src/runner.rs`.

**API JS:**

```js
const files  = await repo.glob('crates/**/*.rs', { maxResults?: 2000, includeIgnored?: false });
const listed = await repo.listFiles({ dir?: '.', maxResults?: 2000, includeIgnored?: false });
const text   = await repo.read('Cargo.toml', { maxBytes?: 262144, startLine?, endLine? });
// => { path, content, bytes, truncated, totalLines }
const status = await repo.gitStatus();
// => { branch, head, dirty, files: [{ path, status, staged, untracked }] }
const diff   = await repo.gitDiff(target?, { statOnly?: false, maxBytes?: 524288 });
// => { target, content, stat, bytes, truncated, empty }
const log    = await repo.gitLog({ limit?: 20, range?: string });
// => [{ sha, shortSha, author, date, subject }]
```

**Comportamiento:**
- **Seguridad estricta:**
  - Todas las operaciones son **read-only**, sin shell, acotadas estrictamente al `cwd` canonicalizado del workflow (rechazan `..` fuera de `cwd`, enlaces simbólicos/reparse points, archivos especiales/FIFOs y directorios `.git/` internos en `read`).
  - Respetan `.gitignore` por defecto en `repo.glob` (con `{ includeIgnored: false }`), límite de resultados (máx. 4.096 rutas) y límite de lectura por llamada (máx. 1 MiB, con indicador `truncated: true` cuando se recorta).
  - Las operaciones Git reutilizan el ejecutor seguro de `wf-codex` (sin hooks, sin `fsmonitor`, `GIT_TERMINAL_PROMPT=0`, timeout acotado, `spawn_blocking`).
- **Determinismo en reanudación:**
  - Cada llamada `repo.*` genera una clave `(op, params, occurrence)` y se persiste como `JournalEntry::HostRead { seq, key, result }` (con hash/payload acotado).
  - Al reanudar un workflow (sin `--invalidate-repo`), `repo.*` devuelve el resultado grabado en el journal para garantizar el 100 % de reproducibilidad del flujo de control y de las claves de los agentes posteriores.
  - Con `--invalidate-repo` (o si el usuario fuerza nueva lectura), se re-evalúa contra el árbol actual y se registra la nueva entrada.
- **Pruebas sin disco real:** `RepoProvider` es un trait inyectable en `Scheduler` (con `FakeRepoProvider` en tests unitarios del motor).

**Tests:**
- `repo_glob_and_read_stay_inside_cwd_and_reject_symlinks_and_traversal`.
- `repo_git_status_and_diff_work_without_launching_any_agent`.
- `repo_calls_are_replayed_deterministically_from_journal_on_resume`.
- `repo_read_and_diff_enforce_max_bytes_with_explicit_truncation`.
- `repo_invalidate_flag_re_reads_live_tree_and_propagates_changes`.

**Progreso:** implementada. Las lecturas guardan un resultado acotado, su SHA-256 y el número de ocurrencia. `resume --invalidate-repo` y `workflow_run(invalidate_repo: true)` abren una nueva secuencia de lecturas. La reanudación posterior reproduce esa secuencia. Las lecturas de archivos usan un directorio abierto y rechazan enlaces por componente. El proveedor usa libgit2 para observar Git sin ejecutar filtros externos del repositorio y limita a cuatro las operaciones nativas simultáneas. La espera del host se acota a 20 segundos.

**Commit:** `feat(engine): add deterministic journaled repo.* host primitives`

---

## Tarea 3: Soporte TypeScript (`oxc`) y validación declarativa `meta.argsSchema`

**Archivos:** modifica `crates/wf-engine/Cargo.toml`, `crates/wf-engine/src/{meta.rs,refs.rs,runtime.rs}`, `crates/wf-store/src/workflows.rs`, `crates/codex-wf/src/mcp/preview.rs`.

**Comportamiento:**
- **TypeScript sin Node ni `tsc`:**
  - Usar `oxc_parser` en modo `SourceType::ts()` (o `.ts` / auto-detección) + `oxc_transformer` / `oxc_codegen` (todos licencia MIT, compatibles con `deny.toml`; si falta algún crate en caché offline, ejecutar `cargo fetch` con escalación y volver a `--offline`) para aceptar scripts `.ts` y anotaciones de tipos TypeScript en workflows guardados (`workflows/<name>.ts` o `.js`) e inline.
  - Conservar números de línea exactos (o mapeo de línea en errores de sintaxis/runtime).
  - Rechazar enums/namespaces con emisión compleja o `import`/`export` adicionales con mensaje claro; solo type-stripping puro (tipos, interfaces, anotaciones, `as`, genéricos).
- **`meta.argsSchema`:**
  - Añadir campo opcional `args_schema: Option<Value>` a `WorkflowMeta` (objeto JSON Schema literal en `export const meta`).
  - Validarlo en `parse_script` contra `NoExternalSchemas` + `jsonschema::JSONSchema::compile`.
  - En `workflow_run` / `codex-wf run` / `workflow()` hijo, validar `args` contra `meta.argsSchema` **antes de lanzar ningún agente**, devolviendo un error preciso con la ruta del campo inválido.
  - Incluir un resumen de `argsSchema` en `dry_run` / preview.

**Tests:**
- `typescript_workflow_strips_types_and_executes_in_quickjs`.
- `typescript_syntax_error_reports_accurate_line_number`.
- `meta_args_schema_rejects_invalid_args_before_starting_agents`.
- `child_workflow_validates_args_against_its_args_schema`.
- `workflows_find_supports_ts_and_js_and_flags_same_name_collision`.

**Progreso:** implementada. OXC detecta la sintaxis TypeScript, elimina los tipos y conserva un mapa de posiciones para los errores de QuickJS. La vista previa valida los argumentos antes de crear el run y el motor repite esa validación para ejecuciones directas e hijas. Los scripts guardados mantienen `.ts` y los nombres quedan reservados para ambas extensiones dentro del mismo directorio.

**Commit:** `feat(engine): support TypeScript type-stripping and meta.argsSchema validation`

---

## Tarea 4: Backoff adaptativo (AIMD) para rate-limits 429 y auto-pausa por cuota

**Archivos:** modifica `crates/wf-core/src/types.rs`, `crates/wf-codex/src/events.rs`, `crates/wf-engine/src/scheduler.rs`.

**Comportamiento:**
- **Clasificación de fallos de backend (`FailureKind`):**
  - Enriquecer `AgentOutcome::Failed` con `kind: FailureKind` (`Generic`, `RateLimit { retry_after_ms }`, `QuotaExhausted`, `SandboxDenied`, `Timeout`, `SchemaInvalid`), con `#[serde(default)]`.
  - En `wf-codex/src/events.rs`, detectar 429 / `rate_limit_exceeded` (extrayendo `retry_after` si existe) frente a `insufficient_quota` / límite de cuota agotado.
- **Control adaptativo AIMD en `Scheduler`:**
  - Sustituir el `tokio::sync::Semaphore` de tamaño fijo por un `AdaptiveLimiter` propio (`Mutex<{ active, limit, max_limit, success_streak }> + Notify`) para reducir y aumentar la concurrencia en caliente sin bloquear ni filtrar permisos.
  - Ante `RateLimit`: aplicar backoff exponencial con jitter acotado (p.ej. `2s`, `4s`, `8s`, `16s`, `30s` ±20 % acotado, hasta 5 reintentos o `retry_after_ms`) y **reducir temporalmente el límite activo a la mitad** (multiplicative decrease, mínimo 1), recuperando +1 slot por cada 2 agentes completados sin 429 (additive increase) hasta `limits.max_concurrent`.
  - Emitir `RunEvent::Limit` explícito cuando se activa el throttling AIMD.
- **Auto-pausa ante `QuotaExhausted`:**
  - Al detectar cuota agotada real, pausar automáticamente el `Scheduler` (`self.pause()`) y registrar `RunEvent::Limit { message: "API quota exhausted; run paused automatically" }` en lugar de quemar el resto de agentes con fallos en cascada.

**Tests:**
- `rate_limit_triggers_exponential_backoff_and_reduces_concurrency`.
- `sustained_success_recovers_aimd_concurrency_up_to_limit`.
- `quota_exhausted_auto_pauses_scheduler_and_emits_limit`.

**Progreso:** implementada. Los fallos tipados conservan la lectura de journals antiguos. El límite adaptativo mide intentos activos y suelta el permiso antes de esperar por el siguiente intento. El scheduler registra las reducciones, la recuperación y la pausa por cuota.

**Commit:** `feat(engine): add AIMD rate-limit backoff and automatic pause on quota exhaustion`

---

## Tarea 5: Reanudación flexible, composición multinivel y worktrees nombrados

**Archivos:** modifica `crates/wf-core/src/{types.rs,key.rs}`, `crates/wf-engine/src/{reuse.rs,children.rs,scheduler.rs}`, `crates/wf-codex/src/worktree.rs`, `crates/codex-wf/src/{cli.rs,commands/resume.rs,commands/apply.rs}` (nuevo).

**Comportamiento:**
- **Reanudación avanzada:**
  - Soportar opciones en `codex-wf resume` y `workflow_run(resume_from)` (`rerun_agents: Vec<String>`, `from_phase: Option<String>`, `invalidate_repo: bool`):
    - `--rerun <agentId,...>`: invalida explícitamente esos agentes y sus dependientes sin tirar el resto del journal.
    - `--from-phase <phase>`: invalida desde esa fase en adelante.
    - `--invalidate-on-git-change` (o `meta.cacheByRepoState: true`): incluye `HEAD` + hash del diff del árbol en `agent_key` para agentes `read-only` si el usuario/script opta por caché ligada al estado del repo.
  - Corregir M7: cuando `writing_started` es `true` por un agente `WorkspaceWrite` compartido no cacheado/interrumpido, invalidar también los `ReadOnly` posteriores a esa escritura compartida.
- **Composición multinivel con detección de ciclos (`children.rs`):**
  - Elevar el límite de anidamiento de `workflow()` de 1 a profundidad máxima `4` (configurable ≤ 4), manteniendo una pila de `(origin, digest)` activos para detectar y rechazar ciclos (`A -> B -> A`) inmediatamente con error claro.
  - Emitir eventos estructurados `RunEvent::ChildStarted` / `RunEvent::ChildFinished` (con `parent_child_id`, `name`, `depth`) para que la TUI pueda renderizar un árbol colapsable real de sub-workflows.
  - Presupuesto compartido de memoria QuickJS acotado (p.ej. techo total de 256 MiB entre padre e hijos activos).
- **Worktrees nombrados y comando `apply` (`worktree.rs`, `prelude.js`, `commands/apply.rs`):**
  - Crear worktrees sobre ramas locales explícitas `codex-wf/<runId>/<agentId>` en lugar de `(detached)` (eliminando la rama junto al worktree si `!changed`).
  - Exponer `await worktree.diff(wt, { maxBytes?: 524288 })` en el script para que un agente integrador pueda leer el parche exacto de cada worktree sin usar comandos externos. El host valida que `wt.path` pertenezca exactamente al registro de worktrees creados en esta ejecución (nunca acepta rutas arbitrarias del script).
  - Añadir subcomando CLI `codex-wf apply <runId> <agentId> [--check] [--force]` para previsualizar o aplicar limpiamente el diff/rama de un worktree conservado sobre el repo principal (rechazando si el árbol destino está sucio salvo `--force`).

**Tests:**
- `resume_with_rerun_and_from_phase_recomputes_only_selected_scope`.
- `shared_write_invalidates_subsequent_read_only_agents_on_resume`.
- `nested_workflows_support_depth_4_and_reject_cycles`.
- `worktree_creates_named_branch_and_removes_branch_when_unchanged`.
- `cli_apply_check_and_apply_patches_from_preserved_worktree`.

**Progreso:** implementada. La reanudación invalida desde la primera selección según el orden durable del journal. El sufijo es conservador porque JavaScript puede ramificar o consumir resultados sin declarar dependencias. El límite de profundidad es configurable hasta cuatro y los slots por profundidad acotan el total de memoria QuickJS a 256 MiB. El journal de eventos guarda el identificador del hijo, el de su padre y su estado. Los worktrees se registran antes de exponer su diff y `apply --check` verifica el parche sobre el repositorio original sin modificarlo.

**Commit:** `feat(engine,codex): add selective resume, cycle-safe nested workflows and named worktrees`

---

## Tarea 6: Rendimiento de `RunSink`, I/O asíncrono y pool de `parse_script`

**Archivos:** modifica `crates/wf-store/src/{sink.rs,events.rs,journal.rs,agent_types.rs}`, `crates/wf-engine/src/{meta.rs,child_sources.rs}`.

**Comportamiento:**
- **Handle persistente en `RunSink`:**
  - Mantener el `File` de `events.jsonl` abierto dentro de `RunSink` (como `Journal`) evitando `open`/`metadata`/`seek`/`close` por cada `AgentUpdate`.
  - Mantener `fsync` únicamente en eventos duraderos de journal (`AgentStarted`, `AgentFinished`, `HostRead`, `ScriptRevision`), con flush normal en `events.jsonl`.
- **Escritura asíncrona / fuera del hilo Tokio:**
  - Mover `fsync` y I/O de disco de `RunSink`, `AgentTypes::resolve` y `StoredWorkflows::load` fuera de locks globales usando un canal acotado o `spawn_blocking` con confirmación de persistencia (`oneshot` en operaciones write-ahead críticas para no perder garantías de durabilidad).
- **Reutilización del validador QuickJS en `parse_script`:**
  - Usar un `Runtime`/`Context` de sintaxis por hilo (thread-local reseteable) o solo invocar QuickJS tras el pase de `oxc`, evitando crear un VM nuevo por cada archivo en `Workflows::find` y `preview`.

**Tests:**
- `run_sink_persists_high_frequency_events_without_losing_journal_durability`.
- `agent_types_and_child_sources_do_not_hold_mutex_across_io`.
- `parse_script_reuses_syntax_runtime_without_leaking_state_between_scripts`.

**Progreso:** implementada. `RunSink` conserva abierto `events.jsonl`, comprueba su identidad antes de confirmar eventos de ciclo de vida y sincroniza el journal antes del reconocimiento. Los eventos de agentes, las lecturas registradas y la carga de roles e hijos usan operaciones bloqueantes fuera del hilo Tokio. Los mensajes síncronos de fase, log y control conservan su orden de emisión. QuickJS reutiliza un runtime de sintaxis por hilo con un contexto nuevo por compilación.

**Commit:** `perf(store,engine): keep RunSink handle open and offload blocking IO and syntax checks`

---

## Aceptación de M11

- [x] Un script TypeScript con `meta.argsSchema`, `repo.gitDiff()`, `agent.try()` y `parallel(..., { concurrency: 2 })` se ejecuta, reanuda deterministamente y pasa con backend falso.
- [x] `429` activa backoff + AIMD y cuota agotada auto-pausa la ejecución.
- [x] `workflow()` soporta hasta 4 niveles y detecta ciclos; `worktree` crea rama nombrada y `codex-wf apply --check` valida el parche.
- [x] `cargo xtask ci` pasa en Windows y WSL sin llamadas reales a modelos.
