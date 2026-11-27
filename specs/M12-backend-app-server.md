# M12: Backend `app-server` y contabilidad real de tokens

**Estado:** implementado · **Rama:** `main` · **Requiere:** M9, M11 · **Diseño:** [`01-diseno-v2.md`](01-diseno-v2.md) §3

**Objetivo:** introducir un backend nativo basado en `codex app-server` compartido por ejecución (manteniendo `ExecBackend` como fallback), habilitando streaming real, modelo efectivo, agentes multi-turno y reintentos de JSON Schema en el mismo hilo, aprobaciones interactivas de herramientas (resolviendo el bloqueo estructural D8), y contabilidad desglosada de tokens cacheados y de razonamiento.

---

## Tarea 1: Dividir `AgentBackend` y desglosar `TokenUsage`

**Archivos:** modifica `crates/wf-core/src/{backend.rs,types.rs,events.rs,fake.rs}`, `crates/wf-codex/src/{backend.rs,events.rs}`, `crates/wf-engine/src/{scheduler.rs,reuse.rs}`, `crates/wf-store/src/{journal.rs,sink.rs}`, `crates/wf-tui/src/model.rs`, `crates/codex-wf/src/mcp/result.rs`.

**Produce:**

```rust
// wf-core: contabilidad real de tokens con compatibilidad serde con eventos antiguos
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TokenUsage {
    pub input: u64,              // total input bruto
    pub cached_input: u64,       // subconjunto de input servido desde caché
    pub cache_write_input: u64,  // escritura de caché (si el backend la reporta)
    pub output: u64,             // total output
    pub reasoning_output: u64,   // subconjunto de output de razonamiento
}

impl TokenUsage {
    #[must_use]
    pub fn uncached_input(&self) -> u64 {
        self.input.saturating_sub(self.cached_input)
    }
    #[must_use]
    pub fn effective_total(&self) -> u64 {
        self.uncached_input().saturating_add(self.output)
    }
    #[must_use]
    pub fn gross_total(&self) -> u64 {
        self.input.saturating_add(self.output)
    }
}
```

**Comportamiento:**
- **División de traits en `wf-core/src/backend.rs`:**
  - `AgentBackend` queda reducido exclusivamente a lo que usa el motor: `run`, `start_session` (opcional para multi-turno), `model_defaults`, `capabilities`.
  - Crear `HostAdminBackend` separado para las operaciones de CLI/sesión/monitor (`host_server`, `host`, `command`, `session`, `manage`), eliminando métodos stub en implementaciones del motor y fakes.
- **Desglose de tokens en `wf-codex/src/events.rs`:**
  - Leer `cached_input_tokens`, `cache_write_input_tokens` y `reasoning_output_tokens` desde `turn.completed.usage` (ya presentes en todos los fixtures reales de 0.166/0.167).
  - Conservar retrocompatibilidad de deserialización en `AgentEvent::Tokens` con `#[serde(default)]` en los nuevos campos.
- **Presupuesto configurable (`budgetMode`) y API JS `budget.usage()`:**
  - Mantener el presupuesto desactivado por defecto. Cuando el usuario solicita un presupuesto explícito, aplicar `budget.mode` de `config.toml` (o parámetro `budget_mode` de `workflow_run` / CLI): `"effective"` (no cacheados + salida, por defecto en v2) o `"gross"` (total bruto), reportando siempre ambos totales y el desglose completo en `workflow_result`.
  - Exponer `budget.usage()` en `prelude.js` devolviendo `{ input, cachedInput, uncachedInput, cacheWriteInput, output, reasoningOutput, effectiveTotal, grossTotal }`; `budget.spent()` y `budget.remaining()` operan según el `budgetMode` efectivo de la ejecución.

**Tests:**
- `events_parser_extracts_cached_and_reasoning_tokens_from_real_fixtures`.
- `old_tokens_event_without_cached_fields_still_deserializes`.
- `budget_effective_mode_excludes_cached_input_tokens`.
- `result_envelope_reports_cached_uncached_output_and_reasoning_breakdown`.

**Progreso:** implementada. El motor recibe `AgentBackend` y las funciones administrativas usan `HostAdminBackend`. La captura real guardada conserva tokens cacheados y de razonamiento. El journal guarda el desglose junto al total bruto compatible y recupera el total antiguo como gasto sin desglose si faltan los eventos. `budget.usage()`, el panel y `workflow_result` muestran los contadores. La CLI y MCP permiten elegir el modo y persisten la elección al reanudar.

