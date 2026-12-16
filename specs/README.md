# Plan de implementación de codex-wf

**Objetivo:** dar a Codex workflows dirigidos por scripts, con muchos agentes en segundo plano, panel en terminal y reanudación, en PowerShell y WSL bash.

**Arquitectura:** un binario Rust ejecuta scripts JavaScript/TypeScript en QuickJS embebido y lanza agentes vía `AgentBackend` (`codex exec --json` en v1; `codex app-server` compartido con fallback a `exec` en v2/M12). El panel lee los archivos de la ejecución y envía órdenes por un canal local. Codex lo lanza mediante una skill y un servidor MCP.

**Tecnología:** Rust 1.99, tokio, rquickjs, oxc_parser, ratatui, crossterm, rmcp, sha2, jsonschema, clap.

**Diseño:** [`00-diseno.md`](00-diseno.md) (v1, M0–M8) y [`01-diseno-v2.md`](01-diseno-v2.md) (v2, M9–M14, con cambios rompedores explícitos). Lee el diseño correspondiente y el plan del hito antes de empezar.

## V3 · Integración sin fork

Leer [diseño, contratos y entrega](02-diseno-v3.md) antes de implementar. Los planes se ejecutan en el orden de la tabla. El estado inicial es pendiente de implementación. Las casillas de cada plan y sus evidencias determinan el avance.

| Hito | Resultado |
|---|---|
| [M14.5 · Viabilidad sin fork](M14.5-viabilidad.md) | Probar cliente, transporte e interfaz antes de seleccionar una integración. |
| [M15 · Integración en Codex](M15-integracion.md) | Operar desde la conversación y abrir vistas solo cuando se soliciten. |
| [M16 · Control y dirección de agentes](M16-control.md) | Cambiar el rumbo de un agente activo sin confundir turnos ni repetir trabajo. |
| [M17 · Equipos y tareas compartidas](M17-equipos.md) | Coordinar agentes mediante tareas reclamables y mensajes persistentes. |
| [M18 · Planificación adaptativa](M18-planificacion.md) | Convertir un objetivo explícito en un plan ejecutable, verificable y revisable. |
| [M19 · Checkpoints y reanudación selectiva](M19-recuperacion.md) | Restaurar cambios aislados y reutilizar resultados independientes con evidencia. |
| [M20 · Cuota, caché y selección de modelos](M20-eficiencia.md) | Recuperarse de límites y medir coste y calidad sin cambiar la autorización. |
| [M21 · Canales y automatización reactiva](M21-canales.md) | Entregar eventos de fuentes autorizadas con deduplicación y trazabilidad. |
| [M22 · Catálogo, distribución y plugins](M22-catalogo.md) | Descubrir, instalar y actualizar workflows reproducibles con procedencia verificable. |
| [M23 · Aceptación integral y distribución](M23-aceptacion.md) | Demostrar recuperación, seguridad y rendimiento en los clientes soportados. |

## Cómo trabajar

M0 a M14 están implementados (ver `verificacion-final.md`). El hito **M14** recoge la remediación de todos los hallazgos críticos, altos y medios de la revisión adversarial de v2. Para trabajo pendiente o posterior, sigue el orden y trabaja directamente en `main`, sin ramas y sin esperar revisión entre tareas. El usuario no estará presente durante la ejecución: no le preguntes nada ni esperes una respuesta.

No empieces un hito hasta cumplir la aceptación del anterior, salvo las comprobaciones que solo puede hacer una persona: esas se anotan en `specs/verificacion-final.md` y sigues.

