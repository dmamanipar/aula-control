# F-003 · Mosaico de pantallas por aula

- **Estado:** en revisión
- **Fase:** 1
- **Paridad con Veyon:** sí (vista de equipos en miniatura)

## Objetivo
El docente ve en miniatura las pantallas de todos los equipos o de los seleccionados, y puede ampliar una.

## Criterios de aceptación

1. C1 — Con el mosaico abierto, cada miniatura se renueva sola cada 2 s aproximadamente.
2. C2 — El alumno ve que el docente está viendo su pantalla, **también sin grabación**, y no puede ocultar el aviso.
3. C3 — El aviso se pide mostrar antes de tomar la primera imagen: la primera petición no devuelve ninguna.
4. C4 — Al cerrar el mosaico, el aviso desaparece en unos segundos y no se toman más imágenes.
5. C5 — Las miniaturas no se guardan en disco ni forman parte de la evidencia, y no retrasan las capturas de sesión.
6. C6 — El servidor descarta imágenes que no pidió.

Pruebas: C1, C3 y C4 en `crates/agente/tests/with_server.rs`; el escalado en `crates/video`. C2 se comprobó con las
dos aplicaciones. Falta la revisión de seguridad y probar con 40 equipos.

## Contrato (`proto/`)
Sin cambios: `ThumbnailRequest` (control) y `Thumbnail` (medios).

## Reparto
Implementado por la sesión principal: `crates/{video,servidor,agente}`, `apps/{consola,alumno}`.

## Límites
- Son imágenes sueltas, no video: no sirve para seguir movimiento.
- La imagen abarca todos los monitores del equipo.
- Quién miró y cuándo queda solo en el registro del programa, no en la auditoría persistente.
