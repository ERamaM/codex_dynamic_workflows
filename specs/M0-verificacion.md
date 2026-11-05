# M0: Verificación

**Estado:** pendiente · **Rama:** `m0-verificacion` · **Diseño:** §4, §7, §9, §10

**Objetivo:** responder con evidencia a las incógnitas de §4 antes de escribir el motor.

**Resultado:** `specs/M0-resultados.md`, fixtures en `crates/wf-codex/tests/fixtures/` y scripts desechables en `spikes/m0/`.

**Coste:** usa prompts mínimos, como "Responde OK". Si una prueba necesita más de 20 agentes, pregunta antes.

Para cada pregunta, anota en `M0-resultados.md`: versión de Codex, entorno, comando exacto, salida relevante, conclusión y decisión. Escribe "no comprobado" si no pudiste comprobarla.

## Tarea 1: Preparar WSL

**Requiere al usuario:** `sudo apt install build-essential` y, si hace falta, iniciar sesión en Codex.

- [ ] Instala rustup en Ubuntu. Debe poder instalar la toolchain de `rust-toolchain.toml`.
- [ ] Instala el binario `x86_64-unknown-linux-musl` de la versión de Codex usada en Windows en `~/.local/bin/codex`, y comprueba su integridad con la suma o firma publicada.
- [ ] Comprueba que `command -v codex` ya no apunta a `/mnt/c` y que `codex --version` coincide con Windows.
- [ ] Crea la copia de WSL: `git clone $CODEX_WF_WINDOWS_REPO ~/code/dynamic_workflow`.
- [ ] Instala `cargo-deny` y ejecuta `cargo xtask ci` en esa copia. Debe pasar.
- [ ] Commit: `chore(m0): document WSL setup` con los pasos en `README.md`.

## Tarea 2: Eventos y salida estructurada de `codex exec`

Haz esto en PowerShell y en WSL:

- [ ] Captura `codex exec --json --sandbox read-only --ephemeral --skip-git-repo-check` con prompt por stdin, y guárdalo como `exec-simple.jsonl`.
- [ ] Repite con `--output-schema`: `exec-schema.jsonl`.
- [ ] Provoca una llamada a herramienta: `exec-tool.jsonl`.
- [ ] Provoca una escritura denegada en `read-only`: `exec-denied.jsonl`.
- [ ] Provoca un modelo inválido: `exec-failed.jsonl`.
- [ ] Interrumpe un proceso en ejecución y anota lo emitido y su código de salida.
- [ ] Revisa las fixtures antes de versionarlas: sin credenciales, datos personales ni rutas privadas innecesarias.
- [ ] Documenta qué evento indica inicio, herramienta, tokens, mensaje final, éxito y fallo.
- [ ] Commit: `test(m0): capture codex exec fixtures`.

**Decisión:** aplica el criterio de §4. Cambia a `app-server` solo si no se puede saber que un agente sigue vivo o cómo terminó; en ese caso, para y consulta. Si faltan tokens o herramientas, sigue con esos datos como no disponibles.

## Tarea 3: Worktree

- [ ] Ejecuta `codex exec --worktree` con un cambio mínimo en un repo temporal de prueba, en ambos entornos.
- [ ] Anota dónde se crea, si los eventos dan su ruta y rama, y quién debe limpiarlo.
- [ ] Prueba fuera de un repo Git y anota el error: `exec-worktree-no-git.jsonl`.

**Decisión:** si `codex-wf` no puede obtener la ruta, crea el worktree él mismo con `git worktree add` y lanza `codex exec -C <ruta>`. Si tampoco es fiable, retira `isolation` de v1 y actualiza el diseño.

## Tarea 4: Skill, MCP y aprobación

Crea en `spikes/m0/mcp` un servidor MCP mínimo con `rmcp`, con una herramienta `ping`. Regístralo con un `CODEX_HOME` temporal, sin tocar la configuración real.

- [ ] Comprueba si `$nombre` invoca una skill en la TUI de Codex.
- [ ] Comprueba si el servidor puede pedir aprobación mediante elicitation.
- [ ] Registra qué ve el usuario en el aviso de aprobación normal de una herramienta MCP.
- [ ] Vuelca el entorno que recibe el servidor, con y sin `env_vars`, sin registrar valores secretos: `WT_SESSION`, `WSL_DISTRO_NAME`, `TMUX`, `TMUX_PANE`.
- [ ] Comprueba si `-c mcp_servers.<nombre>.enabled=false` desactiva el servidor en `codex exec`.

**Decisión:**
- Si no hay elicitation, usa la alternativa de §9.
- Si `$nombre` no funciona, usa el mecanismo real y actualiza el diseño.
- Si `-c ... enabled=false` no sirve, encuentra otra forma de impedir la recursión. Sin ella, M2 no puede cerrarse.

## Tarea 5: Procesos y panel

- [ ] Desde el servidor MCP del spike, abre un panel con las órdenes de §10 en PowerShell y WSL, y comprueba `move-focus`.
- [ ] Comprueba lo anterior con el sandbox por defecto de Codex.
- [ ] Lanza desde el MCP un proceso desacoplado que escriba un latido cada segundo. Cierra Codex y comprueba si sigue vivo, en ambos entornos.
- [ ] En WSL, cierra la última ventana y comprueba si el proceso sigue vivo.

**Decisión:**
- Si el panel no abre con ese sandbox, documenta la configuración necesaria y que `install` debe aplicarla o avisar.
- Si el proceso muere en Windows, prueba `CREATE_BREAKAWAY_FROM_JOB`.
- Si WSL lo detiene, acepta `interrupted` y documenta el comportamiento.

## Tarea 6: Aviso al terminar

- [ ] Comprueba si `codex queue` entrega un mensaje a una sesión abierta y si el modelo lo procesa solo.
- [ ] Averigua cómo puede conocer el servidor MCP el id de la sesión que lo llamó.

**Decisión:** si no funciona, **para y consulta**, porque afecta al criterio de éxito de §1.

## Tarea 7: Límites de API

- [ ] Lanza 6 agentes mínimos a la vez y anota errores 429 y tiempos.
- [ ] Solo si lo anterior va bien, repite con 16.

**Decisión:** ajusta el valor por defecto si 6 provoca errores frecuentes. Anota el error exacto para que M2 lo trate como reintentable.

## Aceptación

- [ ] Todas las preguntas de §4 tienen respuesta o constan como "no comprobado" con motivo.
- [ ] Las fixtures están versionadas y sin datos sensibles.
- [ ] `00-diseno.md` y los planes M1 a M5 reflejan las decisiones, incluida la versión mínima de Codex.
- [ ] `cargo xtask ci` pasa en Windows y WSL.
