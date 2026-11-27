# M10: MCP v2, configuración y DX

**Estado:** completado en CI · pendiente prueba desde un cliente Codex real · **Rama:** `main` · **Requiere:** M9 · **Diseño:** [`01-diseno-v2.md`](01-diseno-v2.md) §3

**Objetivo:** eliminar la fricción heredada del flujo de aprobación en dos pasos, reducir la superficie de herramientas MCP al mínimo útil en cada contexto, incorporar notificaciones MCP de progreso en tiempo real, implementar `~/.codex-wf/config.toml` y simplificar las skills y el workspace.

**Cambio rompedor explícito:** en v2 se retiran `workflow_prepare` y `workflow_start` en favor de `workflow_run` (con modo `dry_run: true` para vista previa sin ejecución).

---

## Tarea 1: Configuración jerárquica (`config.toml`)

**Progreso:** doctor reproduce y detecta TOML inválido. Las pruebas cubren precedencia, vínculos, claves desconocidas,
límites y la configuración persistida antes de lanzar. Para desactivar la retención en TOML se usa
uto_clean_days = 0 porque el formato no admite 
ull. La limpieza global usa solo ajustes globales.
Los terminales añadidos en M13 tienen aviso y comando manual hasta que se implemente su soporte.


**Archivos:** crea `crates/wf-core/src/config.rs` y `crates/wf-store/src/config.rs`; modifica `crates/wf-core/src/lib.rs`, `crates/wf-core/src/limits.rs`, `crates/codex-wf/src/runner.rs`, `crates/codex-wf/src/commands/{run.rs,doctor.rs}`, `crates/codex-wf/src/terminal.rs`.

**Formato de `~/.codex-wf/config.toml` y `<repo>/.codex-wf/config.toml`:**

```toml
[limits]
max_concurrent = 6          # 1..=16; por defecto max(1, min(6, CPUs - 2))
large_warning = 25          # aviso de ejecución grande
default_stall_ms = 600000   # 1_000..=86_400_000
default_timeout_ms = 0      # 0 = sin límite de pared global por defecto; o 1_000..=86_400_000

[defaults]
model = "gpt-5.4"           # opcional; sobreescribible por agentType o script
effort = "medium"           # opcional

[backend]
mode = "auto"               # auto | app-server | exec (usado en M12; en M10 se parsea y valida)

[budget]
mode = "effective"          # effective (uncached+output) | gross (total bruto); solo aplica si el usuario pide budget

[approvals]
interactive = true          # permite responder aprobaciones desde TUI/UI cuando haya cliente conectado (M12/M13)
timeout_secs = 120          # 10..=600; al vencer se deniega fail-closed

[panel]
auto_open = true            # abrir split automáticamente al arrancar
preferred = "auto"          # auto | wt | tmux | wezterm | kitty | ghostty | zellij | web | manual
split_size = 0.45           # 0.2..=0.7

[retention]
auto_clean_days = 30        # opcional; null desactiva limpieza sugerida/automática
```

**Comportamiento:**
- Precedencia: defecto embebido < `~/.codex-wf/config.toml` < `<repo>/.codex-wf/config.toml` (buscando hacia arriba hasta la raíz Git, sin seguir symlinks) < parámetros explícitos de CLI/MCP.
- **Seguridad:** `.codex-wf/config.toml` de proyecto **nunca** puede elevar techos de seguridad (`max_concurrent > 16`, `max_agents > 1000`, `max_items > 4096`, `script_memory > 64 MiB`, ni modificar permisos/sandbox), ni activar `approvals.interactive` si el config global lo fijó en `false`, ni cambiar `retention.auto_clean_days` a un valor más agresivo que borre runs ajenos al proyecto. Campos desconocidos producen error explícito (`#[serde(deny_unknown_fields)]`).
- `retention.auto_clean_days`: cuando está configurado en `~/.codex-wf/config.toml`, `codex-wf clean` lo usa como `--older-than` por defecto y `doctor` informa de runs elegibles para limpieza (nunca borra en silencio durante `workflow_run`).
- `doctor` valida ambos archivos e informa de errores de sintaxis o valores aplicados.
- Los valores efectivos de límites, backend y modelo por defecto se graban en `run.json` al iniciar la ejecución para que `resume` sea reproducible.

