# Prueba rápida (versión en desarrollo)

Todavía no hay instaladores ni consola gráfica: el docente escribe órdenes en una consola.

## 1. Compilar

Requiere Rust 1.89 o posterior y Node 20.19 o posterior. Desde la carpeta del proyecto, en PowerShell:

```powershell
cargo build --release
cd apps\alumno; npm install; npx tauri build --no-bundle; cd ..\..
```

## 2. Crear los certificados del aula (una sola vez)

```powershell
.\target\release\aula.exe pki crear $HOME\aula\pki
.\target\release\aula.exe pki alta $HOME\aula\pki PC-01
```

Repita `alta` con un nombre distinto por cada equipo. **`pki\ca.key` no debe salir del equipo del docente.**

## 3. Equipo del docente

Abra el puerto UDP 9500 (PowerShell como administrador):

```powershell
New-NetFirewallRule -DisplayName "Aula Control" -Direction Inbound -Protocol UDP -LocalPort 9500 -Action Allow
```

Arranque el servidor:

```powershell
.\target\release\aula-servidor.exe $HOME\aula\datos $HOME\aula\pki\servidor
```

## 4. Equipo del alumno

Copie en una carpeta:

- `apps\alumno\src-tauri\target\release\aula-alumno.exe`;
- la carpeta `pki\equipos\PC-01`, renombrada a `equipo`;
- un archivo `servidor.txt` con la dirección del docente, por ejemplo `192.168.1.10:9500`.

Ejecute `aula-alumno.exe`. Necesita WebView2 y el redistribuible de Visual C++.

## 5. Órdenes del docente

| Orden | Efecto |
|---|---|
| `equipos` | lista los equipos y su estado |
| `formulario PC-01` | abre en el alumno el formulario de código y nombre |
| `iniciar PC-01 60 10` | sesión de 60 minutos, una captura cada 10 s |
| `ampliar PC-01 15` | añade 15 minutos |
| `finalizar PC-01` | termina antes de tiempo |

Las capturas quedan en `datos\grabaciones\AAAA-MM-DD\HHMMSS_codigo_nombre\`. Para comprobar que nadie las alteró:

```powershell
.\target\release\aula.exe evidencias verificar <carpeta> --clave $HOME\aula\datos\clave_servidor.pub
```

## Probar en un solo equipo

La ventana del alumno ocupa toda la pantalla y no se cierra. Para ensayar, compílela en modo depuración
(`npx tauri build --debug --no-bundle`) y active el modo de prueba, que deja una ventana normal:

```powershell
$env:AULA_PRUEBA = "1"; .\apps\alumno\src-tauri\target\debug\aula-alumno.exe $HOME\aula\pki\equipos\PC-01 127.0.0.1:9500
```

## Límites actuales

- El alumno puede terminar el proceso desde el administrador de tareas (falta el servicio, F-002).
- El formulario cubre un solo monitor.
- No arranca solo con Windows.
- No abra dos copias del programa en el mismo equipo: se desconectan entre sí.