**Commit:** `feat(core,codex): split AgentBackend traits and track cached/reasoning token usage`

---

## Tarea 2: `AppServerBackend` compartido por ejecución con streaming y modelo efectivo

**Archivos:** crea `crates/wf-codex/src/app_server/{mod.rs,client.rs,events.rs}`; modifica `crates/wf-codex/src/lib.rs`, `crates/wf-core/src/{types.rs,events.rs}`, `crates/codex-wf/src/{runner.rs,commands/doctor.rs}`.

**Comportamiento:**
- **Ciclo de vida del servidor por run:**
  - Al iniciar un workflow con `backend = "auto"` (defecto v2) o `"app-server"`, `AppServerBackend` lanza un único `codex app-server` dedicado sobre socket privado en el directorio temporal del run (reutilizando el `ProcessTree` seguro de M9 y cerrándolo ordenadamente al terminar el run).
  - Negocia capacidades (`initialize`) y comprueba versión mínima soportada (`>= 0.167.0`). Si `app-server` no está disponible o falla la negociación y `backend = "auto"`, hace fallback explícito a `ExecBackend` registrando un `RunEvent::Limit` informativo (nunca silencioso).
- **Ejecución concurrente sobre un solo servidor:**
  - Cada `agent()` abre un hilo (`thread/start` con `cwd`, `sandbox`, `model`, `effort`, `mcp_servers.codex-wf.enabled=false`) y ejecuta `turn/start` (con `outputSchema` si hay `schema`).
  - Cancelación por `turn/interrupt` con timeout de gracia antes de cerrar el hilo.
- **Streaming real y modelo efectivo:**
  - Añadir variante `AgentEvent::ActivityDelta { kind: ActivityKind, item_id: String, delta: String }` (acotada a 4 KiB por evento, coalesciendo deltas a ~100 ms o 512 bytes para no saturar `events.jsonl`) y traducir `item/*/delta` y `thread/tokenUsage/updated` a eventos incrementales.
  - Capturar el **modelo efectivo** y **esfuerzo efectivo** reportados por `thread/start` / `turn/started` en `AgentEvent::Started { session_id, #[serde(default)] effective_model: Option<String>, #[serde(default)] effective_effort: Option<String> }` para que la TUI distinga confirmado vs pedido.

**Tests (con servidor WebSocket falso en memoria, sin Codex ni red):**
- `app_server_backend_runs_parallel_agents_over_shared_connection`.
- `app_server_streams_activity_deltas_and_token_updates`.
- `app_server_captures_confirmed_effective_model_and_effort`.
- `app_server_interrupts_turn_on_cancel_and_cleans_up_on_drop`.
- `auto_backend_falls_back_to_exec_with_explicit_limit_notice`.

**Progreso:** implementada. El runner mantiene una conexi?n privada por ejecuci?n y valida la pol?tica de sandbox antes de cada primer turno. En modo `auto`, un fallo de arranque o negociaci?n se registra como `Limit` antes de pasar a `exec`. Los deltas se agrupan por actividad y los contadores incrementales se muestran en vivo. El presupuesto carga el total del turno una sola vez. Pruebas WebSocket en memoria con respuestas fuera de orden, interrupci?n, cierre de hilo y rechazo de una pol?tica m?s amplia.

**Commit:** `feat(codex): implement shared AppServerBackend with streaming and effective model`

---

## Tarea 3: Reintentos de JSON Schema en el mismo hilo y agentes multi-turno

**Archivos:** modifica `crates/wf-core/src/backend.rs`, `crates/wf-codex/src/app_server/mod.rs`, `crates/wf-engine/src/{prelude.js,runtime.rs,scheduler.rs}`.

**API JS:**

```js
// Sesión multi-turno opcional (solo cuando el script necesita conversar con el mismo agente)
const reviewer = await agent.session({ agentType: 'code-reviewer', label: 'audit' });
const draft = await reviewer.send('Analiza crates/wf-engine');
const refined = await reviewer.send('Aporta prueba concreta del hallazgo #2', { schema: PROOF_SCHEMA });
await reviewer.close();
```

