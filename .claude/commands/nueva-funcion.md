---
description: Lleva una función del backlog de la ficha a la implementación en paralelo (pasos 1 a 4 del flujo de CLAUDE.md)
argument-hint: F-NNN o descripción breve de la función
---

Función solicitada: $ARGUMENTS

Sigue el flujo de `CLAUDE.md`:

1. Si no existe la ficha en `docs/fichas/`, lanza el subagente `arquitecto` para crearla (y proponer el cambio en `proto/` si hace falta). Muéstrame la ficha y **espera mi aprobación** antes de seguir si cambia el contrato o hay preguntas abiertas.
2. Si la ficha cambia `proto/`, lanza `seguridad-acceso` para revisar el contrato.
3. En **un solo mensaje**, lanza en paralelo:
   - cada especialista que nombra la ficha, con `isolation: "worktree"` y la instrucción exacta del informe del arquitecto;
   - `qa-pruebas`, también con `isolation: "worktree"`, para escribir las pruebas de aceptación desde la ficha.
4. Cuando terminen, resume en una tabla: subagente · worktree/rama · archivos cambiados · pruebas añadidas · peticiones a otros dueños.
5. Marca la ficha como `en revisión` en `docs/backlog.md` (pídeselo a `arquitecto`) y sugiere `/revisar F-NNN`.
