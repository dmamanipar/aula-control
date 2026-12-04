# F-010 · Recolectar archivos (entregas)

- **Estado:** en revisión
- **Fase:** 2
- **Paridad con Veyon:** sí (recoger archivos)

## Objetivo
El docente pide una entrega a todos los equipos o a los seleccionados; cada alumno elige qué archivos enviar.

## Criterios de aceptación

1. C1 — La petición, con sus indicaciones y límites, aparece en la ventana de cada equipo elegido.
2. C2 — Nada sale del equipo sin que el alumno elija los archivos.
3. C3 — El archivo guardado es idéntico al enviado (SHA-256) y no reemplaza ninguna entrega anterior.
4. C4 — El servidor rechaza extensiones no permitidas, el exceso sobre el tamaño total, más de 50 archivos por equipo,
   nombres peligrosos y envíos sin entrega abierta.
5. C5 — Cada entrega queda en una carpeta por alumno, con una línea en `entregas.jsonl`.
6. C6 — El alumno ve si el servidor recibió cada archivo; el docente, cuántos recibió de cada equipo.

Pruebas: C1–C5 en `crates/agente/tests/with_server.rs`. C6 se comprobó con las dos aplicaciones.
**El cuadro de Windows para elegir archivos no se ha probado.** Falta la revisión de seguridad.

## Contrato (`proto/`)
No cambia el esquema. Se reutilizan los mensajes así (**convención nueva, a revisar por `arquitecto`**):

1. servidor → agente, control: `FileCollectRequest`. Con `collect_id` vacío significa que la entrega se cerró.
2. agente → servidor, control: `FileOffer` anuncia un archivo que quiere entregar.
3. servidor → agente, control: `FileRequest` lo acepta, o `FileError` lo rechaza.
4. agente → servidor, **stream bidireccional nuevo**: `FileChunk`... `FileDone`.
5. servidor → agente, por el mismo stream: `FileDone` confirma que quedó guardado.

## Reparto
Implementado por la sesión principal: `crates/{protocolo,servidor,agente}`, `apps/{consola,alumno}`.

## Casos límite
- Corte de red a mitad: se descarta lo parcial y el alumno vuelve a entregar.
- Reinicio del servidor: la entrega abierta se pierde (los archivos ya recibidos se conservan); hay que pedirla otra vez.
- Una entrega nueva sustituye a la anterior del mismo equipo.

## Pendiente
- Firmar el registro de entregas como se hace con las capturas.
- Guardar la entrega abierta en la base de datos.

## Revisión
Sin tipos indicados se rechazan programas y accesos directos; lo recibido se marca como venido de la red
(`docs/revisiones/F-003-a-F-010.md`, I4).
