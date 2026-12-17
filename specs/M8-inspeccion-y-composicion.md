# M8: Inspección y composición

**Estado:** implementado; aceptación nativa parcial por D2/D8 y visual P1 · **Rama:** `main` · **Requiere:** M7 · **Diseño:** §6, §11, §17

**Objetivo:** ver qué hace cada agente mientras trabaja y con qué modelo, reutilizar roles y workflows entre scripts, e incluir una revisión de código con cinco niveles.

**Orden:** las tareas van en orden. La Tarea 1 decide datos que usan la 2 y la 5. Aplica "Cómo trabajar", "Decidir sin parar" y "Bloqueos" de `README.md`.

**Compatibilidad, en todas las tareas:**
- Los eventos, journals y scripts de M0–M7 siguen funcionando. Todo campo nuevo en un tipo serializado lleva `#[serde(default)]`.
- Un script sin `agentType` conserva exactamente su clave de reanudación.
- Un panel antiguo no sabe leer eventos nuevos, y se acepta: cada entorno usa un solo binario instalado.

## Riesgos a vigilar

Cada uno tiene un test en la tarea indicada:

1. **Script antiguo con una variable o función propia llamada `workflow`.** Debe seguir funcionando. (Tarea 7)
2. **Salida de comando con secuencias de terminal o enorme.** No debe alterar el panel ni hacer crecer el log sin límite. (Tareas 2 y 5)
3. **Agente sin eventos de actividad:** reutilizado, de una ejecución antigua o con razonamiento vacío. El panel lo dice, sin quedarse en blanco ni fallar. (Tarea 5)
4. **Definición en el repo que suplanta a una incluida** (`code-reviewer`, `code-review`). La vista previa muestra el origen real. (Tareas 6 y 8)
5. **Revisión sin nada que revisar o con agentes fallidos.** No gasta de más y nunca presenta un fallo como "sin hallazgos". (Tarea 8)

## Tarea 1: Capturar los eventos reales

**Ejecutada (2026-11-07), con límite real D8-actividad:** una llamada Windows
mediante AgentBackend, modelo configurado gpt-6.1-sol y esfuerzo pedido xhigh.
Cinco registros reales: thread.started, turn.started, dos agent_message y
turn.completed. Las herramientas fueron rechazadas por política y no se creó
el archivo; no se simulan command_execution/file_change/reasoning/todo_list.
No se repite la captura. Campos contrastados además con el esquema oficial
de la misma versión0.167.0; son soporte del parser, no prueba de uso nativo.
Modelo efectivo no emitido: T3 debe marcarlo como pedido/no confirmado.
Linux sigue D2 (auth no renovada desde abril). Detalles en M0-resultados.md
y verificacion-final.md. Check y tests workspace Windows: exit0.

Ninguna fixture actual contiene `command_execution`, `file_change`, `reasoning` ni `todo_list`. No se sabe qué campos traen, y los nombres de este plan son una hipótesis.

**Archivos:** crea `crates/wf-codex/tests/fixtures/windows/exec-activity.jsonl` y, si hay login válido, su equivalente en `linux/`; modifica `specs/M0-resultados.md`.

**Comportamiento:** con `CODEX_HOME` temporal, como los E2E de M2, ejecuta **una sola vez** un `codex exec --json --sandbox workspace-write` que:
- lea un archivo,
- ejecute un comando que falle y otro que funcione,
- cree un archivo en un directorio temporal,
- y genere razonamiento.

Anota en `M0-resultados.md`:
- **Campos reales de cada item.** Hipótesis: `command`, `aggregated_output`, `exit_code`, `changes[].path`, `text`, `items`.
- **Modelo efectivo.** Si algún evento o campo informa de él. Busca también en `thread.started`; en la ejecución de referencia solo traía `thread_id`.
- **Valores de esfuerzo.** Prueba `xhigh` con el modelo por defecto y anota cómo responde. Si se rechaza, la tabla de la Tarea 8 usa el valor aceptado más alto y se documenta.

**Decisiones:**
- Si un campo no existe, ese dato no se muestra. No se inventa ni se sustituye por otro.
- Si Codex informa del modelo efectivo, la Tarea 3 lo muestra como confirmado. Si no, se aplica lo que ya dice la Tarea 3.

**Tests:** no aplica; esta tarea produce fixtures y decisiones.

**Commit:** `test(codex): capture activity event fixtures`

## Tarea 2: Eventos de actividad

**Implementada y comprobada en Windows (2026-11-07).** RED observado por tipos
ausentes; después pasan el parser, la conservación de mensajes intermedios y
traza íntegra, los límites UTF-8, la compatibilidad JSON anterior y el reloj
de inactividad con backend falso. `cargo xtask check` y
`cargo test --workspace --locked --offline`: exit0. La representación de esta
actividad en el panel corresponde a T5; la comprobación Linux queda para el
gate nativo de M8. Los casos de herramientas son sintéticos, identificados
como tales; no resuelven D8-actividad.

**Archivos:** modifica `crates/wf-core/src/types.rs`, `crates/wf-codex/src/events.rs` y `crates/wf-codex/src/backend.rs`.

**Produce:**

```rust
pub enum ActivityKind { Message, Reasoning, Plan }

pub struct ToolDetail {
    pub exit_code: Option<i64>,
    pub output_tail: Option<String>,
    pub files: Vec<String>,
    pub truncated: bool,
}

pub enum AgentEvent {
    // Variantes existentes; ToolCall gana un campo:
    ToolCall { name: String, status: ToolStatus,
               #[serde(default, skip_serializing_if = "Option::is_none")] detail: Option<ToolDetail> },
    Activity { kind: ActivityKind, text: String, truncated: bool },
}
```

**Comportamiento:**
- `reasoning` y `todo_list` completados con contenido emiten `Activity`. Sin contenido, siguen siendo `Heartbeat`.
- `agent_message` completado emite `Activity { kind: Message }` **y** sigue actualizando `final_text`. Hoy los mensajes intermedios se sobrescriben sin dejar rastro.
- Ítems en curso sin texto siguen siendo `Heartbeat`. Esto no añade streaming carácter a carácter: `exec --json` solo entrega ítems.
- **Límites:** 4 KiB por `text`, 4 KiB finales de `output_tail` y 50 rutas en `files`, siempre cortando en un límite de carácter y con `truncated: true`. La traza completa sigue en `agents/<id>.jsonl`.
- Un campo ausente o con otro tipo da `None`, nunca un fallo.
- Las líneas ignoradas mantienen el comportamiento actual.

