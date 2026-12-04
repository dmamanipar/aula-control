"""Reproduce en este equipo los eventos de ratón y teclado enviados por el servidor."""

TECLAS_ESPECIALES = {
    "Return": "enter", "KP_Enter": "enter", "BackSpace": "backspace", "Tab": "tab",
    "Escape": "esc", "Delete": "delete", "Insert": "insert", "Home": "home", "End": "end",
    "Prior": "page_up", "Next": "page_down", "Left": "left", "Right": "right", "Up": "up",
    "Down": "down", "Shift_L": "shift", "Shift_R": "shift_r", "Control_L": "ctrl",
    "Control_R": "ctrl_r", "Alt_L": "alt", "Alt_R": "alt_r", "Super_L": "cmd",
    "Super_R": "cmd_r", "Win_L": "cmd", "Win_R": "cmd_r", "Caps_Lock": "caps_lock",
    "space": "space", "ISO_Level3_Shift": "alt_gr", "Menu": "menu", "Print": "print_screen",
    **{f"F{i}": f"f{i}" for i in range(1, 13)},
}


class EjecutorEntrada:
    def __init__(self, capturador):
        self.capturador = capturador
        self.disponible = False
        self.error = ""
        self._geo = None
        try:
            from pynput import keyboard, mouse
            self._kb_mod, self._mouse_mod = keyboard, mouse
            self.teclado = keyboard.Controller()
            self.raton = mouse.Controller()
            self.disponible = True
        except Exception as e:      # sin pynput o sin sesión gráfica: solo vista
            self.error = str(e)

    def _geometria(self):
        if self._geo is None:
            self._geo = self.capturador.geometria()
        return self._geo

    def refrescar_geometria(self):
        self._geo = None

    def _posicionar(self, ev):
        if "x" in ev and "y" in ev:
            izq, arr, ancho, alto = self._geometria()
            x = izq + min(ancho - 1, max(0, int(float(ev["x"]) * ancho)))
            y = arr + min(alto - 1, max(0, int(float(ev["y"]) * alto)))
            self.raton.position = (x, y)

    def _boton(self, nombre):
        B = self._mouse_mod.Button
        return {"izquierdo": B.left, "derecho": B.right, "medio": B.middle}.get(nombre, B.left)

    def _tecla(self, ev):
        Key, KeyCode = self._kb_mod.Key, self._kb_mod.KeyCode
        keysym, char = ev.get("keysym", ""), ev.get("char", "")
        if keysym in TECLAS_ESPECIALES:
            return getattr(Key, TECLAS_ESPECIALES[keysym], None)
        if len(keysym) == 1:
            return KeyCode.from_char(keysym)
        if char:
            return KeyCode.from_char(char)
        return None

    def aplicar(self, ev: dict):
        if not self.disponible:
            return
        try:
            t = ev.get("tipo")
            if t in ("mover", "pulsar", "soltar"):
                self._posicionar(ev)
                if t == "pulsar":
                    self.raton.press(self._boton(ev.get("boton")))
                elif t == "soltar":
                    self.raton.release(self._boton(ev.get("boton")))
            elif t == "rueda":
                self.raton.scroll(0, int(ev.get("dy", 0)))
            elif t == "tecla":
                k = self._tecla(ev)
                if k is not None:
                    (self.teclado.press if ev.get("accion") == "pulsar" else self.teclado.release)(k)
        except Exception:
            pass
