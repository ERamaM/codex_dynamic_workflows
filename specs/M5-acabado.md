# M5: Acabado

**Estado:** implementado; login Linux/aceptación visual pendientes justificados · **Rama:** `main` · **Requiere:** M4 · **Diseño:** §2, §6, §8, §11

M0 automatizado superado en Windows y WSL; las pruebas de sesión pendientes constan en `verificacion-final.md`. Se continúa por orden, sin dar por implementadas las tareas pendientes.

Base M0 Windows: Codex mínimo comprobado 0.166.0; exec y tokens disponibles, MCP desactivable con `enabled=false`, worktrees gestionados por el host. Aprobación, panel y aviso TUI siguen pendientes; detalles en `M0-resultados.md`.


**Objetivo:** reutilizar workflows entre sesiones y dejar el proyecto listo para el uso diario.

## Tarea 1: Workflows guardados

Implementada: precedencia personal/proyecto/directorio más cercano, nombres
portables, rechazo de links/reparse en ancestros y publicación atómica sin
sobrescribir. Decisión conservadora: ante un destino existente se exige nombre
nuevo; no se ofrece reemplazo implícito ni confirmación suministrada por modelo.
Panel s pide ámbito 1 proyecto/2 personal, también en runs archivados. MCP
workflow_save y workflow_prepare(name) conectados; conservar aprobación normal.
TDD: API ausente y saved workflows not available en rojo; pasa reutilización
con args tras recrear servicio, rechazo sin ejecución y protocolo save/name.

**Archivos:** crea `crates/wf-store/src/workflows.rs`; modifica `crates/codex-wf/src/mcp/tools.rs` y `crates/wf-tui/src/app.rs`.

**Produce:** `find_workflows(cwd: &Path) -> Vec<SavedWorkflow>` y `save_workflow(run: &RunDir, scope: Scope, cwd: &Path) -> Result<PathBuf, StoreError>`.

**Comportamiento:**
- Busca en `<repo>/.codex-wf/workflows/` y `~/.codex-wf/workflows/`; el de proyecto tiene prioridad.
- En monorepos, gana el directorio más cercano al `cwd`.
- El nombre sale de `meta.name` validado: sin separadores de ruta ni `..`.
- No sigue enlaces simbólicos al escribir y no sobrescribe sin confirmación.
- Conecta `s` en el panel, `workflow_save` y `name` en `workflow_prepare`.
- Con `name`, se sigue pidiendo aprobación.

**Tests:**
- `project_workflow_overrides_personal`.
- `closest_project_directory_wins`.
- `save_rejects_path_traversal_in_name`.
- `save_refuses_symlink_target`.
- `saved_workflow_runs_with_args`.

**Commit:** `feat(workflows): save and reuse workflows`

## Tarea 2: `budget` de extremo a extremo

Implementada: configuración MCP/CLI llega a budget.total (baseline ya verde),
sobre añade presupuesto, gasto conocido, restante null si falta uso y agotamiento.
Nuevo test rojo del sobre y del caso último agente; verde tras registrar el cruce
del límite sin exigir otra llamada. No arrancan agentes nuevos al agotarse; los
ya activos pueden superar el tope, advertido en preview/sobre. Los tokens existen
en M0, por eso no se retira el presupuesto; el uso ausente no se inventa como cero.

**Archivos:** modifica `crates/codex-wf/src/mcp/tools.rs` y `crates/codex-wf/src/commands/run.rs`.

**Comportamiento:** el valor de `workflow_start` y `--budget` llega a `budget.total`. Si M0 demostró que no hay tokens, `total` es `null`, y la vista previa y el informe lo indican.

**Tests:**
- `budget_reaches_script`.
- `budget_exhaustion_appears_in_result_envelope`.
- `missing_token_data_is_reported`.

**Commit:** `feat(budget): enforce token budget end to end`

## Tarea 3: Limpieza de ejecuciones

Implementada: clean muestra candidatos de más de 30 días por defecto; --apply
es imprescindible para borrar y excluye --dry-run. Conserva estados activos,
leases ocupadas y todo worktree retenido (más conservador que solo dirty), links,
Git y datos ilegibles. Verifica destinos absolutos bajo runs antes de borrar.
Windows rechazó rename con lock abierto también escalado: se reclama .cleaning
bajo lease y RunLock lo rechaza antes/después de adquirir; después se libera el
handle, renombra y borra solo el destino verificado. Si queda una reclamación
tras un fallo, exige inspección manual y no la salta. Regresión roja/verde del
reclamo y tres tests cleanup pasan; check/workspace Windows verdes. Unix symlink
pendiente CI WSL al cerrar el hito. No se limpió estado real del usuario.

**Archivos:** crea `crates/codex-wf/src/commands/clean.rs`.

**Produce:** `codex-wf clean [--older-than <días>] [--dry-run]`.

**Comportamiento:** nunca toca ejecuciones activas ni worktrees con cambios. Es manual, y por defecto solo muestra lo que borraría.

**Tests:**
- `clean_skips_running_and_kept_worktrees`.
- `dry_run_deletes_nothing`.

**Commit:** `feat(cli): add run cleanup`

## Tarea 4: Documentación y CI

**Archivos:** modifica `README.md`; crea `docs/guia.md`, `docs/solucion-de-problemas.md` y un script de ejemplo en `examples/`.

- [x] Guía PowerShell/WSL: uso, permisos, costes, reanudación/desinstalación; instalación final M7.
- [x] Limitaciones reales M0 y diagnóstico de login, panel y procesos documentados.
- [x] Comandos desde cero Windows/WSL con homes nuevos sin auth; watch/guardar/q en PTY nativo ambos.
- [x] Todos los JS de examples pasan parse_script; test rojo con carpeta ausente, luego verde.
- [x] CI remoto no aplicable: no hay remoto autorizado; CI local en ambos sistemas al cerrar.

**Commit:** `docs: add user guide and examples`

## Aceptación

CI final sobre 08628f4: Windows 171 tests y WSL, fmt/clippy/tests/doc/deny verdes.
E2E guardado tras reiniciar MCP, args.answer42/budget50000 y un agente real Windows
pasa (15384 tokens). Guía desde cero sin auth, runtime/args/presupuesto/resume,
limpieza/uninstall y panel/guardar/q nativos pasan en ambos sistemas. Linux real
requiere login D2. En TUI Windows se detectó args serializado como cadena:
dos regresiones rojas/verdes añaden tipos JSON al esquema y Args (JSON) al preview;
repetición conserva array [4,5], formulario completo y resultado durable
{args:[4,5],budget:321,remaining:321}; respuesta final visible M5_SAVED_ARGS_OK.
Skill cargada por $workflow, permisos MCP Allow una vez y elicitation True;
TUI recién reiniciada, sin agentes en este caso. Frontend/daemon/panel propios
cerrados y auth temporal retirada. No se reintentó el E2E de agente ya verde.

- [x] Windows: guardado y reinicio MCP con agente real; $workflow tras reinicio TUI reutiliza args array. Linux motor/MCP/panel pasan; TUI con modelo bloqueada por login D2.
- [x] §1 recorrido: lanzar/reutilizar/reanudar comprobados según evidencia; informe automático pendiente integración M6 y split/foco visual pendiente humano; Linux real D2. No se declara §1 totalmente cumplido.
- [x] `cargo xtask ci` pasa en ambos entornos (08628f4, incluye corrección de args nativos).
