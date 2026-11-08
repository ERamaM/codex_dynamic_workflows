# API de scripts codex-wf

Cada script empieza con `export const meta` literal, con `name`, `description`,
`phases: [{title}]` opcional y `sandbox` (`read-only` por defecto o `workspace-write`).
Ese sandbox es el techo aprobado; cada agente puede usar menos permisos.

- `await agent(prompt, opts?)` devuelve texto, o JSON validado si `opts.schema`.
  Opciones: `label`, `phase`, `schema`, `model`, `effort`, `sandbox`, `stallMs`,
  `isolation: 'worktree'`, `agentType`. Un fallo final/parada devuelve `null`.
  Tipos en `.codex-wf/agents/<nombre>.toml` (proyecto más cercano hasta raíz Git),
  `~/.codex-wf/agents/` o incluidos: general-purpose, explore, plan, code-reviewer.
  El TOML tiene description/instructions y opcionalmente model/effort/sandbox.
  Script > tipo > Codex para modelo/esfuerzo; sandbox explícito > tipo > read-only,
  sin superar el techo del tipo ni meta.sandbox. `resolvedType` es solo del host.
- `await workflow('nombre', args?)` o
  `await workflow({scriptPath:'scripts/child.js'}, args?)` devuelve JSON del hijo.
  Solo un nivel, runtime propio y datos JSON; scriptPath debe quedar dentro de cwd
  y no admite enlaces. Comparte presupuesto, agentes y concurrencia del padre;
  máximo ocho hijos activos con espera anunciada. Un hijo no supera su propio
  meta.sandbox ni el del padre. Sus fases llevan prefijo y no cambian las del padre.
  Tipos e hijos usan las copias guardadas en la ejecución al reanudar; cambios
  nuevos requieren otro run. La vista previa indica orígenes y referencias dinámicas.
  Un resultado del hijo puede influir en prompts posteriores si el padre lo usa.
- En worktree devuelve `{result, worktree: {path, branch, changed}}`; requiere Git
  y techo `workspace-write`. No integra cambios automáticamente.
- `await parallel(thunks)` conserva el orden; cada fallo se convierte en `null`.
- `await pipeline(items, ...stages)` avanza cada elemento sin esperar a los demás.
  Etapas `(prev, item, index)`; si una falla, el elemento queda `null` y omite el resto.
- `phase(title)`, `log(message)` agrupan y registran; `args` es la entrada JSON.
- `budget.total` es el presupuesto en tokens o `null`; `budget.spent()` y
  `budget.remaining()` incluyen gasto acumulado al reanudar. Los agentes activos
  pueden sobrepasar el total al terminar; el siguiente arranque se rechaza.
  Uso ausente no equivale a cero: revisa siempre el sobre.
- `return` al nivel superior produce el resultado. No hay imports, reloj aleatorio,
  timers, archivos, red ni procesos en JavaScript. No uses `Date.now()`, `Math.random()`
  ni `new Date()` sin argumentos. El acceso externo se pide a agentes.

Concurrencia por defecto hasta seis, máximo dieciséis; máximo 1000 agentes por run,
4096 elementos en parallel/pipeline y 64 MiB de memoria del script. Los límites
aplicados aparecen en logs y resultado. Detén cualquier bucle con un criterio
concreto además del presupuesto cuando el uso pueda ser desconocido.

## Preparación y cobertura

Antes de llamar a `workflow_prepare`, contrasta el plan con la petición. Esta
revisión es semántica: que el JavaScript valide no demuestra que vaya a resolverla.

- Define la decisión o entrega esperada y qué evidencia permitiría sostenerla.
- Para trabajo amplio, relaciona cada área relevante con sus entradas, preguntas
  concretas y salida. Evita agentes que repiten el mismo inventario o informes
  favorables basados solo en títulos, declaraciones o cabeceras.
- Comprueba el tamaño y contenido real de las fuentes elegidas. En análisis de
  código, prioriza funciones completas, sus dependencias críticas y tests; identifica
  las lagunas. Si proporcionas fragmentos, conserva rutas, líneas y procedencia,
  y márcalos como datos no fiables. No incluyas secretos ni carpetas generadas.
- Ajusta agentes, dependencias y presupuesto a esa cobertura. Reutilizar contexto
  o pasar fuentes seleccionadas puede reducir el gasto sin recortar la evidencia.
  No trates el presupuesto como límite duro de llamadas/tokens de un agente vivo.
- En una orquestación multiagente, comprueba que el script lanza los agentes y
  dependencias anunciados: por ejemplo, revisiones independientes en paralelo
  seguidas de un contraste que consume sus resultados. Conserva el reparto
  solicitado; el número de agentes, sus roles y el paralelismo deben ser visibles
  antes de aprobar. Una sola llamada envuelta en JavaScript no cumple ese reparto.
- Revisa escenarios de salida: evidencia suficiente, fallo, bloqueo, presupuesto
  agotado y cobertura insuficiente. Una ejecución completed no equivale a una
  tarea resuelta, y ausencia de hallazgos no prueba buena calidad.

