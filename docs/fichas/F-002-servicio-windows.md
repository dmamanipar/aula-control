# F-002 · Servicio de Windows y agente por sesión de usuario

- **Estado:** en curso (etapa 1 de 2)
- **Fase:** 1
- **Paridad con Veyon:** sí (servicio de Veyon)

## Objetivo
El programa del alumno arranca solo y no se puede dejar cerrado sin permisos de administrador.

## Etapa 1: arrancar y mantener abierto

1. C1 — Un servicio `LocalSystem` de arranque automático abre el programa del alumno en cada sesión con un
   usuario delante, con los permisos de ese usuario.
2. C2 — Si el programa se cierra, vuelve a abrirse en pocos segundos; si falla repetidamente, se reintenta más
   despacio, sin abandonar.
3. C3 — Un usuario sin privilegios no puede detener el servicio ni modificar el programa instalado.
4. C4 — Abierto por el servicio no muestra ventana hasta que haya algo que mostrar; si no puede arrancar, muestra
   el motivo. El aviso de grabación, vista o control no cambia.
5. C5 — Al detener o desinstalar el servicio se cierra lo que abrió.

Pruebas: C2 y C5 en `crates/agente/src/windows/supervisor.rs`. C4 se comprobó con la aplicación.
**C1 y C3 no se han probado:** requieren instalar el servicio como administrador en un equipo.

## Etapa 2 (pendiente): custodia de la clave
La clave del equipo debe quedar solo al alcance del servicio, que mantendría la conexión con el servidor y se
comunicaría con la ventana por una tubería con nombre limitada al usuario de la sesión. Cambia el reparto entre
servicio y agente, así que necesita un ADR de `arquitecto`. Hasta entonces el hallazgo I7 sigue abierto.

## Contrato (`proto/`)
Sin cambios.

## Reparto
Implementado por la sesión principal: `crates/agente`, `apps/alumno`, `empaquetado/`.

## Límites
- El alumno aún puede cerrar el programa; vuelve a los pocos segundos y el corte consta en la evidencia (F-001).
- Puede leer `equipo\key.pem` (etapa 2).
- Un usuario administrador puede detener el servicio.
- No captura ni controla el escritorio seguro (F-013).
- Instalación a mano; el MSI corresponde a F-007.