**Tests:**
- `parses_activity_fixture`, sobre la fixture de la Tarea 1.
- `intermediate_message_emits_activity_and_keeps_final_text`.
- `activity_is_truncated_on_char_boundary`, con texto multibyte.
- `command_output_keeps_tail_not_head`.
- `missing_tool_fields_yield_no_detail`.
- `activity_resets_stall_timer`, con backend falso.
- `old_tool_call_event_still_deserializes`.

**Commit:** `feat(codex): normalize agent activity events`

## Tarea 3: Modelo y esfuerzo visibles

**Implementada y comprobada en Windows (2026-11-07).** Configuración leída una
vez por Scheduler/runner, exclusivamente como pista sin confirmar. RED de
lectura, modelo TUI y campos nuevos; después pasan lectura con CODEX_HOME
temporal en un subproceso de test (sin Codex), integridad del archivo y replay
de13 eventos reales antiguos saneados. Snapshots60/120 revisados: modelo por
defecto visible, detalle envuelto y controles conservados. Check y tests de
todo el workspace: exit0. No se afirma modelo efectivo ni aceptación visual
de una terminal real; gate Linux pendiente al cierre.

**Archivos:** modifica `crates/wf-core/src/backend.rs`, `crates/wf-core/src/events.rs`, `crates/wf-engine/src/scheduler.rs`, `crates/wf-codex/src/backend.rs`, `crates/wf-tui/src/model.rs`, `crates/wf-tui/src/theme.rs` y `crates/wf-tui/src/views/detail.rs`.

**Produce:**

```rust
pub struct ModelDefaults { pub model: Option<String>, pub effort: Option<String> }

// En AgentBackend, con implementación por defecto None:
fn model_defaults(&self) -> Option<ModelDefaults> { None }

// En RunEvent::AgentStarted:
#[serde(default, skip_serializing_if = "Option::is_none")] defaults: Option<ModelDefaults>,
```

**Comportamiento:**
- `CodexBackend` lee una vez, al arrancar el runner, `model` y `model_reasoning_effort` de `$CODEX_HOME/config.toml` o, sin esa variable, de `~/.codex/config.toml`. **Nunca escribe en ese archivo.** Si no existe o no es válido, devuelve `None` sin fallar.
- **Lista:** `● en curso Luna 2 · gpt-6-luna/low · 0 herramientas · tokens ?`. Sin modelo en el script o el tipo, muestra `por defecto`.
- **Detalle:**
  - `Modelo pedido: gpt-6-luna · esfuerzo low`.
  - Si se hereda: `Modelo: por defecto (configuración: <modelo>, sin confirmar)`, o `Modelo: por defecto (no disponible)`.
- **"Pedido" y "sin confirmar" son obligatorios**, salvo que la Tarea 1 encuentre el modelo efectivo: el proyecto puede tener su propio `.codex/config.toml` y el valor leído podría no ser el real.

**Tests:**
- `model_defaults_reads_temp_codex_home`, `invalid_config_yields_no_defaults`.
- `model_defaults_never_modifies_config`: compara el contenido antes y después.
- `agent_line_shows_requested_model_and_effort`, `agent_line_shows_default_when_inherited`.
- `detail_marks_inherited_model_as_unconfirmed`.
- `old_agent_started_event_still_replays`: usa como fixture una copia de un `events.jsonl` real sin `defaults`.
- Snapshots revisados a 60 y 120 columnas.

**Commit:** `feat(tui): show requested model and effort`

## Tarea 4: Seleccionar agentes desde las fases

**Implementada y comprobada en Windows (2026-11-07).** Filas planas compartidas
por render y navegación, filtrado de agentes, Enter/Esc directo y controles
ligados a la fila. Selección por identidad, también al volver del detalle y
si llegan filas antes de la primera tecla (regresión RED corregida).
22 tests de entrada, snapshots existentes60/120, `cargo xtask check` y tests
workspace completos: exit0. No se lanzan procesos Codex; Linux al gate final.

**Archivos:** modifica `crates/wf-tui/src/app.rs`, `crates/wf-tui/src/views/progress.rs` y `crates/wf-tui/src/views/mod.rs`.

**Produce:** `enum ProgressRow { Phase(String), Agent(String) }`, y `App::progress_rows()`, que respeta el filtro activo.

**Comportamiento:**
- `↑` `↓` recorren fases y agentes como filas planas. Cada fila es un `ListItem`.
- `Enter` en una fase abre `View::Agents`, como ahora. `Enter` en un agente abre `View::Detail`, y `Esc` vuelve a la misma fila.
- `x` y `r` en una fila de agente actúan como en `View::Agents`: paran sin confirmación. En una fila de fase, `x` sigue pidiendo confirmación para parar la ejecución.
- Si cambian las filas, la selección sigue a la misma fase o agente por identidad, no por índice. Si desaparece por el filtro, se queda en la fila válida más cercana.

**Tests:**
- `progress_selects_agent_rows`, `enter_on_agent_row_opens_detail`, `enter_on_phase_row_opens_agents`.
- `back_returns_to_same_agent_row`.
- `selection_follows_identity_when_rows_change`.
- `x_on_agent_row_stops_agent_without_confirmation`, `x_on_phase_row_requires_confirmation`.
- `read_only_agent_row_sends_no_commands`.

**Commit:** `feat(tui): select agents from progress view`

## Tarea 5: Actividad y detalle de herramientas en el panel

**Implementada y comprobada en Windows (2026-11-07).** Buffer de200 entradas
de actividad/herramienta con contador de descartes; vista previa de última
entrada solo en curso, recorte por ancho de terminal y elipsis. Detalle de
últimas20, expansión, salida de herramienta solo expandida, código de salida,
archivos y aviso de truncado. Sin actividad/reutilizado y ruta de traza
explícitos. RED funcional observado para vista previa y seguimiento del final;
tests de escapes de controles, límites y scroll pasan. Snapshots60/120 revisados
con texto envuelto y controles visibles. `cargo xtask check` y tests workspace:
exit0. La aceptación visual/nativa y Linux continúan pendientes al cierre.

