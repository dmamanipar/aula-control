# Aula Control

Sistema cliente-servidor estilo **Veyon** para una red local (LAN). Desde una sola consola permite:

- **Ver y controlar** las PC de la red: miniaturas en vivo y control de ratón y teclado.
- **Identificar a cada participante**: el servidor abre en cada PC un formulario obligatorio para escribir el **código** y el **nombre completo**.
- **Sesiones con tiempo límite controladas desde el servidor**: se fija la duración, se inicia, se puede **ampliar** y se termina sola al cumplirse el tiempo.
- **Grabar capturas de pantalla** de cada PC durante toda la sesión, cada N segundos, ordenadas por fecha y alumno.
- **Enviar archivos** desde el servidor. Cada PC los ve en una lista y los **descarga** cuando quiere.
- Extras: bloquear y desbloquear pantallas, enviar mensajes, reconexión automática y descubrimiento automático del servidor.

---

## 1. Arquitectura

```
┌──────────────────────── SERVIDOR (docente) ────────────────────────┐
│  interfaz.py  (Tkinter)     visor.py (vista/control remoto)        │
│        │  eventos (cola)        ▲                                  │
│        ▼                        │                                  │
│  nucleo.py ── sesiones · reloj (autoridad del tiempo) · grabación  │
│             · archivos · anuncio UDP                               │
└──────┬───────────────────────────────────────────────▲─────────────┘
       │ TCP 9500 (mensajes JSON + datos binarios)      │ UDP 9501 (anuncio)
┌──────▼─────────────────────── CLIENTE (cada PC) ──────┴─────────────┐
│  nucleo.py ── conexión/reconexión · capturas · stream · descargas  │
│  captura.py (mss)   entrada.py (pynput)   interfaz.py (formulario, │
│                                          cuenta regresiva, archivos)│
└─────────────────────────────────────────────────────────────────────┘
```

```
aula_control/
├── common/
│   ├── protocolo.py      # formato de mensajes y conexión
│   └── utilidades.py     # configuración, HMAC, formatos
├── servidor/
│   ├── __main__.py       # python -m servidor
│   ├── nucleo.py         # lógica (sin interfaz)
│   ├── interfaz.py       # consola del docente
│   └── visor.py          # ventana de vista y control remoto
├── cliente/
│   ├── __main__.py       # python -m cliente
│   ├── nucleo.py         # lógica (sin interfaz)
│   ├── interfaz.py       # formulario, tiempo, archivos, bloqueo
│   ├── captura.py        # captura de pantalla
│   └── entrada.py        # aplica ratón y teclado remotos
├── pruebas/prueba_integracion.py
├── iniciar_servidor.bat / iniciar_cliente.bat / *.sh
└── requirements.txt
```

### Protocolo
Cada mensaje lleva: 4 bytes con la longitud de la cabecera, una **cabecera JSON** `{"t": tipo, "d": datos, "n": bytes}` y luego **n bytes binarios** (JPEG o trozo de archivo). Las órdenes y los datos pesados comparten una sola conexión TCP sin pasar por base64.

| Dirección | Mensajes |
|---|---|
| Servidor → Cliente | `reto`, `bienvenida`, `pedir_registro`, `registro_ok`, `sesion_iniciar`, `sesion_tiempo`, `sesion_fin`, `miniatura_pedir`, `stream_iniciar/detener`, `entrada`, `archivo_oferta`, `archivo_inicio/trozo/fin/error`, `mensaje`, `bloquear` |
| Cliente → Servidor | `hola`, `registro`, `captura`, `miniatura`, `frame`, `archivo_pedir`, `archivo_recibido`, `aviso` |

**Autenticación:** el servidor envía un reto aleatorio y el cliente responde con `HMAC-SHA256(clave_del_aula, reto)`. La clave nunca viaja por la red y un cliente con otra clave queda rechazado.

---

## 2. Flujo de trabajo

1. **Arrancar** el servidor y los clientes. Los clientes encuentran solos al servidor y aparecen en la pestaña **Equipos**.
2. **Paso 1 – Identificación:** seleccionar los equipos y pulsar **Enviar formulario**. En cada PC aparece una ventana que no se puede cerrar. El participante escribe su **código** y su **nombre completo**, y la tabla del servidor se actualiza.
3. **Paso 2 – Sesión:** indicar la **duración (minutos)** y **cada cuántos segundos se captura**, y pulsar **▶ Iniciar sesión y grabación**.
   - El botón no funciona si algún equipo seleccionado no completó el formulario.
   - El servidor pide confirmación y muestra la hora de fin.
   - El cliente ve una barra fija con la **cuenta regresiva**, que se pone roja en los últimos 5 minutos.
4. **Ampliar:** indicar los minutos y pulsar **＋ Ampliar tiempo**. El cliente recibe un aviso y su cuenta regresiva se ajusta.
5. **Fin:** la sesión termina **sola** al cumplirse el tiempo, o antes con **■ Finalizar sesión ahora**. El cliente deja de capturar.
6. **Archivos:** **Enviar archivo(s)…**. En cada PC el archivo aparece en *Archivos enviados por el servidor*. El usuario pulsa **⬇ Descargar…**, elige dónde guardarlo y el sistema verifica su integridad con SHA-256.
7. **Control remoto:** doble clic en un equipo o en su miniatura. Para manejar el ratón y el teclado hay que marcar *Permitir control*.

