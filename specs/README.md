# Plan de implementación de codex-wf

**Objetivo:** dar a Codex workflows dirigidos por scripts, con muchos agentes en segundo plano, panel en terminal y reanudación, en PowerShell y WSL bash.

**Arquitectura:** un binario Rust ejecuta scripts JavaScript en QuickJS embebido y lanza cada agente como un proceso `codex exec --json`. El panel lee los archivos de la ejecución y envía órdenes por un canal local. Codex lo lanza mediante una skill y un servidor MCP.

**Tecnología:** Rust 1.99, tokio, rquickjs, oxc_parser, ratatui, crossterm, rmcp, sha2, jsonschema, clap.

**Diseño:** [`00-diseno.md`](00-diseno.md). Es la fuente de verdad. Lee el diseño y el plan del hito antes de empezar.

## Cómo trabajar

Ejecuta los hitos **en orden**, uno por rama, y sin empezar el siguiente hasta cumplir la aceptación del actual.

| Orden | Plan | Resultado |
|---|---|---|
| 0 | [M0: Verificación](M0-verificacion.md) | Incógnitas resueltas y fixtures reales |
| 1 | [M1: Motor](M1-motor.md) | Scripts, planificador y journal con backend falso |
| 2 | [M2: Agentes](M2-agentes.md) | `codex-wf run` con agentes reales |
| 3 | [M3: Panel](M3-panel.md) | `codex-wf watch` con controles |
| 4 | [M4: Integración](M4-integracion.md) | MCP, skill, `install`, `doctor` y split |
| 5 | [M5: Acabado](M5-acabado.md) | Workflows guardados y `budget` completos |

Para cada tarea:
1. Escribe el test que se indica y comprueba que falla.
2. Implementa lo mínimo para que pase.
3. Ejecuta `cargo xtask check`; al terminar la tarea, también `cargo test --workspace --locked`.
4. Haz un commit con el mensaje indicado.

Al terminar cada hito, ejecuta `cargo xtask ci`, marca las casillas del plan y actualiza su estado.

## Cuándo parar y preguntar

Para y consulta al usuario, sin improvisar, si:
- Un resultado de M0 contradice el diseño y su plan no indica qué hacer.
- Necesitas `sudo`, instalar algo fuera del repo, publicar o añadir un remoto.
- Una dependencia exige una licencia que no está en `deny.toml`.
- Hay que relajar un lint, un límite de seguridad o un antiobjetivo del diseño.
- Un test fin a fin va a consumir más de 20 agentes.

Si cambias una decisión del diseño con aprobación, actualiza `00-diseno.md` en el mismo commit.

## Restricciones globales

- Rust 1.99.0, edición 2024, `publish = false`. Todo crate usa `[lints] workspace = true`.
- `unsafe_code = "forbid"`. `unwrap`, `expect`, `panic!`, `todo!`, `unimplemented!` y `dbg!` solo en tests.
- Debe funcionar en Windows y en Linux (WSL). Cada entorno usa su propio binario, configuración y estado.
- Único cruce permitido entre entornos: `wt.exe` desde WSL para abrir el panel.
- Prohibidos `--dangerously-bypass-approvals-and-sandbox` y `danger-full-access`.
- Ningún workflow arranca sin aprobación del usuario.
- Estado en `~/.codex-wf/`. Workflows de proyecto en `<repo>/.codex-wf/workflows/`.
- Concurrencia por defecto `max(1, min(6, CPUs - 2))`, hasta 16. Máximo de 1000 agentes por ejecución y 4096 elementos en `parallel` o `pipeline`.
- Los scripts tienen 64 MiB de memoria, sin `import`, temporizadores, archivos, red ni procesos. `Date.now()`, `Math.random()` y `new Date()` sin argumentos lanzan un error.
- Los tests normales no lanzan Codex ni usan la red. Los fin a fin llevan `#[ignore]`, requieren `CODEX_WF_E2E=1` y se ejecutan solo si el usuario lo pide.
- Los límites aplicados nunca son silenciosos: aparecen en el log y en el resultado.

## Estructura de crates

| Crate | Responsabilidad | Depende de |
|---|---|---|
| `wf-core` | Tipos compartidos, `AgentBackend`, eventos, límites | - |
| `wf-store` | Directorios de ejecución, journal, eventos, bloqueo | `wf-core` |
| `wf-engine` | QuickJS, API de scripts, planificador, reutilización | `wf-core`, `wf-store` |
| `wf-codex` | Backend `codex exec` y normalización de eventos | `wf-core` |
| `wf-tui` | Modelo y vistas del panel | `wf-core`, `wf-store` |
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
- Si Codex trabaja en sandbox, algunas pruebas de M0 y los fin a fin (lanzar `codex`, abrir paneles, usar la red) pueden requerir aprobación.
