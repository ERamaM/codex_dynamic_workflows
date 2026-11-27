# M13: Panel v2, terminales/web y catálogo de workflows

**Estado:** implementado y verificado · **Rama:** `main` · **Requiere:** M10, M11, M12 · **Diseño:** [`01-diseno-v2.md`](01-diseno-v2.md) §3

**Objetivo:** convertir el panel TUI en una consola operativa completa (reintentar fallidos, logs, resultado final, traza completa, búsqueda, portapapeles, aprobaciones interactivas, streaming y caché de layout), ampliar el soporte de terminales + añadir un dashboard web local opcional (`codex-wf ui`), y llevar `code-review` y una biblioteca de workflows built-in a nivel de producción.

---

## Tarea 1: Panel TUI v2 — Controles operativos y nuevas vistas (`wf-tui`)

**Archivos:** modifica `crates/wf-tui/src/{app.rs,input.rs,model.rs,theme.rs}` y `crates/wf-tui/src/views/{mod.rs,progress.rs,agents.rs,detail.rs,runs.rs}`; crea `crates/wf-tui/src/views/{logs.rs,result.rs,approval.rs}`.

**Nuevas teclas y vistas:**

| Tecla | Acción |
|---|---|
| `r` | Reintentar agente **`Running`, `Failed` o `Stopped`** (en ejecución viva; opcionalmente abre selector rápido de modelo/esfuerzo con `R`) |
| `l` | Vista dedicada de **Logs y límites** completos con scroll (reemplaza la limitación de solo 2 líneas en `Progress`) |
| `o` | Vista de **Resultado final** (`result.json` formateado con scroll y plegado) |
| `t` | En `Detail`, cargar y navegar la **traza completa** desde `agents/<id>.jsonl` bajo demanda (paginada/acotada en memoria) |
| `/` | **Búsqueda incremental** (en `Detail`, `Logs`, `Result` y lista de agentes) con `n` / `N` para siguiente/anterior |
| `c` | **Copiar al portapapeles** (prompt, resultado o comando manual) usando API nativa segura o secuencia OSC 52 como fallback |
| `a` / `d` | Responder a **aprobaciones interactivas pendientes** (`ApprovalRequested` de M12): `a` aprobar una vez, `A` aprobar para el agente, `d` denegar |
| `j` `k` / `PgUp` `PgDn` / `g` `G` | Navegación uniforme en **todas** las listas y vistas de scroll |

**Comportamiento:**
- **Reintento de agentes en curso, fallidos o detenidos (semántica exacta sin romper QuickJS):**
  - En un agente **`Running`** (o en espera de backoff 429): `r` envía `ControlCommand::RestartAgent { id, model_override: None, effort_override: None }` y reinicia el intento en caliente; `R` abre un selector rápido de modelo/esfuerzo antes de enviar el reinicio.
  - En un agente **`Failed` o `Stopped`** (cuyo `await agent(...)` ya retornó en QuickJS): cuando la ejecución ya es terminal (o tras confirmación si sigue viva), `r` / `R` lanza una **reanudación selectiva** (`resume` con `--rerun <agentId>` y override opcional de modelo/esfuerzo) reutilizando todos los agentes completados del journal y volviendo a ejecutar únicamente ese agente y sus dependientes.
- **Acumulación de streaming (`ActivityDelta`) y modelo efectivo confirmado:**
  - `AgentModel::observe` agrega `AgentEvent::ActivityDelta` por `item_id` en la entrada activa (hasta el límite de 4 KiB por ítem con indicador `streaming…`) y muestra el **modelo/esfuerzo efectivo confirmado** (sin etiqueta `unconfirmed`) cuando `AgentEvent::Started` los aporta desde `AppServerBackend`.
