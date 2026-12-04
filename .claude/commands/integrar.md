---
description: Integra una ficha revisada en main tras pasar todas las puertas de calidad (paso 6 y 7)
argument-hint: F-NNN
---

Ficha: $ARGUMENTS

1. Comprueba que `docs/revisiones/$ARGUMENTS.md` existe y no tiene hallazgos `BLOQUEANTE` abiertos.
2. En la rama `revision/$ARGUMENTS`, ejecuta todas las puertas de calidad de `CLAUDE.md` y muéstrame el resultado de cada una.
3. Si todo está en verde:
   - **pídeme confirmación** y, con mi sí, fusiona en `main` con un commit en español que cite la ficha;
   - pide a `arquitecto` que marque la ficha como `integrada` en `docs/backlog.md`;
   - lanza `documentador` para actualizar los manuales.
4. Si algo falla, no integres: indica qué puerta falló y qué subagente es dueño del arreglo.
