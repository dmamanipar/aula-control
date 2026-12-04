# Aula Control — guía del proyecto para Claude Code

Sistema de gestión de aulas informáticas al estilo de Veyon. Funciones propias:

- formulario obligatorio de **código y nombre completo** lanzado desde el servidor;
- **sesiones cronometradas** que solo controla el servidor (iniciar, ampliar, finalizar);
- **grabación continua de capturas** como evidencia verificable;
- **distribución y recolección de archivos**.

El análisis tecnológico completo está en `docs/adr/` y en el documento «Aula Control – Análisis tecnológico y estructura multiagente».

## Stack (ver ADR-0001)

| Pieza | Tecnología |
|---|---|
| Servicio, agente y servidor | Rust (edición 2021, tokio) |
| Transporte | QUIC (quinn) + TLS 1.3 mutuo (rustls); mensajes Protocol Buffers (prost) |
| Captura | DXGI / Windows.Graphics.Capture · X11 XShm / PipeWire · ScreenCaptureKit |
| Video | H.264 (openh264 o hardware), JPEG/WebP para miniaturas y evidencias |
| Datos del servidor | SQLite (sqlx) + evidencias en disco con manifiesto encadenado y firmado |
| Consola y UI del alumno | Tauri 2 + TypeScript + Svelte |
| Instaladores | MSI (cargo-wix), .deb/.rpm, .pkg notarizado |

## Estructura del repositorio

```
CLAUDE.md                  ← este archivo (lo mantiene el director)
.claude/agents/            ← definición de los 11 subagentes
.claude/commands/          ← /nueva-funcion /revisar /integrar /estado
proto/aula/v1/             ← CONTRATO entre agente, servidor y consola
crates/protocolo           ← tipos generados del proto, codificación, canales QUIC
crates/seguridad           ← certificados del aula, mTLS, reglas de acceso, LDAP
crates/captura             ← captura de pantalla (comun/, windows/, linux/, macos/)
crates/video               ← codificación, miniaturas, ancho de banda, demo
crates/agente              ← servicio del sistema + agente de sesión (por SO)
crates/servidor            ← servidor de aula: sesiones, reloj, grabación, archivos, API
crates/cli                 ← herramienta de administración `aula`
apps/consola               ← consola docente (Tauri)
apps/alumno                ← ventana del alumno (formulario, cuenta regresiva, descargas)
pruebas/                   ← aceptación, simulador de flota, caos de red, rendimiento
empaquetado/ .github/      ← instaladores y CI
docs/adr docs/fichas docs/revisiones docs/manuales
prototipo-python/          ← prototipo funcional: ORÁCULO de comportamiento (solo lectura)
```

## Roles

La **sesión principal** actúa como **director**: es quien orquesta, delega en los subagentes y es la única que integra en `main`. Los subagentes no se llaman entre sí.

| Subagente | Posee (solo él escribe aquí) |
|---|---|
| `arquitecto` | `docs/adr/`, `docs/fichas/`, `proto/` (junto con `seguridad-acceso`), `docs/backlog.md` |
| `seguridad-acceso` | `crates/protocolo/`, `crates/seguridad/` |
| `agente-windows` | `crates/agente/src/windows/`, `crates/captura/src/windows/` |
| `agente-linux-macos` | `crates/agente/src/{linux,macos}/`, `crates/captura/src/{linux,macos}/` |
| `video-captura` | `crates/video/`, `crates/captura/src/comun/`, `crates/captura/src/lib.rs` |
| `servidor-sesiones` | `crates/servidor/`, `crates/cli/` |
| `consola-ui` | `apps/consola/`, `apps/alumno/` |
| `qa-pruebas` | `pruebas/` |
| `revisor-seguridad` | `docs/revisiones/` (no modifica código) |
| `empaquetado-devops` | `empaquetado/`, `.github/`, `Cargo.toml` raíz (solo la sección de workspace) |
| `documentador` | `docs/manuales/` |

El código compartido de un crate que no está en la tabla (por ejemplo `crates/agente/src/main.rs`) es del subagente cuyo nombre empieza el crate en la tabla. Si hay duda, decide el director y lo anota aquí.

## Flujo de trabajo por función (siempre en este orden)

1. **Ficha.** `arquitecto` crea `docs/fichas/F-NNN-nombre.md` a partir de `docs/fichas/PLANTILLA.md`. Incluye criterios de aceptación verificables, mensajes del contrato afectados y los subagentes implicados.
2. **Contrato.** Si la ficha cambia `proto/`, `arquitecto` propone el cambio y `seguridad-acceso` lo revisa. Nadie implementa contra un contrato no aprobado. Los cambios son compatibles hacia atrás (solo campos nuevos con números nuevos) salvo que un ADR diga lo contrario.
3. **Implementación en paralelo.** El director lanza a los especialistas de la ficha **a la vez**, cada uno con `isolation: worktree`. Cada uno toca solo sus carpetas.
4. **Pruebas en paralelo.** `qa-pruebas` escribe las pruebas de aceptación desde la ficha, sin mirar la implementación, al mismo tiempo que el paso 3.
5. **Revisión.** `revisor-seguridad` revisa el diff completo con contexto limpio y escribe `docs/revisiones/F-NNN.md` con hallazgos `BLOQUEANTE` / `IMPORTANTE` / `MENOR`. Si hay un `BLOQUEANTE`, se vuelve al paso 3.
6. **Integración.** El director fusiona los worktrees, ejecuta todas las puertas de calidad y marca la ficha como `integrada` en `docs/backlog.md`.
7. **Documentación.** `documentador` actualiza los manuales afectados.

Los comandos `/nueva-funcion F-NNN`, `/revisar F-NNN` e `/integrar F-NNN` automatizan este flujo.

## Puertas de calidad (todas obligatorias antes de integrar)

```
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo +nightly fuzz run decodificar_mensaje -- -max_total_time=600   # crates/protocolo
python prototipo-python/pruebas/prueba_integracion.py                  # el oráculo sigue verde
pruebas de aceptación de la ficha (pruebas/aceptacion/F-NNN*)
CI verde en Windows, Linux y macOS
```

## Reglas firmes

- **Ningún subagente edita fuera de sus carpetas.** Si necesita un cambio ajeno, lo pide en su informe final y el director lo encarga al dueño.
- **El servidor es la única autoridad del tiempo.** El cliente solo muestra la cuenta regresiva y se detiene por su cuenta únicamente si pierde la red y vence su reloj local.
- **La grabación es evidencia.** Nunca se reescribe ni se borra una captura. Cada imagen entra en el manifiesto con su SHA-256, el hash anterior y la hora del servidor. Los huecos (sin red, pantalla segura de UAC) se registran, no se ocultan.
- **`unsafe` solo en los módulos de plataforma**, con un comentario `// SAFETY:` que explique la invariante.
- **Nada de secretos en el repositorio.** Las claves de aula y los certificados de prueba se generan en tiempo de prueba.
- **Privacidad.** El alumno debe ver siempre cuándo se le graba. Ninguna función puede ocultar el indicador de grabación.
- **Idioma.** Identificadores de código en inglés. Comentarios, documentación, mensajes de interfaz, fichas y commits en español.
- **El prototipo en Python no se modifica.** Solo se lee y se ejecuta para comparar comportamiento.

## Definición de terminado de una ficha

Todos los criterios de aceptación tienen una prueba automatizada que pasa. Las puertas de calidad están en verde. La revisión no tiene hallazgos `BLOQUEANTE`. El manual está actualizado. La ficha figura como `integrada` en `docs/backlog.md`.