**Comportamiento:**
- **Schema retry en el mismo hilo (`scheduler.rs`):**
  - Cuando el backend soporta sesiones (`AppServerBackend`) y la salida del agente falla validación JSON Schema, en vez de destruir el contexto y relanzar el prompt original entero, el `Scheduler` envía un turno de corrección **sobre el mismo `thread_id`** indicando exclusivamente el error de validación JSON Schema.
  - En `ExecBackend` (sin sesiones), conserva el fallback actual de reintento con prompt ampliado.
  - Ahorra hasta un 80–90 % de tokens y tiempo en fallos de formato sobre contextos largos.
- **Agentes conversacionales (`agent.session`):**
  - Permite encadenar turnos en un mismo hilo dentro del mismo `sandbox` y `worktree` (si aplica), compartiendo semáforo de concurrencia por turno (no bloquea un slot mientras espera código JS), presupuesto, cancelación y journal por `(session_key, turn_index)`.
  - Al finalizar el script (o al fallar), las sesiones abiertas se cierran automáticamente en `Drop`/finally del host.

**Tests:**
- `schema_retry_reuses_existing_thread_when_backend_supports_sessions`.
- `schema_retry_falls_back_to_fresh_prompt_on_exec_backend`.
- `agent_session_runs_multiturn_and_replays_from_journal_on_resume`.
- `unclosed_agent_sessions_are_closed_when_script_finishes_or_fails`.

**Progreso:** implementada. El motor mantiene el hilo y su worktree entre turnos y solo adquiere un slot durante cada env?o. Los fallos de validaci?n generan un turno con el error de JSON Schema y siguen usando el esquema original. En `exec` se reenv?a el prompt ampliado. La clave de journal incorpora la identidad de sesi?n, el ?ndice del turno y la huella de los turnos precedentes. Una reanudaci?n puede recuperar todo el di?logo del journal sin abrir un hilo. Si debe continuar despu?s de recuperar un prefijo, abre un hilo y a?ade la transcripci?n acotada al primer turno nuevo. La verificaci?n de worktrees sigue siendo conservadora. El monitor y el presupuesto contabilizan la diferencia entre los totales acumulados de turnos consecutivos. La VM cierra las sesiones pendientes al terminar o al fallar.

**Commit:** `feat(engine,codex): add same-thread schema retries and multi-turn agent sessions`

---

## Tarea 4: Aprobaciones interactivas de permisos desde el canal de control (resolución de D8)

**Archivos:** modifica `crates/wf-core/src/{control.rs,events.rs,types.rs}`, `crates/wf-codex/src/app_server/mod.rs`, `crates/wf-engine/src/scheduler.rs`, `crates/codex-wf/src/control.rs`.

**Produce:**

```rust
// wf-core
pub enum ApprovalDecision { ApproveOnce, ApproveForAgent, Deny { reason: Option<String> } }

// RunEvent gana:
ApprovalRequested { request_id: String, agent_id: String, kind: String, summary: String, expires_in_secs: u64 },
ApprovalResolved  { request_id: String, agent_id: String, decision: ApprovalDecision },

// ControlCommand gana:
RespondApproval { request_id: String, decision: ApprovalDecision },
RegisterInteractive { client_id: String, ttl_secs: u64 }, // heartbeat desde TUI / codex-wf ui
```

**Comportamiento:**
- **Resolución de D8 sin relajar el sandbox ni usar bypass:**
  - `meta.sandbox` sigue siendo el techo duro (nunca `danger-full-access`).
  - La TUI (`codex-wf watch`) y el dashboard web (`codex-wf ui`) envían un `ControlCommand::RegisterInteractive { client_id, ttl_secs: 15 }` cada 5 s mientras están abiertos; así el runner sabe con certeza si existe un operador conectado.
  - Cuando `app-server` emite una petición de aprobación para una herramienta/comando dentro de la política de Codex (por ejemplo, un comando `git` en `read-only` que la política de Codex requiere aprobar):
    - Si `approvals.interactive = true` en `config.toml` **y** existe al menos un cliente interactivo registrado con lease vigente, el `Scheduler` emite `RunEvent::ApprovalRequested` y pausa el turno esperando `ControlCommand::RespondApproval` (sin consumir el `stallMs` del agente) hasta `approvals.timeout_secs` (defecto 120 s).
    - Si el timeout vence, el cliente se desconecta o no hay interfaz interactiva habilitada/conectada, responde `Deny` (**fail-closed**) con diagnóstico claro en el agente y sin colgar la ejecución.
  - Todas las aprobaciones y denegaciones quedan registradas en `events.jsonl` para trazabilidad completa.