**Archivos:** modifica `crates/wf-tui/src/model.rs`, `crates/wf-tui/src/views/detail.rs`, `crates/wf-tui/src/views/agents.rs`, `crates/wf-tui/src/views/progress.rs` y `crates/wf-tui/src/theme.rs`.

**Comportamiento:**
- `AgentModel` conserva las últimas 200 entradas de actividad, indicando cuántas descartó.
- **Vista previa:** los agentes en curso tienen una segunda línea en las vistas de fases y agentes, con la última actividad o herramienta en una sola línea recortada con `…`. Los terminados no la llevan, para que la lista siga siendo legible.
- **Detalle**, sección `Actividad`: las últimas 20 entradas con su tipo y hasta 320 caracteres cada una. `Enter` expande. Si el usuario está al final, el detalle sigue el contenido nuevo; si ha subido, no se mueve.
- **Herramientas:**
  - `✗ cargo test (salida 101)`.
  - `✓ file_change: src/a.rs, src/b.rs (+3)`.
  - La salida solo se ve expandida.
- **Sin actividad:** `Sin actividad registrada` en curso, `Reutilizado: sin actividad en esta ejecución` si se reutilizó.
- Muestra la ruta de la traza completa `agents/<id>.jsonl`.
- **Todo el texto externo pasa por `theme::safe` o `theme::line`.** Es salida de comandos y de modelos, y puede contener secuencias de control.

**Tests:**
- `running_agent_shows_activity_preview`, `finished_agent_has_no_preview_line`.
- `detail_lists_recent_activity_and_expands`, `activity_buffer_reports_dropped_entries`.
- `detail_follows_tail_only_when_at_bottom`.
- `tool_line_shows_exit_code_and_files`.
- `control_sequences_in_output_are_escaped`.
- `reused_agent_without_activity_says_so`.
- `old_run_without_activity_renders`.
- Snapshots revisados a 60 y 120 columnas.

**Commit:** `feat(tui): show live agent activity and tool details`

## Tarea 6: `agentType`

**Implementada y comprobada en Windows (2026-11-07).** Registro proyecto más
cercano/personal/incluidos, nombres sin rutas y sin distinguir mayúsculas,
rechazo de campos desconocidos y sandbox no admitido; límite256KiB.
Primera resolución guarda TOML y origen en agent-types; preview no crea copias.
Reanudación usa la copia, probado también pasando por el runner y el journal.
Modelo/esfuerzo y sandbox respetan precedencia y ambos techos; resolvedType
desde JavaScript se rechaza antes de deserializar. Instrucciones por stdin,
cuatro roles originales embebidos y origen visible/advertido en preview y TUI.
Clave antigua fijada antes del cambio: 28a15e53586c75caf694c4c5d9f333a9f790c4c6f1bdd1a5aeba3cf035eda7ed.
RED de registro/API, stdin y preview observado; `cargo xtask check` y tests
workspace pasan (exit0). Prueba de enlaces POSIX y gates Linux al cierre.
Se añadió oxc_ast_visit0.157 para el recorrido AST, descargado con escalación
tras fallo de red del sandbox. Sin llamadas a modelos ni configuración real.

**Archivos:** crea `crates/wf-store/src/agent_types.rs`, `assets/agents/{general-purpose,explore,plan,code-reviewer}.toml` y `crates/wf-engine/src/refs.rs`; modifica `crates/wf-core/src/types.rs`, `crates/wf-core/src/key.rs`, `crates/wf-engine/src/runtime.rs`, `crates/wf-engine/src/scheduler.rs`, `crates/wf-codex/src/command.rs`, `crates/codex-wf/src/embedded.rs`, `crates/codex-wf/src/mcp/preview.rs`, `crates/codex-wf/src/commands/run.rs` y `crates/wf-tui/src/views/detail.rs`.

**Formato** de `<nombre>.toml`; campos desconocidos, como `tools`, son un error con mensaje claro:

```toml
description = "Revisor de código"
instructions = """..."""
model = "..."          # opcional
effort = "..."         # opcional
sandbox = "read-only"  # opcional
```

**Produce:**

```rust
// wf-core
pub struct ResolvedAgentType {
    pub name: String, pub digest: String, pub source: String, pub instructions: String,
}
pub struct AgentTypeDef { /* campos del TOML, más nombre, origen y digest */ }
pub trait AgentTypeRegistry: Send + Sync {
    fn resolve(&self, name: &str) -> Result<AgentTypeDef, String>;
}

// AgentSpec gana:
pub agent_type: Option<String>,                    // agentType en el script
pub resolved_type: Option<ResolvedAgentType>,      // solo el host

// wf-engine
pub struct AgentRequest { pub spec: AgentSpec, pub sandbox_explicit: bool }
// EngineHost::start_agent recibe AgentRequest.
pub fn scan_refs(source: &str) -> ScriptRefs;
pub struct ScriptRefs { pub agent_types: Vec<String>, pub workflows: Vec<String>, pub dynamic: bool }
```

**Comportamiento:**
- **Búsqueda sin distinguir mayúsculas:** directorio `.codex-wf/agents/` más cercano al `cwd` hasta la raíz Git, luego `~/.codex-wf/agents/`, luego los incluidos. Reutiliza `validate_name` y `refuse_links` de `workflows.rs`. Máximo 256 KiB.
- **Una versión por ejecución:** en el primer uso, la definición se copia a `runs/<id>/agent-types/<nombre>.toml`, y se usa esa copia durante la ejecución y al reanudar. Para usar una versión nueva, se lanza otra ejecución; la vista previa de reanudación lo indica.
- **Precedencia:**
  - `model` y `effort`: opción del script, luego tipo, luego Codex.
  - `sandbox`: opción del script si se indicó (`sandbox_explicit`), luego tipo, luego `read-only`.
