# F-009 · Abrir programas y páginas web en los equipos

- **Estado:** en revisión
- **Fase:** 2
- **Paridad con Veyon:** sí (iniciar aplicación, abrir sitio web)

## Objetivo
El docente abre una página web o un programa en todos los equipos o en los seleccionados.

## Criterios de aceptación

1. C1 — La página se abre en el navegador del alumno. Solo se admiten direcciones `http` y `https`; sin
   esquema se entiende `https`.
2. C2 — Solo se pueden abrir los programas de la lista del aula, `programas.txt` en la carpeta de datos del
   servidor (`Nombre = programa`, uno por línea).
3. C3 — El equipo rechaza direcciones de otro tipo y rutas relativas o de red.
4. C4 — Durante una sesión, cada apertura consta en la auditoría firmada.

Pruebas: C1 a C4 en `crates/agente/tests/with_server.rs`, `crates/servidor/src/actions.rs` y
`crates/protocolo/src/names.rs`, con un sistema simulado. **No se ha comprobado que Windows abra realmente la
página o el programa.** Falta la revisión de seguridad.

## Contrato (`proto/`)
Sin cambios: `OpenUrl` y `LaunchApp` por el canal de control. No se envían argumentos.

## Reparto
Implementado por la sesión principal: `crates/{protocolo,servidor,agente}`, `apps/{consola,alumno}`.

## Límites
- El equipo no responde si pudo abrirlo: el contrato no tiene mensaje para ello.
- La lista se comprueba en el servidor; el equipo confía en el servidor autenticado.
- Solo Windows. Se abre con los permisos del alumno.
