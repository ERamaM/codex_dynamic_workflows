# M3: Panel

**Estado:** implementado; CI Windows/WSL verde, aceptación visual manual pendiente · **Rama:** `main` · **Requiere:** M2 · **Diseño:** §11

M0 automatizado superado en Windows y WSL; las pruebas de sesión pendientes constan en `verificacion-final.md`. Se continúa por orden, sin dar por implementadas las tareas pendientes.

Base M0 Windows: Codex mínimo comprobado 0.166.0; exec y tokens disponibles, MCP desactivable con `enabled=false`, worktrees gestionados por el host. Aprobación, panel y aviso TUI siguen pendientes; detalles en `M0-resultados.md`.


**Objetivo:** seguir y controlar una ejecución desde `codex-wf watch`.

T1 implementada: modelo puro y replay incremental, siete tests nuevos en Windows.
Rojo inicial por tipos ausentes; verde después de implementar. También se comprobó
en rojo y corrigió una fase fantasma cuando el agente declara su propia fase.
`cargo xtask check` y `cargo test --workspace --locked --offline` pasan.
T2 implementada: cuatro vistas, ocho snapshots revisados a 60/120 columnas y nueve
tests de render, incluyendo 20x5/resize, Unicode, monocromo, uso desconocido, ausencia
de runner y escape de controles de terminal. Regresiones rojas/verdes para la barra
de teclas cortada a 60 columnas y la fase con agentes activos.
T3 implementada: watch incremental, navegación, filtros, controles IPC y restauración
de terminal. 13 tests de teclado, 11 de render y 8 de watch pasan en Windows;
check, tests del workspace y CI completo pasan en Windows y WSL.
La confirmación queda ligada al runId original, incluso si cambia la selección.
El detalle expandido permite más de 65.535 filas y limita el scroll al contenido.
Ratatui 0.30.2 sustituye 0.29 para eliminar paste sin relajar cargo-deny.
M2 tiene CI Windows/WSL verde; sus E2E Linux requieren login (D2), excepción humana
documentada en `verificacion-final.md` para continuar sin saltar un gate técnico.

## Tarea 1: Modelo de estado

**Archivos:** crea `crates/wf-tui/src/{lib,model,reader}.rs`.

**Produce:**

```rust
pub struct RunModel { /* run, fases, agentes, avisos */ }
impl RunModel { pub fn apply(&mut self, event: &RunEvent); }
pub struct EventReader;
impl EventReader {
    pub fn open(path: &Path) -> Self;
    pub fn poll(&mut self) -> Result<Vec<RunEvent>, StoreError>;
}
```

`poll` devuelve vacío si el archivo no existe. Una línea incompleta se conserva y se procesa cuando llega el resto.

**Tests:**
- `reader_waits_when_file_is_missing`.
- `reader_keeps_partial_line_until_complete`.
- `reopen_rebuilds_same_model`: el modelo incremental es igual al reconstruido.
- `model_tracks_phase_counts_tokens_tools_and_retries`.
- `unknown_phase_gets_own_group`.

**Commit:** `feat(tui): build run model from event log`

## Tarea 2: Vistas

**Archivos:** crea `crates/wf-tui/src/views/{runs,progress,agents,detail}.rs` y `theme.rs`.

**Comportamiento:** las vistas de §11 con la barra de teclas. Si la anchura es inferior a 60 columnas, recorta el texto de forma legible y sin desbordar. Cada estado lleva símbolo además de color: `✓`, `●`, `✗`, `○`.

**Tests**, con `TestBackend` e `insta`:
- Snapshots de cada vista a 60 y 120 columnas.
- `does_not_panic_at_20x5_or_resize`.
- `state_is_visible_without_color`.
- `single_run_skips_run_list`.
- `long_prompt_and_unicode_do_not_break_layout`.

**Commit:** `feat(tui): render run, phase, agent and detail views`

## Tarea 3: Navegación y controles

**Archivos:** crea `crates/wf-tui/src/{app,input}.rs`; modifica `crates/codex-wf/src/commands/watch.rs`.

**Produce:** `App::handle_key(&mut self, key: KeyEvent) -> Option<ControlCommand>`, función pura respecto a la terminal, con las teclas de §11.

**Comportamiento:**
- `x` sobre una ejecución pide confirmación; sobre un agente, no.
- `q` cierra solo el panel.
- Sin runner vivo, el panel está en solo lectura y lo indica.
- `s` guarda el workflow con la función de M5; hasta entonces, indica que no está disponible.

**Tests:**
- `navigation_moves_between_levels`.
- `filter_cycles_statuses`.
- `p_toggles_pause_command`, `r_restarts_selected_agent`.
- `x_on_run_requires_confirmation`.
- `read_only_when_runner_dead_sends_no_commands`.

**Commit:** `feat(tui): add navigation and run controls`

## Aceptación

- [x] `cargo xtask ci` pasa en Windows y WSL sobre c1e455f.
- [ ] Prueba manual con una ejecución real en Windows Terminal, en PowerShell y WSL: pendiente de persona; PTY Windows con fixtures valida pausa/reapertura/parada y PTY Linux valida replay/salida. Gates Codex Windows M4–M6 ejecutados; Linux requiere login D2. Ver verificación final.
- [x] Cerrar el panel no afecta a la ejecución: prueba IPC con backend falso y PTY Windows con proceso auxiliar; reapertura conserva estado pausado.
- [ ] Inspección visual en split de 60 columnas pendiente de persona; ocho snapshots a 60/120, controles y resize automatizados pasan sin regeneración en ambos sistemas.

Justificación vigente de las dos casillas: P1 (inspección/foco de la terminal
real; la habilidad computer-use no permite automatizar terminales) y D2 (login
Linux). M4/M6 ya ejecutaron sus gates Windows; no siguen pendientes por falta de
implementación. Ver el cierre actual en verificacion-final.md.