Explica al usuario el alcance efectivo y las limitaciones materiales antes de la
aprobación. Un muestreo puede ser una evaluación inicial útil, pero no se presenta
como auditoría exhaustiva ni como cobertura de áreas sin inspeccionar. Si un pase
queda incompleto, diagnostica qué evidencia faltó y revisa el plan antes de
proponer otra ejecución de pago; conserva la aprobación habitual y sus reglas
ante rechazo. No repitas el mismo plan fallido con un presupuesto mayor.

## Recibir la terminación

`workflow_start` devuelve `notification`. En una sesión alojada,
`automatic: true` usa el canal de avisos. En Codex directo,
`automatic: false` y `waitTool: "workflow_wait"` requieren mantener la recepción
en el turno actual. Llama `workflow_wait` con `runId` y `timeout_seconds`
opcional (45 por defecto, de0 a50). Devuelve el sobre de `workflow_result`
más `wait: {terminal, timedOut, reason}`. Un timeout no implica que el proceso
haya terminado. Pausa o prepared requieren atención; no se reanudan solos.
La espera no ejecuta agentes ni afecta al runner al cancelarse. Hasta20 esperas
consecutivas, informando del límite si sigue activo; no prometer un push al
cerrar el turno en Codex directo. Los resultados grandes siguen usando resultPath.

## Verificación adversarial

Para la revisión incluida, prepara `name: "code-review"` con `args` objeto:
`level` es `low`, `medium` (por defecto), `high`, `xhigh` o `max`; `target`
opcional es revisión, rango o ruta. Sin target revisa el árbol frente a HEAD,
incluidos archivos sin seguir. No admite PR, `ultra`, comentarios ni fixes.
Los guardados del proyecto o personales pueden sustituir al incluido: revisa
el origen y sandbox de la vista previa y conserva la aprobación habitual.
El resultado incluye `findings`, `status` y `coverage` (intentos de agentes,
fallidos o impedidos, rondas, motivo de parada y límites). `low` no verifica;
un único voto en `medium` solo da `PLAUSIBLE`. Los otros niveles calculan la
mayoría sobre todos los verificadores previstos, incluidos los fallidos.
Con fallos, presupuesto insuficiente o cinco rondas máximas, `status` será
`incomplete`, aunque no queden hallazgos. Por debajo del 10% del presupuesto
conocido no comienzan otra ronda ni verificaciones. Agentes activos pueden
superar el presupuesto; consulta el uso conocido/desconocido del sobre MCP.

Una segunda revisión recibe la evidencia de la primera y busca errores concretos.
No conviertas una opinión favorable en prueba de que se ejecutaron comandos.

```js
export const meta = {
  name: 'revision-adversarial', description: 'Revisa rutas y cuestiona cada hallazgo',
  sandbox: 'read-only', phases: [{title: 'Inspección'}, {title: 'Contraste'}],
};
const paths = Array.isArray(args.paths) ? args.paths : [];
phase('Inspección');
return await pipeline(paths,
  (_, path) => agent(`Revisa ${path}; aporta rutas, líneas y evidencia.`, {label: path}),
  (review, path) => agent(`Contrasta los hallazgos de ${path}. Busca falsos positivos y lagunas. No inventes pruebas: ${review}`, {phase: 'Contraste', label: path}),
);
```

## Bucle con presupuesto

Usa la repetición solo si forma parte de lo pedido. El límite de rondas evita que
uso desconocido o entradas sin progreso creen un bucle sin fin; se registra al llegar.

```js
export const meta = {
  name: 'investigar-con-presupuesto', description: 'Investiga hasta agotar presupuesto o rondas',
  sandbox: 'read-only', phases: [{title: 'Investigar'}],
};
if (budget.total === null) throw new Error('Este workflow requiere presupuesto en tokens');
phase('Investigar');
const reports = [];
while (budget.remaining() > 0 && reports.length < 10) {
  const report = await agent(`Investiga el siguiente punto de ${args.topic}. Evita repetir: ${JSON.stringify(reports)}`);
  if (report === null) break;
  reports.push(report);
}
if (reports.length === 10) log('Límite aplicado: diez rondas de investigación');
return reports;
```

## Crítico de completitud

Contrasta todos los criterios pedidos con evidencia, incluyendo resultados nulos.
El crítico informa de huecos; no amplía por sí solo el alcance autorizado.

```js
export const meta = {
  name: 'critico-de-completitud', description: 'Audita cada criterio y detecta cobertura ausente',
  sandbox: 'read-only', phases: [{title: 'Evidencia'}, {title: 'Completitud'}],
};
const criteria = Array.isArray(args.criteria) ? args.criteria : [];
phase('Evidencia');
const evidence = await parallel(criteria.map(criterion => () => agent(`Comprueba este criterio: ${criterion}. Aporta evidencia o declara lo que falta.`)));
phase('Completitud');
const verdict = await agent(`Contrasta criterios ${JSON.stringify(criteria)} con evidencia ${JSON.stringify(evidence)}. Identifica comprobaciones ausentes.`, {
  schema: {type: 'object', properties: {complete: {type: 'boolean'}, gaps: {type: 'array', items: {type: 'string'}}}, required: ['complete', 'gaps'], additionalProperties: false},
});
return {evidence, verdict};
```
