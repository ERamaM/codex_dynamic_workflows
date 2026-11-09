# Plan de implementación de codex-wf

**Objetivo:** dar a Codex workflows dirigidos por scripts, con muchos agentes en segundo plano, panel en terminal y reanudación, en PowerShell y WSL bash.

**Arquitectura:** un binario Rust ejecuta scripts JavaScript en QuickJS embebido y lanza cada agente como un proceso `codex exec --json`. El panel lee los archivos de la ejecución y envía órdenes por un canal local. Codex lo lanza mediante una skill y un servidor MCP.

**Tecnología:** Rust 1.99, tokio, rquickjs, oxc_parser, ratatui, crossterm, rmcp, sha2, jsonschema, clap.

**Diseño:** [`00-diseno.md`](00-diseno.md). Es la fuente de verdad. Lee el diseño y el plan del hito antes de empezar.

## Cómo trabajar

M0 a M8 están implementados. **M8 tiene aceptación nativa parcial por D2/D8 y visual P1**, detalladas en `verificacion-final.md`; CI y package pasan en Windows y WSL. Para trabajo pendiente o posterior, sigue el orden y trabaja directamente en `main`, sin ramas y sin esperar revisión entre tareas. El usuario no estará presente durante la ejecución: no le preguntes nada ni esperes una respuesta.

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

Si M0 contradice el diseño, aplica la decisión indicada en su plan. Si no la hay, elige la opción más conservadora que respete las restricciones globales, actualiza `00-diseno.md` en el mismo commit, anótalo en `verificacion-final.md` y sigue.

Una funcionalidad inviable se retira de v1 y se anota. Nunca se simula ni se da por hecha.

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
- Los scripts tienen 64 MiB de memoria, sin `import`, temporizadores, archivos, red ni procesos. `Date.now()`, `Math.random()` y `new Date()` sin argumentos lanzan un error.
- Los tests normales no lanzan Codex ni usan la red. Los fin a fin llevan `#[ignore]`, requieren `CODEX_WF_E2E=1` y se ejecutan una vez al cerrar M2, M4, M5, M6, M7 y M8; repítelos solo si un fallo lo exige. M8 Tarea 1 hace además una captura real de eventos.
- **Autocontenido:** para usar `codex-wf` no hacen falta Node, Rust, un compilador, Python ni runtimes de C. Solo hace falta Codex; Git, Windows Terminal y tmux son opcionales.
- Los límites aplicados nunca son silenciosos: aparecen en el log y en el resultado.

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
