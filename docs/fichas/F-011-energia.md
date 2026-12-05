# F-011 · Encender, reiniciar, apagar y cerrar sesión

- **Estado:** en revisión
- **Fase:** 2
- **Paridad con Veyon:** sí (encender, reiniciar, apagar, cerrar sesión)

## Objetivo
El docente enciende, reinicia, apaga o cierra la sesión de Windows de todos los equipos o de los seleccionados.

## Criterios de aceptación

1. C1 — El alumno ve un aviso con el plazo antes de que se ejecute la orden (entre 10 segundos y 10 minutos).
2. C2 — El docente puede cancelar mientras no venza el plazo.
3. C3 — La consola pide confirmar antes de reiniciar, apagar o cerrar sesión.
4. C4 — Para encender, el servidor recuerda la dirección física (MAC) de cada equipo que se ha conectado y envía
   el paquete de encendido por la red local.
5. C5 — Durante una sesión, la orden y la cancelación constan en la auditoría firmada.

Pruebas: C1, C2 y C5 en `crates/agente/tests/with_server.rs`; C4 (lectura de la MAC y formato del paquete) en
`crates/servidor/src/actions.rs`; C3 es de la consola, sin prueba automática. **No se ha apagado, reiniciado ni
encendido ningún equipo real.** Falta la revisión de seguridad.

## Contrato (`proto/`)
Sin cambios: `PowerAction`. Convención nueva: `ACTION_UNSPECIFIED` cancela la orden pendiente. El encendido no
usa el contrato; la MAC se toma de la tabla ARP del servidor y se guarda en `equipos-mac.txt`.

## Reparto
Implementado por la sesión principal: `crates/{servidor,agente}`, `apps/{consola,alumno}`.

## Límites
- Las órdenes las ejecuta el programa del alumno: un equipo sin sesión de usuario abierta no las recibe.
- No se fuerza el cierre de programas con trabajo sin guardar; Windows puede detener el apagado.
- El encendido exige activar Wake-on-LAN en la BIOS y la tarjeta de red, red cableada y la misma subred (se
  supone una máscara /24 además de la difusión general).
- Solo Windows.