### Cómo se controla el tiempo
- El **servidor es la única autoridad**. Guarda la hora de fin de cada equipo, la revisa cada medio segundo, cierra la sesión al vencer y resincroniza la cuenta regresiva de los clientes cada 20 s.
- Si un cliente se desconecta durante la sesión, la sesión **sigue corriendo** en el servidor. Al reconectarse, el servidor le envía el tiempo restante y la grabación continúa.
- Las capturas que no se pudieron enviar durante el corte se guardan en memoria (hasta 120) y se envían al reconectar.
- Si el cliente sigue sin red cuando vence su reloj local, deja de capturar por su cuenta.

### Qué se graba
```
grabaciones/
└── 2026-12-04/
    └── 091530_A-2024-017_Maria_Jose_Perez_Quispe/
        ├── captura_00001_091530.jpg
        ├── captura_00002_091540.jpg
        ├── ...
        ├── registro_capturas.csv   # n, archivo, fecha_hora, ancho, alto, bytes
        └── sesion.json             # equipo, IP, código, nombre, inicio, ampliaciones,
                                     # fin programado, fin real, motivo, nº de capturas
```
Para convertir las capturas en un video (opcional, con ffmpeg):
```
ffmpeg -framerate 2 -pattern_type glob -i "captura_*.jpg" -c:v libx264 -pix_fmt yuv420p sesion.mp4
```

---

## 3. Instalación

Requiere **Python 3.10 o superior** con Tkinter. En Windows y macOS viene incluido. En Linux: `sudo apt install python3-tk`.

```bash
pip install -r requirements.txt      # mss, Pillow, pynput
```

**Servidor (PC del docente):**
```bash
cd aula_control
python -m servidor          # o doble clic en iniciar_servidor.bat
```

**Cliente (cada PC):**
```bash
cd aula_control
python -m cliente           # o iniciar_cliente.bat
```

La primera ejecución crea `servidor/config_servidor.json` y `cliente/config_cliente.json`:

| Archivo | Clave | Significado |
|---|---|---|
| servidor | `clave` | **Clave del aula.** Debe ser igual en el servidor y en todos los clientes. Cámbiela. |
| servidor | `puerto` | Puerto TCP (9500 por defecto) |
| servidor | `carpeta_grabaciones` | Dónde se guardan las capturas |
| servidor | `duracion_defecto_min`, `intervalo_captura_s`, `calidad_jpeg` | Valores iniciales |
| cliente | `servidor_ip` | Vacío = descubrimiento automático. Escriba la IP si la red bloquea el broadcast. |
| cliente | `carpeta_descargas` | Carpeta propuesta para las descargas (vacío = Descargas) |
| cliente | `permitir_cerrar` | `false`: al cerrar la ventana se minimiza y el cliente sigue activo |

### Cortafuegos
Abra en el **servidor** el puerto **TCP 9500** de entrada, y en los **clientes** el puerto **UDP 9501** de entrada (para el descubrimiento). Ejemplo en Windows (consola como administrador):
```
netsh advfirewall firewall add rule name="AulaControl TCP" dir=in action=allow protocol=TCP localport=9500
netsh advfirewall firewall add rule name="AulaControl UDP" dir=in action=allow protocol=UDP localport=9501
```

### Generar ejecutables (.exe) e inicio automático
```bash
pip install pyinstaller
pyinstaller --noconsole --onefile --name AulaServidor servidor/__main__.py --paths .
pyinstaller --noconsole --onefile --name AulaCliente  cliente/__main__.py  --paths .
```
Para que el cliente arranque con Windows, ponga un acceso directo a `AulaCliente.exe` en `shell:startup`. Si debe arrancar para todos los usuarios, use `shell:common startup`.

### Prueba automática
```bash
python pruebas/prueba_integracion.py        # en Linux sin pantalla: xvfb-run -a python ...
```
Recorre el flujo completo: autenticación, formulario, sesión con ampliación y fin automático, capturas, descarga verificada, vista y control remoto, rechazo por clave incorrecta y reconexión a mitad de sesión.

---

## 4. Límites y mejoras posibles
- **Cifrado:** el tráfico va sin cifrar dentro de la LAN (la clave sí está protegida). Para cifrarlo, envuelva los sockets con `ssl` usando un certificado propio.
- **Pantalla de inicio de sesión de Windows / UAC / Ctrl+Alt+Supr:** una aplicación de usuario no puede capturarlas ni controlarlas. Para eso hace falta un servicio de Windows, como hace Veyon.
- **Wayland (Linux):** la captura y el control requieren una sesión X11.
- **macOS:** hay que conceder permisos de *Grabación de pantalla* y *Accesibilidad* al intérprete o ejecutable.
- **Uso responsable:** informe a los usuarios de que sus pantallas se graban durante la sesión. El cliente lo muestra en pantalla mientras graba. Revise la normativa de protección de datos que le aplique.
