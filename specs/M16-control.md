# M16 · Control y dirección de agentes

**Implementado y verificado offline** · Requiere M15 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Cambiar el rumbo de un agente activo sin confundir turnos ni repetir trabajo.

## Contrato

Extender workflow_control manteniendo pause, continue y stop. Añadir inspect_agent, stop_agent, restart_agent y steer_agent. Acciones de agente requieren agent_id y generación. Mensaje de 1 a 8192 bytes UTF-8. Solo restart acepta override explícito de modelo/esfuerzo validado. Redactar contenido en eventos públicos.

## Implementación en orden

### T1 · Contrato

Ampliar wf-core/control.rs y backend.rs con capacidades y handle asociado al agente. Reutilizar StopAgent y RestartAgent. Mapear CLI, MCP, TUI y vista integrada al mismo control. inspect devuelve estado, fase, último tipo de actividad y generaciones, sin exponer texto privado por defecto.

### T2 · Dirección en vivo

En wf-codex/app_server enlazar run, intento, agente, thread y turno devuelto. Enviar turn/steer con expectedTurnId y entrada de texto según protocolo negociado. Validar acuse del mismo turno. Distinguir accepted de efecto observado. En exec responder unsupported y ofrecer reinicio explícito. No reinyectar instrucciones en otro turno.

### T3 · Carreras y auditoría

Serializar stop, restart, steer y final por generación en scheduler. Al reiniciar cancelar y esperar liberación de recursos antes de reservar nueva generación. Registrar hash de mensaje y recibo privado. Una corrección modifica el linaje de reutilización. Tras timeout incierto no reenviar automáticamente.

### T4 · Operación

Añadir selector por identidad estable en skills, TUI y web. Mostrar qué controles están disponibles y por qué. Interfaz de respuesta a aprobaciones limitada al propietario interactivo con petición vigente. Sin autoaprobación por mensajes ni por el planificador.

## Pruebas

Fake de app-server cubre turno A que termina antes del acuse, inicio de B, respuesta con otro ID, desconexión, duplicado, agente ya detenido, usuario ajeno y override prohibido. Demostrar una sola instrucción al mismo turno, cero reinicios implícitos y ausencia de texto en logs. Confirmar que detener agente no cancela sus hermanos.

## Recuperación

Si se pierde el canal, conservar el resultado durable y enseñar estado incierto. Desactivar solo las capacidades incompatibles. Una aprobación caducada nunca se aplica a una petición nueva.

## Aceptación

- [x] M16-T1 DTO y permisos compartidos.
- [x] M16-T2 Steering vinculado y fallback exec.
- [x] M16-T3 Carreras y reanudación seguras.
- [x] M16-T4 Control conversacional y visual equivalentes.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
