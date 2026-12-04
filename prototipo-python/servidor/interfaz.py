"""Interfaz gráfica del servidor (consola del docente / administrador)."""
import datetime as dt
import io
import os
import queue
import subprocess
import sys
import tkinter as tk
from tkinter import filedialog, messagebox, scrolledtext, simpledialog, ttk

from PIL import Image, ImageTk

from common.utilidades import formato_tiempo, ip_local
from servidor.nucleo import EN_SESION, NucleoServidor
from servidor.visor import VisorRemoto

COLUMNAS = (
    ("equipo", "Equipo", 130), ("ip", "IP", 110), ("codigo", "Código", 90),
    ("nombre", "Nombre completo", 210), ("estado", "Estado", 170),
    ("restante", "Restante", 80), ("fin", "Termina", 70), ("capturas", "Capturas", 70),
)
MINI_W, MINI_H = 240, 150


class AppServidor:
    def __init__(self, root: tk.Tk, cfg: dict):
        self.root = root
        self.cfg = cfg
        self.q: queue.Queue = queue.Queue()
        self.nucleo = NucleoServidor(cfg, lambda ev, eq, d=None: self.q.put((ev, eq, d or {})))
        self.visores: dict[str, VisorRemoto] = {}
        self.miniaturas: dict[str, dict] = {}

        root.title("Aula Control – Servidor")
        root.geometry("1280x760")
        root.minsize(1000, 600)
        self._construir()
        try:
            self.nucleo.arrancar()
        except OSError as e:
            messagebox.showerror("Aula Control", f"No se pudo abrir el puerto {cfg['puerto']}:\n{e}")
            root.destroy()
            return
        self.lbl_servidor.config(
            text=f"Servidor activo en {ip_local()}:{cfg['puerto']}   ·   Grabaciones en: "
                 f"{os.path.abspath(cfg['carpeta_grabaciones'])}")
        root.protocol("WM_DELETE_WINDOW", self._salir)
        root.after(50, self._procesar_cola)
        root.after(1000, self._tic)

    # ------------------------------------------------------------ interfaz
    def _construir(self):
        estilo = ttk.Style()
        try:
            estilo.theme_use("clam")
        except tk.TclError:
            pass
        estilo.configure("Accion.TButton", padding=6)
        estilo.configure("Inicio.TButton", padding=8, font=("Segoe UI", 10, "bold"))

        self.lbl_servidor = ttk.Label(self.root, padding=(8, 6), text="Iniciando…")
        self.lbl_servidor.pack(fill="x")

        cuerpo = ttk.PanedWindow(self.root, orient="horizontal")
        cuerpo.pack(fill="both", expand=True, padx=6)

        # --- izquierda: pestañas Equipos / Miniaturas
        izq = ttk.Frame(cuerpo)
        cuerpo.add(izq, weight=4)
        self.pestanas = ttk.Notebook(izq)
        self.pestanas.pack(fill="both", expand=True)

        tab_tabla = ttk.Frame(self.pestanas)
        self.pestanas.add(tab_tabla, text="Equipos")
        self.tabla = ttk.Treeview(tab_tabla, columns=[c[0] for c in COLUMNAS],
                                  show="headings", selectmode="extended")
        for clave, titulo, ancho in COLUMNAS:
            self.tabla.heading(clave, text=titulo)
            self.tabla.column(clave, width=ancho, anchor="w")
        sb = ttk.Scrollbar(tab_tabla, orient="vertical", command=self.tabla.yview)
        self.tabla.configure(yscrollcommand=sb.set)
        self.tabla.pack(side="left", fill="both", expand=True)
        sb.pack(side="right", fill="y")
        self.tabla.tag_configure("desconectado", foreground="#888")
        self.tabla.tag_configure("sesion", background="#e6f4ea")
        self.tabla.tag_configure("urgente", background="#fdecea")
        self.tabla.bind("<Double-1>", lambda e: self._ver_pantalla())

        tab_mini = ttk.Frame(self.pestanas)
        self.pestanas.add(tab_mini, text="Miniaturas")
        self.lienzo_mini = tk.Canvas(tab_mini, highlightthickness=0, bg="#20232a")
        sb2 = ttk.Scrollbar(tab_mini, orient="vertical", command=self.lienzo_mini.yview)
        self.lienzo_mini.configure(yscrollcommand=sb2.set)
        sb2.pack(side="right", fill="y")
        self.lienzo_mini.pack(side="left", fill="both", expand=True)
        self.marco_mini = tk.Frame(self.lienzo_mini, bg="#20232a")
        self.lienzo_mini.create_window(0, 0, anchor="nw", window=self.marco_mini)
        self.marco_mini.bind("<Configure>", lambda e: self.lienzo_mini.configure(
            scrollregion=self.lienzo_mini.bbox("all")))
        self.lienzo_mini.bind("<Configure>", lambda e: self._ordenar_miniaturas())

        # --- derecha: acciones
        der = ttk.Frame(cuerpo, padding=(8, 0))
        cuerpo.add(der, weight=1)

        ttk.Button(der, text="Seleccionar todos", command=self._seleccionar_todos,
                   style="Accion.TButton").pack(fill="x", pady=(0, 6))

        f1 = ttk.LabelFrame(der, text=" 1. Identificación ", padding=8)
        f1.pack(fill="x", pady=4)
        ttk.Button(f1, text="Enviar formulario (código y nombre)",
                   command=self._pedir_registro, style="Accion.TButton").pack(fill="x")

        f2 = ttk.LabelFrame(der, text=" 2. Sesión cronometrada ", padding=8)
        f2.pack(fill="x", pady=4)
        self.var_duracion = tk.IntVar(value=int(self.cfg["duracion_defecto_min"]))
        self.var_intervalo = tk.IntVar(value=int(self.cfg["intervalo_captura_s"]))
        self.var_ampliar = tk.IntVar(value=10)
        self._campo(f2, "Duración (minutos):", self.var_duracion, 1, 1440)
        self._campo(f2, "Captura cada (segundos):", self.var_intervalo, 1, 600)
        self.lbl_fin_previsto = ttk.Label(f2, foreground="#555")
        self.lbl_fin_previsto.pack(fill="x", pady=(2, 6))
        ttk.Button(f2, text="▶  Iniciar sesión y grabación", command=self._iniciar,
                   style="Inicio.TButton").pack(fill="x", pady=2)
        fila = ttk.Frame(f2)
        fila.pack(fill="x", pady=(8, 2))
        ttk.Spinbox(fila, from_=1, to=600, width=5, textvariable=self.var_ampliar).pack(side="left")
        ttk.Label(fila, text=" min").pack(side="left")
        ttk.Button(fila, text="＋ Ampliar tiempo", command=self._ampliar).pack(
            side="left", fill="x", expand=True, padx=(6, 0))
        ttk.Button(f2, text="■  Finalizar sesión ahora", command=self._finalizar,
                   style="Accion.TButton").pack(fill="x", pady=(6, 0))

        f3 = ttk.LabelFrame(der, text=" Control remoto ", padding=8)
        f3.pack(fill="x", pady=4)
        ttk.Button(f3, text="Ver / controlar pantalla", command=self._ver_pantalla,
                   style="Accion.TButton").pack(fill="x", pady=1)
        fila2 = ttk.Frame(f3)
        fila2.pack(fill="x", pady=1)
        ttk.Button(fila2, text="Bloquear", command=lambda: self._bloquear(True)).pack(
            side="left", fill="x", expand=True)
        ttk.Button(fila2, text="Desbloquear", command=lambda: self._bloquear(False)).pack(
            side="left", fill="x", expand=True, padx=(4, 0))
        ttk.Button(f3, text="Enviar mensaje…", command=self._mensaje,
                   style="Accion.TButton").pack(fill="x", pady=1)

        f4 = ttk.LabelFrame(der, text=" Archivos ", padding=8)
        f4.pack(fill="x", pady=4)
        ttk.Button(f4, text="Enviar archivo(s) a los equipos…", command=self._enviar_archivos,
                   style="Accion.TButton").pack(fill="x")

        ttk.Button(der, text="Abrir carpeta de grabaciones", command=self._abrir_grabaciones,
                   style="Accion.TButton").pack(fill="x", pady=(10, 2))
        ttk.Button(der, text="Quitar desconectados de la lista", command=self._olvidar).pack(fill="x")

        # --- abajo: registro de actividad
        self.txt_log = scrolledtext.ScrolledText(self.root, height=8, state="disabled",
                                                 font=("Consolas", 9))
        self.txt_log.pack(fill="x", padx=6, pady=6)

    def _campo(self, padre, texto, var, mini, maxi):
        fila = ttk.Frame(padre)
        fila.pack(fill="x", pady=2)
        ttk.Label(fila, text=texto).pack(side="left")
        ttk.Spinbox(fila, from_=mini, to=maxi, width=6, textvariable=var).pack(side="right")

    # ----------------------------------------------------------- utilidades
    def _log(self, texto, equipo=None):
        linea = f"[{dt.datetime.now():%H:%M:%S}] " + (f"{equipo}: " if equipo else "") + texto + "\n"
        self.txt_log.configure(state="normal")
        self.txt_log.insert("end", linea)
        self.txt_log.see("end")
        self.txt_log.configure(state="disabled")

    def _seleccionados(self, avisar=True) -> list[str]:
        sel = list(self.tabla.selection())
        if not sel and avisar:
            messagebox.showwarning("Aula Control", "Seleccione al menos un equipo en la lista.")
        return sel

    def _seleccionar_todos(self):
        self.tabla.selection_set(self.tabla.get_children())

    def _mostrar_problemas(self, titulo, problemas):
        if problemas:
            messagebox.showwarning(titulo, "\n".join(problemas))

    def _entero(self, var, nombre) -> int | None:
        try:
            v = int(var.get())
            if v <= 0:
                raise ValueError
            return v
        except (tk.TclError, ValueError):
            messagebox.showerror("Aula Control", f"Indique un valor válido para «{nombre}».")
            return None

    # -------------------------------------------------------------- acciones
    def _pedir_registro(self):
        sel = self._seleccionados()
        if sel:
            self._mostrar_problemas("Formulario", self.nucleo.pedir_registro(sel))

    def _iniciar(self):
        sel = self._seleccionados()
        if not sel:
            return
        minutos = self._entero(self.var_duracion, "Duración")
        intervalo = self._entero(self.var_intervalo, "Captura cada")
        if not minutos or not intervalo:
            return
        info = {r["equipo"]: r for r in self.nucleo.instantanea()}
        sin_registro = [e for e in sel if not info.get(e, {}).get("codigo")]
        if sin_registro:
            messagebox.showwarning(
                "Aula Control", "Estos equipos aún no completaron el formulario de código y nombre:\n\n"
                + "\n".join(sin_registro) + "\n\nEnvíe primero el formulario (paso 1).")
            return
        fin = dt.datetime.now() + dt.timedelta(minutes=minutos)
        if not messagebox.askyesno(
                "Iniciar sesión",
                f"Se iniciará la sesión en {len(sel)} equipo(s).\n\n"
                f"Duración: {minutos} min (termina a las {fin:%H:%M})\n"
                f"Captura de pantalla cada {intervalo} s\n\n¿Continuar?"):
            return
        self._mostrar_problemas("Iniciar sesión", self.nucleo.iniciar_sesion(sel, minutos, intervalo))

    def _ampliar(self):
        sel = self._seleccionados()
        minutos = sel and self._entero(self.var_ampliar, "Ampliar")
        if sel and minutos:
            self._mostrar_problemas("Ampliar tiempo", self.nucleo.ampliar(sel, minutos))

    def _finalizar(self):
        sel = self._seleccionados()
        if sel and messagebox.askyesno("Finalizar", f"¿Finalizar la sesión en {len(sel)} equipo(s)?"):
            self._mostrar_problemas("Finalizar", self.nucleo.finalizar(sel))

    def _ver_pantalla(self, equipo=None):
        if equipo is None:
            sel = self._seleccionados()
            if not sel:
                return
            equipo = sel[0]
        if equipo in self.visores:
            self.visores[equipo].lift()
            return
        info = {r["equipo"]: r for r in self.nucleo.instantanea()}.get(equipo, {})
        if not info.get("conectado"):
            messagebox.showwarning("Aula Control", f"{equipo} no está conectado.")
            return
        titulo = f"{equipo} – {info.get('nombre') or 'sin registrar'}"
        self.visores[equipo] = VisorRemoto(self.root, self.nucleo, equipo, titulo,
                                           al_cerrar=lambda e: self.visores.pop(e, None))

    def _bloquear(self, activar):
        sel = self._seleccionados()
        if sel:
            texto = "Pantalla bloqueada por el docente" if activar else ""
            self.nucleo.bloquear(sel, activar, texto)

    def _mensaje(self):
        sel = self._seleccionados()
        if sel:
            texto = simpledialog.askstring("Mensaje", "Texto a mostrar en los equipos:", parent=self.root)
            if texto:
                self.nucleo.enviar_mensaje(sel, texto)

    def _enviar_archivos(self):
        sel = self._seleccionados()
        if not sel:
            return
        rutas = filedialog.askopenfilenames(title="Archivos para enviar a los equipos")
        problemas = []
        for ruta in rutas:
            problemas += self.nucleo.ofrecer_archivo(sel, ruta)
        self._mostrar_problemas("Enviar archivos", sorted(set(problemas)))

    def _abrir_grabaciones(self):
        ruta = os.path.abspath(self.cfg["carpeta_grabaciones"])
        try:
            if sys.platform.startswith("win"):
                os.startfile(ruta)  # type: ignore[attr-defined]
            elif sys.platform == "darwin":
                subprocess.Popen(["open", ruta])
            else:
                subprocess.Popen(["xdg-open", ruta])
        except OSError as e:
            messagebox.showinfo("Grabaciones", f"Carpeta: {ruta}\n({e})")

    def _olvidar(self):
        self.nucleo.olvidar([r["equipo"] for r in self.nucleo.instantanea()])
        self._refrescar()

    # ----------------------------------------------------- refresco / eventos
    def _procesar_cola(self):
        frames, refrescar = {}, False
        for _ in range(400):
            try:
                ev, eq, d = self.q.get_nowait()
            except queue.Empty:
                break
            if ev == "frame":
                frames[eq] = d                          # solo el fotograma más reciente
            elif ev == "log":
                self._log(d["texto"], eq)
            elif ev in ("miniatura", "captura"):
                self._actualizar_miniatura(eq, d["jpeg"])
                refrescar = refrescar or ev == "captura"
            else:
                refrescar = True
        for eq, d in frames.items():
            v = self.visores.get(eq)
            if v:
                v.mostrar_frame(d["jpeg"])
        if refrescar:
            self._refrescar()
        self.root.after(40, self._procesar_cola)

    def _tic(self):
        self._refrescar()
        try:
            fin = dt.datetime.now() + dt.timedelta(minutes=int(self.var_duracion.get()))
            self.lbl_fin_previsto.config(text=f"Si inicia ahora, termina a las {fin:%H:%M}")
        except (tk.TclError, ValueError):
            self.lbl_fin_previsto.config(text="")
        self.root.after(1000, self._tic)

    def _refrescar(self):
        filas = self.nucleo.instantanea()
        existentes = set(self.tabla.get_children())
        for r in filas:
            estado = r["estado"] if r["conectado"] else (
                "Desconectado (sesión en curso)" if r["estado"] == EN_SESION else "Desconectado")
            restante = r["restante"]
            valores = (r["equipo"], r["ip"], r["codigo"] or "—", r["nombre"] or "—", estado,
                       formato_tiempo(restante) if restante is not None else "—",
                       f"{dt.datetime.fromtimestamp(r['fin']):%H:%M}" if restante is not None else "—",
                       r["capturas"])
            tags = ()
            if not r["conectado"]:
                tags = ("desconectado",)
            elif restante is not None:
                tags = ("urgente",) if restante <= 300 else ("sesion",)
            if r["equipo"] in existentes:
                self.tabla.item(r["equipo"], values=valores, tags=tags)
                existentes.discard(r["equipo"])
            else:
                self.tabla.insert("", "end", iid=r["equipo"], values=valores, tags=tags)
            self._rotulo_miniatura(r)
        for iid in existentes:
            self.tabla.delete(iid)
            m = self.miniaturas.pop(iid, None)
            if m:
                m["marco"].destroy()
                self._ordenar_miniaturas()

    # ----------------------------------------------------------- miniaturas
    def _crear_miniatura(self, equipo):
        marco = tk.Frame(self.marco_mini, bg="#2d313a", padx=4, pady=4, cursor="hand2")
        img = tk.Label(marco, bg="#111", width=MINI_W, height=MINI_H)
        img.pack()
        rot = tk.Label(marco, bg="#2d313a", fg="white", anchor="w", justify="left",
                       font=("Segoe UI", 9), wraplength=MINI_W)
        rot.pack(fill="x")
        for w in (marco, img, rot):
            w.bind("<Double-1>", lambda e, eq=equipo: self._ver_pantalla(eq))
            w.bind("<Button-1>", lambda e, eq=equipo: self.tabla.selection_set(eq))
        self.miniaturas[equipo] = {"marco": marco, "img": img, "rot": rot, "tk": None}
        self._ordenar_miniaturas()
        return self.miniaturas[equipo]

    def _ordenar_miniaturas(self):
        ancho = max(1, self.lienzo_mini.winfo_width())
        cols = max(1, ancho // (MINI_W + 16))
        for i, eq in enumerate(sorted(self.miniaturas)):
            self.miniaturas[eq]["marco"].grid(row=i // cols, column=i % cols, padx=6, pady=6)

    def _actualizar_miniatura(self, equipo, jpeg):
        m = self.miniaturas.get(equipo) or self._crear_miniatura(equipo)
        try:
            img = Image.open(io.BytesIO(jpeg))
            img.thumbnail((MINI_W, MINI_H))
        except Exception:
            return
        m["tk"] = ImageTk.PhotoImage(img)
        m["img"].configure(image=m["tk"], width=MINI_W, height=MINI_H)

    def _rotulo_miniatura(self, r):
        m = self.miniaturas.get(r["equipo"]) or self._crear_miniatura(r["equipo"])
        texto = f"{r['equipo']}  ·  {r['nombre'] or 'sin registrar'}"
        if r["restante"] is not None:
            texto += f"\n⏱ {formato_tiempo(r['restante'])}  ·  {r['capturas']} capturas"
        elif not r["conectado"]:
            texto += "\n(desconectado)"
        m["rot"].configure(text=texto, fg="white" if r["conectado"] else "#888")

    def _salir(self):
        en_curso = [r for r in self.nucleo.instantanea() if r["estado"] == EN_SESION]
        if en_curso and not messagebox.askyesno(
                "Salir", f"Hay {len(en_curso)} sesión(es) en curso. Si sale, se finalizarán.\n¿Salir?"):
            return
        self.nucleo.detener()
        self.root.destroy()