- **Árbol de sub-workflows y métricas en vivo:**
  - Cabecera enriquecida: estado, duración total, tiempo transcurrido por agente en la fila, slots activos (`3/6`), tokens desglosados (`12k fresh · 84k cached · 4k out`), coste de progreso (`6/9`) y badge explícito cuando hay aprobaciones pendientes (`! 1 approval`).
  - Fases con desglose visual claro (`✓ 3  ● 2  ✗ 1` en vez de mezclar `Failed` dentro de `finished`).
  - Sub-workflows (`ChildStarted`/`ChildFinished` de M11) agrupados visualmente con colapsado (`Space`).
- **Rendimiento de renderizado:**
  - Cachear `wrapped(...)` en `Detail` por `(agent_id, revision, expanded, width)` para eliminar el recálculo 20×/s.
  - Cuando `expanded == true`, permitir recorrer todas las herramientas y hasta las 200 entradas de actividad cacheadas (no solo 10 y 20).
  - Eliminar la línea duplicada de `effort` en `Detail` cuando `spec.model` está definido.

**Tests:**
- `retry_key_works_on_failed_and_stopped_agents_and_supports_override`.
- `logs_and_result_views_scroll_and_search_without_clipping`.
- `approval_dialog_emits_respond_approval_command`.
- `detail_wrap_cache_avoids_recompute_on_unchanged_revision`.
- `header_displays_slots_elapsed_and_cached_vs_fresh_tokens`.
- Snapshots `insta` actualizados a 60 y 120 columnas para todas las vistas nuevas.

**Progreso:** implementada. El panel reintenta agentes activos por control local y reanuda desde un agente fallido o detenido. `R` ofrece cambio de modelo y esfuerzo. Si el workflow sigue activo, pide confirmación antes de detenerlo y reanudarlo. Las vistas de logs, resultado y traza usan navegación, búsqueda y copia. La traza de ambos backends se lee en páginas de 32 KiB. Las aprobaciones se vinculan a la solicitud visible y ofrecen una vista completa cuando el comando ocupa más líneas. El monitor muestra tiempos de los eventos nuevos, uso cacheado y no cacheado, progreso de agentes y el árbol de sub-workflows. El detalle reutiliza su layout hasta que cambian el agente, la revisión, el ancho o la expansión. Las pruebas visuales usan capturas de 60 y 120 columnas.

**Commit:** `feat(tui): add failed-agent retry, logs/result/trace views, search, approvals and wrap cache`

---

## Tarea 2: Soporte extendido de terminales y Dashboard Web local (`codex-wf ui`)

**Archivos:** modifica `crates/codex-wf/src/{terminal.rs,cli.rs,commands/mod.rs}`; crea `crates/codex-wf/src/commands/ui.rs` (y assets HTML/CSS/JS embebidos mínimos en `assets/ui/index.html`, sin dependencias CDN ni Node).

**Comportamiento:**
- **Más terminales nativos en `terminal.rs`:**
  - Añadir detección y `split-pane` nativo (sin shell) para:
    - **WezTerm** (`WEZTERM_PANE` → `wezterm cli split-pane --right --percent <pct> -- ...`)
    - **Kitty** (`KITTY_WINDOW_ID` + `KITTY_LISTEN_ON` → `kitten @ launch --location=vsplit --keep-focus ...`)
    - **Zellij** (`ZELLIJ` → `zellij action new-pane --direction right -- ...`)
    - **Ghostty** y **VS Code / Cursor integrated terminal** (`TERM_PROGRAM=vscode` / `VSCODE_PID`): sin API de split externa fiable, proponer automáticamente `codex-wf ui` si `panel.preferred == "web"` o devolver el comando manual limpio `codex-wf watch <runId>` con diagnóstico claro.
  - Respetar `panel.preferred` y `panel.split_size` de `config.toml` (M10).
