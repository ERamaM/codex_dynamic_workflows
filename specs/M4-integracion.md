# M4: Integración con Codex

**Estado:** implementado; pendientes humanos explícitos · **Rama:** `main` · **Requiere:** M3 · **Diseño:** §9, §10

M0 automatizado superado en Windows y WSL; las pruebas de sesión pendientes constan en `verificacion-final.md`. Se continúa por orden, sin dar por implementadas las tareas pendientes.

Base M0 Windows: Codex mínimo comprobado 0.166.0; exec y tokens disponibles, MCP desactivable con `enabled=false`, worktrees gestionados por el host. Aprobación, panel y aviso TUI siguen pendientes; detalles en `M0-resultados.md`.


**Objetivo:** que una sola petición en Codex lance el workflow, abra el panel y devuelva el informe, en PowerShell y WSL.

T1 implementada: servidor stdio rmcp, preparación sin ejecutar, tokens ligados a
script/configuración y vista previa, 15 min/un solo uso, aprobación por elicitation,
reanudación aprobada y controles sin nueva aprobación. Siete tests de servicio y
una prueba de protocolo con JSON-RPC/elicitation/continue pasan en Windows.
TDD: módulo/resultado ausentes y cambio del origen de resume en rojo; verdes tras
implementar. El aviso y el cierre integrado todavía están pendientes.
T2 implementada: apertura automática al arrancar y con workflow_open; tmux directo
sin shell, split WT nativo/WSL con foco de retorno y fallback manual visible.
Conhost abre ventana aparte sin requerir WT. Cinco tests de planificación y uno
de comillas pasan; probe nativo Rust confirma stdin/stdout de consola reales.
Guardado se conecta en M5. Cierre CI/E2E pendiente.
T3 implementada: skill y referencia embebidas, tres patrones JS parseados por el
motor y nombres de herramientas contrastados con el router real. Validador de
skill-creator, check y tests de workspace pasan.
T4 implementada: install/uninstall/doctor, backups y manifiesto de propiedad,
preservación de comentarios/servidores/ediciones del usuario, diagnóstico de
colisiones, versiones, entorno y skill antigua. Cinco tests Windows pasan;
test de ancestro symlink Unix queda para CI WSL. CLI nativo Windows comprobado
sin auth ni cuota: install dos veces, doctor, uninstall dos veces, todos exit 0.
Codex mcp add pierde comentarios: se usa en home temporal y se fusiona solo su
registro con toml_edit, conservando el archivo del usuario. T5 sigue pendiente.
T5 implementada con la alternativa M0: aviso durable/panel y consulta explícita
workflow_result; no entrega automática a un hilo cuya identidad no está probada.
Dos tests de notificación y E2E MCP Windows pasan (un agente real, 15.391 tokens).
La aprobación del E2E procede de un cliente de prueba de protocolo; aceptación
visual en la TUI Codex sigue pendiente. CI final M4 pendiente de repetir tras T5.

Aplica las decisiones de M0 sobre elicitation, `$workflow`, `codex queue` y sandbox. Donde difieran, manda `M0-resultados.md` y el diseño actualizado.

Actualización M0: elicitation mostró formulario real en Windows y devolvió cancel;
conservar esa vía y probar accept antes de dar aprobación por cerrada. SessionEnd
entrega el id correcto, pero las variables de id heredadas no identifican al llamante.
Un hijo MCP con fallback sin breakaway murió al cerrar Codex; los hijos abiertos
por WT sobrevivieron. El runner de producto debe medir y mostrar esa degradación.

## Tarea 1: Servidor MCP

**Archivos:** crea `crates/codex-wf/src/mcp/{mod,tools,preview,tokens}.rs`.

**Produce:** las herramientas de §9. Argumentos y resultados con tipos serializables y esquema, usando `rmcp` por stdio.

**Comportamiento:**
- `workflow_prepare` valida sin ejecutar, guarda el script y devuelve la vista previa y un token. Caduca a los 15 min, es de un solo uso y está ligado al `sha256` del script, los `args`, el `cwd` y el `budget`.
- `workflow_start` requiere aprobación según §9; devuelve `runId` de inmediato.
- `resume_from` se prepara y aprueba igual que un inicio. `workflow_continue` no requiere aprobación.
- `workflow_result` devuelve el sobre de §9. Por encima de 64 KiB, sustituye `result` por su ruta.

**Tests:**
- `prepare_reports_syntax_error_with_line_and_starts_nothing`.
- `prepare_rejects_danger_full_access`.
- `start_requires_valid_token`.
- `token_is_single_use_and_expires`.
- `token_is_invalid_if_script_args_cwd_or_budget_changed`.
- `declined_approval_starts_nothing`.
- `resume_requires_approval_continue_does_not`.
- `result_envelope_includes_limits_failures_and_worktrees`.
- `large_result_is_replaced_by_path`.

**Commit:** `feat(mcp): expose workflow tools with approval`

## Tarea 2: Apertura del panel

**Archivos:** crea `crates/codex-wf/src/terminal.rs`.

**Produce:**

```rust
pub enum PanelPlan { Tmux(CommandSpec), WindowsTerminal(CommandSpec), NewWindow(CommandSpec), Manual { command: String } }
pub fn plan_panel(env: &TerminalEnv, run_id: &str, cwd: &Path) -> PanelPlan;
```

**Comportamiento:** aplica la tabla de §10 con los comandos validados en M0. Sin shell intermedio. Un fallo al abrir devuelve `Manual`, y la ejecución continúa.

