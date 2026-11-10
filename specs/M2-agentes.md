# M2: Agentes reales

**Estado:** implementado; E2E Linux pendiente de login · **Rama:** `main` · **Requiere:** M1 · **Diseño:** §5, §7, §8

M0 automatizado superado en Windows y WSL; las pruebas de sesión pendientes constan en `verificacion-final.md`. Se continúa por orden, sin dar por implementadas las tareas pendientes.

Base M0 Windows: Codex mínimo comprobado 0.166.0; exec y tokens disponibles, MCP desactivable con `enabled=false`, worktrees gestionados por el host. Aprobación, panel y aviso TUI siguen pendientes; detalles en `M0-resultados.md`.


**Objetivo:** ejecutar workflows reales con `codex exec` desde `codex-wf run`, desacoplados y reanudables.

Progreso: T1 normalizador (47967af), T2 backend (1827c01), T3 worktrees (9cefe72)
verificados y comprometidos. T4 (e4dc047) implementada y verificada en Windows;
CI WSL pasó 88 tests y falló en licencias de interprocess. Sustitución por IPC nativo
ya compilada: check, 88 tests y CI completo Windows pasan, sin relajar licencias.
T5: ambos E2E reales pasan en Windows. Corrigieron dos fallos no detectados por
los helpers anteriores: transporte de MCP ausente y pipes heredados por el runner.
CI Windows posterior pasa con 91 tests; IPC sobre 7b38a09 también pasa CI WSL.
CI final pasa en ambos entornos (91 Windows, 92 Linux). E2E Linux ejecutados:
fallan por token no renovable y requieren login, D2 en `verificacion-final.md`.
Se continúa M3 conforme a la excepción para comprobaciones que requieren persona.
Normalizador distingue mensaje final de `turn.completed`; no trata texto intermedio como éxito.
No hubo 429 real en M0: el caso unitario está etiquetado como sintético, no como fixture capturada.

## Tarea 1: Normalizar eventos

**Archivos:** crea `crates/wf-codex/src/events.rs`.

**Produce:** `parse_event_line(line: &str) -> ParsedLine`, con `ParsedLine { Event(AgentEvent), Final(String), Failure { reason, retryable }, Ignored(IgnoreReason) }`.

**Tests**, con las fixtures de M0:
- `simple_fixture_gives_started_and_final`.
- `tool_fixture_gives_tool_call`.
- `failed_fixture_gives_failure`.
- `rate_limit_error_is_retryable`, con el error real anotado en M0.
- `unknown_event_is_ignored_not_fatal`, `non_json_line_is_ignored_not_fatal`.
- Si M0 demuestra que no hay tokens, `missing_tokens_gives_no_token_event`.

**Commit:** `feat(codex): normalize codex exec events`

## Tarea 2: Backend `codex exec`

**Archivos:** crea `crates/wf-codex/src/{backend,command,process}.rs`.

**Produce:**

```rust
pub struct CodexBackend { pub program: PathBuf, pub cwd: PathBuf, pub run_dir: PathBuf }
impl AgentBackend for CodexBackend { /* ... */ }
pub fn build_command(cfg: &CodexBackend, spec: &AgentSpec, schema_file: Option<&Path>) -> CommandSpec;
pub fn resolve_codex(env: &Env) -> Result<PathBuf, CodexError>;
```

**Comportamiento:**
- Prompt por stdin. Cada argumento va separado, sin pasar por un shell.
- Incluye siempre la desactivación del MCP de `codex-wf` confirmada en M0.
- En Windows, invoca el `.cmd` de npm sin que el prompt pase por `cmd.exe`, o resuelve el ejecutable real.
- Parada del árbol de procesos con Job Objects en Windows, sin `unsafe` propio (preferible un crate), y grupos de procesos en Linux.
- En WSL, rechaza un `codex` cuya ruta empiece por `/mnt/`.

**Tests:**
- `command_never_contains_bypass_flag_or_danger_full_access`.
- `command_disables_own_mcp`.
- `sandbox_and_model_flags_are_mapped`.
- `rejects_codex_from_mnt_in_wsl`.
- Con un **proceso falso** de test (`[[bin]]` de un crate de test), que reproduce una fixture y lee stdin:
  - `prompt_with_quotes_newlines_accents_and_large_size_arrives_intact`, con un prompt de 1 MiB.
  - `cwd_with_spaces_and_accents_works`.
  - `cancel_kills_process_tree`, incluido un hijo del falso.
  - `crash_without_final_event_is_failed_with_stderr_tail`.

**Commit:** `feat(codex): run agents with codex exec`

## Tarea 3: Worktree y fallos claros

**Archivos:** crea `crates/wf-codex/src/worktree.rs`.

**Comportamiento:** aplica la decisión de M0. Implementa la comprobación de reutilización de M1, Tarea 6. Elimina worktrees sin cambios y conserva los que tengan cambios.