- **Dashboard Web local opcional (`codex-wf ui [runId] [--port 0]`):**
  - Servidor HTTP/1.1 + SSE (Server-Sent Events) implementado directamente sobre `tokio::net::TcpListener` (cero crates web pesados adicionales, respetando `deny.toml` y el tamaño del binario estático), ligado **exclusivamente a `127.0.0.1`** con token aleatorio en la URL (`http://127.0.0.1:<port>/?token=<random>`) y una sola página HTML/CSS/JS autocontenida embebida en el binario (sin CDN ni Node).
  - Ideal para entornos sin split de terminal (app de escritorio de Codex, terminal integrada de VS Code/Cursor, pantallas grandes).
  - Envía `RegisterInteractive` al runner mientras haya una pestaña SSE abierta para poder resolver aprobaciones interactivas (M12) también desde el navegador.
  - Las acciones de control (`pause`, `continue`, `stop`, `restart`, `approval`) exigen `POST` con cabecera `X-Codex-Wf-Token` validada en tiempo constante y `Origin` coincidente con `http://127.0.0.1:<port>` (protección CSRF/DNS rebinding).

**Tests:**
- `plan_panel_supports_wezterm_kitty_zellij_and_respects_config_preference`.
- `web_ui_binds_loopback_only_and_rejects_missing_or_wrong_token`.
- `web_ui_streams_run_events_over_sse_and_proxies_control_commands`.

**Progreso:** implementada. WezTerm, Kitty y Zellij reciben argumentos directos. WezTerm y Kitty respetan el tamaño configurado, y Zellij calcula el reparto de su panel en mosaico. Con `preferred = "web"`, el comando manual abre el servidor de loopback y muestra su URL autenticada. El dashboard consume el registro del run por SSE, renueva la sesión interactiva mientras la pestaña sigue conectada y envía los controles al runner. Ghostty y VS Code / Cursor muestran el comando manual cuando no hay un split disponible.

**Commit:** `feat(terminal,ui): add WezTerm/Kitty/Zellij splits and optional local web dashboard`

---

## Tarea 3: `code-review` v2 (alcance determinista, dedup inteligente y verificadores diversos)

**Archivos:** modifica `assets/workflows/code-review.js`, `skills/code-review/SKILL.md`, `crates/codex-wf/tests/code_review.rs`.

**Comportamiento:**
- **Fase `Scope` determinista (sin agente LLM):**
  - Usar `repo.gitStatus()`, `repo.gitDiff(target, { statOnly: true })` y `repo.gitLog()` (de M11) para calcular `{ empty, files, summary, diffStat }` en milisegundos, con 0 tokens, 0 fallos por política D8 y 100 % determinista.
  - Si `target` es un path o rango, validar contra Git directamente antes de lanzar revisores.
- **Deduplicación inteligente por proximidad:**
  - Normalizar ruta (`/` y sin `./`), agrupar hallazgos del mismo archivo dentro de una ventana de ±5 líneas (o mismo símbolo si se incluye) independientemente de la categoría exacta, fusionando descripciones y evitando multiplicar verificadores 3–5× por el mismo bug.
- **Verificadores diversos con trazabilidad completa:**
  - En niveles con `N >= 3` verificadores, variar la estrategia de falsación entre verificadores (p.ej. verificador 1: traza de flujo de datos; verificador 2: condiciones de borde/tests existentes; verificador 3: contraejemplo mínimo), evitando N clones correlacionados.
  - Incluir `verifications: [{ refuted, reason, agentId }]` en cada hallazgo final.
- **Uso de `agent.try()` y `meta.argsSchema`:**
  - Declarar `meta.argsSchema` formal para `{ target?, level?, focus?, exclude? }`.
  - Registrar motivos concretos de fallo (`timeout`, `budget`, `sandbox`, `schema`) en `coverage.failures`.

**Tests:**
- `code_review_v2_computes_scope_deterministically_with_zero_scope_agents`.
- `code_review_v2_merges_adjacent_line_findings_before_verification`.
- `code_review_v2_assigns_distinct_verification_strategies_and_keeps_reasons`.
- `code_review_v2_validates_args_via_meta_args_schema`.

