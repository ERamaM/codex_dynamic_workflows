# Eficiencia local: inspector, A/B e histórico opt-in (M20 T4/T5)

Las tres opciones se habilitan en el config.toml global de codex-wf. El proyecto no puede habilitarlas. Ejemplo con nombres de modelo ilustrativos que debes sustituir por modelos disponibles en el proveedor elegido.

```toml
auto_resume_quota = true
cache_warmup = true
[routing_policy]
allowed_models = ["modelo-rapido"]
[[routing_policy.rules]]
role = "explore"
complexity = "low"
model = "modelo-rapido"
```

Solo se reintenta automáticamente una lectura sin sesión ni aislamiento, con dueño conocido, permiso vigente y hora de reinicio fiable dentro de 24 horas. La pausa manual y stop invalidan la alarma. Tras cerrar el runner hace falta reanudar explícitamente para reconciliar el estado. Dos reinicios sin avance devuelven el control al usuario. Si el reloj cambia y la alarma no se confirma a tiempo, revisa el estado antes de continuar.

El agrupamiento experimental se limita a un mismo scheduler y a solicitudes compatibles con prompt idéntico. Retiene a las siguientes hasta recibir respuesta o un máximo de cinco segundos. Solo los contadores del backend prueban un acierto. Elegir modelo no configura presupuesto. Los valores explícitos tienen prioridad y no hay cambio automático de proveedor.

## CLI

```text
codex-wf efficiency inspect [run-id]
codex-wf efficiency experiment <experiment.json>
codex-wf efficiency history record <experiment.json> --opt-in
codex-wf efficiency history list
codex-wf efficiency history recommend [--role <role>]
codex-wf efficiency history delete
```

Todas las órdenes imprimen JSON estructurado. `inspect` selecciona la ejecución
indicada o la más reciente si se omite. `history delete` (alias `clear`) borra
explícitamente el archivo local de histórico; no toca ejecuciones ni
configuración.

## Inspector local

`inspect_run` lee los eventos durables y el journal reales de una ejecución:

- `components`: tamaño en bytes y SHA-256 por componente de entrada
  (`prompt`, `instructions` si hay tipo resuelto, `schema` si existe), más el
  resumen por componente con bytes totales, únicos y duplicados.
- `digestOverlaps`: digests repetidos entre agentes, con bytes, repeticiones,
  bytes duplicados y componentes implicados. No se promete un acierto de caché
  del backend.
- `requestedModel`/`requestedEffort`: lo solicitado, incluidas las
  sobrescrituras `Configured`; `confirmedModel`/`confirmedEffort`: solo lo
  observado en `AgentEvent::Started`. Si no hay confirmación queda `null`; no se
  rellena con lo solicitado ni se infiere un fallback de proveedor.
- `usage`: uso detallado (`knownTokens`, `grossTokens`, `effectiveTokens`,
  entrada, caché, salida y razonamiento), tokens reportados sin desglose
  (`unknownTokens`), agentes sin uso (`missingUsageAgents`) y `usageComplete`.
- `contentIncluded: false`. El informe nunca incluye prompts, instrucciones,
  esquemas, textos de respuesta, motivos de error, sesiones ni rutas. Los
  fallos se clasifican por una etiqueta segura.

## Experimentos A/B reproducibles

La entrada es un JSON estricto (rechaza campos desconocidos, incluidos campos de
contenido crudo) con dos brazos `base` y `candidate`. Cada brazo declara `policy`
y una lista `fixtures` con `fixture`, `snapshot`, `quality` opcional, `errors`,
`latencyMs`, `usage` y `unknownTokens` opcional. `mode` es obligatorio y vale
`observed` o `simulation`; el informe expone `mode`, `simulation` y `observed`
para no mezclar simulación con medición real.

La comparación exige exactamente el mismo conjunto de fixtures y el mismo
`snapshot` en ambos brazos. Ordena los fixtures canónicamente, rechaza duplicados
y calcula `inputDigest` sobre la entrada normalizada, por lo que el mismo
conjunto produce el mismo informe aunque cambie el orden. Incluye:

- errores totales y fixtures con errores, calidad media y delta;
- latencias `p50` y `p95` por rango más cercano (`nearest-rank`) y sus deltas;
- tokens conocidos (`knownTokens` = bruto detallado), desconocidos
  (`unknownTokens`), efectivos y desglose por uso;
- ahorro bruto y efectivo como `base - candidate`: un valor negativo significa
  que la candidata consume más y marca `negativeSavings: true`;
- pares por fixture con `snapshot`, métricas de ambos brazos y deltas.

## Histórico local opt-in

`history record` solo escribe con `--opt-in` explícito; sin esa bandera falla y
no crea archivos. Guarda únicamente agregados del informe en
`<state-root>/efficiency/history.jsonl` (límite 2 MiB, rechazo de enlaces) y
nunca el contenido de fixtures o prompts. `history list` lo muestra.
`history recommend` usa solo entradas `observed`, excluye las de simulación y
propone una política por rol ordenando por errores por fixture, calidad media,
tokens efectivos por fixture, latencia `p95` y nombre de política. La respuesta
lleva `preferencesChanged: false`: la recomendación es informativa y no cambia
preferencias automáticamente. `history delete` elimina el archivo completo.

Los fixtures y pruebas de contrato están en
`crates/codex-wf/tests/efficiency.rs`.