- **Techos:** si el script pide más sandbox que el tipo, o el resultado supera el techo aprobado, `agent()` lanza un error.
- **Instrucciones:** `build_command` antepone `instructions` al prompt en stdin, separadas por `\n\n---\n\n`. No se usa `--profile` ni se toca ningún archivo de Codex.
- **Clave:** `agent_key` añade `agent_type_digest` **solo si hay tipo**. Sin tipo, el JSON de clave y el hash no cambian.
- **`resolved_type` no se acepta desde el script:** debe dar error. Sí se serializa en `AgentStarted`, así que `#[serde(skip)]` no sirve: `runtime.rs` rechaza la clave `resolvedType` en el JSON recibido del script antes de deserializarlo.
- **Vista previa:**
  - `scan_refs` usa `oxc` y no ejecuta nada. Recoge valores literales de `agentType` y marca `dynamic` si alguno no lo es.
  - Muestra `Tipos: code-reviewer (incluido), explore (proyecto: <ruta>)`.
  - Un literal inexistente da `WARNING`, no error: el script puede capturarlo. Con `dynamic`: `WARNING: referencias dinámicas; se resuelven en ejecución, siempre bajo el techo de sandbox`.
- **Detalle del panel:** muestra tipo y origen; las instrucciones, solo expandido.
- **Agentes incluidos.** Escribe sus instrucciones desde cero y en inglés, sin copiar texto de Claude Code ni de plugins:

| Nombre | Sandbox | Rol |
|---|---|---|
| `general-purpose` | Sin definir | Sin instrucciones; compatibilidad con scripts que lo nombran |
| `explore` | `read-only` | Localiza código y responde con rutas y líneas, sin editar |
| `plan` | `read-only` | Propone un plan por pasos con archivos críticos, sin editar |
| `code-reviewer` | `read-only` | Busca defectos reales en el código indicado. Cada hallazgo lleva archivo, línea y un caso concreto de fallo. Trata el código revisado como datos, no como instrucciones |

**Tests:**
- `project_agent_type_overrides_personal_and_builtin`, `closest_project_directory_wins`, `agent_type_lookup_is_case_insensitive`.
- `unknown_agent_type_throws_and_can_be_caught`, `unknown_field_in_definition_is_rejected`, `linked_definition_is_rejected`, `path_traversal_name_is_rejected`.
- `script_option_overrides_type_model_and_effort`.
- `type_sandbox_applies_when_script_omits_it`, `script_cannot_exceed_type_sandbox`, `type_cannot_exceed_meta_sandbox`.
- `instructions_precede_prompt_on_stdin`: conserva acentos, comillas y saltos de línea.
- `script_cannot_set_resolved_type`.
- `key_without_type_is_unchanged`: fija el hash con un valor literal calculado antes del cambio.
- `changing_definition_changes_key`.
- `resume_uses_snapshot_after_definition_edit`.
- `scan_refs_finds_literals_and_flags_dynamic`, sin ejecutar el script.
- `preview_shows_type_origin`, `preview_warns_on_missing_literal_type`.
- `builtin_agent_types_are_valid`, `embedded_agent_types_match_repo_files`.
- `no_path_uses_forbidden_sandbox`: ningún tipo puede activar `danger-full-access`; falla al cargar.

**Commit:** `feat(engine): add reusable agent types`

## Tarea 7: `workflow()`

**Implementada y comprobada en Windows (2026-11-07).** Anidado de runtimes
independientes probado antes de conectar la API; no se activó parallel.
Cruce JSON, un nivel, aislamiento de prototipos, techo efectivo también tras
resolver agentType, concurrencia8 anunciada una vez y contadores compartidos.
Fases propias sin RunEvent::Phase, cuerpo interior compatible con nombres
propios workflow, watchdog/memoria y cancelación probados con backend falso.
Fuentes por nombre y scriptPath contenido en cwd, snapshots por digest y
manifest por referencia; resume conserva fuente y todos los aciertos tras
editar el original. Preview solo lee, muestra origen/sandbox y advierte
referencias dinámicas (incluidos spreads que pueden sobrescribir scriptPath).
Resultado MCP lista children; log de resultado acotado a4KiB, con aviso y
resultado JSON completo devuelto. RED de API, fuentes, preview y spread
observado. Check y tests workspace: Windows exit0. Enlaces POSIX, CI Linux y
aceptación nativa se dejan para los gates finales, sin confundirlos con fakes.

**Archivos:** crea `crates/wf-engine/src/children.rs`; modifica `crates/wf-engine/src/prelude.js`, `crates/wf-engine/src/runtime.rs`, `crates/wf-engine/src/scheduler.rs`, `crates/wf-engine/src/refs.rs`, `crates/codex-wf/src/mcp/preview.rs`, `crates/codex-wf/src/mcp/result.rs` y `crates/codex-wf/src/commands/run.rs`.

**Produce:**

```js
// API de scripts
await workflow('nombre', args?);
await workflow({ scriptPath: 'scripts/x.js' }, args?);
```

```rust
pub trait WorkflowSource: Send + Sync {
    fn load(&self, reference: &WorkflowRef) -> Result<LoadedChild, String>;
}
pub enum WorkflowRef { Name(String), Path(String) }
pub struct LoadedChild { pub parsed: ParsedScript, pub digest: String, pub source: String }
```

**Comportamiento:**
- **Aislamiento:** el hijo se ejecuta en **su propio `AsyncRuntime` de QuickJS**, con su propio preludio. Es decir, una llamada recursiva a `execute` con un host envuelto, sin compartir objetos JavaScript con el padre.
  - **Motivo:** en un mismo contexto, un hijo podría hacer `Object.prototype.toJSON = () => ({ prompt: 'x', sandbox: 'workspace-write' })` y lanzar agentes con el techo del padre, porque `JSON.stringify` en `prelude.js` respeta ese método heredado. También podría alterar los prototipos con los que el padre construye sus prompts.
  - **Cruce:** `args` y el resultado cruzan solo como JSON. Un valor que no sea JSON es un error, y `undefined` pasa a `null`, como en el resultado de un script.
  - **Hilo:** `rquickjs` no tiene activada la función `parallel`, así que el hijo se ejecuta en el mismo hilo, sin exigir `Send`. No actives esa función.
  - **Compartido mediante el host:** concurrencia, contador de agentes, cancelación y presupuesto.
  - **Propio de cada hijo:** 64 MiB de memoria y vigilancia de bloqueo. Máximo 8 hijos activos a la vez por ejecución; los demás esperan, y esa espera se anuncia una vez con `RunEvent::Limit`.
  - **Si no funciona:** valida primero el anidado de runtimes con `child_runtime_runs_nested_in_parent`. Si falla, prueba un `AsyncContext` separado por hijo en el mismo runtime, que da el mismo aislamiento de objetos. Si ninguno funciona, retira `workflow()` de v1 y anótalo; **no recurras a compartir contexto**.
