# codex-wf v2: Rediseño arquitectónico, endurecimiento y mejoras

| | |
|---|---|
| **Estado** | Especificación aprobada para planificación (pendiente de implementación) |
| **Fecha** | 2026-11-27 |
| **Base auditada** | `codex-wf` 0.1.0 (`main` en `4e8f7ff`, M0–M8 implementados) |
| **Relación con v1** | Evolución con cambios rompedores explícitos respecto a [`00-diseno.md`](00-diseno.md) |

## 1. Propósito

`codex-wf` v0.1.0 demostró la viabilidad de workflows JavaScript aislados en QuickJS con ejecución desacoplada, journal write-ahead, TUI y MCP sobre Windows y WSL. Sin embargo, tanto el uso real como una auditoría exhaustiva de los siete crates y herramientas auxiliares han puesto de manifiesto tres categorías de deuda y oportunidad:

1. **Defectos reales de seguridad, fiabilidad y portabilidad** descubiertos al auditar el código línea por línea (escapes del reloj determinista, bypass del watchdog de script, panic remoto por `stallMs`, persistencia no fail-closed, carreras TOCTOU en IPC/resume/watchers, corrupción de `EventReader` en crash-tail, bugs en Windows `\\?\` / `wt.exe ;` / `toml_edit`, etc.).
2. **Fricción heredada del flujo antiguo de v1**: protocolo MCP en dos viajes (`workflow_prepare` + `workflow_start` reenviando el preview literal), 18 tools donde 7 son inoperantes en Codex directo, polling de 100 ms con bucles de hasta 20× `workflow_wait`, y ausencia real de `~/.codex-wf/config.toml`.
3. **Techo funcional de `exec --json` y del runtime mínimo**: sin streaming incremental, sin reintentos de JSON Schema en el mismo hilo, sin aprobación interactiva de permisos (bloqueo D8), sin primitivas deterministas de repo para el script, sin contabilidad desglosada de tokens cacheados, y una TUI con controles limitados (imposibilidad de reintentar agentes fallidos o ver resultado/logs completos).

En v2 se autorizan **cambios rompedores** de API MCP, esquemas internos de eventos/journal (con versión explícita), CLI y estructura de crates cuando simplifiquen la arquitectura y eliminen deuda estructural.

## 2. Invariantes que se conservan de v1

Aunque v2 rompe compatibilidad donde conviene, mantiene intactas las garantías fundamentales de [`00-diseno.md`](00-diseno.md) y `AGENTS.md`:

- **Sin fork de Codex** y **sin** `--dangerously-bypass-approvals-and-sandbox` ni `danger-full-access` en ningún camino.
- **Arranque directo solicitado**: la petición explícita del usuario autoriza el workflow; no hay confirmación humana secundaria ni ejecución implícita en consultas ordinarias.
- **Presupuesto opt-in**: desactivado por defecto; solo se aplica si el usuario lo solicita explícitamente.
- **Calidad Rust**: `unsafe_code = "forbid"`, cero `unwrap`/`expect`/`panic!`/`todo!`/`dbg!` fuera de tests, `cargo xtask ci` en verde en Windows y WSL.
- **Pruebas del motor sin procesos ni red**: todo acceso a Codex pasa por `AgentBackend`.
- **Autocontenido**: binario estático por plataforma sin requerir Node, Python ni runtimes de C para el usuario final.
- **Sin recortes silenciosos**: todo límite aplicado aparece en eventos, panel y sobre de resultado.

## 3. Decisiones clave de v2

| Área | v1 (0.1.0) | v2 (rediseño) | Hito |
|---|---|---|---|
| **Corrección de base** | Defectos latentes en sandbox, IPC, store, TUI y watchers | Endurecimiento completo con tests de regresión RED→GREEN antes de añadir features | **M9** |
| **Lanzamiento MCP** | 2 pasos (`workflow_prepare` + `workflow_start` con token y preview literal) | `workflow_run` unificado (con `dry_run`, `max_concurrent`, `wait_seconds`) + progreso MCP `notifications/progress` | **M10** |
| **Superficie MCP** | 18 tools fijas (7 inútiles fuera de `codex-wf session`) | ~8 tools en Codex directo; tools de `wf-watch` expuestas solo cuando existe sesión alojada (o vía flag explícito) | **M10** |
| **Propiedad de runs MCP** | UUID de proceso efímero (se pierde al reiniciar MCP) | Vinculada a `threadId` cuando el cliente lo aporta; UUID de conexión solo como fallback sin `threadId` | **M10** |
| **Configuración** | `~/.codex-wf/config.toml` documentado pero no implementado | Carga real jerárquica (`~/.codex-wf/config.toml` < `.codex-wf/config.toml` < flags/args) | **M10** |
| **Primitivas del script** | Solo `agent`/`workflow`; hasta listar `git diff` exige un LLM | Namespace determinista `repo.*` (`glob`, `read`, `gitStatus`, `gitDiff`, `gitLog`) acotado a `cwd` y grabado en journal | **M11** |
| **Errores y flujo JS** | `agent`/`parallel`/`pipeline` colapsan todo error a `null` | `agent.try()`, `parallel.settled()`, `parallel(..., { concurrency })`, `race()`, `timeoutMs`, `ScriptAgentOptions` DTO | **M11** |
| **Tipos y entrada JS** | Solo JS plano, validación manual de `args` en cada script | Soporte TypeScript (type-stripping con `oxc`) y `meta.argsSchema` validado antes de arrancar | **M11** |
| **Rate-limits (429)** | 2 reintentos fijos de 1 s y 2 s | Backoff exponencial con jitter, reducción adaptativa de concurrencia (AIMD) y auto-pausa por cuota | **M11** |
| **Persistencia caliente** | `open/lock/stat/seek/write/close` en cada evento sobre hilo Tokio | Handle persistente en `RunSink` + writer asíncrono/`spawn_blocking` + separación estricta de errores fatales | **M11** |
| **Backend de agentes** | Solo `codex exec --json` (1 proceso por agente, sin streaming, sin multi-turno) | `AppServerBackend` compartido por run (streaming, modelo efectivo, multi-turno, schema-retry en mismo hilo, aprobaciones en TUI) + `ExecBackend` como fallback | **M12** |
| **Contabilidad de tokens** | Solo `input_tokens + output_tokens` brutos | Desglose `uncached_input`, `cached_input`, `cache_write`, `output`, `reasoning` + presupuesto configurable sobre tokens efectivos | **M12** |
| **Panel TUI y UI** | Sin reintento de fallidos, 2 líneas de log, sin resultado ni búsqueda, wrap en cada frame | Reintento de fallidos/detenidos (`r`), vistas Logs (`l`) y Resultado (`o`), traza completa, búsqueda (`/`), portapapeles (`c`), caché de layout, más terminales + `codex-wf ui` web local opcional | **M13** |
| **Workflows incluidos** | Solo `code-review` (con bugs en `max`, dedup y scope por LLM) | `code-review` v2 (scope determinista `repo.*`, dedup normalizada, `reasons` preservados, `alreadySeen` en `max`) + `bug-hunt`, `refactor-worktrees`, `test-coverage`, `deep-research` | **M13** |

## 4. Mapa de hitos v2 y orden de ejecución

M9 usa `weida-winpipe` en Windows para crear la named pipe con una DACL asociada al SID del token del proceso desde la primera instancia. La dependencia queda fijada en `0.1.0-alpha.17` y expone una API segura al workspace. `winsafe` obtiene el mismo SID para el directorio privado del socket de sesión. La alternativa `interprocess` se descartó porque introducía dependencias con licencia `0BSD` fuera de `deny.toml`. [API del wrapper](https://docs.rs/weida-winpipe/0.1.0-alpha.17)

Cada hito mantiene la disciplina TDD del proyecto (test que falla → implementación mínima → `cargo xtask ci` en Windows y WSL → commit por tarea).

| Orden | Plan | Enfoque | Dependencias |
|---|---|---|---|
| 9 | [M9: Endurecimiento y corrección de bugs](M9-endurecimiento-y-bugs.md) | Cerrar todos los bugs críticos, altos y medios verificados en la auditoría | M8 |
| 10 | [M10: MCP v2, configuración y DX](M10-mcp-config-y-dx.md) | `workflow_run`, `notifications/progress`, tools dinámicas, `config.toml`, skill concisa y limpieza de repo | M9 |
| 11 | [M11: Motor de scripts v2](M11-motor-v2.md) | `repo.*` determinista, errores tipados, TypeScript + `argsSchema`, AIMD 429, reanudación flexible, worktrees nombrados, `RunSink` rápido | M9, M10 |
| 12 | [M12: Backend `app-server` y tokens reales](M12-backend-app-server.md) | Split de `AgentBackend`, `AppServerBackend`, streaming, multi-turno, aprobaciones interactivas, tokens cacheados/razonamiento, `ProcessTree` unificado | M9, M11 |
| 13 | [M13: Panel v2, terminales/web y workflows](M13-panel-v2-y-workflows.md) | TUI v2 completa, aprobación desde TUI, WezTerm/Kitty/Ghostty/Zellij, `codex-wf ui`, `code-review` v2 y catálogo built-in | M10, M11, M12 |
| 14 | [M14: Remediación de auditoría v2](M14-remediacion-v2.md) | Cierre TDD de hallazgos críticos, altos y medios de la revisión adversarial de M9–M13 | M13 |

## 5. Resumen de hallazgos de la auditoría profunda (2026-11-27)

La auditoría completa de los 7 crates, `xtask`, `skills/`, `assets/` y CI verificó **52 hallazgos concretos** con archivo y línea exactos, todos trazados a tareas de M9–M13:

- **Críticos (7):**
  1. Escape de reloj determinista por `Reflect.construct` no capturado (`wf-engine/src/prelude.js:64-73`) → M9 T1.
  2. Bypass infinito del watchdog de script + spam en disco por errores capturables del host (`wf-engine/src/runtime.rs:131-148`) → M9 T1.
  3. Panic remoto del runner por `spec.stall_ms` sin cota (`wf-engine/src/scheduler.rs:376, 397`) → M9 T1.
  4. Fallos de persistencia durable del journal capturables desde JS, violando fail-closed (`wf-engine/src/scheduler.rs`, `runtime.rs`) → M9 T2.
  5. Bypass de verificación `SourceIdentity` por mayúsculas/minúsculas y rutas no normalizadas en hijos (`wf-engine/src/child_sources.rs:60-70`, `codex-wf/src/commands/run.rs:247`) → M9 T2.
  6. Snapshot de `agentType` en dos archivos que bloquea permanentemente el `resume` si se interrumpe (`wf-store/src/agent_types.rs:94-110`) → M9 T2.
  7. `clean --apply` interrumpido deja `runs/cleaning-<uuid>` que bloquea para siempre `install`, `uninstall` y `clean` (`codex-wf/src/commands/clean.rs:158-188`) → M9 T6.

- **Altos (25+):**
  - **Engine/Store:** bypass de JSON de retorno vía `JSON.stringify` mutado (`runtime.rs:163`), `Workflows::find` sigue symlinks antes de `refuse_links`, `Scheduler::attempt` descarta eventos `Tokens` y corta cleanup al cancelar/reintentar, retries/restart ignoran `budget`, fallos en `WorkspaceWrite` compartido no activan barrera de escritura, `scan_refs` ignora alias y spreads (`refs.rs:38-92`), `meta.rs` strict vs `runtime.rs` sloppy, falsos positivos de `FILE_ATTRIBUTE_REPARSE_POINT (0x400)` en Windows OneDrive/Dev Drive, NUL-byte crash tail bloquea `Journal`.
  - **Codex/Watch:** `BrokenPipe` de stdin aborta `try_join!` y oculta `turn.failed`/stderr, `ESRCH` en `ProcessGroupChild::kill` en Unix, zombis en `worktree.rs` + nested git repo rompe `snapshot()` + worktrees sin cambios nunca reutilizables + bloqueo de Tokio por Git síncrono, `resolve_codex` aborta en el primer hit de `PATH` y falta layout hoisted de npm, `session_rpc.rs` colisión de `id` con peticiones del servidor y tope fatal de 256 frames, `cron.rs` `1/2` dispara en domingo y `mon-sun` falla + salto de reloj mata el job, `session.rs` `is_alive()` con lock exclusivo da falsos positivos, `monitor.rs` starvation por `MissedTickBehavior::Burst`, UTF-8 truncado falso en límite 4096, avisos de parada descartados al llenar batch de 56 KiB.
  - **CLI/MCP/IPC:** cualquier error de `listener.accept()` mata el workflow completo, DACL TOCTOU y `pipe.disconnect()` en named pipe de Windows, `GetUserNameW` en `private_socket_dir`, límite `SUN_PATH` sin validar en `session.rs`, handlers MCP síncronos bloqueando Tokio `current_thread`, carrera de 1 s entre `workflow_start` y `workflow_wait` (`not-started`), leak de directorios `prepared` en cada `resume`, `install.rs` paniquea con `toml_edit` `IndexMut` y corrupción parcial en upgrade, `watcher::status` TOCTOU, `loops.rs` emite `Completed` al parar, rutas `\\?\` sin limpiar en Windows, inyección de `;` en `wt.exe` y foco `-w 0`, `process_env::prepare()` rompe `Stdio::inherit()` en `session`.
  - **TUI/Packaging/Workflows:** `EventReader` se corrompe o crashea tras crash-tail repair de `wf-store`, `\r\n` de Windows renderiza `\r` literal y Bidi sin escapar, caja de logs de `Progress` oculta `Error:` y duplica límites, `xtask package` escribe nombre incorrecto en `.sha256`, `xtask smoke` hardcodea `/bin/dirname`, 4 bugs en `code-review.js` (`xhigh` budget, `max` sin `alreadySeen`, dedup frágil, descarte de `reasons` y etiquetas idénticas).

## 6. Riesgos y mitigaciones de v2

| Riesgo | Mitigación |
|---|---|
| Protocolo `app-server` cambia entre versiones de Codex | Mantener `ExecBackend` como fallback comprobado y negociar capacidades/versión al iniciar `app-server` |
| `repo.*` rompe determinismo al reanudar si el repo cambió | Registrar cada resultado de `repo.*` en el journal como evento de entrada determinista, con opción explícita de invalidar |
| Aprobaciones interactivas desde TUI bloquean ejecuciones sin panel abierto | Política explícita: solo activar modo interactivo si hay cliente TUI conectado o timeout configurable con rechazo fail-closed |
| Expansión del scope de v2 retrasa valor entregable | Cada hito (M9 → M13) es independientemente desplegable y pasa `cargo xtask ci` completo |
| Espacio en disco en `C:` y builds dobles en Windows | M9/M10 corrigen el doble build de `xtask ci` en Windows y eliminan `spikes/m0/mcp` del workspace |
