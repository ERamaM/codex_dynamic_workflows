# M18 · Planificación adaptativa

**Implementado y verificado offline** · Requiere M17 · [Diseño y reglas comunes](02-diseno-v3.md) · [Índice](README.md)

Convertir un objetivo explícito en un plan ejecutable, verificable y revisable.

## Contrato

Crear una skill ultracode de invocación explícita. Entrada goal, scope, constraints, acceptance, mode (review o implement), optional distribution. En MCP usar workflow_run con nombre registrado y args validados. Ninguna palabra en un archivo, ejemplo citado, hook o conversación ordinaria dispara trabajo.

## Implementación en orden

### T1 · Plan inicial

Inventariar rutas con repo.* y pedir al planificador mediante AgentBackend una respuesta JSON declarativa. Campos planVersion, tasks de M17, outputs, evidence y stop. Rechazar claves extra, código ejecutable y referencias fuera del ámbito. Si falla el esquema, un intento de reparación con errores filtrados. No evaluar JS generado por el modelo como plan.

### T2 · Ejecución

Compilar el plan al tablero. Elegir ejecución secuencial para una dependencia y paralela para grupos independientes. Respetar distribución pedida, modelo explícito y techo de permisos. Asignar tipos existentes, no inventar nombres. Auditar toda ruta solicitada con estados pending, inspected, verified, excluded con motivo o missing.

### T3 · Adaptación

Al terminar cada ola comparar evidencia y criterios. Replanificar solo tareas pendientes con diff de plan versionado y hash de entrada. Máximo tres revisiones, parar antes tras dos rondas sin evidencia nueva. Rechazar aumento de sandbox, alcance o sustitución silenciosa del objetivo. Propagar stop y errores de cuota.

### T4 · Control de calidad

Usar hallazgos con archivo, líneas, huella, escenario y evidencia. Verificador independiente intenta refutar. Consolidar sin sumar duplicados como votos. Un test fallido, una contradicción sin resolver o muestreo impiden dictamen exhaustivo. Informe con intentos, omisiones, veredicto y coste.

### T5 · Experiencia

Mostrar plan, motivos de cambios, progreso real y pendientes en M15. Admitir correcciones del dueño mediante M16. Guardar plantilla solo si se pide, sin datos de ejecución. Añadir ejemplos de auditoría y de implementación aislada con test previo y revisión.

## Pruebas

Fixtures con plan hostil, tarea duplicada, nueva dependencia, archivo omitido, verificador fallido, bucle repetido y agente que solicita más permisos. La frase «explica ultracode» no ejecuta nada. Comparar árbol de tareas con la distribución solicitada. Sin petición de presupuesto se mantiene null.

## Recuperación

Persistir cada versión aceptada antes de lanzar tareas. Reanudar desde la última revisión consistente. Si una nueva propuesta falla, no mezclar sus tareas con la versión vigente. Terminar incomplete con causas.

## Aceptación

- [x] M18-T1 Entrada explícita y plan validado.
- [x] M18-T2 Grafo respeta distribución.
- [x] M18-T3 Adaptación finita.
- [x] M18-T4 Cobertura y contraste auditables.
- [x] M18-T5 Interfaz y plantillas sin datos privados.

Aplicar la matriz del diseño común. Registrar RED, GREEN, revisión independiente y resultado de `cargo xtask ci` en la ficha del hito. Marcar solo las filas demostradas.