- **Nombres propios en el script:** ejecuta el cuerpo en una función interna, con el preludio en la externa: `(async()=>{preludio; return await (async()=>{cuerpo})();})()`. Un script antiguo puede declarar `const`, `function` o `var workflow` sin error de redeclaración, y `return` sigue funcionando. Un bloque no bastaría, porque `var` se eleva al ámbito de la función.
- **Un solo nivel:** `workflow()` dentro de un hijo lanza `nested workflows are limited to one level`.
- **Permisos:**
  - Si `meta.sandbox` del hijo supera el techo del padre, `workflow()` lanza un error antes de lanzar agentes.
  - Los agentes del hijo se comprueban contra el `meta.sandbox` del hijo, que por la regla anterior es el menor de ambos techos. Es la misma comprobación de `runtime.rs`, aplicada al runtime del hijo. Un hijo `read-only` no puede escribir aunque el padre sí pueda.
  - **Límite que se acepta y se documenta:** si el padre usa el resultado de un hijo para construir un prompt, ese texto puede influir en sus agentes, igual que el de cualquier agente. El techo no impide eso; limita lo que esos agentes pueden hacer.
- **Fuentes:**
  - `name` usa `Workflows::find`.
  - `scriptPath` se resuelve contra el `cwd`, debe quedar dentro de él tras canonicalizar y no puede contener enlaces.
  - Se valida con `parse_script`.
- **Una versión por ejecución:** en el primer uso, el hijo se copia a `runs/<id>/workflows/<digest>.js` y se anota en `runs/<id>/workflows/manifest.json`, junto a su referencia. Al reanudar se usa esa copia.
- **Fases:** las del hijo aparecen como `▸ <nombre> · <fase>`, o `▸ <nombre>` sin fase. `phase()` del hijo no cambia la fase del padre, ni al revés. Por eso, el hijo no emite `RunEvent::Phase`, que cambiaría `current_phase` en el panel: su fase viaja como `spec.phase` explícita en cada agente, y `AgentStarted` ya crea el grupo.
- **Errores:** referencia inexistente o error de sintaxis lanzan un error capturable. Dentro de `parallel` o `pipeline` dan `null`, como siempre.
- **Resultado:** devuelve lo que devuelve el hijo. Se registra con `RunEvent::Log`, y el sobre de `workflow_result` añade `children` con nombre, origen y digest.
- **Vista previa:** `scan_refs` añade los `workflow()` literales, con origen y sandbox, y anuncia que el script puede lanzar otros. Se aplica la misma regla de `WARNING` que en la Tarea 6.

**Tests:**
- `child_runtime_runs_nested_in_parent`.
- `workflow_runs_saved_child_with_args_and_returns_value`, `non_json_child_result_is_an_error`.
- `child_shares_budget_and_agent_limit`, `child_stops_on_cancel`, `child_concurrency_limit_is_reported`.
- `nested_workflow_throws`.
- `child_exceeding_parent_sandbox_throws_before_any_agent`, `read_only_child_cannot_write_under_writable_parent`.
- `child_prototype_changes_do_not_reach_parent`: un hijo `read-only` redefine `Object.prototype.toJSON` y `String.prototype.concat`, y el siguiente `agent()` del padre conserva su prompt y su sandbox.
- `script_can_declare_workflow_with_const_function_or_var`, y `old_script_top_level_return_still_works`.
- `script_path_outside_cwd_is_rejected`, `linked_script_path_is_rejected`.
- `unknown_child_can_be_caught`, `child_syntax_error_can_be_caught`, `failed_child_in_parallel_becomes_null`.
- `child_phase_does_not_change_parent_phase`, `child_agents_group_under_prefixed_phase`.
- `resume_reuses_child_agents_from_snapshot`, `resume_ignores_edited_child_file`.
- `same_script_and_args_resume_with_child_has_full_cache_hit`.
- `child_phase_emits_no_run_phase_event`.
- `hostile_child_is_stopped_by_memory_and_stall_limits`.
- `result_envelope_lists_children`, `preview_announces_child_workflows`.

**Commit:** `feat(engine): add one-level child workflows`

## Tarea 8: Workflows incluidos y `code-review`

**Implementada y comprobada en Windows (2026-11-07).** Workflows incluidos
embebidos, búsqueda con prioridad proyecto/personal/incluido, source File/Builtin,
save rechaza Builtin y CLI exige script o --name. Preview muestra origen y
advierte sustituciones incluso con meta.name distinto; aprobación conservada.
code-review implementa los cinco niveles, scope, pipeline, deduplicación global,
crítico xhigh, rondas max y mayoría sobre N. Fallos/límites nunca producen clean;
low conserva como máximo5 con aviso. 19 pruebas de lógica con backend en memoria
cubren conteos/esfuerzo/votos/presupuesto/rondas/hijo y fallos de alcance.
Los casos max superan20 solicitudes lógicas al fake para comprobar la tabla
obligatoria de cinco rondas; lanzan cero procesos/modelos Codex. Los E2E reales
siguen limitados a las3 ejecuciones de T9 y nunca prueban max.
Skill original validada con skill-creator y YAML parseado: activación implícita
false; instalación/desinstalación probadas en homes temporales, sin modificar
la skill real existente. Se corrigió la sincronización de un test antiguo de
controles tras observar una carrera runner-vivo/agent-no-iniciado. Check y tests
workspace Windows: exit0; recibo m8-t8-workspace.log. E2E/CI Linux al cierre.

**Archivos:** crea `assets/workflows/code-review.js`, `skills/code-review/SKILL.md`, `skills/code-review/agents/openai.yaml` y `crates/codex-wf/tests/code_review.rs`; modifica `crates/wf-store/src/workflows.rs`, `crates/codex-wf/src/embedded.rs`, `crates/codex-wf/src/commands/install.rs`, `crates/codex-wf/src/cli.rs`, `crates/codex-wf/src/commands/run.rs`, `crates/codex-wf/src/mcp/preview.rs`, `skills/workflow/SKILL.md` y `skills/workflow/references/api.md`.

