---
description: Revisión adversarial independiente de una ficha implementada (paso 5)
argument-hint: F-NNN
---

Ficha: $ARGUMENTS

1. Fusiona en una rama temporal `revision/$ARGUMENTS` los worktrees de la ficha, sin integrar en `main`.
2. Lanza el subagente `revisor-seguridad` sobre esa rama. Pásale solo el identificador de la ficha y la rama, **no** tu resumen de la implementación: debe formarse su propia opinión.
3. Lee `docs/revisiones/$ARGUMENTS.md`:
   - si hay hallazgos `BLOQUEANTE`, relanza a los dueños de los archivos afectados con cada hallazgo y vuelve al punto 2;
   - si no los hay, muéstrame los `IMPORTANTE` y propón `/integrar $ARGUMENTS`.