| Orden | Plan | Resultado |
|---|---|---|
| 0 | [M0: Verificación](M0-verificacion.md) | Incógnitas resueltas y fixtures reales |
| 1 | [M1: Motor](M1-motor.md) | Scripts, planificador y journal con backend falso |
| 2 | [M2: Agentes](M2-agentes.md) | `codex-wf run` con agentes reales |
| 3 | [M3: Panel](M3-panel.md) | `codex-wf watch` con controles |
| 4 | [M4: Integración](M4-integracion.md) | MCP, skill, `install`, `doctor` y split |
| 5 | [M5: Acabado](M5-acabado.md) | Workflows guardados y `budget` completos |
| 6 | [M6: Monitor y loop](M6-monitor-loop.md) | `monitor_start`, `$loop`, recordatorios y cron |
| 7 | [M7: Empaquetado](M7-empaquetado.md) | Un zip autocontenido que se instala de una vez |
| 8 | [M8: Inspección y composición](M8-inspeccion-y-composicion.md) | Actividad y modelo en el panel, `agentType`, `workflow()` y `code-review` |
| 9 | [M9: Endurecimiento y bugs](M9-endurecimiento-y-bugs.md) | Corrección TDD de todos los bugs críticos, altos y medios de la auditoría |
| 10 | [M10: MCP v2, config y DX](M10-mcp-config-y-dx.md) | `workflow_run`, `notifications/progress`, tools dinámicas, `config.toml` y skills concisas |
| 11 | [M11: Motor v2](M11-motor-v2.md) | `repo.*` determinista, errores tipados, TS + `argsSchema`, AIMD 429, worktrees nombrados y `RunSink` rápido |
| 12 | [M12: Backend `app-server`](M12-backend-app-server.md) | `AppServerBackend`, streaming, multi-turno, aprobaciones TUI y tokens cacheados/razonamiento |
| 13 | [M13: Panel v2 y workflows](M13-panel-v2-y-workflows.md) | TUI operativa v2, más terminales, `codex-wf ui`, `code-review` v2 y catálogo built-in |
| 14 | [M14: Remediación v2](M14-remediacion-v2.md) | Corrección TDD de hallazgos de la revisión adversarial de M9–M13 |

Para cada tarea:
1. Escribe el test que se indica y comprueba que falla.
2. Implementa lo mínimo para que pase.
3. Ejecuta `cargo xtask check`; al terminar la tarea, también `cargo test --workspace --locked`.
4. Haz un commit con el mensaje indicado.

Al terminar cada hito, ejecuta `cargo xtask ci`, marca las casillas del plan y actualiza su estado.

Mantén siempre al día `specs/verificacion-final.md`, y haz commit de él tras cada hito, para que sea útil aunque la ejecución se corte. Debe recoger:
- Qué se implementó y qué se comprobó, en cada entorno, con el comando usado.
- Qué no se pudo comprobar y por qué.
- Los pasos manuales pendientes para el usuario.
- Cada decisión tomada sin consultar y cada criterio de éxito de §1 que no se cumpla.

## Decidir sin parar

Si una verificación real contradice el diseño, aplica la decisión indicada en su plan. Si no la hay, elige la opción más conservadora que respete las restricciones globales, actualiza `01-diseno-v2.md` (o `00-diseno.md` para v1) en el mismo commit, anótalo en `verificacion-final.md` y sigue.

En M9–M13 están expresamente autorizados los cambios rompedores documentados en [`01-diseno-v2.md`](01-diseno-v2.md) (unificación MCP `workflow_run`/`workflow_control`, refactor de `AgentBackend`, eventos v2, etc.), siempre conservando todas las restricciones globales de seguridad y calidad.

Una funcionalidad inviable se retira y se anota. Nunca se simula ni se da por hecha.

## Bloqueos

Un bloqueo es algo que no puedes resolver sin el usuario:
- Faltan requisitos que necesitan `sudo` o iniciar sesión.
- `exec --json` no permite saber si un agente sigue vivo o cómo terminó (§4).
- Una dependencia imprescindible exige una licencia fuera de `deny.toml` y no tiene alternativa.
- Solo se puede seguir relajando un lint, un límite de seguridad o un antiobjetivo.
- Hay que publicar, añadir un remoto o hacer push.

Ante un bloqueo: no sigas esa línea ni uses un atajo, anótalo en `verificacion-final.md` y **continúa con todo lo que no dependa de él**. Termina solo cuando no quede nada que hacer sin el usuario.

No reintentes en bucle una acción denegada: prueba una alternativa permitida o anótala como bloqueo. No hagas pruebas de más de 20 agentes.

**Espacio en disco:** `C:` tiene poco margen y aloja `D:` y el disco de WSL. Antes de cada hito, comprueba el espacio libre. Por debajo de 10 GB en `C:`, ejecuta `cargo clean`. Por debajo de 5 GB, no compiles más y anótalo como bloqueo.

## Restricciones globales