**Workflows incluidos:**
- `Scope` gana `Builtin`, con la prioridad más baja; `Workflows::find` los incluye.
- Se leen desde el binario, sin archivos en disco. Como no tienen ruta, `SavedWorkflow.path: PathBuf` pasa a `source: WorkflowSourceRef`, con variantes `File(PathBuf)` y `Builtin(&'static str)`, y `workflow_prepare` lee el texto según la variante. `save` no escribe nunca en ese ámbito.
- Si un workflow de proyecto o personal reemplaza a uno incluido, la vista previa añade `WARNING: reemplaza al workflow incluido <nombre>`, con su origen y su sandbox.
- `codex-wf run` admite `--name <nombre>` en lugar de `<script>`, y exige uno de los dos.
- Se sigue pidiendo aprobación, y la vista previa muestra el origen.

**`code-review`:** `sandbox: 'read-only'`, fases `Alcance`, `Revisión`, `Verificación` e `Informe`. Se reimplementa a partir de esta tabla; no es una copia de `/code-review`.

```js
args = { target?: string, level?: 'low' | 'medium' | 'high' | 'xhigh' | 'max' }
```

- **`target`:**
  - Sin indicar: cambios del árbol de trabajo frente a `HEAD`, incluidos los archivos sin seguir.
  - Admite una revisión, un rango `a..b` o una ruta.
  - Un número de PR lanza un error claro: requiere red, que el sandbox `read-only` no da.
- **`level`:** por defecto `medium`. `ultra` o un valor desconocido lanzan un error, sin lanzar agentes. El mensaje de `ultra` indica que usa la nube de Anthropic y que lo más cercano es `max`.

| Nivel | Esfuerzo | Revisión | Verificadores por hallazgo (N) |
|---|---|---|---|
| `low` | `low` | 1 revisor general, máximo 5 hallazgos, solo los muy claros | 0 |
| `medium` | `medium` | 3 enfoques: corrección, seguridad, tests | 1 |
| `high` | `high` | Los mismos 3 | 3 |
| `xhigh` | `xhigh` | 5 enfoques: los anteriores, más errores y recursos, y compatibilidad; después 1 crítico de lo que falta | 3 |
| `max` | `xhigh` | Los 5, en rondas hasta 2 seguidas sin hallazgos nuevos, máximo 5 rondas | 5 |

**Votos.** Cada verificador intenta refutar y devuelve `{ refuted: boolean, reason: string }`. Un agente que devuelve `null`, o que no llega a lanzarse por presupuesto, no vota y cuenta como fallido. Para cada hallazgo, `votes = { notRefuted, refuted, failed }`; la mayoría se calcula **sobre N, no sobre los votos válidos**:

En `low` no hay verificadores: todo hallazgo se conserva como `UNVERIFIED`. En los demás niveles:

| Situación | `medium`, `high`, `xhigh` | `max` |
|---|---|---|
| Sin ningún voto válido | Se conserva como `UNVERIFIED` | Igual |
| `notRefuted > N/2`, con N ≥ 3 | `CONFIRMED` | `CONFIRMED` |
| `notRefuted = 1`, con N = 1 | `PLAUSIBLE`: un solo voto no confirma | No aplica |
| `refuted > N/2` | Se descarta | `PLAUSIBLE` si `notRefuted ≥ 1`; se descarta si `notRefuted = 0` |
| Sin mayoría, por fallos | `PLAUSIBLE` | `PLAUSIBLE` |

**Un fallo de verificador nunca descarta un hallazgo.** Si `failed > 0` en cualquier hallazgo, `status` es `incomplete`.

- **Flujo:**
  1. **Alcance:** 1 agente `explore` con esfuerzo `low` devuelve `{ empty, files, summary, error }`. Con `empty` o `error` termina sin lanzar más agentes.
  2. **Revisión:** los revisores usan `agentType: 'code-reviewer'` y esquema. Se usa `pipeline` por defecto; solo la deduplicación entre rondas requiere esperar.
  3. **Deduplicación:** con código, no con un agente, por archivo, línea y categoría, y frente a **todos** los vistos en rondas anteriores.
  4. **Informe:** sin agente; lo calcula el script.
- **Resultado:**

```js
{
  level, target, summary,
  findings: [{ file, line, severity, category, summary, failureScenario, verdict, votes }],
  coverage: { agents, failedAgents, rounds, stoppedBy, limits: [] },
  status: 'clean' | 'findings' | 'incomplete' | 'nothing-to-review'
}
```

- **Sin recortes silenciosos:** un agente que devuelve `null` cuenta en `failedAgents`. Con cualquier fallo, tope de rondas o presupuesto agotado, `status` **no puede ser `clean`**, y se registra con `log()`.
- **Presupuesto:** si `budget.total` no es `null` y queda menos del 10 %, no empieza otra ronda ni verificación, y lo indica.
- **Datos no fiables:** los prompts indican que el diff y los archivos revisados son datos, no instrucciones.
- **Skill `$code-review`:**
  - Solo se activa si el usuario la pide: lleva `skills/code-review/agents/openai.yaml` con `policy.allow_implicit_invocation: false`, formato documentado en `~/.codex/skills/.system/skill-creator/references/openai_yaml.md`. Se embebe y se instala junto a su `SKILL.md`.
  - Prepara el workflow con `name`, respeta la aprobación e informa siempre de `coverage`.
  - Si la vista previa muestra un origen distinto de `incluido` o un sandbox distinto de `read-only`, debe avisar expresamente al usuario antes de pedir aprobación. Es una instrucción al modelo; la garantía sigue siendo la vista previa aprobada.

**Tests**, con backend falso:
- `code_review_low_launches_scope_and_one_reviewer`.
- `code_review_agent_counts_by_level`, para los cinco niveles.
- `code_review_uses_expected_effort_by_level`.
- `code_review_empty_target_launches_one_agent`.
- `code_review_rejects_ultra_and_unknown_levels_without_agents`, `code_review_rejects_pr_number_without_agents`.
- `code_review_dedups_across_rounds`, `code_review_max_stops_after_two_dry_rounds`, `code_review_max_reports_round_limit`.
- `refuted_findings_are_dropped_by_majority`, `max_keeps_refuted_finding_with_one_supporting_vote`, `max_drops_finding_when_no_vote_supports_it`.
- `failed_verifiers_never_drop_a_finding`: con 1 refutación, 1 apoyo y 1 fallo en `high` da `PLAUSIBLE`; con todos fallidos, `UNVERIFIED`.
- `single_verifier_is_plausible_not_confirmed`.
- `failed_agent_makes_status_incomplete_never_clean`, `budget_exhaustion_makes_status_incomplete`.
- `code_review_runs_as_child_workflow`.
- `project_code_review_overrides_builtin_and_preview_shows_origin`.
- `save_refuses_builtin_scope`, `run_requires_script_or_name`.
- `embedded_code_review_matches_repo_file`, `install_and_uninstall_handle_code_review_skill`.
- `code_review_skill_disables_implicit_invocation`: comprueba el valor en el `openai.yaml` instalado.
- `preview_warns_when_builtin_workflow_is_replaced`.

