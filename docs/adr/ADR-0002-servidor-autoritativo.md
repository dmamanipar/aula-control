# ADR-0002 · Servidor de aula separado y autoritativo

- **Estado:** aceptado
- **Fecha:** 2026-12-04

## Contexto
En Veyon la consola (Master) habla directamente con cada equipo. Aula Control necesita que el tiempo de la sesión y la grabación no dependan de que la consola siga abierta, y que las evidencias se guarden en un solo lugar.

## Opciones consideradas
1. Consola que habla directamente con los equipos, como Veyon.
2. **Servidor de aula como servicio independiente; la consola es un cliente de su API.**

## Decisión
Opción 2:
- el servidor guarda en SQLite el estado de equipos, participantes y sesiones;
- es la única autoridad del tiempo y recibe y verifica todas las capturas;
- la consola se conecta por HTTPS + WebSocket;
- la vista en vivo pasa por el servidor como relé, sin recodificar.

## Consecuencias
- Cerrar o colgar la consola no detiene sesiones ni grabación, y un reinicio del servidor las retoma.
- Varias consolas (docente y supervisor) pueden ver la misma aula.
- La vista en vivo suma un salto de red; en una LAN el coste es de pocos ms. Si molesta, un ADR posterior puede permitir la conexión directa de la consola al agente solo para el video.
