# Catálogo de ejemplos y revisión de fuentes (M22-T4)

Esta nota describe los cuatro ejemplos ejecutables de `examples/`, los
manifiestos de paquete v1 que los acompañan y el modo web explícito de
`deep-research`. Los ejemplos no se registran en la lista de workflows
built-in: se ejecutan por ruta con `codex-wf run examples/<nombre>.js --args
'<JSON>'` o `workflow_run` con `script_path`. Una ejecución real con Codex
consume cuota; las pruebas de este repositorio usan un backend falso y no
usan red.

## Ejemplos

| Archivo | Sandbox | Argumentos | Comportamiento |
|---|---|---|---|
| `examples/teams.js` | `workspace-write` | `topic?` | Equipo M17 con dos productores, un consumidor dependiente y revisiones independientes; las tareas de escritura usan worktrees aislados. |
| `examples/coverage-audit.js` | `read-only` | `paths`, `focus?` | Descubre archivos con `repo.glob`, audita cada ruta en paralelo con `code-reviewer`, exige que el agente devuelva los archivos realmente inspeccionados y convierte hallazgos, omisiones y rutas fuera de alcance en cobertura explícita. Un archivo no inspeccionado deja el estado en `incomplete`. |
| `examples/iterative-fix.js` | `workspace-write` | `goal`, `paths`, `testCommand?`, `maxRounds?` (1..3) | Ejecuta un bucle acotado de ajustes con tests en worktrees aislados. Cada ronda informa `testsPassed` y su verificación; se detiene en la primera ronda que pasa, conserva los intentos y el parche final, y un `code-reviewer` de solo lectura revisa el resultado antes de marcarlo `completed`. Si se agota el límite sin tests verdes o una revisión rechaza el parche, el estado es `incomplete`. |
| `examples/parallel-migration.js` | `workspace-write` | `goal`, `groups`, `verifyCommand?` | Crea un tablero M17 con un miembro trabajador por grupo y un revisor independiente. Cada tarea `write: true` se ejecuta en un worktree aislado con `team.work`; después `team.review` valida resultado y evidencia. Los cambios nunca se aplican solos: quedan en sus worktrees para inspección o aplicación explícita. |

Los ejemplos normalizan rutas de Windows y `./`, rechazan rutas absolutas,
`..`, `.git` y comas donde el glob las usaría como separador, y respetan el
prefijo de un `cwd` dentro de un subdirectorio de Git. Los worktrees con
cambios se conservan y se explican en el resultado.

## Manifiestos y generador

`examples/generate-manifests.py` es un generador local sin red ni dependencias
externas (solo biblioteca estándar de Python). Calcula el SHA-256 en minúsculas
del workflow de cada ejemplo y escribe `examples/manifests/<nombre>.json` con
los campos camelCase del manifiesto v1:

- `manifestVersion`, `namespace`, `name`, `version`, `minEngine`, `entry`
- `files`: ruta relativa al SHA-256 hexadecimal
- `argsSchema`, `capabilities`, `sandbox`, `provenance`
- `dependencies` (vacío en estos ejemplos), `license`, `description`, `tags`
  y `example` con argumentos JSON de muestra.

Uso desde la raíz del repositorio:

```text
python examples/generate-manifests.py
python examples/generate-manifests.py --check
```

`--check` no modifica archivos: falla si un manifiesto no existe o no coincide
con el workflow y sus hashes actuales. Los ejemplos no incluyen scripts de
postinstalación. `license` queda como `UNLICENSED` porque este repositorio no
ha elegido una licencia de distribución; un paquete publicado debe declarar la
licencia real decidida por su autor. Los manifiestos describen paquetes
locales reproducibles; la exportación, inspección, instalación, rollback,
desinstalación y búsqueda usan la API de `wf-store` y no descargan nada al
listar.

## `deep-research` con web explícito

Sin `args.web`, `deep-research` conserva el comportamiento local anterior:
solo usa `explore` de solo lectura sobre el repositorio, verifica cada cita
contra `repo.read` y devuelve las citas locales en `citations`. No se lanza
ningún agente web ni cambia la forma del resultado local.

`args.web: true` es una petición explícita y opcional. El script sigue sin
tener red, procesos ni acceso directo a archivos en QuickJS: delega la
investigación externa en un agente capaz (`agentType: "general-purpose"`,
sandbox `read-only`) a través de `AgentBackend`. El host y el agente deben
tener habilitada su propia herramienta web o de navegador; el workflow no
concede permisos nuevos ni usa red desde el motor. Si el tipo de agente
configurado no tiene esa capacidad, debe devolver `missingSources` o fallar el
agente, y el informe queda parcial.

En modo web el resultado separa:

- `citations`: citas locales `archivo:línea` verificadas con `repo.read`.
- `externalCitations`: citas externas con `url`, `date`, `evidence`, `claim` y
  `agentId`; el contenido de las páginas se trata como dato no confiable.
- `contradictions`: temas con fuentes y detalle cuando las fuentes externas
  discrepan; no se ocultan ni se resuelven inventando evidencia.
- `missingSources`: URLs con motivo cuando la fuente no es accesible o no hay
  capacidad web. Cada fuente inaccesible se registra como fallo `source` en
  `coverage.failures`.

Una fuente inaccesible o un agente web fallido produce `status: "incomplete"`
con informe parcial: las citas locales y externas disponibles se conservan y
se sintetizan. El prompt de síntesis mantiene separadas ambas evidencias y
solo referencia índices locales. Las pruebas offline usan respuestas
ficticias con fuentes contradictorias, fuentes inaccesibles y fallo del agente
web, sin red ni procesos.

## Pruebas offline

```text
cargo test -p codex-wf --test builtin_workflows
cargo test -p codex-wf --test catalog_examples
cargo test -p codex-wf --test examples
cargo test -p wf-engine --test team_workflow
```

`builtin_workflows` cubre el comportamiento local heredado y el modo web
explícito de `deep-research` con backend y repositorio simulados.
`catalog_examples` ejecuta los cuatro ejemplos contra un backend falso,
comprueba el generador de manifiestos y verifica sandbox, agentes capaces y
worktrees sin lanzar Codex ni usar la red.
