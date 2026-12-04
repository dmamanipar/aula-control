# ADR-0001 · Núcleo en Rust, consola en Tauri 2, transporte QUIC con mTLS

- **Estado:** aceptado
- **Fecha:** 2026-12-04

## Contexto
Aula Control debe igualar a Veyon (servicio que el alumno no puede detener, captura y control en Windows, Linux y macOS, decenas de equipos por aula) y añadir sesiones cronometradas con evidencias verificables. El prototipo en Python valida el flujo, pero no sirve como servicio privilegiado ni rinde para 40 pantallas.

## Opciones consideradas
1. Python + Tkinter/Qt: rápido de escribir; pobre como servicio y en captura.
2. C++20 + Qt 6, como Veyon: probado, pero sin seguridad de memoria en un proceso con privilegios de SYSTEM.
3. **Rust + Tauri 2**: nativo y seguro en memoria. RustDesk demuestra que la captura y la entrada multiplataforma son viables en Rust.
4. C# .NET 10 + WPF/Avalonia: excelente en Windows, débil en Linux y macOS.
5. Go + WebRTC (Pion) + consola web: cómodo, pero la captura rápida exige cgo y el control de calidad de WebRTC no está pensado para una LAN con 40 flujos.

## Decisión
Opción 3:
- Rust (tokio) para el servicio, el agente y el servidor de aula;
- Tauri 2 + TypeScript + Svelte para la consola y la ventana del alumno;
- QUIC (quinn) + TLS 1.3 mutuo (rustls) con mensajes Protocol Buffers (prost);
- SQLite (sqlx) en el servidor.

## Consecuencias
- Una sola lengua para agente, servidor y backend de la consola. El compilador detecta muchos errores antes de ejecutar, lo que encaja bien con el desarrollo por agentes.
- Curva de aprendizaje de Rust para el equipo.
- WebCodecs para H.264 en la consola no está garantizado en WebKitGTK: se necesita un respaldo MJPEG en Linux.
- Si el despliegue resultara ser solo Windows y el equipo dominara C#, reevaluar con un ADR nuevo.
