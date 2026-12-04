# F-006 · Bloquear pantalla y enviar mensajes

- **Estado:** en revisión
- **Fase:** 1
- **Paridad con Veyon:** sí (bloquear pantalla, enviar mensaje de texto)

## Objetivo
El docente bloquea y desbloquea las pantallas, y envía un texto, a todos los equipos o a los seleccionados.

## Criterios de aceptación

1. C1 — Al bloquear, el alumno ve una pantalla de bloqueo hasta que el docente desbloquea.
2. C2 — Si se está grabando, la pantalla de bloqueo lo indica.
3. C3 — Un equipo que se reconecta conserva el bloqueo si el docente no lo quitó.
4. C4 — Si pierde el servidor durante 2 minutos, el equipo se desbloquea solo.
5. C5 — El mensaje aparece aunque la ventana esté oculta o se esté grabando, hasta que el alumno pulsa «Entendido».
6. C6 — Los textos vacíos o de más de 500 caracteres se rechazan.

Pruebas: C1, C3, C4, C5 y C6 en `crates/agente/tests/with_server.rs`. C2 se comprobó a mano con las dos
aplicaciones en modo de prueba. **La pantalla completa del bloqueo no se ha probado.** Falta la revisión de seguridad.

## Contrato (`proto/`)
Sin cambios: `Lock` y `TextMessage` por el canal de control.

## Reparto
Implementado por la sesión principal: `crates/{servidor,agente}`, `apps/{consola,alumno}`.

## Límites
El bloqueo es una ventana a pantalla completa que se mantiene al frente; **no intercepta el teclado**:

- Ctrl+Alt+Supr y el administrador de tareas permiten salir.
- Cubre un solo monitor.

Impedirlo requiere el servicio del sistema (F-002) y código de plataforma.

## Casos límite
- Reinicio del servidor: los bloqueos viven en memoria; al reconectar, los equipos quedan desbloqueados.
- Equipo desconectado: no se puede bloquear ni enviarle mensajes; sí queda anulado un bloqueo anterior.

## Pendiente
Registrar bloqueos y mensajes en la auditoría persistente.

## Revisión
Durante una sesión, el inicio y el fin del bloqueo constan en la auditoría firmada (`docs/revisiones/F-003-a-F-010.md`, B1).