- Rust 1.99.0, edición 2024, `publish = false`. Todo crate usa `[lints] workspace = true`.
- `unsafe_code = "forbid"`. `unwrap`, `expect`, `panic!`, `todo!`, `unimplemented!` y `dbg!` solo en tests.
- Debe funcionar en Windows y en Linux (WSL). Cada entorno usa su propio binario, configuración y estado.
- Único cruce permitido entre entornos: `wt.exe` desde WSL para abrir el panel.
- Prohibidos `--dangerously-bypass-approvals-and-sandbox` y `danger-full-access`.
- Una petición explícita del usuario autoriza el workflow; arranca directamente, sin una segunda confirmación humana. Se conserva la validación de entradas, caller y sandbox (petición del 2026-11-09).
- Presupuestos de tokens desactivados por defecto; solo se activan si el usuario pide un límite explícito.
- Estado en `~/.codex-wf/`. Workflows de proyecto en `<repo>/.codex-wf/workflows/`.
- Concurrencia por defecto `max(1, min(6, CPUs - 2))`, hasta 16. Máximo de 1000 agentes por ejecución y 4096 elementos en `parallel` o `pipeline`.
- Los scripts tienen 64 MiB de memoria (y techo compartido en hijos en M11), sin `import`, temporizadores, acceso directo a archivos, red ni procesos; en M11 el host expone únicamente el namespace determinista read-only `repo.*` acotado a `cwd` y grabado en journal. `Date.now()`, `Math.random()` y `new Date()` sin argumentos lanzan un error.
- Los tests normales no lanzan Codex ni usan la red. Los fin a fin llevan `#[ignore]`, requieren `CODEX_WF_E2E=1` y se ejecutan solo al cerrar los hitos que lo indiquen (en v2: únicamente al cerrar M12/M13 si hay login válido, máximo 3 workflows cortos; si falla auth/política se anota como bloqueo sin repetir en bucle).
- **Autocontenido:** para usar `codex-wf` no hacen falta Node, Rust, un compilador, Python ni runtimes de C. Solo hace falta Codex; Git, Windows Terminal, tmux, WezTerm, Kitty y Zellij son opcionales.
- Los límites aplicados nunca son silenciosos: aparecen en el log y en el resultado.
- En M10 se retira `spikes/m0/mcp` de `[workspace] members` y en M12 se divide `AgentBackend` (motor) de `HostAdminBackend` (CLI/sesión/monitor).

## Estructura de crates

| Crate | Responsabilidad | Depende de |
|---|---|---|
| `wf-core` | Tipos compartidos, `AgentBackend`, eventos, límites | - |
| `wf-store` | Directorios de ejecución, journal, eventos, bloqueo | `wf-core` |
| `wf-engine` | QuickJS, API de scripts, planificador, reutilización | `wf-core`, `wf-store` |
| `wf-codex` | Backend `codex exec` y normalización de eventos | `wf-core` |
| `wf-tui` | Modelo y vistas del panel | `wf-core`, `wf-store` |
| `wf-watch` | Monitores, planificador de loops y entrega a la sesión | `wf-core`, `wf-store` |
| `codex-wf` | Binario: CLI, runner, MCP, control, instalación | Todos |

El motor no depende de `wf-codex` ni de ninguna crate de terminal.

## Riesgos a vigilar

Son casos que el diseño no detalla y que afectan a un uso real. Cada uno tiene un test en el plan indicado:

1. **Rutas y prompts con espacios, acentos, comillas o saltos de línea.** Deben llegar intactos. (M2, Tarea 2)
2. **Eventos desconocidos o líneas no JSON de otra versión de Codex.** Se ignoran con registro, sin fallar. (M2, Tarea 1)
3. **`isolation: 'worktree'` fuera de un repo Git.** Solo falla ese agente, con un motivo claro. (M2, Tarea 3)
4. **Panel abierto mientras se escribe el evento o antes de que exista el archivo.** Espera; no falla. (M3, Tarea 1)
5. **Script con error de sintaxis o `meta` inválido.** Error con línea en `workflow_prepare`; no se lanza ningún agente. (M1, Tarea 2 y M4, Tarea 1)

## Entorno

- Windows: repo en `$env:CODEX_WF_REPO`, en un Dev Drive.
- WSL: copia en `~/code/dynamic_workflow`, nunca en `/mnt/d`, sincronizada con Git.
- **Sandbox:** dentro del sandbox de Windows fallan la red de `cargo` (error TLS `SEC_E_NO_CREDENTIALS`), `wsl.exe` (`E_ACCESSDENIED`) y las escrituras en `.git`. Comprobado el 2026-11-05. Ejecuta esos comandos, y otros que fallen por lo mismo, **solicitando escalación** con una justificación concreta. Los aprueba un revisor automático.
- Pide la escalación solo para lo necesario. Compila y prueba dentro del sandbox siempre que puedas. Tras `cargo fetch` con escalación, usa `--offline` si la red es lo único que falla.
- Si el revisor deniega algo, no insistas con el mismo comando: busca una alternativa o anótalo como bloqueo.
- Los comandos de WSL se lanzan desde Windows con `wsl.exe -d Ubuntu -e bash -lc "<comando>"`.