**Tests:**
- `approval_request_resolved_via_control_channel_unblocks_agent_turn`.
- `approval_request_denies_fail_closed_on_timeout_or_headless_mode`.
- `approval_wait_does_not_trigger_agent_stall_timeout`.
- `no_approval_path_ever_enables_danger_full_access`.

**Progreso:** implementada la aprobaci?n por el canal local, con resoluci?n ?nica, timeout, expiraci?n del cliente y trazabilidad en `events.jsonl`. El panel terminal registra y renueva la presencia del operador cada cinco segundos. Los controles visibles de respuesta y la presencia del panel web se integran en M13. La pol?tica granular mantiene el sandbox y solo admite confirmaciones de reglas para comandos en el sandbox existente. Las solicitudes de acceso adicional, escritura fuera de la pol?tica o red se deniegan. La aprobaci?n para el agente se limita a la misma solicitud y nunca env?a una ampliaci?n persistente de la pol?tica a Codex. Las reglas gestionadas que exigen una persona se confirman una sola vez. Probado con WebSocket y control local simulados, incluida la suspensi?n de `stallMs` durante la espera. [Protocolo de Codex 0.167.0](https://github.com/openai/codex/blob/rust-v0.167.0/codex-rs/app-server/README.md) ? [Validaci?n de permisos antes de ejecutar comandos](https://github.com/openai/codex/blob/rust-v0.167.0/codex-rs/core/src/tools/handlers/unified_exec/preparation.rs#L244)

**Commit:** `feat(engine,codex): support interactive fail-closed tool approvals over control channel`

---

## Tarea 5: Unificar `DeliverIfIdle` en una sola conexión RPC para `wf-watch`

**Archivos:** modifica `crates/wf-codex/src/session_rpc.rs`, `crates/wf-watch/src/delivery.rs`, `crates/wf-core/src/backend.rs`.

**Comportamiento:**
- Añadir `SessionRequest::DeliverIfIdle { home, socket, thread_id, message }` que en una **única conexión WebSocket** (`codex app-server proxy`) ejecute `initialize` → `thread/read` → si `status == idle`, inmediatamente `thread/queue/add`, devolviendo `Delivered | Busy | Closed`.
- Elimina la ventana TOCTOU entre dos subprocesos `proxy` separados y reduce a la mitad el overhead de spawn en cada entrega de monitor/loop.

**Tests:**
- `deliver_if_idle_checks_and_queues_in_single_rpc_exchange`.
- `deliver_if_idle_does_not_queue_when_busy_or_closed`.

**Progreso:** implementada. La entrega usa un ?nico proxy y comprueba el candado del frontend de nuevo despu?s de `thread/read`. Las pruebas en memoria cubren estado ocupado, cerrado y cierre entre lectura y encolado. Un error previo al env?o se puede reintentar y un acuse perdido despu?s del env?o se considera una entrega incierta para evitar duplicados. El servidor implementa lectura y encolado como operaciones distintas. Otro cliente puede cambiar el estado del hilo entre ambas llamadas incluso en la misma conexi?n. [C?digo de la cola de Codex 0.167.0](https://github.com/openai/codex/blob/rust-v0.167.0/codex-rs/ext/queue/src/service.rs#L252)

**Commit:** `refactor(codex,watch): combine state check and queue add into single DeliverIfIdle RPC`

---

## Aceptación de M12

- [x] `AppServerBackend` ejecuta workflows paralelos con streaming de deltas, modelo efectivo confirmado y fallback explícito a `ExecBackend`.
- [x] Un error de JSON Schema se corrige en el mismo hilo sin reenviar el prompt original.
- [x] `workflow_result` y el panel muestran el desglose `uncached_input` / `cached_input` / `output` / `reasoning`.
- [x] Una petición de aprobación de herramienta se resuelve por el canal de control o se deniega fail-closed sin bloqueo.
- [x] `cargo xtask ci` pasa en Windows y WSL sin llamadas reales a modelos (más una tanda E2E acotada opcional con `CODEX_WF_E2E=1` para capturar fixtures reales de `app-server` y validar el cierre de D8).

**Verificación:** `cargo xtask ci` pasó en Windows y Ubuntu/WSL sobre `4caa777`.
Los cinco casos de aceptación se verificaron con fixtures, backends falsos y
pruebas de transporte local. La regresión de WSL comprobó que el candado se
libera incluso si queda un descriptor duplicado. La tanda E2E de cuota era
opcional y se omitió por encargo del usuario. La aceptación en una sesión
Codex real de las aprobaciones de D8 sigue pendiente.
