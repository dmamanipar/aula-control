# F-001 · Registro, sesión cronometrada y grabación de evidencias

- **Estado:** en curso
- **Fase:** 1
- **Paridad con Veyon:** no (función propia)

## Objetivo
El docente identifica a cada participante con un formulario, inicia una sesión con un tiempo fijado (ampliable) y el sistema graba capturas de cada pantalla durante toda la sesión como evidencia verificable.

## Criterios de aceptación
1. **C1** — Con «Enviar formulario», la ventana del alumno muestra en ≤ 2 s un formulario modal que no se puede cerrar, con «Código» y «Nombre completo».
2. **C2** — El servidor rechaza un registro con código vacío o con un nombre de menos de dos palabras, y el formulario muestra el motivo.
3. **C3** — El servidor rechaza iniciar sesión en un equipo sin registro y devuelve el equipo y el motivo.
4. **C4** — Una sesión de D minutos se cierra sola a los D·60 s ± 1 s (medido en el servidor).
5. **C5** — Ampliar M minutos mueve la hora de fin exactamente M·60 s. La cuenta regresiva del alumno refleja el nuevo valor en ≤ 2 s y la ampliación queda en auditoría (quién, cuándo, M).
6. **C6** — Con un intervalo de I s, el número de capturas al cerrar es ⌊D·60/I⌋ + 1 ± 1, y no se guarda ninguna captura fuera de la sesión.
7. **C7** — `manifiesto.jsonl` tiene una línea por captura con `sha256` y `sha256_anterior` encadenados. Al cerrar existe `manifiesto.sig`, verificable con la clave pública del servidor. Alterar, borrar o reordenar una imagen hace fallar `aula evidencias verificar`.
8. **C8** — Si se corta la red del agente 10 s a mitad de sesión, la sesión sigue en el servidor. Al reconectar, el agente recibe el tiempo restante y las capturas del corte llegan marcadas como `diferida`.
9. **C9** — Si el servidor se reinicia a mitad de sesión, al volver retoma la sesión con la misma hora de fin.
10. **C10** — Con la red cortada, el agente deja de capturar como máximo 5 s después de vencer su reloj local.
11. **C11** — Mientras dura la sesión, el indicador de grabación es visible en la pantalla del alumno.

## Contrato (`proto/`)
Usa `RegistrationRequest`, `RegistrationSubmit`, `RegistrationResult`, `SessionStart`, `SessionTime`, `SessionEnd`, `Capture`, `CaptureAck` y `CaptureGap` de `proto/aula/v1/aula.proto` (v1 inicial).

Cambio aprobado (2026-12-04): `CaptureAck.rejected_reason = 4`, para que el agente no reenvíe una captura rechazada.

## Reparto
| Subagente | Qué hace | Carpetas |
|---|---|---|
| seguridad-acceso | Canal de control y de capturas sobre QUIC con mTLS; framing | `crates/protocolo`, `crates/seguridad` |
| servidor-sesiones | Registro, motor de sesiones, reloj, evidencias, `aula evidencias verificar` | `crates/servidor`, `crates/cli` |
| agente-windows | Captura DXGI en el agente; lanzar la ventana del alumno | `crates/agente/src/windows`, `crates/captura/src/windows` |
| video-captura | Codificación JPEG de evidencias con calidad fija | `crates/video`, `crates/captura/src/comun` |
| consola-ui | Panel de sesión en la consola; formulario y cuenta regresiva del alumno | `apps/consola`, `apps/alumno` |
| qa-pruebas | Pruebas C1–C11, escenario en el simulador y el oráculo | `pruebas/` |

## Casos límite
- Ampliar en el último segundo: la ampliación gana si el servidor la recibe antes de cerrar.
- Reloj del cliente adelantado 10 min: no afecta a C4 ni C6, porque el servidor manda.
- Dos ampliaciones simultáneas desde dos consolas: se suman ambas y las dos quedan en auditoría.

## Diferencias con el prototipo Python
- Manifiesto encadenado y firmado (el prototipo solo guarda CSV y `sesion.json`).
- La sesión sobrevive a un reinicio del servidor (en el prototipo se pierde).

## Preguntas abiertas
- Retención por defecto de las evidencias (¿90 días?): la decide la institución.

## Avance (2026-12-04)

