"""
Núcleo del cliente: conexión (con descubrimiento automático y reconexión),
grabación de capturas durante la sesión, vista/control remoto y descargas.

No depende de la interfaz: publica eventos con `publicar((evento, datos))`.
"""
import getpass
import hashlib
import json
import os
import platform
import socket
import threading
import time
from collections import deque

from common.protocolo import (Conexion, ConexionCerrada, FIRMA_DESCUBRIMIENTO,
                              PUERTO_DESCUBRIMIENTO)
from common.utilidades import firmar
from cliente.captura import Capturador
from cliente.entrada import EjecutorEntrada

CONFIG_POR_DEFECTO = {
    "servidor_ip": "",            # vacío = descubrir automáticamente en la LAN
    "puerto": 9500,
    "clave": "cambie-esta-clave",
    "carpeta_descargas": "",      # vacío = carpeta Descargas del usuario
    "permitir_cerrar": False,
}


class NucleoCliente:
    def __init__(self, cfg: dict, publicar, capturador=None):
        self.cfg = {**CONFIG_POR_DEFECTO, **cfg}
        self.publicar = publicar
        self.capt = capturador or Capturador()
        self.entrada = EjecutorEntrada(self.capt)
        self.equipo = socket.gethostname()
        self.conn: Conexion | None = None
        self._parar = threading.Event()
        # Sesión
        self.sesion_activa = False
        self.fin_mono = 0.0
        self.intervalo = 10.0
        self.calidad = 70
        self._evt_fin = threading.Event()
        self._pendientes: deque = deque(maxlen=120)   # capturas sin enviar por corte de red
        # Vista remota
        self._stream_on = False
        self._stream_cfg: dict = {}
        # Archivos
        self.ofertas: dict[str, dict] = {}
        self.descargas: dict[str, dict] = {}

    # ----------------------------------------------------------- util
    def _pub(self, evento, **datos):
        self.publicar((evento, datos))

    def _enviar(self, tipo, datos=None, carga=b"") -> bool:
        conn = self.conn
        if conn is None:
            return False
        try:
            conn.enviar(tipo, datos, carga)
            return True
        except OSError:
            return False

    def restante(self) -> float | None:
        return max(0.0, self.fin_mono - time.monotonic()) if self.sesion_activa else None

    def detener(self):
        self._parar.set()
        self.sesion_activa = False
        self._evt_fin.set()
        if self.conn:
            self.conn.cerrar()

    # ------------------------------------------------------ conexión
    def _descubrir(self):
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            s.bind(("", PUERTO_DESCUBRIMIENTO))
            s.settimeout(3)
            fin = time.monotonic() + 3
            while time.monotonic() < fin:
                datos, (ip, _) = s.recvfrom(2048)
                if datos.startswith(FIRMA_DESCUBRIMIENTO):
                    info = json.loads(datos[len(FIRMA_DESCUBRIMIENTO):].decode())
                    return ip, int(info.get("puerto", self.cfg["puerto"]))
        except (OSError, ValueError):
            time.sleep(1)
        finally:
            s.close()
        return None

    def ejecutar(self):
        """Bucle principal (en un hilo): conecta, atiende mensajes y reconecta si se corta."""
        while not self._parar.is_set():
            if self.cfg["servidor_ip"]:
                destino = (self.cfg["servidor_ip"], int(self.cfg["puerto"]))
            else:
                self._pub("estado", texto="Buscando el servidor en la red…", conectado=False)
                destino = self._descubrir()
                if not destino:
                    continue
            conn = None
            try:
                sock = socket.create_connection(destino, timeout=5)
                conn = Conexion(sock)
                tipo, d, _ = conn.recibir()
                if tipo != "reto":
                    raise ConexionCerrada("Respuesta inesperada")
                conn.enviar("hola", {
                    "equipo": self.equipo, "so": f"{platform.system()} {platform.release()}",
                    "usuario": _usuario(), "firma": firmar(self.cfg["clave"], d.get("nonce", "")),
                })
                sock.settimeout(None)
                self.conn = conn
                while True:
                    tipo, d, carga = conn.recibir()
                    if tipo == "rechazo":
                        self._pub("estado", texto=f"Rechazado por el servidor: {d.get('motivo')}",
                                  conectado=False)
                        self._parar.wait(10)
                        break
                    self._procesar(tipo, d, carga)
            except (OSError, ConexionCerrada, ValueError):
                pass
            finally:
                self.conn = None
                self._stream_on = False
                if conn:
                    conn.cerrar()
            if not self._parar.is_set():
                self._pub("estado", texto="Sin conexión con el servidor. Reintentando…", conectado=False)
                self._parar.wait(3)

    def _procesar(self, tipo: str, d: dict, carga: bytes):
        if tipo == "bienvenida":
            self._pub("estado", texto=f"Conectado al servidor {d.get('servidor', '')}", conectado=True)
        elif tipo == "pedir_registro":
            self._pub("formulario")
        elif tipo == "registro_ok":
            self._pub("registrado", codigo=d.get("codigo"), nombre=d.get("nombre"))
        elif tipo == "registro_error":
            self._pub("formulario", error=d.get("motivo"))
        elif tipo == "sesion_iniciar":
            self._sesion_iniciar(d)
        elif tipo == "sesion_tiempo":
            if self.sesion_activa:
                self.fin_mono = time.monotonic() + float(d.get("restante", 0))
                if d.get("ampliado_min"):
                    self._pub("ampliado", minutos=d["ampliado_min"])
        elif tipo == "sesion_fin":
            self._sesion_fin(d.get("motivo", "Sesión finalizada"))
        elif tipo == "miniatura_pedir":
            threading.Thread(target=self._enviar_miniatura, args=(int(d.get("ancho", 360)),),
                             daemon=True).start()
        elif tipo == "stream_iniciar":
            self._stream_cfg = d
            if not self._stream_on:
                self._stream_on = True
                self.entrada.refrescar_geometria()
                threading.Thread(target=self._bucle_stream, daemon=True).start()
        elif tipo == "stream_detener":
            self._stream_on = False
        elif tipo == "entrada":
            self.entrada.aplicar(d)
        elif tipo == "archivo_oferta":
            self.ofertas[d["id"]] = d
            self._pub("oferta", **d)
        elif tipo in ("archivo_inicio", "archivo_trozo", "archivo_fin", "archivo_error"):
            self._archivo(tipo, d, carga)
        elif tipo == "mensaje":
            self._pub("mensaje", texto=d.get("texto", ""))
        elif tipo == "bloquear":
            self._pub("bloquear", activar=bool(d.get("activar")), texto=d.get("texto", ""))

    # ------------------------------------------------------ registro
    def enviar_registro(self, codigo: str, nombre: str) -> bool:
        return self._enviar("registro", {"codigo": codigo, "nombre": nombre})

    # ------------------------------------------------------- sesión
    def _sesion_iniciar(self, d):
        self.intervalo = max(1.0, float(d.get("intervalo", 10)))
        self.calidad = int(d.get("calidad", 70))
        self.fin_mono = time.monotonic() + float(d.get("restante", 0))
        self._pub("sesion", restante=d.get("restante"), intervalo=self.intervalo,
                  reanudada=bool(d.get("reanudada")))
        if not self.sesion_activa:
            self.sesion_activa = True
            self._evt_fin.clear()
            self._pendientes.clear()
            threading.Thread(target=self._bucle_capturas, daemon=True).start()

    def _sesion_fin(self, motivo):
        was = self.sesion_activa
        self.sesion_activa = False
        self._evt_fin.set()
        if was:
            self._pub("fin", motivo=motivo)

    def _bucle_capturas(self):
        """Toma una captura al iniciar y luego cada `intervalo` segundos, hasta el fin."""
        n = 0
        while self.sesion_activa:
            # Si se perdió la conexión, el cliente igual se detiene al vencer su reloj local.
            if self.conn is None and time.monotonic() > self.fin_mono + 5:
                self._sesion_fin("Tiempo cumplido")
                break
            try:
                jpeg, (w, h) = self.capt.capturar(calidad=self.calidad)
                n += 1
                self._pendientes.append(({"n": n, "ts": time.time(), "w": w, "h": h}, jpeg))
                # Envía las pendientes en orden; si no hay red, quedan en memoria (máx. 120)
                while self._pendientes:
                    datos, img = self._pendientes[0]
                    if not self._enviar("captura", datos, img):
                        break
                    self._pendientes.popleft()
            except Exception as e:
                self._enviar("aviso", {"texto": f"Error de captura: {e}"})
            if self._evt_fin.wait(self.intervalo):
                break

    # ---------------------------------------------------- vista remota
    def _enviar_miniatura(self, ancho):
        try:
            jpeg, _ = self.capt.capturar(ancho_max=ancho, calidad=50)
            self._enviar("miniatura", {}, jpeg)
        except Exception:
            pass

    def _bucle_stream(self):
        while self._stream_on and self.conn is not None:
            t0 = time.monotonic()
            cfg = self._stream_cfg
            try:
                jpeg, (w, h) = self.capt.capturar(ancho_max=int(cfg.get("ancho", 1366)),
                                                  calidad=int(cfg.get("calidad", 55)))
                if not self._enviar("frame", {"w": w, "h": h}, jpeg):
                    break
            except Exception:
                time.sleep(0.5)
            espera = 1.0 / max(1, int(cfg.get("fps", 8))) - (time.monotonic() - t0)
            if espera > 0:
                time.sleep(espera)
        self._stream_on = False

    # ------------------------------------------------------ descargas
    def carpeta_descargas(self) -> str:
        c = self.cfg.get("carpeta_descargas") or os.path.join(os.path.expanduser("~"), "Downloads")
        os.makedirs(c, exist_ok=True)
        return c

    def descargar(self, id_: str, ruta_destino: str) -> bool:
        oferta = self.ofertas.get(id_)
        if not oferta:
            return False
        self.descargas[id_] = {"ruta": ruta_destino, "nombre": oferta["nombre"],
                               "tam": int(oferta.get("tam", 0)), "fh": None, "rec": 0,
                               "sha": hashlib.sha256(), "ultimo_pct": -1}
        if not self._enviar("archivo_pedir", {"id": id_}):
            self.descargas.pop(id_, None)
            self._pub("descarga_error", id=id_, texto="Sin conexión con el servidor")
            return False
        return True

    def _archivo(self, tipo, d, carga):
        id_ = str(d.get("id"))
        info = self.descargas.get(id_)
        if info is None:
            return
        try:
            if tipo == "archivo_inicio":
                info["tam"] = int(d.get("tam", info["tam"]))
                info["fh"] = open(info["ruta"] + ".parcial", "wb")
                self._pub("descarga_progreso", id=id_, pct=0)
            elif tipo == "archivo_trozo" and info["fh"]:
                info["fh"].write(carga)
                info["sha"].update(carga)
                info["rec"] += len(carga)
                pct = int(info["rec"] * 100 / info["tam"]) if info["tam"] else 100
                if pct >= info["ultimo_pct"] + 5:
                    info["ultimo_pct"] = pct
                    self._pub("descarga_progreso", id=id_, pct=pct)
            elif tipo == "archivo_fin" and info["fh"]:
                info["fh"].close()
                parcial = info["ruta"] + ".parcial"
                if info["sha"].hexdigest() != d.get("sha256"):
                    os.remove(parcial)
                    raise OSError("El archivo llegó dañado (no coincide la verificación SHA-256)")
                os.replace(parcial, info["ruta"])
                self.descargas.pop(id_, None)
                self._enviar("archivo_recibido", {"id": id_, "nombre": info["nombre"]})
                self._pub("descargado", id=id_, ruta=info["ruta"])
            elif tipo == "archivo_error":
                raise OSError(d.get("motivo", "Error del servidor"))
        except OSError as e:
            if info.get("fh") and not info["fh"].closed:
                info["fh"].close()
            self.descargas.pop(id_, None)
            self._pub("descarga_error", id=id_, texto=str(e))


def _usuario() -> str:
    try:
        return getpass.getuser()
    except Exception:
        return ""
