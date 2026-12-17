# M21 · Canales y automatización reactiva

**Implementado y verificado offline** · Requiere M20 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Entregar eventos de fuentes autorizadas con deduplicación y trazabilidad.

## Contrato

Extender wf-watch y mcp/watch sin listener público por defecto. Sobre ChannelEvent con sourceId, eventId, occurredAt, kind, subject, cursor, payload limitado y clasificación trust asignada por el host. Destino vinculado a propietario, proyecto y sesión.

## Implementación en orden

### T1 · Suscripciones

CLI y MCP para crear, listar, pausar, reanudar y eliminar suscripciones. Declarar origen, tipos, filtro, destino, vigencia y acción autorizada. El proyecto no puede habilitar envíos o ejecuciones por sí mismo. Por defecto solo notificar.

### T2 · Adaptadores

Implementar fuente de archivos acotada al repo, fin de proceso de monitor existente, CI y PR de GitHub con transporte inyectable y webhook local opt-in. Preferir API autenticada del usuario ya autorizada. Verificar firma sobre bytes originales antes de interpretar el cuerpo, limitar tamaño a 64 KiB y rechazar duplicados. Sin secretos en URL o logs.

### T3 · Cola

Journal de recepción y outbox por destino con clave sourceId/eventId/destino. Confirmar cursor después de persistir, reintento acotado y cola de fallos inspeccionable. Agrupar ráfagas por tema, preservar evento final, indicar descartes y no retener payload completo por defecto.

### T4 · Entrega

MCP consulta eventos pendientes por cursor. En sesión alojada entregar resumen cuando corresponda con acuse. Separar recibido, encolado, enviado y confirmado. Nunca reabrir una sesión cerrada. Escapar texto no fiable y no seguir instrucciones en contenido externo.

### T5 · Reglas

Solo una petición explícita de automatización puede vincular filtro a un workflow ya autorizado, digest, sandbox, argumentos tipados y caducidad. Revalidar todo al activarse. Rechazar bucles por causalidad y limitar una ejecución activa por regla. Nada de publicar, fusionar ni enviar mensajes externos por defecto.

## Pruebas

Simular CI repetida, PR con instrucciones hostiles, firma falsa, archivo reemplazado por enlace, rotación, más de 1000 eventos, cursor vencido, caída entre efecto y acuse y entrega a thread ajeno. Probar stop sin avisos tardíos y revocación antes del disparo. Sin red en tests.

## Recuperación

Suspender fuente si falla autorización. Conservar cursor y errores saneados. Replay manual de notificaciones sin relanzar acciones ambiguas. Al desinstalar cerrar listeners y cancelar leases.

## Aceptación

- [x] M21-T1 Autorización por suscripción.
- [x] M21-T2 Cuatro familias de fuentes.
- [x] M21-T3 Cola recuperable.
- [x] M21-T4 Entrega trazable.
- [x] M21-T5 Reglas sin ejecución inferida.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
