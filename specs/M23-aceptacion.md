# M23 · Aceptación integral y distribución

**Implementación parcial** · Requiere M22 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Demostrar recuperación, seguridad y rendimiento en los clientes soportados.

## Contrato

Cerrar únicamente criterios demostrados. Producir matriz de trazabilidad requisito → test → evidencia → resultado → limitación y decisión por plataforma. No declarar producción, firmar, publicar ni instalar por haber compilado.

## Implementación en orden

### T1 · Prueba vertical

Fixture de repo sintético con Git SHA-1 y SHA-256. Lanzar desde MCP, crear plan, reclamar dos tareas, enviar corrección, generar parche aislado, verificar, simular cuota, matar el runner tras persistir, recuperar y confirmar solo una entrega final. Comparar resultado y worktrees con control sin interrupción.

### T2 · Regresión y privacidad

Reproducir incidentes previos de leases, rescate, JSONL, controles obsoletos y sandbox. Probar homes independientes, datos corruptos, disco lleno inyectado, cola saturada, nombres Unicode, consumidor lento y desconexión. Auditar permisos de sockets, archivos, UI y artefactos exportados con canarios sintéticos.

### T3 · Rendimiento

Benchmark opt-in con backend falso de 1, 6 y 16 concurrentes, 20 agentes por escenario como máximo, más replay de 4096 elementos sin lanzar agentes. Ejecutar base y candidato en la misma máquina con calentamiento y diez repeticiones. Informar dispersión, p50/p95, memoria, I/O y tiempos de cancelación. Investigar empeoramiento >15% repetido en dos series. Cero pérdida de eventos terminales.

### T4 · Clientes

Recorrer matriz M14.5 con versión final. Comprobar perfil textual sin ventanas, panel opcional, teclado, contraste, foco, mensajes largos, reconexión y cierre. Separar CI Linux de WSL, mock de cliente real, prueba de transporte de aceptación visual. Registrar explícitamente qué falta si no hay acceso.

### T5 · Entrega

Ejecutar validaciones comunes más scripts/test-publication.py, scanner Gitleaks con historia y árbol, actionlint, cargo deny --locked check y cargo xtask package desde main limpio del commit aprobado. Verificar SHA256SUMS, procedencia, extracción, instalación y desinstalación en homes temporales. Si hay cambios ajenos usar clon local aislado del commit, sin descartar cambios ni enviar a red. Documentar diferencias con v2, reversión y riesgos.

## Pruebas

Integrar tests offline en CI habitual. Validar que el verificador de trazabilidad falla con un criterio obligatorio sin evidencia, reporte de otro commit, test omitido presentado como éxito o secreto canario. Exigir cero defectos críticos o altos abiertos para recomendar producción. No rebajar umbrales ni ocultar fallos intermitentes.

## Recuperación

Mantener último ZIP verificado y checksum sin reemplazar hasta validar candidato. Ante fallo, informe de no aceptación con pasos mínimos, propietario y casos pendientes. No modificar instalación de uso diario. Limpiar solo artefactos propios que ya no se necesiten.

## Aceptación

- [x] M23-T1 Caso integral reproducible.
- [x] M23-T2 Regresiones y privacidad.
- [ ] M23-T3 Comparativa de rendimiento.
- [ ] M23-T4 Matriz real de clientes.
- [x] M23-T5 Paquete y veredicto con evidencia.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
