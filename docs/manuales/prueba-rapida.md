# Prueba rápida (versión en desarrollo)

Todavía no hay instaladores. Para generar de una vez las carpetas del docente y de cada alumno (equivale a los pasos 1 y 2):

```powershell
powershell -ExecutionPolicy Bypass -File empaquetado\windows\preparar-prueba.ps1 -Equipos PC-01,PC-02
```

## 1. Compilar

Requiere Rust 1.89 o posterior y Node 20.19 o posterior. Desde la carpeta del proyecto, en PowerShell:

```powershell
cargo build --release
cd apps\alumno; npm install; npx tauri build --no-bundle; cd ..\..
cd apps\consola; npm install; npx tauri build --no-bundle; cd ..\..
```

## 2. Crear los certificados del aula (una sola vez)

```powershell
.\target\release\aula.exe pki crear $HOME\aula\pki
.\target\release\aula.exe pki alta $HOME\aula\pki PC-01
```

Repita `alta` con un nombre distinto por cada equipo. **`pki\ca.key` no debe salir del equipo del docente.**

**Proteja las claves.** Quien lea `ca.key` o `pki\servidor` puede hacerse pasar por el docente y controlar los
equipos. El guion de preparación deja la carpeta `docente` solo para el usuario que lo ejecuta y los
administradores; si la copia a otro equipo o crea las claves a mano, restrinja los permisos usted. Los alumnos
no deben usar la cuenta de Windows del docente. Guarde `ca.key` aparte (por ejemplo, en una memoria) cuando no
esté dando de alta equipos.

## 3. Equipo del docente

Abra el puerto UDP 9500 (PowerShell como administrador):

```powershell
New-NetFirewallRule -DisplayName "Aula Control" -Direction Inbound -Protocol UDP -LocalPort 9500 -Action Allow
```

Abra la consola `aula-consola.exe` de la carpeta `docente` generada. Usa `pki\servidor` y guarda en `datos`, ambas junto al ejecutable.

## 4. Equipo del alumno

Copie en una carpeta:

- `apps\alumno\src-tauri\target\release\aula-alumno.exe`;
- la carpeta `pki\equipos\PC-01`, renombrada a `equipo`;
- un archivo `servidor.txt` con la dirección del docente, por ejemplo `192.168.1.10:9500`.

Ejecute `aula-alumno.exe`. Necesita WebView2 y el redistribuible de Visual C++.

### Arranque automático con el servicio (opcional)

En la carpeta del alumno, con PowerShell **como administrador**:

```powershell
.ula-agente.exe instalar
```

Copia el programa a `C:\Program Files\Aula Control` e instala el servicio **Aula Control · Agente**. Desde entonces
el programa del alumno se abre solo en cada sesión, sin ventana hasta que haga falta, y si se cierra vuelve a
abrirse. Antes de instalar, cierre el que esté abierto a mano. Para actualizar, repita `instalar` desde la carpeta
nueva. Para quitarlo:

```powershell
.ula-agente.exe desinstalar
```

Pruébelo primero en un solo equipo. Los fallos del servicio quedan en `servicio.log`, en la carpeta instalada.

## 5. Uso de la consola del docente

Los botones actúan sobre **todos** los equipos, o solo sobre los marcados en la lista.

| Botón | Efecto |
|---|---|
| Pedir formulario | abre en los alumnos el formulario de código y nombre |
| Iniciar | sesión con los minutos y el intervalo indicados; avisa de quien no se registró |
| Ampliar | añade minutos a las sesiones en curso |
| Finalizar | termina antes de tiempo (pide un segundo clic) |
| Enviar archivo | elige un archivo (hasta 2 GB) y lo pone en la lista de los alumnos |
| Bloquear / Desbloquear | cubre la pantalla del alumno con el texto indicado |
| Enviar (mensaje) | muestra un texto hasta que el alumno pulsa Entendido |
| Pedir entrega / Cerrar entrega | los alumnos eligen y envían sus archivos |
| Abrir entregas | abre la carpeta de lo recibido |
| Ver pantallas | muestra en miniatura las pantallas; un clic amplía una |
| Tomar el control | en una pantalla ampliada, maneja el ratón y el teclado de ese equipo |
| Abrir grabaciones | abre la carpeta de evidencias |

Con sesiones en curso, cerrar la ventana solo la minimiza. En el alumno, la franja de grabación se puede
arrastrar a otro sitio de la pantalla. Al terminar la sesión la ventana del alumno se oculta sola a los
5 segundos; el programa sigue conectado y reaparece cuando se le pide algo.