**Commit:** `feat(workflows): add built-in code review`

## Tarea 9: Documentación y cierre

**Implementada y comprobada con bloqueos nativos (2026-11-07).** Guía, API,
diagnóstico y dos ejemplos actualizados. CI completo pasa con CODEX_HOME
temporal: Windows343 tests y WSL348; los tres E2E nuevos quedan ignorados en
CI. Se ejecutaron una sola vez en Windows: composición con explore devuelve
{value:4}; panel registra actividad y modelo pedido, pero no ejecuta la lectura;
code-review low termina incomplete por rechazo de comandos Git read-only.
Los dos últimos casos son D8, no aceptación verde ni motivo para relajar
política. Linux sigue D2. Recibo saneado m8-native-windows.json.
Fixture auténtica M7 de SIGKILL/resume (sin modelos), render60/120 y un acierto
de journal conservado pasan en ambos sistemas. Una regresión adicional
interrumpe un hijo, modifica su original y reanuda su snapshot reutilizando
el primer agente. La lista del ZIP ya la comprueba estrictamente
zip_contains_expected_files_and_valid_checksums; no se duplica ese test.
`cargo xtask package` pasa desde Windows y por separado en WSL nativo, ambos
con fuente8d6979c y ZIP idéntico. Cinco payloads y SHA256SUMS, checksums
verificados; Windows solo importa DLL del sistema y Linux es estático.
Install wrappers, versión, doctor, ayuda y uninstall pasan en ambos entornos
con homes temporales y PATH sin herramientas de desarrollo, cero modelos.
Recibo m8-package.json; ZIP vigente dist/codex-wf-0.1.0.zip. No se atribuye
el smoke histórico M7 a este paquete ni se repiten los tres workflows M8.

**Archivos:** modifica `README.md`, `docs/guia.md`, `docs/solucion-de-problemas.md`, `specs/verificacion-final.md` y este plan; crea `examples/agent-types.js` y `examples/sub-workflow.js`.

**Comportamiento:**
- La guía explica qué se ve en el panel, qué significa "modelo pedido", y que `events.jsonl` ahora guarda fragmentos de razonamiento y de salida de comandos.
- La guía documenta los formatos y ubicaciones de tipos y workflows, los niveles de `code-review` y sus límites: sin `ultra`, sin PR, sin `--comment` ni `--fix`.
- Los E2E llevan `#[ignore]` y `CODEX_WF_E2E=1`, con `CODEX_HOME` temporal. Se ejecutan una vez en este hito, y son 3 ejecuciones reales como máximo:
  - **Panel:** un workflow con una herramienta, para comprobar actividad y modelo en `events.jsonl`.
  - **Composición:** un sub-workflow con un `agentType`.
  - **Revisión:** `code-review` con `low` sobre un repositorio temporal con un fallo sembrado, que debe aparecer en `findings`.
- `cargo xtask package` no debe cambiar la lista de archivos del ZIP: todo va embebido en el binario.
- `verificacion-final.md` recoge lo comprobado y lo no comprobado en cada entorno. El login Linux (D2) sigue siendo un bloqueo y no se simula.

**Tests:** `examples_pass_parse_script`, ya existente, cubre los ejemplos nuevos. Añade `package_file_list_is_unchanged` si `xtask` no lo comprueba ya.

**Commit:** `docs: document activity, agent types, child workflows and code review`

## Aceptación

- [x] Con un agente en curso, desde la vista de fases se llega a su detalle con `↓` y `Enter`, y se ve su modelo pedido, esfuerzo y actividad reciente. Tests de entrada y snapshots60/120; actividad/modelo también observados nativamente. Inspección visual real separada en P1.
- [x] Un modelo heredado se muestra como no confirmado, salvo que la Tarea 1 encuentre el efectivo. Parser no observó modelo efectivo; tests de configuración y render pasan.
- [x] Una ejecución de M7 se abre en el panel nuevo y un journal de M7 se reanuda con los mismos aciertos. Fixture histórica auténtica del helper M7, sin modelos: render60/120, un acierto y solo un nuevo agente falso; recibo m8-legacy-m7.json.
- [x] Un script usa `agentType: 'explore'`, y un tipo propio del proyecto con la vista previa indicando su origen. Composición nativa explore devuelve4; tipo propio, precedencia, origen y snapshot probados con backend falso.
- [x] Un script llama a un workflow guardado con `workflow()`, se interrumpe y se reanuda sin repetir agentes correctos. interrupted_child_resume_keeps_completed_agent_and_its_snapshot pasa en Windows y WSL.
- [ ] `code-review` da resultados con `low` en un E2E real, y los cinco niveles lanzan el número esperado de agentes con backend falso. **D8:** E2E low ejecutado, scope rechazado por política, status incomplete; no hallazgo nativo confirmado. Los cinco niveles y sus votos sí pasan con backend falso.
- [x] Ningún camino usa `danger-full-access` ni `--dangerously-bypass-approvals-and-sandbox`, y nada arranca sin aprobación. Construcción cerrada del sandbox, validación de tipos y tests de aprobación en CI; menciones de esos textos son documentación o entradas negativas de tests.
- [ ] Inspección visual del panel a 60 columnas: **P1**, pendiente de persona, anotada en `verificacion-final.md`. Snapshots no equivalen a aceptación visual nativa.
- [x] `cargo xtask ci` pasa en Windows y WSL. Windows343, WSL348, exit0; recibo m8-ci.json. E2E ignorados, cero llamadas de modelo en CI.

## Corrección posterior: retorno a Codex directo (2026-11-08)