**Tests:**
- Uno por fila de §10.
- `cwd_with_spaces_and_accents_is_one_argument`.
- `distro_name_comes_from_environment`.
- `spawn_failure_falls_back_to_manual_without_failing_run`.

**Commit:** `feat(mcp): open the panel next to the session`

## Tarea 3: Skill `$workflow`

**Archivos:** crea `skills/workflow/SKILL.md` y `skills/workflow/references/api.md`, embebidos en el binario.

**Contenido:**
- Solo con petición explícita del usuario.
- Pasos: explorar si hace falta, escribir el script, `workflow_prepare`, `workflow_start`, explicar cómo seguirlo.
- La API de §6 y los patrones: verificación adversarial, bucle hasta agotar, crítico de completitud.
- Elegir `sandbox` mínimo; tamaño acorde con lo pedido.
- Redactar el informe desde el sobre, sin volcar datos y mencionando límites y fallos.
- Sin instrucciones que eludan la aprobación.

**Tests:**
- `skill_examples_parse_with_parse_script`: todo ejemplo JS de la skill pasa `parse_script`.
- `skill_mentions_only_existing_tools`.

**Commit:** `feat(skill): add workflow authoring skill`

## Tarea 4: `install`, `uninstall` y `doctor`

**Archivos:** crea `crates/codex-wf/src/commands/{install,uninstall,doctor}.rs`.

**Comportamiento de `install`**: actúa solo en el entorno actual, usa `codex mcp add` si cubre lo necesario y añade `env_vars`. Copia la skill y es idempotente. Hace copia de seguridad antes de editar `config.toml` y conserva el resto. **`uninstall`** revierte solo lo instalado.

**`doctor`** comprueba: versión mínima de Codex; en WSL, que `codex` no venga de `/mnt/`; `$CODEX_HOME`; MCP y skill registrados; terminal detectada; repo en OneDrive; si la política autoaprueba; y la skill antigua `codex-dynamic-workflows`, con un aviso pero sin tocarla.

**Tests**, con `CODEX_HOME` temporal:
- `install_is_idempotent`.
- `install_preserves_comments_and_other_servers`.
- `uninstall_removes_only_own_entries`.
- `doctor_warns_about_old_skill_without_touching_it`.
- `doctor_flags_codex_from_mnt_in_wsl`.

**Commit:** `feat(cli): add install, uninstall and doctor`

## Tarea 5: Aviso al terminar y fin a fin

**Archivos:** crea `crates/codex-wf/src/notify.rs`.

**Comportamiento:** aplica la decisión de M0. Un fallo de aviso nunca altera el estado de la ejecución.

**Tests:**
- `notification_failure_does_not_fail_run`.
- `notification_contains_run_id_and_status_only`.
- Fin a fin, al cerrar el hito y con un `CODEX_HOME` de pruebas: `e2e_mcp_prepare_start_result`.

**Commit:** `feat(mcp): notify the session when a run ends`

## Aceptación

Contrato posterior, 2026-11-09: la petición explícita autoriza el arranque directo,
sin elicitation ni segunda confirmación. Las comprobaciones históricas de
aprobación abajo describen el contrato anterior, retirado por el usuario.
Tests CLI/MCP/resume sin stdin/elicitation pasan; integridad/caller/sandbox se
conservan. Ver direct-start.json y specs/README.md.

Cierre 2026-11-07 sobre 04d5058: `cargo xtask ci` pasa completo en Windows
(154 tests) y WSL, con deny sin relajar política. CLI install/doctor/uninstall
también pasó en Linux con home temporal sin auth. TUI Windows 0.167.0 mostró
elicitation completa: True inició un runner auxiliar local y False no inició
nada. Durante el runner la sesión quedó disponible. El E2E MCP independiente
con un agente Codex real pasó. Se verificaron identidad en tools/call y queue
en TUI idle/busy/cerrada; M6 integrará el transporte con detección de cierre.
Mientras tanto, el informe se consulta por workflow_result y el sobre no promete
entrega automática. M0-resultados contiene el detalle y los límites de evidencia.

Se justifican como pendientes humanos: login Linux (refresh inválido D2),
inspección visual del split/foco WT y prueba de cierre del host con runner activo.
No impiden M5 según la excepción de specs/README; no se declaran comprobados.

Prueba manual en PowerShell y en WSL, con Windows Terminal:

- [x] `codex-wf install` y `codex-wf doctor` terminan sin errores (Windows/WSL, homes temporales).
- [x] Pedir un workflow muestra aprobación completa (Windows); Linux requiere login D2.
- [x] Apertura nativa comprobada; split/foco visual WT queda como paso humano documentado.
- [x] Se puede seguir usando Codex durante la ejecución (TUI Windows, agente auxiliar local de 60 s).
- [x] Sobre con límites/fallos consultable por workflow_result; entrega automática aplazada a M6 y explícita en el sobre.
- [x] Rechazar aprobación no lanza nada (protocolo y TUI real Windows).
- [x] `cargo xtask ci` pasa en ambos entornos.

## Propiedad de ejecuciones MCP (2026-11-11)

- [x] Restringir lectura, espera, listado, panel, control, guardado y reanudación al llamador. Las sesiones alojadas se vinculan a host e hilo. Las conexiones directas añaden su identidad de conexión y el hilo si el cliente lo aporta.
- [x] Guardar solo ejecuciones propias ya arrancadas y mantener el guardado sin sobrescritura. La CLI local mantiene el acceso a ejecuciones anteriores.