**Tests**, con repos Git temporales:
- `worktree_outside_git_repo_fails_only_that_agent_with_clear_reason`.
- `unchanged_worktree_is_removed`, `changed_worktree_is_kept_and_reported`.
- `reuse_check_detects_modified_worktree`.

**Commit:** `feat(codex): manage agent worktrees`

## Tarea 4: Runner desacoplado

**Archivos:** crea en `crates/codex-wf/src/` los módulos `cli.rs`, `runner.rs`, `control.rs`, `commands/{run,status,list,stop,pause,resume}.rs`.

**Produce:**
- `codex-wf run <script> [--args <json>] [--cwd <ruta>] [--budget <n>] [--yes]`.
- `codex-wf runner <runId>`, oculto en la ayuda.
- `codex-wf status`, `list`, `stop`, `pause`, `continue`, `resume [--force]`.
- Protocolo de control de líneas JSON: `pause`, `continue`, `stop`, `stop_agent`, `restart_agent`, `status`. Named pipe en Windows y socket Unix en Linux, restringido al usuario actual.

**Comportamiento:**
- `run` valida el script, lo guarda en `runs/<runId>`, muestra la vista previa de §9 y pide confirmación si no hay `--yes`. Después lanza el runner desacoplado y devuelve `runId`.
- El runner toma el bloqueo y crea un archivo de estado con `pid`.
- `status` detecta un runner muerto y marca `interrupted`.
- `resume` conserva el `runId`, añade al journal y avisa si hay cambios sin confirmar y agentes con `workspace-write`. Una ejecución `completed` requiere `--force`.

**Tests**, con backend falso seleccionable solo en tests:
- `run_returns_run_id_while_runner_continues`.
- `second_runner_for_same_run_fails_clearly`.
- `dead_runner_is_reported_as_interrupted`.
- `pause_continue_and_stop_work_over_control_channel`.
- `resume_completed_requires_force`, `resume_warns_about_dirty_tree_for_write_agents`.

**Commit:** `feat(cli): add detached runner and control commands`

## Tarea 5: Fin a fin

**Archivos:** crea `crates/codex-wf/tests/e2e.rs` y `crates/codex-wf/tests/workflows/three-agents.js`.

Consume cuota: ejecútalo solo al cerrar el hito. El workflow tiene 3 agentes de solo lectura con esquema.

- [ ] `e2e_three_agents_with_schema` en PowerShell y WSL. **Justificado:** D2, Linux requiere login; evidencia Windows y fixtures nativos en el cierre final.
- [ ] `e2e_stop_and_resume_reuses_completed`: los agentes terminados no vuelven a gastar tokens. **Justificado:** D2, Linux requiere login; evidencia Windows y fixtures nativos en el cierre final.

Ambos verdes en Windows con Codex 0.167.0 y home temporal. WSL ejecutados con Codex
0.166.0: fallan por autenticación; casillas justificadas por D2, no marcadas como verdes.

**Commit:** `test(e2e): cover real codex workflow`

## Aceptación

- [x] Auditoría 2026-11-09: operaciones Git internas usan hooksPath privado vacío,
  sin modificar configuración Git; post-checkout inocuo RED->GREEN en repo temporal.
  Cinco tests worktree y checks/workspace Windows pasan; CI multiplataforma pendiente.

- [x] Auditoría 2026-11-09: conservar entregables ignorados por Git y detectar
  cambios en su contenido antes de reutilizar. Regresión RED->GREEN, cuatro tests
  worktree y checks/workspace Windows pasan; CI final multiplataforma pendiente.

- [x] `cargo xtask ci` pasa en Windows y WSL.
- [ ] Los fin a fin pasan en ambos entornos. **Justificado:** D2, Linux requiere login; evidencia Windows y fixtures nativos en el cierre final.
- [ ] Parar un workflow no deja procesos de `codex` vivos. **Justificado:** D2, Linux requiere login; evidencia Windows y fixtures nativos en el cierre final.

Pendientes de aceptación real Linux por D2. Windows: stop/resume y consulta posterior
de procesos propios pasan; Job Objects y grupos con descendiente se probaron con
helpers en ambos sistemas. No se deduce de ello un E2E Linux autenticado.

Las casillas abiertas quedan justificadas por D2 del cierre final. El probe
Linux M7 de SIGKILL/resume confirmó interrupted, reuso de agent-1 y stop; es un
fixture nativo sin Codex/modelos. Detectó un auxiliar superviviente al SIGKILL,
que se terminó tras verificar exe/cwd. Esta muerte forzada externa tiene el
límite v1 documentado en §8 y la guía; no equivale a la orden normal stop.

## Endurecimiento de worktrees (2026-11-11)

- [x] Vincular la inspección y la reutilización al gitdir registrado al crear el worktree. Si cambia el gitfile, se conserva el árbol y se rechaza la inspección. La regresión de Windows usa dos worktrees temporales y verifica el entregable.
- [x] Desactivar fsmonitor en las llamadas internas. La configuración confiada de Git sigue siendo parte de la frontera del host.