**Tests:**
- `config_loads_global_and_project_override_with_precedence`.
- `project_config_cannot_exceed_security_ceilings_or_use_symlinks`.
- `unknown_config_field_produces_clear_error`.
- `missing_config_uses_defaults_silently`.
- `doctor_reports_invalid_config_toml`.

**Commit:** `feat(config): load global and project codex-wf config.toml`

---

## Tarea 2: Herramienta unificada `workflow_run` y propiedad estable

**Progreso:** implementado y verificado con MCP en memoria y con el runner nativo sin agentes. Las dos
pruebas de arranque dieron RED por herramienta inexistente; en GREEN, un único mensaje devolvió el
ID y el resultado cuando se pidió espera. Se eliminaron los tokens de workflow. Una reanudación
revalida la huella del original y restaura los archivos al fallar el arranque. En modo directo,
el dueño por hilo se conserva entre reconexiones; las ejecuciones sin hilo siguen ligadas a la conexión.


**Archivos:** modifica `crates/codex-wf/src/mcp/{mod.rs,tools.rs,preview.rs,tokens.rs,caller.rs}`, `crates/codex-wf/src/runner.rs`, `crates/codex-wf/src/main.rs`.

**Produce:**

```rust
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunWorkflowRequest {
    pub script: Option<String>,
    pub script_path: Option<PathBuf>,
    pub name: Option<String>,
    #[schemars(schema_with = "json_args_schema")]
    pub args: Option<Value>,
    pub cwd: Option<PathBuf>,
    pub budget: Option<u64>,
    pub max_concurrent: Option<usize>,
    pub resume_from: Option<String>,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub dry_run: bool,
    /// Espera inicial acotada antes de devolver (0 = arranque inmediato sin esperar).
    #[serde(default)]
    #[schemars(range(min = 0, max = 50))]
    pub wait_seconds: u64,
}
```

**Comportamiento:**
- **`workflow_run` reemplaza a `workflow_prepare` + `workflow_start`:**
  - Valida script, `meta`, `argsSchema` (ver M11), referencias estáticas (`agentType` / `workflow()`), sandbox y `resume_from` en una sola llamada.
  - Con `dry_run: true`: devuelve `{ dryRun: true, preview, meta, references, warnings }` **sin** crear ningún directorio en `runs/` ni emitir token.
  - Con `dry_run: false` (por defecto): crea la ejecución, fija las referencias estáticas verificadas, lanza el runner, abre el panel (si `panel.auto_open`) y devuelve `{ runId, preview, panel, notification, result? }`. Si `wait_seconds > 0` y el workflow termina dentro de ese plazo, incluye directamente el sobre `result` evitando una segunda llamada MCP.
- **Eliminación de `PendingStart` y tokens en memoria:** se elimina `tokens.rs` para workflows (manteniendo el mecanismo de aprobación con elicitation únicamente para `wf-watch` en sesiones alojadas).
- **Propiedad estable entre reinicios MCP (`caller.rs`, `runner.rs`):**
  - En modo directo, si el cliente MCP suministra `_meta.threadId`, `WorkflowOwner::Direct` se vincula a `(codex_home, thread_id)` en lugar del UUID efímero del proceso MCP. Así un reinicio de la conexión MCP no deja huérfanos los runs del hilo activo. Solo si falta `threadId` se recurre al UUID de conexión.
- **Ejecutor no bloqueante (`main.rs`, `mcp/tools.rs`):**
  - Cambiar `codex-wf mcp` a runtime multi-thread de Tokio (o ejecutar todo trabajo de disco/`git`/replay en `tokio::task::spawn_blocking` sin retener `Mutex` durante I/O), mientras QuickJS sigue en su hilo dedicado `workflow-vm`.

