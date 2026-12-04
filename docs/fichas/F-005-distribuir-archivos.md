# F-005 · Distribuir archivos con descarga a elección del alumno

- **Estado:** en revisión
- **Fase:** 1
- **Paridad con Veyon:** sí (transferencia de archivos)

## Objetivo
El docente envía un archivo a todos los equipos o a los seleccionados, y cada alumno decide cuándo descargarlo.

## Criterios de aceptación

1. C1 — El archivo enviado aparece en la ventana de cada equipo elegido, con nombre y tamaño.
2. C2 — Nada se descarga sin que el alumno pulse «Descargar».
3. C3 — El archivo descargado es idéntico al enviado (se comprueba su SHA-256) y nunca se abre ni se ejecuta solo.
4. C4 — Un equipo no puede pedir un archivo que no se le ofreció.
5. C5 — El nombre recibido nunca permite escribir fuera de la carpeta de descargas ni pisar un archivo existente.
6. C6 — Una descarga cortada se reanuda desde donde quedó al volver a pulsar «Descargar».
7. C7 — El docente ve cuántos equipos ya lo recibieron.
8. C8 — Mientras se graba, la franja «GRABANDO» sigue visible aunque se abra la lista de archivos.

Pruebas: C1–C5 y C7 en `crates/agente/tests/with_server.rs` y `crates/agente/src/files.rs`. C6 se prueba a partir
de un `.part` preparado, no cortando la red. C8 se comprobó a mano con las dos aplicaciones. Falta la revisión
de seguridad.

## Contrato (`proto/`)
Sin cambios: se usan `FileOffer`, `FileRequest`, `FileError` (canal de control) y `FileChunk`, `FileDone` (canal de archivo).

Por cada descarga el **servidor** abre un stream unidireccional hacia el agente (hasta ahora solo el agente abría streams).

## Reparto
Implementado por la sesión principal: `crates/{protocolo,servidor,agente}`, `apps/{consola,alumno}`.

## Casos límite
- Corte de red a mitad de la descarga: queda un `.part` y se reanuda (C6).
- Reinicio del servidor: los envíos se guardan en memoria, así que hay que volver a enviar el archivo.
- El docente modifica el original tras enviarlo: el servidor distribuye la copia que hizo al enviar.
- Equipo desconectado al enviar: no recibe la oferta; se le vuelve a enviar.

## Diferencias con el prototipo Python
Se admite reanudar descargas y el servidor guarda una copia del archivo.

## Pendiente
- Registrar las entregas en la auditoría persistente.
- Retirar un archivo ya ofrecido.
- Recolección de entregas (F-010).