Hecho y probado sin red ni interfaz: framing del contrato (`crates/protocolo`), registro, motor de sesiones, evidencias firmadas (`crates/servidor`) y `aula evidencias verificar` (`crates/cli`).

| Criterio | Estado |
|---|---|
| C2, C3, C4, C5, C7 | cubiertos por pruebas en el servidor (falta la parte de formulario de C2 y la cuenta regresiva de C5) |
| C6, C8, C9 | solo la parte del servidor |
| C1, C10, C11 | pendientes (agente e interfaz del alumno) |

También: certificados del aula y TLS mutuo (`crates/seguridad`), canales QUIC (`crates/protocolo`) y servicio de red del servidor (`crates/servidor/src/net.rs`), probados con un agente simulado.

Después: captura en Windows, JPEG, lógica del agente (`crates/agente`) y ventana del alumno (`apps/alumno`). Probado de punta a punta en un solo equipo con la ventana en modo de prueba.

Estado de los criterios que faltaban:

| Criterio | Estado |
|---|---|
| C1, C2, C11 | implementados; el bloqueo a pantalla completa no se ha probado y cubre un solo monitor |
| C5, C8, C10 | con pruebas automáticas del agente contra el servidor |

Pendiente: consola gráfica del docente, pruebas de aceptación en `pruebas/`, revisión de seguridad, CI de `apps/alumno`.

## Desviaciones por confirmar
- La consola gráfica (`apps/consola`) lleva el servidor dentro; ADR-0002 pide un servicio aparte con API HTTPS. Con sesiones en curso, cerrar la ventana solo la minimiza.
- La captura usa GDI, no DXGI como indica ADR-0001; basta para capturas periódicas.
- El agente corre dentro de la ventana del alumno hasta que exista el servicio (F-002): hoy el alumno puede terminarlo.

## Decisiones tomadas al implementar (por confirmar)
- `sha256_anterior` es el hash de la **línea anterior** del manifiesto, no de la imagen anterior: así la cadena protege también horas y marcas.
- La firma cubre `manifiesto.jsonl` y `sesion.json`.
- Tras registrar el cierre hay 5 s de margen antes de sellar, y se admite 1 s de latencia sobre la hora de fin.
- Las capturas diferidas que llegan **después del sellado se rechazan**. Si un corte dura hasta pasado el fin de la sesión, esas capturas se pierden. Decidir si se quiere un margen mayor o un anexo firmado.
- La hora de una captura se calcula como hora de recepción menos (envío − captura) según el reloj del equipo, para que un reloj desfasado no afecte.

## Límites conocidos
- Los formularios pendientes están en memoria: tras reiniciar el servidor hay que pedirlos de nuevo.
- El alta de equipos es manual (copiar archivos) y no hay revocación de certificados.
- `ca.key` permite dar de alta equipos: no debe copiarse a los equipos de los alumnos.
- Quien tenga administrador en un equipo puede extraer su certificado y enviar capturas falsas de ese equipo; no hay límite de ritmo.
- `rustls` marca obsoleto el proveedor `ring` (sin algoritmos poscuánticos).
- Un corte de energía entre escribir el manifiesto y la base de datos puede duplicar una captura al reenviarse; una línea a medio escribir impide seguir añadiendo en esa sesión.
- En Windows la clave privada hereda los permisos de la carpeta de datos: el instalador debe restringirla.

## Cómo probarlo (provisional)

```
aula pki crear pki
aula pki alta pki PC-01
aula-servidor datos pki/servidor 0.0.0.0:9500
cargo run -p aula-servidor --example agente_simulado -- pki/equipos/PC-01 127.0.0.1:9500 A-1 "Ana Ruiz"
```

En la consola del servidor: `formulario PC-01`, `iniciar PC-01 1 5`, `ampliar PC-01 1`, `finalizar PC-01`. El servidor usa el puerto **UDP** 9500. El agente simulado no captura la pantalla ni reconecta; para la ventana real ver `docs/manuales/prueba-rapida.md`.

## Revisión de seguridad (I5 e I6)
- Una sesión admite las capturas que caben en el tiempo transcurrido (más un 10 % y 20 de margen) y 500
  huecos de cada origen.
- La pérdida y la recuperación de la conexión durante una sesión se anotan en el manifiesto.
- Si el servidor se detiene de golpe no hay anotación de pérdida, solo la de reconexión.
