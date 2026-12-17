# M15 · Integración en Codex

**Implementado y verificado offline** · Requiere M14.5 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Operar desde la conversación y abrir vistas solo cuando se soliciten.

## Contrato

Añadir perfil integrado con surface = auto, text, inline, browser o external bajo panel, opcional. Conservar configuración v2 existente y respetar auto_open=false. En perfil integrado auto prefiere texto enriquecido compatible y nunca abre ventana externa por error. La CLI watch y workflow_open explícitos siguen disponibles.

## Implementación en orden

### T1 · Negociación y distribución

Implementar workflow_capabilities y un adaptador en mcp/tools.rs y mcp/preview.rs. Devolver contractVersion, operations, surfaces y progress. Comparar cliente con M14.5. Si solo existe legacy, la skill usa prepare y start vinculados a la misma previsualización, sin doble lanzamiento. Empaquetar manifiesto de plugin local, skills y MCP conforme al contrato público comprobado. No duplicar registros al instalar dos veces.

### T2 · Resumen común

Crear proyección desde wf-store con fase, tareas completadas/previstas, activas, fallidas, omitidas, uso conocido y siguiente acción. workflow_status añade resumen y cursor optativos. Sin total estable mostrar contadores, sin porcentaje inventado. Texto de hasta 4 KiB, detalle paginado y resultados grandes mediante referencia autorizada. Reutilizar en web y MCP.

### T3 · Actualización

Coalescer progreso como máximo cuatro veces por segundo por suscriptor y enviar final inmediato. Reanudar desde cursor al volver. Al desconectar liberar suscripción y conservar runner. Si falta push, usar workflow_wait según skill. Deduplicar final por intento y destino. No prometer que un cliente inactivo recibió un evento sin acuse.

### T4 · Vista integrada

Implementar la superficie aprobada en M14.5, con botones accesibles de pausa, continuación, parada y detalle. Si no hay renderer, entregar resumen textual y acciones por MCP. Para navegador requerir acceso local autorizado y mantener secreto de sesión fuera del historial y trazas. Sin puente seguro mantener apertura manual. Reutilizar terminal.rs para opt-in externo.

### T5 · Instalación

Actualizar install, uninstall, doctor, xtask de paquete, README y skills. Migración reversible de opciones, sin sobrescribir preferencias. Probar instalación directa y plugin por separado en homes vacíos. Detectar servidor anterior y explicar recarga sin matar procesos.

## Pruebas

Fixtures igualan datos entre CLI, MCP y web. Cubrir 0/0, total cambiante, 10 000 eventos rápidos, lector lento, final repetido, reinicio, petición duplicada, cliente sin token y resultados >64 KiB. Comprobar ausencia de proceso externo en cada fallback. Instalar dos veces y desinstalar preservando TOML ajeno.

## Recuperación

Poder elegir text sin perder ejecuciones. Desregistrar únicamente elementos que instaló el producto y no han sido modificados. Mantener watch como recuperación manual.

## Aceptación

- [x] M15-T1 Negociación y plugin verificables.
- [x] M15-T2 Resumen único y paginación.
- [x] M15-T3 Flujo acotado y reconexión.
- [x] M15-T4 Vista disponible con reserva textual.
- [x] M15-T5 Instalación idempotente y reversible.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
