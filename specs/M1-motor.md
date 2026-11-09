# M1: Motor

**Estado:** completado y validado en Windows/WSL · **Rama:** `main` · **Requiere:** M0 · **Diseño:** §6, §8, §12

M0 automatizado superado en Windows y WSL; las pruebas de sesión pendientes constan en `verificacion-final.md`. Se continúa por orden, sin dar por implementadas las tareas pendientes.

Base M0 Windows: Codex mínimo comprobado 0.166.0; exec y tokens disponibles, MCP desactivable con `enabled=false`, worktrees gestionados por el host. Aprobación, panel y aviso TUI siguen pendientes; detalles en `M0-resultados.md`.


**Objetivo:** ejecutar scripts con planificador, journal y reutilización, sin lanzar procesos ni usar la red.

**Decisiones de este plan:**
- La clave excluye los campos que no afectan al resultado: `label`, `phase` y `stallMs`.
- El watchdog detiene un script que no cede el control durante 30 s.
- La API se expone desde un prelude JS sobre una función host `__agent`.
- `async_with!` está obsoleto en rquickjs 0.14: usa su sustituto documentado.

## Tarea 1: Tipos compartidos

**Archivos:** crea `crates/wf-core/src/{lib,types,backend,limits,key}.rs`.

**Produce:**

```rust
pub enum SandboxMode { ReadOnly, WorkspaceWrite } // serde: "read-only", "workspace-write"
pub enum Isolation { Worktree }
pub struct AgentSpec {
    pub prompt: String, pub label: Option<String>, pub phase: Option<String>,
    pub schema: Option<serde_json::Value>, pub model: Option<String>,
    pub effort: Option<String>, pub sandbox: SandboxMode,
    pub isolation: Option<Isolation>, pub stall_ms: Option<u64>,
}
pub struct WorktreeInfo { pub path: PathBuf, pub branch: String, pub changed: bool }
pub enum AgentEvent {
    Started { session_id: Option<String> },
    ToolCall { name: String, status: ToolStatus },
    Tokens { input: u64, output: u64 },
    Heartbeat,
}
pub enum AgentOutcome {
    Completed { text: String, value: Option<serde_json::Value>, worktree: Option<WorktreeInfo> },
    Failed { reason: String, retryable: bool },
    Stopped,
}
#[async_trait::async_trait]
pub trait AgentBackend: Send + Sync {
    async fn run(&self, spec: AgentSpec, events: mpsc::Sender<AgentEvent>,
                 cancel: CancellationToken) -> AgentOutcome;
}
pub struct AgentKey(pub String);
pub fn agent_key(spec: &AgentSpec, occurrence: u32) -> AgentKey;
pub struct Limits { pub max_concurrent: usize, pub max_agents: usize, pub max_items: usize,
                    pub large_warning: usize, pub script_memory: usize, pub script_stall: Duration }
pub fn default_concurrency(cpus: usize) -> usize;
```

**Tests:**
- `agent_key_ignores_display_fields`: cambiar `label`, `phase` o `stall_ms` no cambia la clave.
- `agent_key_changes_with_prompt_schema_sandbox_and_occurrence`.
- `agent_key_is_order_independent_for_schema_keys`: JSON normalizado.
- `default_concurrency`: `1→1`, `2→1`, `3→1`, `8→6`, `32→6`.
- `SandboxMode` rechaza `"danger-full-access"` al deserializar.

**Commit:** `feat(core): add agent model and backend trait`

## Tarea 2: `meta` sin ejecutar

**Archivos:** crea `crates/wf-engine/src/meta.rs`. Dependencia: `oxc_parser`.

**Produce:**

```rust
pub struct WorkflowMeta { pub name: String, pub description: String,
    pub sandbox: SandboxMode, pub phases: Vec<PhaseMeta>, pub when_to_use: Option<String> }
pub struct ParsedScript { pub meta: WorkflowMeta, pub body: String }
pub fn parse_script(source: &str) -> Result<ParsedScript, ScriptError>;
pub struct ScriptError { pub message: String, pub line: Option<u32> }
```

Sin `sandbox`, usa `ReadOnly`. `body` debe poder evaluarse dentro de una función asíncrona, con `meta` definida como constante.

