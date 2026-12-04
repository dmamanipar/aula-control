"""
Protocolo de comunicación cliente <-> servidor.

Cada mensaje viaja por TCP con este formato:

    [4 bytes: longitud de la cabecera (big-endian)]
    [cabecera JSON UTF-8: {"t": tipo, "d": {datos}, "n": bytes_de_carga}]
    [n bytes de carga binaria opcional (JPEG, trozo de archivo, ...)]

Así se mezclan órdenes ligeras (JSON) y datos pesados (imágenes,
archivos) sobre una sola conexión sin codificar en base64.
"""
import json
import socket
import struct
import threading

PUERTO_TCP = 9500                 # conexión principal
PUERTO_DESCUBRIMIENTO = 9501      # anuncio UDP del servidor en la LAN
FIRMA_DESCUBRIMIENTO = b"AULACONTROL1|"
TAM_TROZO = 256 * 1024            # tamaño de cada trozo al enviar archivos
MAX_CABECERA = 1 << 20            # 1 MiB
MAX_CARGA = 64 << 20              # 64 MiB por mensaje


class ConexionCerrada(Exception):
    """La otra parte cerró la conexión o envió datos inválidos."""


class Conexion:
    """Envoltura de un socket TCP con envío seguro entre hilos."""

    def __init__(self, sock: socket.socket):
        self.sock = sock
        self._lock_envio = threading.Lock()
        try:
            sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_KEEPALIVE, 1)
        except OSError:
            pass

    def enviar(self, tipo: str, datos: dict | None = None, carga: bytes = b"") -> None:
        cab = json.dumps({"t": tipo, "d": datos or {}, "n": len(carga)},
                         ensure_ascii=False).encode("utf-8")
        with self._lock_envio:   # cabecera + carga salen juntas, sin intercalarse
            self.sock.sendall(struct.pack("!I", len(cab)) + cab)
            if carga:
                self.sock.sendall(carga)

    def recibir(self) -> tuple[str, dict, bytes]:
        (n,) = struct.unpack("!I", self._exacto(4))
        if n > MAX_CABECERA:
            raise ConexionCerrada("Cabecera demasiado grande")
        try:
            cab = json.loads(self._exacto(n).decode("utf-8"))
            tam = int(cab.get("n", 0))
        except (ValueError, AttributeError) as e:
            raise ConexionCerrada(f"Cabecera inválida: {e}")
        if tam < 0 or tam > MAX_CARGA:
            raise ConexionCerrada("Carga demasiado grande")
        carga = self._exacto(tam) if tam else b""
        return str(cab.get("t", "")), cab.get("d") or {}, carga

    def _exacto(self, n: int) -> bytes:
        buf = bytearray()
        while len(buf) < n:
            parte = self.sock.recv(min(n - len(buf), 1 << 20))
            if not parte:
                raise ConexionCerrada("Conexión cerrada")
            buf += parte
        return bytes(buf)

    def cerrar(self) -> None:
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        try:
            self.sock.close()
        except OSError:
            pass
