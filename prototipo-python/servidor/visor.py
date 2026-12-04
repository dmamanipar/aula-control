"""Ventana de vista en vivo y control remoto (ratón y teclado) de un equipo cliente."""
import io
import time
import tkinter as tk
from tkinter import ttk

from PIL import Image, ImageTk

BOTONES_TK = {1: "izquierdo", 2: "medio", 3: "derecho"}


class VisorRemoto(tk.Toplevel):
    def __init__(self, master, nucleo, equipo: str, titulo: str, al_cerrar):
        super().__init__(master)
        self.nucleo, self.equipo, self.al_cerrar = nucleo, equipo, al_cerrar
        self.title(f"Pantalla de {titulo}")
        self.geometry("1100x720")
        self.minsize(480, 320)

        barra = ttk.Frame(self, padding=4)
        barra.pack(fill="x")
        self.var_control = tk.BooleanVar(value=False)
        ttk.Checkbutton(barra, text="Permitir control (ratón y teclado)",
                        variable=self.var_control).pack(side="left")
        ttk.Label(barra, text="   Fotogramas/s:").pack(side="left")
        self.var_fps = tk.IntVar(value=8)
        sp = ttk.Spinbox(barra, from_=1, to=20, width=4, textvariable=self.var_fps,
                         command=self._reiniciar_stream)
        sp.pack(side="left")
        ttk.Button(barra, text="Ctrl+Alt+Supr no se envía (lo bloquea el S.O.)",
                   state="disabled").pack(side="right")
        self.lbl_info = ttk.Label(barra, text="Esperando imagen…")
        self.lbl_info.pack(side="left", padx=12)

        self.lienzo = tk.Canvas(self, bg="black", highlightthickness=0, takefocus=1)
        self.lienzo.pack(fill="both", expand=True)

        self._img_tk = None
        self._geo = (0, 0, 1, 1)      # desplazamiento x, y, ancho, alto de la imagen dibujada
        self._ultimo_mov = 0.0
        self._frames, self._t0 = 0, time.time()

        lz = self.lienzo
        lz.bind("<Motion>", self._mover)
        for b in (1, 2, 3):
            lz.bind(f"<ButtonPress-{b}>", lambda e, b=b: self._boton(e, b, "pulsar"))
            lz.bind(f"<ButtonRelease-{b}>", lambda e, b=b: self._boton(e, b, "soltar"))
        lz.bind("<MouseWheel>", lambda e: self._rueda(e, 1 if e.delta > 0 else -1))
        lz.bind("<Button-4>", lambda e: self._rueda(e, 1))       # Linux
        lz.bind("<Button-5>", lambda e: self._rueda(e, -1))
        self.bind("<KeyPress>", lambda e: self._tecla(e, "pulsar"))
        self.bind("<KeyRelease>", lambda e: self._tecla(e, "soltar"))

        self.protocol("WM_DELETE_WINDOW", self.cerrar)
        self.nucleo.iniciar_stream(equipo, fps=self.var_fps.get())

    def _reiniciar_stream(self):
        self.nucleo.iniciar_stream(self.equipo, fps=int(self.var_fps.get()))

    def mostrar_frame(self, jpeg: bytes):
        try:
            img = Image.open(io.BytesIO(jpeg))
            img.load()
        except Exception:
            return
        cw, ch = max(1, self.lienzo.winfo_width()), max(1, self.lienzo.winfo_height())
        escala = min(cw / img.width, ch / img.height)
        w, h = max(1, int(img.width * escala)), max(1, int(img.height * escala))
        if (w, h) != img.size:
            img = img.resize((w, h), Image.BILINEAR)
        self._img_tk = ImageTk.PhotoImage(img)
        x, y = (cw - w) // 2, (ch - h) // 2
        self._geo = (x, y, w, h)
        self.lienzo.delete("all")
        self.lienzo.create_image(x, y, anchor="nw", image=self._img_tk)
        self._frames += 1
        dt = time.time() - self._t0
        if dt >= 2:
            self.lbl_info.config(text=f"{self._frames / dt:.1f} fps · {len(jpeg) // 1024} KB/fotograma")
            self._frames, self._t0 = 0, time.time()

    # ------------------------------------------------- envío de entradas
    def _normalizar(self, e):
        x, y, w, h = self._geo
        nx, ny = (e.x - x) / w, (e.y - y) / h
        if 0 <= nx <= 1 and 0 <= ny <= 1:
            return round(nx, 5), round(ny, 5)
        return None

    def _enviar(self, ev: dict):
        if self.var_control.get():
            self.nucleo.enviar_entrada(self.equipo, ev)

    def _mover(self, e):
        ahora = time.time()
        if ahora - self._ultimo_mov < 0.03:     # máx. ~33 movimientos/s
            return
        self._ultimo_mov = ahora
        p = self._normalizar(e)
        if p:
            self._enviar({"tipo": "mover", "x": p[0], "y": p[1]})

    def _boton(self, e, b, accion):
        self.lienzo.focus_set()
        p = self._normalizar(e)
        if p:
            self._enviar({"tipo": accion, "boton": BOTONES_TK[b], "x": p[0], "y": p[1]})

    def _rueda(self, e, dy):
        self._enviar({"tipo": "rueda", "dy": dy})

    def _tecla(self, e, accion):
        char = e.char if (e.char and len(e.char) == 1 and e.char.isprintable()) else ""
        self._enviar({"tipo": "tecla", "accion": accion, "keysym": e.keysym, "char": char})
        return "break"

    def cerrar(self):
        try:
            self.nucleo.detener_stream(self.equipo)
        finally:
            self.al_cerrar(self.equipo)
            self.destroy()