**Archivos.** Nada se descarga solo: cada alumno pulsa **Descargar** (durante la grabación, con el botón
**Archivos** de la franja). Se guardan en `Descargas\Aula Control` sin reemplazar archivos existentes.
La consola muestra cuántos equipos lo descargaron. Un equipo que no estaba conectado no lo recibe, y al
reiniciar el servidor hay que volver a enviarlo. Mientras queden archivos sin descargar, la ventana del
alumno no se oculta.

**Bloqueo.** Es una ventana a pantalla completa: no impide Ctrl+Alt+Supr ni cubre un segundo monitor. Si el
equipo pierde al docente (red caída o consola cerrada) durante 2 minutos, se desbloquea solo.

**Entregas.** Se indican las instrucciones, los tipos permitidos (vacío = todos) y el máximo por alumno. Cada
archivo queda en `datos\entregas\AAAA-MM-DD\HHMMSS_…\equipo_codigo_nombre\` y volver a entregar no reemplaza
lo anterior. Los programas y accesos directos (`.exe`, `.lnk`, `.js`…) se rechazan salvo que escriba su
extensión en los tipos permitidos; lo recibido queda marcado como venido de la red. Pida antes el formulario para que la carpeta lleve el nombre del alumno. Al reiniciar el
servidor hay que pedir la entrega otra vez.

**Ver pantallas.** Las imágenes se renuevan solas y no se guardan. Mientras el docente mira, cada alumno ve el
aviso «El docente está viendo su pantalla», se grabe o no; desaparece pocos segundos después de dejar de mirar.

**Control remoto.** Con una pantalla ampliada, pulse **Tomar el control**: el alumno ve «El docente está
controlando su equipo» y, un segundo después, su equipo obedece. Para terminar, pulse **Soltar el control** o
**Cerrar**. No funciona sobre programas abiertos como administrador, el aviso de UAC ni Ctrl+Alt+Supr, y la
imagen se renueva unas pocas veces por segundo. Solo equipos Windows.

**Abrir webs y programas.** Escriba una dirección (sin `http` se usa `https`) o elija un programa. La lista de
programas está en `datos\programas.txt`, con líneas `Nombre = programa`: un nombre como `notepad.exe` o la ruta
completa en el equipo del alumno. Se crea al abrir la consola por primera vez y puede editarla sin reiniciar. La
consola no puede saber si el equipo logró abrirlo.

**Energía.** Reiniciar, apagar y cerrar sesión piden un segundo clic; el alumno recibe un aviso y 30 segundos
para guardar, y **Cancelar la orden** la anula en ese plazo. No se fuerza el cierre de programas con trabajo sin
guardar. Solo los reciben equipos con una sesión de Windows abierta.

**Encender.** Requiere activar Wake-on-LAN en la BIOS y en la tarjeta de red, red cableada y la misma red que el
docente. El equipo debe haberse conectado antes al menos una vez (su dirección queda en
`datos\equipos-mac.txt`). Seleccione los equipos apagados y pulse **Encender**.

Sin interfaz gráfica sigue disponible `aula-servidor <datos> <pki\servidor>`, con órdenes escritas.
No abra la consola y `aula-servidor` a la vez.

**Qué consta en la evidencia.** Si durante una sesión el docente mira la pantalla, toma el control o la bloquea,
queda anotado con su inicio y su fin en la auditoría de `sesion.json`, que va firmado.

Si durante una sesión se pierde un equipo (red caída o programa cerrado), el manifiesto recoge «conexión perdida
con el equipo» y, al volver, «equipo reconectado» con el tiempo transcurrido. Las capturas que el equipo guardó
durante un corte de red llegan después, marcadas como diferidas. Cada equipo puede guardar como mucho las
capturas que caben en el tiempo transcurrido más un margen; un exceso se rechaza y queda como `capture_limit` en
la auditoría.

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

- El alumno puede terminar el proceso desde el administrador de tareas. Con el servicio vuelve a abrirse a los
  pocos segundos; sin él, no.
- El formulario cubre un solo monitor.
- Sin el servicio, no arranca solo con Windows.
- No abra dos copias del programa en el mismo equipo: se desconectan entre sí.
- La firma de la evidencia prueba qué recibió el servidor y cuándo, **no** que fuera la pantalla real: un alumno
  con conocimientos puede usar la clave de su equipo en un programa modificado. Cerrar ese hueco requiere F-002.
