"""Funciones auxiliares compartidas por servidor y cliente."""
import hashlib
import hmac
import json
import os
import re
import socket
import unicodedata


def cargar_config(ruta: str, por_defecto: dict) -> dict:
    """Lee un JSON de configuración; si no existe lo crea con los valores por defecto."""
    cfg = dict(por_defecto)
    if os.path.exists(ruta):
        try:
            with open(ruta, encoding="utf-8") as f:
                cfg.update(json.load(f))
        except (OSError, ValueError) as e:
            print(f"[config] No se pudo leer {ruta}: {e}. Se usan valores por defecto.")
    else:
        try:
            with open(ruta, "w", encoding="utf-8") as f:
                json.dump(por_defecto, f, indent=2, ensure_ascii=False)
        except OSError:
            pass
    return cfg


def firmar(clave: str, nonce: str) -> str:
    """Firma HMAC-SHA256 del reto enviado por el servidor (la clave nunca viaja)."""
    return hmac.new(clave.encode("utf-8"), nonce.encode("utf-8"), hashlib.sha256).hexdigest()


def firma_valida(clave: str, nonce: str, firma: str) -> bool:
    return hmac.compare_digest(firmar(clave, nonce), str(firma or ""))


def nombre_seguro(texto: str, maximo: int = 60) -> str:
    """Convierte un texto en un nombre válido de carpeta/archivo (sin tildes ni símbolos)."""
    t = unicodedata.normalize("NFKD", texto).encode("ascii", "ignore").decode("ascii")
    t = re.sub(r"[^A-Za-z0-9._ -]", "", t).strip().replace(" ", "_")
    t = re.sub(r"_+", "_", t)
    return (t or "sin_nombre")[:maximo]


def ip_local() -> str:
    """IP de esta máquina en la red local (sin enviar tráfico real)."""
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(("10.255.255.255", 1))
        return s.getsockname()[0]
    except OSError:
        return "127.0.0.1"
    finally:
        s.close()


def formato_tiempo(segundos: float | None) -> str:
    if segundos is None:
        return "—"
    s = max(0, int(round(segundos)))
    h, r = divmod(s, 3600)
    m, s = divmod(r, 60)
    return f"{h:d}:{m:02d}:{s:02d}" if h else f"{m:02d}:{s:02d}"


def formato_tamano(n: int) -> str:
    for unidad in ("B", "KB", "MB", "GB"):
        if n < 1024 or unidad == "GB":
            return f"{n:.0f} {unidad}" if unidad == "B" else f"{n:.1f} {unidad}"
        n /= 1024
    return f"{n} B"
