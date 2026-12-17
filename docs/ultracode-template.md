# Plantilla de argumentos `ultracode`

`codex-wf ultracode-template` imprime una plantilla JSON reutilizable para
invocar explícitamente el workflow registrado `ultracode`. No ejecuta el
workflow, no descubre repositorios, no arranca servidores y no lee
credenciales, identificadores de invocación ni variables de entorno.

```text
codex-wf ultracode-template [--implement] [--output FILE]
```

Sin `--implement` el modo es `review`; con `--implement` el modo es
`implement`. Los argumentos impresos tienen exactamente estas claves:

```json
{
  "goal": "Describe the goal",
  "scope": ["."],
  "constraints": [],
  "acceptance": ["Describe the acceptance criteria"],
  "mode": "review"
}
```

La plantilla omite los campos opcionales `distribution` y `model`, y nunca
incluye presupuesto de tokens. Al adaptarla se deben respetar las condiciones
del contrato de `ultracode`:

- `goal`: cadena con el objetivo explícito.
- `scope`: lista no vacía de rutas relativas al repositorio, archivos o
  directorios; `.` representa la raíz del repositorio.
- `constraints`: lista de restricciones.
- `acceptance`: lista no vacía de criterios de aceptación.
- `mode`: `"review"` o `"implement"`.
- `distribution` opcional: `{workers, parallelism}` entre 1 y 16, con
  `parallelism <= workers`.
- `model` opcional: modelo explícito.

## Salida a archivo

Sin `--output` la plantilla solo se escribe en la salida estándar y no crea
ningún archivo. Con `--output FILE`, el archivo se crea con `create_new`: si ya
existe, la orden falla y conserva el contenido anterior. Tampoco crea
directorios intermedios y rechaza enlaces simbólicos o uniones en cualquier
componente de la ruta mediante `wf_store::refuse_links`. El JSON impreso en la
salida estándar coincide con el contenido escrito.

El nombre `ultracode` está reservado sin distinguir mayúsculas: un workflow
proyecto o personal con ese nombre no puede ocultar al integrado registrado, y
guardar un workflow con ese nombre se rechaza. La invocación del workflow
sigue siendo explícita mediante `workflow_run` o `run --name ultracode`; ninguna
mención en archivos, ejemplos o conversación ordinaria dispara trabajo.
