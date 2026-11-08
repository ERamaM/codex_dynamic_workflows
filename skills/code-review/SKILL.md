---
name: code-review
description: Ejecuta el workflow codex-wf de revisión de código cuando el usuario invoca explícitamente esta skill.
---

# Revisión de código

Prepara `workflow_prepare` con `name: "code-review"`, el `cwd` absoluto y
`args` como objeto JSON. Usa `level: "medium"` si no se indica otro nivel;
admite `low`, `medium`, `high`, `xhigh` y `max`. `target` puede ser revisión,
rango o ruta. Si se omite, revisa cambios frente a HEAD, incluidos archivos
sin seguir. `ultra` usa la nube de Anthropic; lo más cercano aquí es `max`.
Este workflow no admite números de PR, publicar comentarios ni aplicar fixes.

Lee la vista previa antes de arrancar. Si el origen es distinto de `incluido`
o el sandbox distinto de `read-only`, avisa expresamente al usuario de ese
origen y sus permisos antes de pedir aprobación: un workflow del proyecto o
personal puede sustituir al incluido. Envía el token y la vista previa exacta
a `workflow_start`, conservando su aprobación habitual. No sustituyas esa
aprobación por comandos autoaprobados ni cambies argumentos silenciosamente.
Si se rechaza o caduca, no vuelvas a arrancarlo sin una nueva petición.

Comunica el runId, panel o alternativa manual. Si `workflow_start` devuelve
`notification.automatic: false`, recibe el resultado con `workflow_wait`
(45 segundos por llamada, hasta20 esperas; parar ante pausa/prepared o petición
del usuario), en vez de pedir que el usuario vuelva a preguntar. No promete
avisos en reposo: requieren sesión alojada. Una espera agotada no para el run.
Redacta el resultado desde ese sobre o desde `workflow_result`.
Incluye siempre `coverage`: intentos de agentes, fallidos o impedidos,
rondas, motivo de parada y límites. Distingue `clean`, `findings`,
`nothing-to-review` e `incomplete`. Un fallo o un límite no significa ausencia
de defectos. Conserva las etiquetas `UNVERIFIED`, `PLAUSIBLE` y `CONFIRMED`:
un solo verificador nunca confirma un hallazgo. No vuelques trazas completas.
