# F-004 · Vista y control remoto

- **Estado:** en revisión
- **Fase:** 1
- **Paridad con Veyon:** parcial (falta elegir monitor, video fluido y Ctrl+Alt+Supr)

## Objetivo
Desde una pantalla ampliada, el docente maneja el ratón y el teclado del equipo del alumno.

## Criterios de aceptación

1. C1 — El alumno ve que el docente está controlando su equipo, se grabe o no, y no puede ocultar el aviso.
2. C2 — El aviso está a la vista al menos 1 s antes de que el equipo obedezca; lo que llegue antes se descarta.
3. C3 — Si el docente suelta el control, cierra la vista o se pierde la conexión, el control termina en pocos
   segundos y no queda ninguna tecla ni botón pulsado.
4. C4 — Las posiciones son relativas al escritorio completo, así que coinciden con la imagen que ve el docente.
5. C5 — Los caracteres llegan como texto, sin depender de la distribución del teclado del alumno; los atajos
   llegan como teclas físicas.
6. C6 — Solo Windows. En los demás sistemas el equipo ignora las órdenes.
7. C7 — Durante una sesión, el inicio y el fin del control constan en la auditoría firmada (también los de la
   vista y el bloqueo). Si no se puede anotar, no se envía nada.

Pruebas: C2 y C3 en `crates/agente/tests/with_server.rs` (con teclado simulado) y `crates/agente/src/control.rs`;
la tabla de teclas en `crates/agente/src/windows/input.rs`. C1 y C4 se comprobaron con las dos aplicaciones.
Falta una revisión de seguridad independiente y probar el teclado entre dos equipos.

## Contrato (`proto/`)
Sin cambios de esquema: `InputEvent` por el canal de control. **Convenciones nuevas, pendientes de que
`arquitecto` las revise:**

- un `InputEvent` sin evento significa «el docente sigue teniendo el control» (la consola envía uno cada
  segundo y el agente lo da por soltado a los 4 s);
- `Wheel.dx` y `dy` son muescas de rueda; positivo hacia la derecha y hacia abajo;
- `Key.text` no vacío escribe esos caracteres e ignora `usb_hid_usage`.

## Reparto
Implementado por la sesión principal: `crates/{agente,servidor}`, `apps/{consola,alumno}`.

## Límites
- La imagen son fotos sucesivas (unas pocas por segundo), no video.
- No llega a programas abiertos como administrador, ni al aviso de UAC, ni a Ctrl+Alt+Supr.
- La tecla Windows y Alt+Tab los atiende también el equipo del docente.
- El control consta en la auditoría solo si había una sesión en curso; no se anota qué se pulsó.