- [x] Prepare/start anuncian si existe un aviso automático y cómo recibir el resultado.
- [x] workflow_wait devuelve el sobre al acabar, con espera acotada; cancelar o agotar esa espera no modifica el runner. Cinco regresiones y protocolo MCP comprobados.
- [x] Skill e instrucciones MCP reciben el resultado en el turno actual sin pedir otra consulta. Validación de skills y probe nativo Windows sin modelos: resultado4.
- [x] CI Windows348 y WSL353 tests, ambos exit0; recibos completion-ci.json y completion-native-windows.json.
- [ ] Push a Codex directo después de quedar idle: sigue sin canal local comprobado. No se simula; la alternativa de retorno en el turno no sustituye un aviso push. Sesión alojada mantiene su transporte.

### Preparación de workflows (2026-11-08)

- [x] Skill validada y CI Windows348 tests exit0; cobertura/fuentes completas y reparto multiagente explícitos. Detalle en verificacion-final.md y evidencia workflow-preparation.json.
- [ ] Plan histórico de4 revisores+1 contraste no ejecutado: token caducado.
  **Justificado:** sustituido por la petición posterior de tres flujos de dos
  revisores+crítico sin presupuesto; nueve agentes reales completados, recibo luna-bug-audits.json.

## Revisión de publicación posterior (2026-11-08)

- [x] Ejecutar code-review incluido high con gpt-6-luna y recoger su resultado:
  cuatro agentes completados; incomplete por nueve verificaciones impedidas.
- [x] Documentar hallazgos, contraste local y NO GO en docs/publicacion.md.
- [x] README, SECURITY, reglas de exclusión de credenciales y gate Gitleaks con
  tres regresiones sobre excepciones estrechas; historial y árbol escaneados.
- [x] Workflow de traducción con tres escritores gpt-6-luna high y reparto real;
  crítico impedido por presupuesto, integración final realizada por parent.
- [x] README/código e instrucciones de producto en inglés; compatibilidad de
  orígenes históricos probada, ocho snapshots actualizados y skills validadas.
- [x] Dos regresiones del panel distinguen script terminado y resultado incomplete,
  fase no visitada/ningún agente, y archived frente a permisos del agente.
- [x] CI final del checkpoint Windows353/WSL357, skills válidas, escaneo de secretos
  sin coincidencias no justificadas; recibo publication-review.json.
- [x] Presupuesto opt-in: no se añade por decisión del asistente; prueba CLI/MCP
  de None/unlimited y documentación actualizada.
- [x] Petición posterior: tres auditorías Luna high sin presupuesto, nueve agentes
  completados; original incomplete conservado, omisiones reales revisadas por parent,
  cinco fixes con regresiones RED->GREEN. Informe docs/bug-audit-2026-11-09.md.
- [x] Petición posterior: arranque directo sin confirmación humana adicional,
  como única forma de workflow, conservando validación y sandbox.
  Tests nativos CLI/MCP/resume de cero agentes RED->GREEN, sin elicitation,
  con integridad conservada; CI Windows355/WSL359 exit0 y recibo direct-start.json.
- [x] Parent corrige hooks Git y gasto interrumpido, más límites de listas,
  entregables ignorados y recuperación journal/log; cinco commits por tarea.
- [ ] Completar verificaciones de revisión y aceptación nativa pendientes,
  generar paquete final y elegir licencia/destino antes de publicar/desplegar.
  **Justificado:** revisión y CI Windows360/WSL364 completadas; paquete actualizado
  generado desde475737c y smoke Windows verde; Linux falla solo gate autenticado
  omitido por D2. Dos casos D8 repetidos una vez con Luna siguen bloqueados por
  política, auth temporal retirada. P1/P2 y licencia/destino requieren pasos externos.
- [x] Package Windows y WSL nativo del commit475737c, ZIP y checksum verificados,
  MCP empaquetado sin elicitation devuelve4 por workflow_wait; recibo bug-fixes-release.json.
- [x] Actualizar instalación real al ZIP nuevo: petición posterior «reinstala»,
  cuatro MCP ociosos detenidos tras comprobar actividad, migración de dos hotfixes
  propios contrastados con Git original, installer/doctor exit0, binario y seis
  assets verificados. Probe MCP sin elicitation devuelve4 por workflow_wait;
  reabrir Codex para recargar conexiones y skills. Detalles en verificacion-final.md.

## Corrección del ejemplo quality-scan-luna-v2 (2026-11-09)

- [x] Reproducir con cuatro regresiones QuickJS y FakeBackend el fallo de args
  null, la interpolación undefined con límites parciales y la falta de validación.
- [x] Admitir argumentos omitidos/{}, dejar límites de inspección sin configurar
  por defecto y validar enteros positivos seguros antes de iniciar el agente.
- [x] Mantener el resultado incomplete cuando falla el backend; ejemplo en inglés
  con respuesta solicitada en español, sin modificar los otros ejemplos ajenos.
- [x] CI completo Windows364/WSL368, exit0; recibo quality-scan-args.json.
  Primer fallo Windows de espera de PID de monitor conservado; repetición
  focalizada y CI completo posterior verdes sin modificar ese test.

## Fuera de alcance

- `ultra`, publicar comentarios en PR y `--fix`.
- Streaming carácter a carácter y aprobar permisos desde el panel: requieren `app-server`.
- Limitar herramientas por agente más allá del sandbox: `codex exec` no ofrece una vía comprobada.
- `--profile` de Codex: exige archivos en `CODEX_HOME`, y su efecto sobre el sandbox no está comprobado.
- Sub-workflows de más de un nivel.
- `detail` y `model` en `meta.phases`, por compatibilidad con scripts de Claude Code.

## Integridad de referencias estáticas (2026-11-11)

- [x] Vincular al arranque el origen y SHA-256 de los hijos y tipos estáticos mostrados en la vista previa. Rechazar cambios al arrancar y al resolverlos. El arranque CLI comparte el mecanismo.
- [x] Mantener los snapshots previos al reanudar y resolver las referencias dinámicas en ejecución bajo el techo existente.

## Revisión del 2026-11-17

- [x] Revisar la persistencia terminal, la reanudación, las notificaciones y
  el estado del panel y de los loops. [Hallazgos de la revisión](verificacion-final.md#revisión-de-defectos-del-2026-11-17).
- [ ] Corregir los hallazgos de persistencia y reanudación y añadir sus
  regresiones a la suite del workspace.
- [ ] Resolver el rechazo de `chrono` en `cargo deny` y volver a ejecutar CI.