**Tests:**
- `workflow_run_dry_run_validates_without_creating_run_dir`.
- `workflow_run_starts_directly_in_one_call_and_returns_preview`.
- `workflow_run_with_wait_seconds_returns_completed_result_inline`.
- `direct_owner_with_thread_id_survives_mcp_server_restart`.
- `concurrent_mcp_calls_do_not_stall_on_git_or_disk_io`.

**Commit:** `feat(mcp): unify workflow_run, stabilize thread ownership and isolate blocking IO`

---

## Tarea 3: Espera dirigida por eventos y notificaciones `notifications/progress`

**Progreso:** las tres pruebas de progreso, instantánea y margen de arranque dieron RED antes del cambio.
La espera detecta cambios de archivo con backoff de 100–500 ms, conserva una sonda periódica de la lease
y construye el sobre completo al devolver. Las llamadas con token de progreso admiten hasta 300 s.


**Archivos:** modifica `crates/codex-wf/src/mcp/{completion.rs,tools.rs}`, `crates/codex-wf/src/control.rs`.

**Comportamiento:**
- **Notificaciones MCP `notifications/progress`:**
  - Cuando el cliente MCP incluye `_meta.progressToken` en `workflow_wait` (o en `workflow_run` con `wait_seconds > 0`), el servidor emite `notifications/progress` periódicamente (p.ej. cada cambio de fase/agente o cada 2–3 s) con `progress` (agentes terminados), `total` (agentes conocidos), y mensaje descriptivo (`"Review 3/8 · 2 running · 45k tokens"`).
  - Permite elevar el límite de `timeout_seconds` de `workflow_wait` (p.ej. hasta 300 s cuando hay `progressToken`, manteniendo 50 s por defecto sin él), reduciendo drásticamente el número de rondas de espera en Codex directo.
- **Fin del polling ciego cada 100 ms:**
  - Sustituir el bucle `sleep(100ms)` + relectura de `state.json` en `wait_for_result` por notificación reactiva (watching ligero sobre `state.json` / `events.jsonl` con `notify` o consulta de cambio de tamaño/mtime con backoff adaptativo 100 ms → 500 ms) y solo construir el sobre completo una vez al devolver.
- **Semántica exacta de `timeout_seconds == 0`:**
  - Devolver `wait: { terminal, timedOut: false, snapshot: true, reason }` para instantáneas sin espera.

**Tests:**
- `workflow_wait_emits_mcp_progress_notifications_when_token_present`.
- `workflow_wait_zero_returns_snapshot_without_timed_out_true`.
- `workflow_wait_respects_starting_grace_window_without_false_not_started`.

**Commit:** `feat(mcp): stream MCP progress notifications during workflow_wait`

---

## Tarea 4: Registro condicional de herramientas `wf-watch`

**Progreso:** un proceso MCP sin sesión expone ocho herramientas. El proceso con una lease de sesión
ficticia viva expone quince, igual que el arranque con --enable-watch-tools. Al cerrarse la lease,
un nuevo proceso vuelve a ocho. La prueba de protocolo envía pausa, continuación y parada al mismo runner.


**Archivos:** modifica `crates/codex-wf/src/mcp/{tools.rs,mod.rs}`, `crates/codex-wf/src/cli.rs`, `crates/codex-wf/src/commands/install.rs`.

**Comportamiento:**
- Al iniciar `codex-wf mcp`, detectar si el servidor corre bajo una sesión alojada (`CODEX_WF_SESSION_HOST` no vacío y válido) o si se pasó explícitamente `--enable-watch-tools`.
- **Consolidación fija en `workflow_control`:** sustituir `workflow_pause`, `workflow_continue` y `workflow_stop` por una sola herramienta `workflow_control({ runId, action: "pause" | "continue" | "stop" })`.
- **En Codex directo (sin sesión alojada):** `tools/list` expone exactamente **8 herramientas limpias**:
  1. `workflow_run`
  2. `workflow_wait`
  3. `workflow_status`
  4. `workflow_result`
  5. `workflow_control`
  6. `workflow_open`
  7. `workflow_list`
  8. `workflow_save`
  Las 7 herramientas de `wf-watch` (`monitor_prepare`, `monitor_start`, `loop_prepare`, `loop_start`, `schedule_wakeup`, `watch_list`, `watch_stop`) **no se registran** en modo directo.
