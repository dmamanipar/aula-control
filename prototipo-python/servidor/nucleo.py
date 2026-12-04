"""
Núcleo del servidor: red, registro de participantes, control de sesiones
con tiempo límite, grabación de capturas y envío de archivos.

No depende de la interfaz gráfica: comunica todo lo que ocurre mediante
la función `notificar(evento, equipo, datos)` que recibe en el constructor.
"""
import csv
import datetime as dt
import hashlib
import json
import os
import secrets
import socket
import threading
import time
import uuid

from common.protocolo import (Conexion, ConexionCerrada, FIRMA_DESCUBRIMIENTO,
                              PUERTO_DESCUBRIMIENTO, TAM_TROZO)
from common.utilidades import firma_valida, nombre_seguro

# Estados de un equipo cliente
CONECTADO = "Conectado"
ESPERANDO = "Esperando registro"
REGISTRADO = "Registrado"
EN_SESION = "En sesión"
FINALIZADO = "Sesión finalizada"

CONFIG_POR_DEFECTO = {
    "puerto": 9500,
    "clave": "cambie-esta-clave",
    "carpeta_grabaciones": "grabaciones",
    "duracion_defecto_min": 60,
    "intervalo_captura_s": 10,
    "calidad_jpeg": 70,
    "intervalo_miniaturas_s": 5,
    "anunciar_en_red": True,
}


class ClienteRemoto:
    """Estado que el servidor conserva de cada PC (identificado por su nombre de equipo)."""

    def __init__(self, equipo: str):
        self.equipo = equipo
        self.conn: Conexion | None = None
        self.ip = ""
        self.so = ""
        self.usuario_so = ""
        self.codigo = ""
        self.nombre = ""
        self.estado = CONECTADO
        # Sesión
        self.inicio: float | None = None
        self.fin: float | None = None
        self.duracion_inicial_min = 0.0
        self.ampliaciones: list[dict] = []
        self.intervalo = 10.0
        self.carpeta: str | None = None
        self.n_capturas = 0
        self.fin_real: float | None = None
        self.motivo_fin = ""
        # Vista
        self.en_stream = False
        self.ultima_miniatura: bytes | None = None

    @property
    def conectado(self) -> bool:
        return self.conn is not None

    def restante(self) -> float | None:
        if self.estado == EN_SESION and self.fin:
            return max(0.0, self.fin - time.time())
        return None

    def enviar(self, tipo: str, datos: dict | None = None, carga: bytes = b"") -> bool:
        conn = self.conn
        if conn is None:
            return False
        try:
            conn.enviar(tipo, datos, carga)
            return True
        except OSError:
            return False

    def resumen(self) -> dict:
        return {
            "equipo": self.equipo, "ip": self.ip, "so": self.so,
            "codigo": self.codigo, "nombre": self.nombre,
            "estado": self.estado, "conectado": self.conectado,
            "restante": self.restante(), "fin": self.fin,
            "capturas": self.n_capturas, "carpeta": self.carpeta,
        }