**Progreso:** implementada. Git valida rutas, revisiones y rangos antes de que arranquen los revisores. El informe respeta las exclusiones por archivo o directorio. Las descripciones de un mismo símbolo o de líneas próximas se agrupan antes de verificar. Los votos conservan el motivo y el identificador del agente. Los fallos tipados y la falta de presupuesto quedan en `coverage.failures`.

**Commit:** `feat(workflows): upgrade built-in code-review to deterministic scope and smart dedup`

---

## Tarea 4: Biblioteca de workflows built-in

**Archivos:** crea `assets/workflows/{bug-hunt.js,refactor-worktrees.js,test-coverage.js,deep-research.js}`; modifica `crates/codex-wf/src/embedded.rs`, `crates/wf-store/src/workflows.rs`, `crates/codex-wf/tests/builtin_workflows.rs`, `docs/guia.md`.

**Workflows incluidos (todos con `meta.argsSchema`, cobertura explícita y `incomplete` ante cualquier fallo/límite):**

| Nombre | Sandbox | Propósito | Patrón clave |
|---|---|---|---|
| `bug-hunt` | `read-only` | Auditoría profunda de bugs en rutas/módulos concretos (`args: { paths, focus?, depth? }`) | Descubrimiento `repo.glob`, partición por subsistema en paralelo, crítico adversarial dependiente |
| `refactor-worktrees` | `workspace-write` | Refactor o migración en paralelo por lotes de archivos (`args: { goal, groups, verifyCommand? }`) | Agentes con `isolation: 'worktree'` + `worktree.diff()` + agente integrador que verifica conflictos |
| `test-coverage` | `workspace-write` | Identifica rutas sin tests y genera pruebas en worktrees aislados (`args: { paths, framework? }`) | Exploración read-only → generación en worktree → verificación adversarial |
| `deep-research` | `read-only` | Análisis arquitectónico/investigación de un repo grande (`args: { question, areas? }`) | Fan-out por área con `explore` + síntesis final con citas exactas `archivo:línea` |

**Tests:**
- `all_builtin_workflows_pass_parse_script_and_args_schema_validation`.
- `bug_hunt_and_deep_research_run_end_to_end_with_fake_backend_and_repo`.
- `refactor_worktrees_preserves_worktrees_and_reports_conflicts_explicitly`.
- `embedded_builtin_workflows_match_repo_files`.

**Progreso:** implementada. El catálogo resuelve los cinco workflows, conserva la precedencia de proyectos y perfiles y muestra el origen en la vista previa. Los cuatro workflows nuevos validan argumentos y registran el alcance, los fallos y los límites. Las escrituras se hacen en worktrees aislados. Las verificaciones de parches y de citas disponen de pruebas con repositorio y backend simulados.

**Commit:** `feat(workflows): add built-in bug-hunt, refactor-worktrees, test-coverage and deep-research`

---

## Aceptación de M13

- [x] Desde la TUI se puede reintentar un agente fallido, inspeccionar logs y resultado completo, buscar texto, copiar al portapapeles y responder aprobaciones interactivas.
- [x] `terminal.rs` planifica splits para WezTerm, Kitty y Zellij; `codex-wf ui` sirve el dashboard local autenticado por token en loopback.
- [x] `code-review` v2 determina alcance sin gastar agente LLM, deduplica hallazgos adyacentes y conserva las razones de los verificadores.
- [x] Los 5 workflows built-in (`code-review`, `bug-hunt`, `refactor-worktrees`, `test-coverage`, `deep-research`) pasan validación y tests con backend falso.
- [x] `cargo xtask ci` y `cargo xtask package` pasan en Windows y WSL.

La [verificación de M13](verificacion-final.md#m13--panel-v2-y-catálogo-de-workflows)
registra el commit, los logs, el alcance de las pruebas y el SHA-256 del ZIP.
