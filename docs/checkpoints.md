# Checkpoints, rewind y comparación (M19)

Los checkpoints distinguen tres cosas que no se deben confundir:

- El **checkpoint de ejecución** de codex-wf: identificador, padre, run/attempt, cursor durable, versión de plan, referencias, dependencias, configuración efectiva, fingerprints y cobertura parcial.
- El **snapshot de archivos** propietario de codex-wf: solo rutas autorizadas bajo `worktrees/`, con preimagen/postimagen y hashes. Se excluyen credenciales, homes, archivos ignorados y enlaces. Si la captura no cubre todo, el manifiesto queda marcado como parcial.
- La **conversación externa** de Codex: no se captura ni se modifica. codex-wf no restaura la conversación nativa ni promete revertir efectos externos (red, servicios, comandos fuera del espacio gestionado).

## CLI

Todas las órdenes imprimen JSON estructurado. Los identificadores de ejecución y checkpoint se validan antes de tocar el estado.

```text
codex-wf checkpoint list <run-id>
codex-wf rewind <run-id> <checkpoint-id> --preview
codex-wf rewind <run-id> <checkpoint-id> --apply --preview-hash <hash>
codex-wf rewind <run-id> --checkpoint <checkpoint-id> --preview
codex-wf fork-run <run-id>
codex-wf compare-runs <run-id> <other-run-id>
```

### Vista previa y aplicación

Los checkpoints de fase registran metadatos. Antes de aplicar un parche se guardan las imágenes de texto aptas en el worktree. El rewind restaura el contenido anterior del worktree, sin deshacer la integración en el repositorio de destino. `rewind --preview` no escribe archivos. Calcula la diferencia entre preimagen, postimagen y estado actual, declara conflictos si una ruta cambió, bloquea rutas no restaurables (enlaces, binarios no capturados, permisos, rutas fuera de raíz) y devuelve un `previewHash` vinculado al dueño y al estado exacto de la ejecución.

`rewind --apply` exige el `previewHash` vigente. Adquiere el `RunLock` de la ejecución antes de restaurar, de modo que no puede aplicarse mientras un runner escribe. La restauración solo toca archivos propiedad de codex-wf, prepara copias privadas, valida rutas y hashes otra vez, escribe por archivo con progreso durable y revierte solo postimágenes propias intactas si falla. Si detecta un conflicto, conserva los archivos y señala el respaldo. Evita editar los mismos archivos durante la restauración. codex-wf nunca usa `git reset` ni `git clean` globales.

Si se solicita un hash caducado, de otro dueño o de otro estado, la aplicación se rechaza. Hay que repetir la vista previa.

### Fork

`fork-run` prepara un nuevo directorio de ejecución sin arrancar agentes ni crear una rama. Solo se copian candidatos de lectura completados sin aislamiento ni cambios cuando la configuración vincula las claves al estado del repositorio. Al reanudar, el motor vuelve a comprobar las claves. Las ejecuciones sin esa garantía comienzan con la caché vacía.

### Comparación

`compare-runs` compara dos ejecuciones por superficies seguras y acotadas:

- `evidence`: estado, hashes de script, argumentos, journal, eventos, resultado y número de checkpoints.
- `tasks`: identidad estable de tarea, estado, sandbox, aislamiento, fase, modelo y esfuerzo; altas, bajas y cambios.
- `models`: recuento por modelo y esfuerzo, con diferencias.
- `cost`: tokens de entrada/salida, bruto, efectivo, uso desconocido y delta.
- `changes`: rutas `worktrees/...` y worktrees cambiados, con altas y bajas.

No incluye prompts, texto de resultados, contenidos de archivos, credenciales ni rutas absolutas de home.

## MCP

Las herramientas MCP de checkpoints son de solo lectura y están ligadas al llamante propietario de la ejecución:

- `workflow_checkpoint_status`: estado/lista de checkpoints de una ejecución propia.
- `workflow_checkpoint_preview`: vista previa y conflictos con `previewHash` ligado al llamante y al estado exacto.
- `workflow_compare_runs`: comparación segura de dos ejecuciones propias.

No existe herramienta MCP de restauración ni de fork. Restaurar es siempre una acción explícita por CLI (`codex-wf rewind ... --preview` y después `--apply --preview-hash ...`); el fallback de cada respuesta indica la orden concreta. Un hash emitido para un llamante MCP no se debe reutilizar en CLI: hay que obtener una vista previa CLI nueva.

## Panel web

El panel local de `codex-wf ui` muestra una sección de checkpoints de solo lectura con lista, vista previa y comparación con otra ejecución. Las respuestas se proyectan con una lista blanca de campos y límites de profundidad, tamaño y elementos; se eliminan claves de contenido/contenido crudo, secretos y rutas que no empiecen por `worktrees/`. El panel no expone ningún endpoint de aplicación/restauración y muestra el fallback CLI concreto (`checkpoint list`, `rewind --preview`, `rewind --apply --preview-hash` y `compare-runs`).

## Límites

- Solo se restaura estado propiedad de codex-wf dentro de `worktrees/`.
- La cobertura parcial se muestra siempre; un checkpoint parcial no promete restaurar todo el espacio de trabajo.
- Un resultado sin artefacto requerido no es reutilizable.
- GC conserva checkpoints fijados, ancestros usados y recuperaciones pendientes; no se ejecuta restauración implícita al listar, previsualizar, comparar o abrir el panel.
