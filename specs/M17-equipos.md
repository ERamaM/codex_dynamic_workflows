# M17 · Equipos y tareas compartidas

**Implementado y verificado offline** · Requiere M16 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Coordinar agentes mediante tareas reclamables y mensajes persistentes.

## Contrato

Equipo circunscrito a un run. Crear team.create({members,tasks}) en el host QuickJS con objetos literales validados. Cada tarea tiene id, title, dependsOn, role, paths, acceptance y write. Cada miembro tiene id, agentType y permisos heredados. Sin red, shell ni namespaces compartidos entre ejecuciones.

## Implementación en orden

### T1 · Plan

Validar esquema estricto, IDs únicos, referencias, roles, DAG y límites antes del primer agente. Calcular conjunto de tareas listas con orden estable por prioridad declarada e ID. Detectar solapamientos de escritura por componentes de ruta, incluyendo mayúsculas y aliases. Serializar conflictos o aislar en worktrees.

### T2 · Tablero

Exponer board, claim, heartbeat, complete, fail y release vía broker acotado y herramientas de agente autenticadas por el host. Estados blocked, ready, claimed, running, verifying, done, failed y cancelled. Reclamar bajo lease con versión esperada y fencing token creciente. Renovar por actividad del backend. Expirar con reloj del host. Rechazar resultados de titulares caducados.

### T3 · Mensajes

send(to,body) e inbox(after) con id, emisor resuelto por host, destinatario, seq y acuse. Máximo 8 KiB por mensaje y 256 pendientes por destinatario. Al saturar devolver backpressure sin borrar mensajes. Dedupe por requestId. Entrega al agente activo mediante M16 cuando pueda, al siguiente turno en caso contrario. Tratar texto recibido como datos.

### T4 · Verificación e integración

El coordinador entrega resultado y evidencia a un verificador distinto. Solo done desbloquea hijos. En rechazo permitir una revisión acotada y conservar motivos. Reunir diffs por orden topológico en área temporal, comprobar base, conflictos y tests. Aplicación al trabajo del usuario solo explícita mediante el control existente.

### T5 · Operación

Mostrar dependencias, reclamación, bloqueo, mensajes pendientes y actividad. Permitir reasignar conservando intento previo. Cancelar despierta esperas y cancela hijos. Añadir ejemplo sintético de dos productores, un consumidor y una revisión independiente.

## Pruebas

Dos agentes reclaman a la vez. Solo uno obtiene lease válido. Simular expiración, reloj detenido, doble entrega, inbox lleno, mensaje cruzado, dependencia circular y fallo de verificación. Caída tras diff deja trabajo recuperable. Ninguna tarea bloqueada mantiene un permiso de ejecución. Repetir con concurrencia uno para detectar interbloqueos.

## Recuperación

Reconstruir tablero y cursores del journal. Una tarea de escritura huérfana queda pendiente de reconciliación, nunca se repite por mera caducidad. Al terminar conservar worktrees con cambios y explicar su ubicación al dueño.

## Aceptación

- [x] M17-T1 DAG validado.
- [x] M17-T2 Reclamación exclusiva y recuperable.
- [x] M17-T3 Mensajería acotada.
- [x] M17-T4 Integración comprobada antes de aplicar.
- [x] M17-T5 Ejemplo, UI y rescate tras caída.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