**Tests:**
- `parses_literal_meta_and_defaults_to_read_only`.
- Rechaza: sin `meta`, `meta` no inicial, variables, llamadas, spreads, plantillas interpoladas, y `danger-full-access`.
- `reports_line_for_syntax_error`: indica la línea correcta.
- `rejects_static_import`.

**Commit:** `feat(engine): parse workflow metadata without executing`

## Tarea 3: Entorno de ejecución y API

**Archivos:** crea `crates/wf-engine/src/{runtime,prelude.js}`.

**Produce:**

```rust
pub struct RunInput { pub script: ParsedScript, pub args: serde_json::Value,
                      pub budget_total: Option<u64>, pub limits: Limits }
pub struct RunOutput { pub result: serde_json::Value, pub status: RunStatus }
pub enum RunStatus { Completed, Failed { message: String }, Stopped, Interrupted }
pub async fn run_workflow(input: RunInput, host: Arc<dyn EngineHost>) -> RunOutput;
```

`EngineHost` aporta a la Tarea 4 `start_agent`, `phase`, `log` y los tokens gastados.

**Comportamiento:** implementa exactamente §6:
- `pipeline` sin barrera, con etapas `(prev, item, index)`; una etapa que lanza pasa a `null` y omite el resto.
- `parallel` con barrera, que nunca rechaza.
- Rechazo de listas de más de 4096 elementos, con error explícito.

**Tests**, con host falso:
- `pipeline_does_not_wait_between_items`: un elemento lento no retrasa la segunda etapa de otro.
- `pipeline_failed_stage_gives_null_and_skips_rest`.
- `parallel_returns_null_for_failures_and_keeps_order`.
- `list_above_4096_is_an_explicit_error`.
- `schema_result_returns_object`, `worktree_result_has_result_and_worktree`.
- `agent_above_meta_sandbox_throws`.
- `top_level_return_is_the_result`, `args_is_available`.
- **Hostiles:** `blocks_date_now_random_and_argless_date`; `new Date(0)` sí funciona; `no_ambient_capabilities` para `require`, `process`, `fetch` y `setTimeout`; `dynamic_import_fails`; `stops_infinite_loop`; `stops_memory_exhaustion`; `script_error_fails_run_with_message`.

**Commit:** `feat(engine): run workflow scripts in an isolated runtime`

## Tarea 4: Planificador y límites

**Archivos:** crea `crates/wf-engine/src/scheduler.rs` y `crates/wf-core/src/fake.rs` (`FakeBackend`, con feature `test-support`).

**Comportamiento:**
- Semáforo con `max_concurrent`; los excedentes esperan.
- Número de aparición por hash del spec.
- Superar 1000 agentes lanza un error; a partir de 25, un aviso único.
- Reintenta `retryable` con espera exponencial, hasta 2 reintentos.
- Parada por inactividad: 10 min sin eventos o según `stallMs`; hasta 2 reintentos y luego `null`.
- Validación local con `jsonschema`; hasta 3 reintentos con el error en el prompt.
- Pausa: no inicia agentes nuevos; los activos terminan.
- Parada: cancela todo.
- `budget`: si `total` se supera, el siguiente `agent()` lanza un error.

**Tests**, con tiempo simulado de tokio:
- `never_exceeds_max_concurrent`.
- `retries_retryable_failures_then_gives_null`.
- `stall_restarts_then_gives_null`.
- `invalid_schema_output_retries_with_error_in_prompt`, y falla tras 3.
- `pause_blocks_new_agents_and_lets_active_finish`.
- `stop_cancels_all_agents`.
- `agent_limit_throws_and_warning_is_logged_once`.
- `budget_exceeded_throws_on_next_agent`.

**Commit:** `feat(engine): schedule agents with limits and retries`

## Tarea 5: Journal y almacenamiento

**Archivos:** crea `crates/wf-store/src/{lib,paths,journal,events,lock}.rs`.

**Produce:**