class NucleoServidor:
    def __init__(self, cfg: dict, notificar):
        self.cfg = {**CONFIG_POR_DEFECTO, **cfg}
        self.notificar = notificar
        self.clientes: dict[str, ClienteRemoto] = {}
        self.archivos: dict[str, dict] = {}       # id -> {ruta, nombre, tam}
        self.lock = threading.RLock()
        self._activo = False
        self._srv: socket.socket | None = None
        os.makedirs(self.cfg["carpeta_grabaciones"], exist_ok=True)

    # ------------------------------------------------------------------ util
    def _log(self, texto: str, equipo: str | None = None):
        self.notificar("log", equipo, {"texto": texto})

    def _seleccion(self, equipos) -> list[ClienteRemoto]:
        with self.lock:
            return [self.clientes[e] for e in equipos if e in self.clientes]

    def instantanea(self) -> list[dict]:
        with self.lock:
            return [c.resumen() for c in self.clientes.values()]

    # ------------------------------------------------------------ arranque
    def arrancar(self):
        self._activo = True
        self._srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._srv.bind(("0.0.0.0", int(self.cfg["puerto"])))
        self._srv.listen(128)
        hilos = [self._aceptar, self._reloj]
        if self.cfg.get("anunciar_en_red", True):
            hilos.append(self._anunciar)
        for f in hilos:
            threading.Thread(target=f, daemon=True, name=f.__name__).start()
        self._log(f"Servidor escuchando en el puerto TCP {self.cfg['puerto']}.")

    def detener(self):
        self._activo = False
        with self.lock:
            for c in self.clientes.values():
                if c.estado == EN_SESION:
                    self._cerrar_sesion(c, "Servidor detenido")
                if c.conn:
                    c.conn.cerrar()
        if self._srv:
            try:
                self._srv.close()
            except OSError:
                pass

    def _anunciar(self):
        """Difunde por UDP la presencia del servidor para que los clientes lo encuentren solos."""
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        msg = FIRMA_DESCUBRIMIENTO + json.dumps(
            {"puerto": int(self.cfg["puerto"]), "nombre": socket.gethostname()}).encode()
        while self._activo:
            for destino in ("255.255.255.255", "<broadcast>"):
                try:
                    s.sendto(msg, (destino, PUERTO_DESCUBRIMIENTO))
                    break
                except OSError:
                    continue
            time.sleep(2)

    def _aceptar(self):
        while self._activo:
            try:
                sock, addr = self._srv.accept()
            except OSError:
                break
            threading.Thread(target=self._atender, args=(sock, addr), daemon=True).start()

    # ------------------------------------------------- conexión de un cliente
    def _atender(self, sock: socket.socket, addr):
        conn = Conexion(sock)
        cli = None
        try:
            # 1) Autenticación por reto/respuesta con clave compartida
            sock.settimeout(15)
            nonce = secrets.token_hex(16)
            conn.enviar("reto", {"nonce": nonce})
            tipo, d, _ = conn.recibir()
            if tipo != "hola" or not firma_valida(self.cfg["clave"], nonce, d.get("firma")):
                conn.enviar("rechazo", {"motivo": "Clave de aula incorrecta"})
                self._log(f"Conexión rechazada desde {addr[0]} (clave incorrecta).")
                conn.cerrar()
                return
            sock.settimeout(None)

            # 2) Alta o reconexión del equipo
            equipo = str(d.get("equipo") or addr[0])[:64]
            with self.lock:
                cli = self.clientes.get(equipo)
                if cli is None:
                    cli = self.clientes[equipo] = ClienteRemoto(equipo)
                elif cli.conn is not None:
                    cli.conn.cerrar()               # conexión vieja del mismo equipo
                cli.conn = conn
                cli.ip = addr[0]
                cli.so = str(d.get("so", ""))
                cli.usuario_so = str(d.get("usuario", ""))
                cli.en_stream = False
            conn.enviar("bienvenida", {"servidor": socket.gethostname()})
            if cli.codigo:
                conn.enviar("registro_ok", {"codigo": cli.codigo, "nombre": cli.nombre})
            if cli.estado == EN_SESION and (cli.restante() or 0) > 0:
                # Reanuda la sesión tras un corte de red
                conn.enviar("sesion_iniciar", {"restante": cli.restante(), "intervalo": cli.intervalo,
                                               "calidad": self.cfg["calidad_jpeg"], "reanudada": True})
                self._log("Reconectado: se reanuda la sesión en curso.", equipo)
            elif cli.estado == ESPERANDO:
                conn.enviar("pedir_registro", {})
            self._log(f"Equipo conectado desde {addr[0]}.", equipo)
            self.notificar("conectado", equipo, {})

            # 3) Bucle de mensajes
            while True:
                tipo, d, carga = conn.recibir()
                self._procesar(cli, tipo, d, carga)
        except (OSError, ConexionCerrada, ValueError):
            pass
        finally:
            conn.cerrar()
            if cli is not None:
                with self.lock:
                    if cli.conn is conn:
                        cli.conn = None
                        cli.en_stream = False
                self._log("Equipo desconectado.", cli.equipo)
                self.notificar("desconectado", cli.equipo, {})

    def _procesar(self, cli: ClienteRemoto, tipo: str, d: dict, carga: bytes):
        if tipo == "registro":
            codigo = str(d.get("codigo", "")).strip()[:40]
            nombre = " ".join(str(d.get("nombre", "")).split())[:120]
            if not codigo or not nombre:
                cli.enviar("registro_error", {"motivo": "Código y nombre son obligatorios"})
                return
            with self.lock:
                cli.codigo, cli.nombre = codigo, nombre
                if cli.estado != EN_SESION:
                    cli.estado = REGISTRADO
            cli.enviar("registro_ok", {"codigo": codigo, "nombre": nombre})
            self._log(f"Registrado: {codigo} – {nombre}.", cli.equipo)
            self.notificar("registrado", cli.equipo, {})

        elif tipo == "captura":
            self._guardar_captura(cli, d, carga)

        elif tipo == "miniatura":
            cli.ultima_miniatura = carga
            self.notificar("miniatura", cli.equipo, {"jpeg": carga})

        elif tipo == "frame":
            self.notificar("frame", cli.equipo, {"jpeg": carga, "w": d.get("w"), "h": d.get("h")})

        elif tipo == "archivo_pedir":
            threading.Thread(target=self._enviar_archivo, args=(cli, str(d.get("id"))),
                             daemon=True).start()

        elif tipo == "archivo_recibido":
            self._log(f"Archivo descargado por el cliente: {d.get('nombre')}.", cli.equipo)

        elif tipo == "aviso":
            self._log(f"Aviso del cliente: {d.get('texto')}", cli.equipo)

    # ---------------------------------------------------------- registro
    def pedir_registro(self, equipos) -> list[str]:
        """Lanza en los clientes el formulario de código y nombre completo."""
        problemas = []
        for c in self._seleccion(equipos):
            if c.estado == EN_SESION:
                problemas.append(f"{c.equipo}: tiene una sesión en curso")
                continue
            if not c.enviar("pedir_registro", {}):
                problemas.append(f"{c.equipo}: no está conectado")
                continue
            with self.lock:
                c.estado = ESPERANDO
            self.notificar("estado", c.equipo, {})
        self._log(f"Formulario de registro enviado a {len(list(equipos)) - len(problemas)} equipo(s).")
        return problemas

    # ----------------------------------------------------------- sesiones
    def iniciar_sesion(self, equipos, minutos: float, intervalo_s: float) -> list[str]:
        """Inicia la sesión cronometrada y la grabación de capturas. Devuelve los problemas."""
        if minutos <= 0:
            return ["La duración debe ser mayor que cero."]
        intervalo_s = max(1.0, float(intervalo_s))
        problemas = []
        for c in self._seleccion(equipos):
            if not c.conectado:
                problemas.append(f"{c.equipo}: no está conectado"); continue
            if not c.codigo:
                problemas.append(f"{c.equipo}: aún no ha registrado código y nombre"); continue
            if c.estado == EN_SESION:
                problemas.append(f"{c.equipo}: ya tiene una sesión en curso"); continue
            ahora = time.time()
            marca = dt.datetime.fromtimestamp(ahora)
            carpeta = os.path.join(self.cfg["carpeta_grabaciones"], marca.strftime("%Y-%m-%d"),
                                   f"{marca:%H%M%S}_{nombre_seguro(c.codigo, 30)}_{nombre_seguro(c.nombre)}")
            os.makedirs(carpeta, exist_ok=True)
            with self.lock:
                c.inicio, c.fin = ahora, ahora + minutos * 60
                c.duracion_inicial_min = minutos
                c.ampliaciones = []
                c.intervalo = intervalo_s
                c.carpeta = carpeta
                c.n_capturas = 0
                c.fin_real, c.motivo_fin = None, ""
                c.estado = EN_SESION
            self._escribir_metadatos(c)
            c.enviar("sesion_iniciar", {"restante": c.restante(), "intervalo": intervalo_s,
                                        "calidad": self.cfg["calidad_jpeg"]})
            self._log(f"Sesión iniciada: {minutos:g} min, captura cada {intervalo_s:g} s. "
                      f"Termina a las {dt.datetime.fromtimestamp(c.fin):%H:%M:%S}.", c.equipo)
            self.notificar("estado", c.equipo, {})
        return problemas

    def ampliar(self, equipos, minutos: float) -> list[str]:
        if minutos <= 0:
            return ["La ampliación debe ser mayor que cero."]
        problemas = []
        for c in self._seleccion(equipos):
            if c.estado != EN_SESION:
                problemas.append(f"{c.equipo}: no tiene una sesión en curso"); continue
            with self.lock:
                c.fin += minutos * 60
                c.ampliaciones.append({"cuando": dt.datetime.now().isoformat(timespec="seconds"),
                                       "minutos": minutos})
            self._escribir_metadatos(c)
            c.enviar("sesion_tiempo", {"restante": c.restante(), "ampliado_min": minutos})
            self._log(f"Tiempo ampliado {minutos:g} min. Nuevo fin: "
                      f"{dt.datetime.fromtimestamp(c.fin):%H:%M:%S}.", c.equipo)
            self.notificar("estado", c.equipo, {})
        return problemas

    def finalizar(self, equipos, motivo: str = "Finalizada por el servidor") -> list[str]:
        problemas = []
        for c in self._seleccion(equipos):
            if c.estado != EN_SESION:
                problemas.append(f"{c.equipo}: no tiene una sesión en curso"); continue
            self._cerrar_sesion(c, motivo)
        return problemas

    def _cerrar_sesion(self, c: ClienteRemoto, motivo: str):
        with self.lock:
            if c.estado != EN_SESION:
                return
            c.estado = FINALIZADO
            c.fin_real = time.time()
            c.motivo_fin = motivo
        self._escribir_metadatos(c)
        c.enviar("sesion_fin", {"motivo": motivo})
        self._log(f"Sesión finalizada ({motivo}). Capturas guardadas: {c.n_capturas}.", c.equipo)
        self.notificar("estado", c.equipo, {})

    def _reloj(self):
        """El servidor es la única autoridad del tiempo: cierra las sesiones vencidas."""
        ultimo_sync = ultimo_mini = 0.0
        while self._activo:
            time.sleep(0.5)
            ahora = time.time()
            with self.lock:
                lista = list(self.clientes.values())
            for c in lista:
                if c.estado == EN_SESION and c.fin and ahora >= c.fin:
                    self._cerrar_sesion(c, "Tiempo cumplido")
            if ahora - ultimo_sync >= 20:            # resincroniza la cuenta regresiva
                ultimo_sync = ahora
                for c in lista:
                    if c.estado == EN_SESION:
                        c.enviar("sesion_tiempo", {"restante": c.restante()})
            if ahora - ultimo_mini >= float(self.cfg["intervalo_miniaturas_s"]):
                ultimo_mini = ahora
                for c in lista:
                    if c.conectado and not c.en_stream:
                        c.enviar("miniatura_pedir", {"ancho": 360})

    # ---------------------------------------------------------- grabación
    def _guardar_captura(self, c: ClienteRemoto, d: dict, jpeg: bytes):
        if c.estado != EN_SESION or not c.carpeta or not jpeg:
            return
        with self.lock:
            c.n_capturas += 1
            n = c.n_capturas
        momento = dt.datetime.fromtimestamp(float(d.get("ts") or time.time()))
        nombre = f"captura_{n:05d}_{momento:%H%M%S}.jpg"
        try:
            with open(os.path.join(c.carpeta, nombre), "wb") as f:
                f.write(jpeg)
            ruta_csv = os.path.join(c.carpeta, "registro_capturas.csv")
            nuevo = not os.path.exists(ruta_csv)
            with open(ruta_csv, "a", newline="", encoding="utf-8") as f:
                w = csv.writer(f)
                if nuevo:
                    w.writerow(["n", "archivo", "fecha_hora", "ancho", "alto", "bytes"])
                w.writerow([n, nombre, momento.isoformat(timespec="seconds"),
                            d.get("w"), d.get("h"), len(jpeg)])
        except OSError as e:
            self._log(f"Error al guardar captura: {e}", c.equipo)
            return
        c.ultima_miniatura = jpeg
        self.notificar("captura", c.equipo, {"jpeg": jpeg, "n": n})

    def _escribir_metadatos(self, c: ClienteRemoto):
        if not c.carpeta:
            return
        iso = lambda t: dt.datetime.fromtimestamp(t).isoformat(timespec="seconds") if t else None
        datos = {
            "equipo": c.equipo, "ip": c.ip, "sistema": c.so, "usuario_so": c.usuario_so,
            "codigo": c.codigo, "nombre_completo": c.nombre,
            "inicio": iso(c.inicio), "duracion_inicial_min": c.duracion_inicial_min,
            "ampliaciones": c.ampliaciones,
            "fin_programado": iso(c.fin), "fin_real": iso(c.fin_real),
            "motivo_fin": c.motivo_fin, "intervalo_captura_s": c.intervalo,
            "capturas": c.n_capturas,
        }
        try:
            with open(os.path.join(c.carpeta, "sesion.json"), "w", encoding="utf-8") as f:
                json.dump(datos, f, indent=2, ensure_ascii=False)
        except OSError:
            pass

    # ------------------------------------------------------------ archivos
    def ofrecer_archivo(self, equipos, ruta: str) -> list[str]:
        """Pone un archivo a disposición de los clientes; ellos deciden cuándo descargarlo."""
        if not os.path.isfile(ruta):
            return [f"No existe el archivo {ruta}"]
        id_ = uuid.uuid4().hex[:12]
        info = {"id": id_, "ruta": ruta, "nombre": os.path.basename(ruta),
                "tam": os.path.getsize(ruta)}
        with self.lock:
            self.archivos[id_] = info
        problemas, enviados = [], 0
        for c in self._seleccion(equipos):
            if c.enviar("archivo_oferta", {"id": id_, "nombre": info["nombre"], "tam": info["tam"]}):
                enviados += 1
            else:
                problemas.append(f"{c.equipo}: no está conectado")
        self._log(f"Archivo «{info['nombre']}» disponible para {enviados} equipo(s).")
        return problemas

    def _enviar_archivo(self, c: ClienteRemoto, id_: str):
        info = self.archivos.get(id_)
        if not info or not os.path.isfile(info["ruta"]):
            c.enviar("archivo_error", {"id": id_, "motivo": "El archivo ya no está disponible"})
            return
        sha = hashlib.sha256()
        try:
            tam = os.path.getsize(info["ruta"])
            if not c.enviar("archivo_inicio", {"id": id_, "nombre": info["nombre"], "tam": tam}):
                return
            with open(info["ruta"], "rb") as f:
                while True:
                    trozo = f.read(TAM_TROZO)
                    if not trozo:
                        break
                    sha.update(trozo)
                    if not c.enviar("archivo_trozo", {"id": id_}, trozo):
                        return
            c.enviar("archivo_fin", {"id": id_, "sha256": sha.hexdigest()})
            self._log(f"Enviando «{info['nombre']}» ({tam} bytes)…", c.equipo)
        except OSError as e:
            c.enviar("archivo_error", {"id": id_, "motivo": str(e)})

    # ----------------------------------------- vista y control remoto
    def iniciar_stream(self, equipo: str, fps: int = 8, ancho: int = 1366, calidad: int = 55):
        for c in self._seleccion([equipo]):
            c.en_stream = True
            c.enviar("stream_iniciar", {"fps": fps, "ancho": ancho, "calidad": calidad})

    def detener_stream(self, equipo: str):
        for c in self._seleccion([equipo]):
            c.en_stream = False
            c.enviar("stream_detener", {})

    def enviar_entrada(self, equipo: str, evento: dict):
        for c in self._seleccion([equipo]):
            c.enviar("entrada", evento)

    def enviar_mensaje(self, equipos, texto: str):
        for c in self._seleccion(equipos):
            c.enviar("mensaje", {"texto": texto})
        self._log(f"Mensaje enviado: {texto}")

    def bloquear(self, equipos, activar: bool, texto: str = ""):
        for c in self._seleccion(equipos):
            c.enviar("bloquear", {"activar": activar, "texto": texto})
        self._log("Pantallas bloqueadas." if activar else "Pantallas desbloqueadas.")

    def olvidar(self, equipos):
        """Quita de la lista equipos desconectados sin sesión activa."""
        with self.lock:
            for e in list(equipos):
                c = self.clientes.get(e)
                if c and not c.conectado and c.estado != EN_SESION:
                    del self.clientes[e]