- **En sesiones `codex-wf session` (o con `--enable-watch-tools`):** se exponen las 8 herramientas de workflow + las 7 de `wf-watch` (15 en total).
- Actualizar `get_info()` (instrucciones MCP) para documentar exclusivamente el contrato v2 (`workflow_run`, `workflow_wait` con progreso, `workflow_control`).

**Tests:**
- `mcp_direct_mode_hides_hosted_only_watch_tools`.
- `mcp_hosted_session_exposes_watch_tools`.
- `workflow_control_dispatches_pause_continue_and_stop`.

**Commit:** `feat(mcp): expose watch tools only in hosted sessions and consolidate workflow_control`

---

## Tarea 5: Adelgazamiento de skills y limpieza estructural del workspace

**Progreso:** workflow y su referencia quedan en 49 y 99 líneas. Las cuatro skills pasaron
quick_validate.py con Python de WSL. Dos pruebas dieron RED por longitud y pertenencia al workspace.
El prototipo M0 conserva sus fuentes como workspace independiente. Se retiraron dos archivos
.pyc regenerables de spikes/m0/private y se conservaron sus fuentes y evidencias.


**Archivos:** modifica `skills/workflow/SKILL.md`, `skills/workflow/references/api.md`, `skills/code-review/SKILL.md`, `Cargo.toml`, `README.md`; archiva o retira `spikes/m0/mcp` de `[workspace] members` y limpia artefactos desechables de `spikes/m0/private/`.

**Comportamiento:**
- **Skills concisas y enfocadas en resultados:**
  - Reescribir `skills/workflow/SKILL.md` (objetivo: ≤ 55 líneas) y `references/api.md` (≤ 110 líneas) reflejando `workflow_run`, `workflow_control`, `config.toml` y las reglas de cobertura sin repetir avisos históricos obsoletos (`incluido`, flujos de confirmación retirados, etc.).
  - Actualizar `skills/code-review/SKILL.md` al flujo de una sola llamada con `workflow_run(name: "code-review", args: ...)`.
  - Validar todas las skills con `quick_validate` y los tests de `crates/codex-wf/tests/skill.rs`.
- **Limpieza del workspace:**
  - Sacar `spikes/m0/mcp` de `[workspace] members` en `Cargo.toml` para no compilarlo ni auditarlo en cada CI (o moverlo fuera del workspace principal).
  - Documentar en `specs/` la separación entre historial de v0.1.0 y estado activo de v2, evitando que `verificacion-final.md` siga creciendo sin estructura.

**Tests:**
- `embedded_skills_match_repo_and_pass_validation`.
- `workspace_ci_excludes_archived_m0_probe`.

**Commit:** `refactor(skills,workspace): streamline workflow skills and clean workspace members`

---

## Aceptación de M10

- [ ] Un workflow se lanza y devuelve resultado desde Codex con `workflow_run` (+ `workflow_wait` con `notifications/progress` si tarda) sin paso intermedio de preview literal.
- [x] En Codex directo, `tools/list` muestra ≤ 8 herramientas limpias sin tools inoperantes de `wf-watch`.
- [x] `~/.codex-wf/config.toml` y `.codex-wf/config.toml` configuran concurrencia, defaults y panel con precedencia y techos verificados.
- [x] Reiniciar el servidor MCP no deja huérfanos los runs del mismo `threadId`.
- [x] `cargo xtask ci` pasa en Windows y WSL.

Verificación sobre `f54774d`: Windows y WSL pasaron `cargo xtask ci`. El proceso
MCP nativo sin agentes devolvió el resultado en la misma llamada y el cliente
en memoria comprobó las notificaciones de progreso. El uso desde un cliente
Codex real queda pendiente por la exclusión de E2E del encargo. Las pruebas de
protocolo, de CLI y de configuración no necesitaron login ni cuota.