```rust
pub struct RunDir { /* rutas de §8 */ }
pub fn state_root() -> Result<PathBuf, StoreError>; // ~/.codex-wf o CODEX_WF_HOME
pub enum JournalEntry {
    ScriptRevision { revision: u32, sha256: String },
    AgentStarted { seq: u64, agent_id: String, key: AgentKey, sandbox: SandboxMode, isolated: bool },
    AgentFinished { seq: u64, agent_id: String, outcome: StoredOutcome, tokens: u64 },
}
pub struct Journal; // open, append (fsync en AgentFinished), read_all
pub fn append_event(dir: &RunDir, event: &RunEvent) -> Result<(), StoreError>;
pub struct RunLock; // acquire(dir) -> Result<RunLock, StoreError::AlreadyRunning>
```

`RunEvent` es la fuente del panel y debe incluir: run, fase, agente, herramienta, tokens, log, aviso de límite y final.

**Tests:**
- `read_all_tolerates_truncated_last_line`.
- `corruption_before_last_line_is_an_error`.
- `second_lock_fails_and_is_released_on_drop`.
- `run_ids_paths_work_with_spaces_and_accents`.
- `events_round_trip`.

**Commit:** `feat(store): persist journal, events and run lock`

## Tarea 6: Reanudación

**Archivos:** crea `crates/wf-engine/src/reuse.rs`; conéctalo a `scheduler.rs`.

**Produce:** `ReusePolicy::from_journal(&[JournalEntry]) -> ReusePolicy` y `decide(&mut self, key, spec) -> ReuseDecision { Reuse(StoredOutcome), Run }`.

**Algoritmo** (§8):
- `read-only`: reutiliza si hay un resultado correcto con esa clave. Los fallos y los interrumpidos se ejecutan.
- `workspace-write` sin worktree: reutiliza hasta que un agente de esa clase se ejecute de verdad en esta reanudación; después, todos se ejecutan.
- Con worktree: reutiliza si `WorktreeInfo.path` existe y su `HEAD` y estado coinciden con lo guardado. La comprobación se hace mediante un rasgo que el backend real implementa en M2.
- Los tokens gastados se acumulan entre reanudaciones.

**Tests:**
- `unchanged_script_reuses_everything`.
- `failed_agent_reruns_without_repeating_successful_read_only_agents`.
- `changed_result_propagates_only_to_dependents`.
- `write_agent_real_run_disables_later_write_reuse`.
- `missing_worktree_is_not_reused`.
- `no_journal_is_nothing_to_resume`.
- `budget_accumulates_across_resume`.
- **`proptest`:** para órdenes de finalización y fallos arbitrarios, ningún `read-only` correcto se repite y ningún `workspace-write` reutiliza tras una ejecución real anterior.

**Commit:** `feat(engine): resume runs from the journal`

## Aceptación

- [x] `cargo xtask ci` pasa en Windows y WSL (ec82e17; 62 tests).
- [x] `wf-engine` no depende de `wf-codex` ni de crates de terminal.
- [x] Un workflow con backend falso escribe un journal y, al reanudarlo, da un 100 % de aciertos.

Tareas 1–6 implementadas con tests primero en rojo y commits individuales. `AgentBackend`
usa explícitamente un Future boxed equivalente a async-trait para evitar el lint que genera
esa macro en Rust 1.99. `from_journal` devuelve Result para informar nothing to resume.
JSON Schema usa 0.18.3 con drafts 2019/2020 y resolver sin I/O: las versiones recientes
arrastraban MIT-0, fuera de deny.toml. No se relajó ninguna política.

## Auditoría posterior (2026-11-09)

- [x] Recuperar finales write-ahead ausentes del log al reabrir RunSink;
  inyección de fallo real de append, recuperación exactamente una vez y
  checks/workspace Windows pasan. No se promete transacción entre dos archivos.

- [x] Recuperar gasto conocido de agentes interrumpidos desde eventos, sin duplicar
  totales de finales del journal; regresión RED->GREEN, 12 pruebas de reuso y
  checks/workspace Windows pasan. Presupuestos siguen opcionales y desactivados por defecto.

- [x] max_items inferior al techo4096 se aplica a parallel/pipeline antes de agentes;
  regresión RED->GREEN y checks/workspace Windows pasan. CI final multiplataforma pendiente.
