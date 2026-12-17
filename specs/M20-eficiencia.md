# M20 · Cuota, caché y selección de modelos

**Implementado y verificado offline** · Requiere M19 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Recuperarse de límites y medir coste y calidad sin cambiar la autorización.

## Contrato

Ampliar adaptive.rs, scheduler.rs, token_usage.rs y adaptadores. Conservar configuración anterior por defecto. Opciones opt-in auto_resume_quota, cache_warmup y routing_policy. No asociar un límite de gasto a elegir un modelo.

## Implementación en orden

### T1 · Clasificar

Normalizar por proveedor rate limit transitorio, límite de uso con reset fiable, saldo agotado, autenticación fallida y desconocido. Respetar retry_after y AIMD existente. Persistir fuente del reset y UTC. Distinguir pausa manual, cuota y presupuesto.

### T2 · Reactivar

Programar despertar durable con wf-watch, sin mantener proceso de agente ni permiso ocupado. Solo si hay opt-in, reset fiable dentro de 24 h, dueño válido e intento vigente. Al reiniciar reconciliar bajo lease y volver a comprobar. Una pausa manual o stop invalida alarma. Tras dos resets consecutivos sin progreso volver a manual.

### T3 · Agrupar

Construir clave de compatibilidad por identidad, modelo, esfuerzo, tipo, herramientas, esquema, sandbox, cwd y prefijo exacto. No juntar proyectos o sesiones distintas. En modo experimental dejar salir el primero y liberar hermanos al primer evento de respuesta o tras 5 s. Error y cancelación liberan cola. No prometer cache hit sin contadores del backend.

### T4 · Selección e inspector

Política declarativa por rol y complejidad con modelos permitidos y prioridad de override explícito. Registrar solicitado y confirmado por separado. Sin fallback de proveedor implícito. Inspector local muestra tamaños por componente, solapamiento por digest, uso bruto, efectivo, razonamiento y clases desconocidas. Sin contenido privado.

### T5 · Experimentos

Comparar política base y candidata sobre el mismo conjunto de fixtures y snapshots. Registrar calidad, errores, latencias p50/p95 y tokens conocidos. Recomendaciones basadas en históricos locales opt-in con borrado. No cambiar preferencias automáticamente.

## Pruebas

Reloj virtual y casos 429 con y sin retry_after, 401, reset pasado, salto de reloj, reinicio, cancelación, diez agentes compatibles y dos incompatibles. Comprobar cero tareas duplicadas y tope global compartido. Comparar caché fría/caliente, facturación desconocida y ahorro negativo. Separar simulación y medición real.

## Recuperación

Deshabilitar políticas restaura comportamiento v2. Los timers huérfanos se descartan con razón. Si no se conoce el reset, mostrar instrucción manual.

## Aceptación

- [x] M20-T1 Clasificación verificable.
- [x] M20-T2 Despertar único y cancelable.
- [x] M20-T3 Agrupación aislada.
- [x] M20-T4 Selección explicable.
- [x] M20-T5 Informe A/B reproducible.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
