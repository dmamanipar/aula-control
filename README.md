# Aula Control — estructura de desarrollo multiagente

Repositorio base para desarrollar **Aula Control** con Claude Code y 11 subagentes especializados. Aula Control es un sistema de gestión de aulas al estilo de Veyon, con:

- formulario obligatorio de código y nombre;
- sesiones cronometradas que controla el servidor;
- grabación de evidencias verificables;
- archivos.

## Qué contiene

| Ruta | Para qué |
|---|---|
| `CLAUDE.md` | Reglas del proyecto, roles, flujo de trabajo y puertas de calidad. Claude Code lo lee siempre. |
| `.claude/agents/` | Los 11 subagentes: arquitecto, seguridad-acceso, agente-windows, agente-linux-macos, video-captura, servidor-sesiones, consola-ui, qa-pruebas, revisor-seguridad, empaquetado-devops, documentador. |
| `.claude/commands/` | `/nueva-funcion`, `/revisar`, `/integrar`, `/estado`. |
| `docs/adr/` | Decisiones de arquitectura: ADR-0001 (stack) y ADR-0002 (servidor autoritativo). |
| `docs/fichas/` | Plantilla y primera ficha aprobada: **F-001** (registro, sesión cronometrada y grabación). |
| `docs/backlog.md` | Las 19 fichas del plan, con su fase y su paridad con Veyon. |
| `proto/aula/v1/aula.proto` | Contrato v1 entre agente, servidor y consola (compila con `protoc`). |
| `crates/` | Workspace Rust con un crate por responsabilidad. Compila y pasa `clippy -D warnings`. |
| `prototipo-python/` | El prototipo funcional anterior, usado como **oráculo** de comportamiento. |
| `.github/workflows/ci.yml` | CI inicial en Windows, Linux y macOS. |

## Cómo empezar

1. Instala Rust estable, Node 20+ y Claude Code.
2. Inicializa el repositorio y abre Claude Code en la carpeta:
   ```bash
   git init && git add . && git commit -m "Estructura inicial multiagente"
   claude
   ```
3. Comprueba que se cargaron los agentes con `/agents`.
4. Empieza por la fase 0 y luego por la primera ficha:
   ```
   /nueva-funcion F-000
   /nueva-funcion F-001
   /revisar F-001
   /integrar F-001
   ```
5. Consulta el avance cuando quieras con `/estado`.

## Cómo trabaja

```
ficha (arquitecto) → contrato (arquitecto + seguridad-acceso)
   → especialistas en paralelo, cada uno en su worktree  ┐
   → qa-pruebas escribe las pruebas desde la ficha       ┘
   → revisor-seguridad revisa sin haber visto el desarrollo
   → la sesión principal integra si todas las puertas están en verde
   → documentador actualiza los manuales
```

Cada subagente solo escribe en sus carpetas (tabla en `CLAUDE.md`). Así varios pueden trabajar a la vez sin pisarse.

## Modelos
Los agentes que toman decisiones de seguridad o tocan código privilegiado usan Opus. El resto usa Sonnet, y la documentación usa Haiku. Puedes cambiarlo en el campo `model:` de cada archivo de `.claude/agents/`.
