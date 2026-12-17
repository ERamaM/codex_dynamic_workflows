# M19 · Checkpoints y reanudación selectiva

**Implementado y verificado offline** · Requiere M18 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Restaurar cambios aislados y reutilizar resultados independientes con evidencia.

## Contrato

Distinguir checkpoint de ejecución, snapshot de archivos y conversación externa. Solo se puede restaurar estado propiedad de codex-wf. No modificar la conversación nativa ni atribuir rollback de efectos externos. Contratos CLI checkpoint list, rewind --preview, rewind --apply y fork-run (nueva ejecución, sin crear ramas del repositorio de desarrollo).

## Implementación en orden

### T1 · Manifiesto

En wf-store registrar checkpointId, parent, run/attempt, cursor durable, versión de plan, fuentes, entradas, dependencias, configuración efectiva, fingerprints antes/después, referencias de parches y hashes. Capturar al inicio y fin de fase y antes de integrar un parche autorizado. Guardar solo contenido necesario de rutas autorizadas. Excluir credenciales, homes, archivos ignorados y enlaces. Marcar cobertura parcial.

### T2 · Reutilización

Añadir grafo de procedencia en wf-engine/reuse.rs. Nodo identificado por tarea estable, prompt, tipo, modelo, esfuerzo, sandbox, steering, esquema, lecturas y dependencias. Invalidar descendientes de entradas cambiadas. Un agente que pudo leer libremente requiere fingerprint completo fiable o queda invalidado. Mantener semántica v2 de sufijo para scripts sin dependencias demostrables. Nunca repetir ni dar por aplicado un efecto externo.

### T3 · Vista previa

Calcular diferencias entre preimagen, postimagen y estado actual. Si el usuario cambió una ruta, declararla conflict. Bloquear archivos nuevos ajenos, enlaces, symlinks intermedios, archivos binarios no capturados, cambios de permisos no restaurables y rutas fuera de raíz. Presentar hash de preview asociado al dueño y al estado exacto.

### T4 · Restauración

Requerir solicitud explícita con hash vigente y lease sin agentes escritores. Preparar copias privadas, validar otra vez rutas y hashes, escribir por archivo con intención durable y progreso. Ante fallo revertir solo postimágenes propias intactas, listar conflictos y conservar respaldo. Prohibido reset global o clean Git.

### T5 · Comparación y limpieza

Nueva ejecución hereda referencias inmutables y solo resultados válidos. Comparar dos ejecuciones por evidencia, tareas, modelos, coste y cambios. GC por referencias conserva ancestros usados, checkpoints fijados y recuperaciones pendientes. Integrar vista CLI, MCP y panel.

## Pruebas

DAG A→B y C→D, cambio de A invalida solo A/B si la independencia está probada. Plan opaco invalida conservadoramente. Probar archivo editado manualmente, borrado, renombrado, CRLF, ruta Unicode, OID SHA-256, fallo tras segundo archivo, carrera de enlace y GC simultáneo. Todo conflicto conserva bytes originales del usuario.

## Recuperación

Reabrir transacción incompleta en modo diagnóstico. No sobrescribir ediciones posteriores. Permitir rescate desde copias verificadas y restauración en directorio aislado. Un resultado sin artefacto requerido no es reutilizable.

## Aceptación

- [x] M19-T1 Manifiestos y ámbito.
- [x] M19-T2 Invalidación conservadora y selectiva.
- [x] M19-T3 Preview vinculado.
- [x] M19-T4 Restauración reversible.
- [x] M19-T5 Comparación y GC seguros.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
