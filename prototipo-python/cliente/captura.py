"""Captura de la pantalla completa (todos los monitores) en JPEG."""
import io
import threading

from PIL import Image


class Capturador:
    """Usa `mss` (rápido y multiplataforma). Una instancia de mss por hilo."""

    def __init__(self):
        self._local = threading.local()

    def _sct(self):
        if not hasattr(self._local, "sct"):
            import mss
            self._local.sct = mss.mss()
        return self._local.sct

    def geometria(self) -> tuple[int, int, int, int]:
        """(izquierda, arriba, ancho, alto) del escritorio virtual completo."""
        m = self._sct().monitors[0]
        return m["left"], m["top"], m["width"], m["height"]

    def capturar(self, ancho_max: int | None = None, calidad: int = 70) -> tuple[bytes, tuple[int, int]]:
        sct = self._sct()
        raw = sct.grab(sct.monitors[0])
        img = Image.frombytes("RGB", raw.size, raw.bgra, "raw", "BGRX")
        if ancho_max and img.width > ancho_max:
            img = img.resize((ancho_max, max(1, round(img.height * ancho_max / img.width))),
                             Image.BILINEAR)
        buf = io.BytesIO()
        img.save(buf, "JPEG", quality=int(calidad))
        return buf.getvalue(), img.size
