"""Interfaz del cliente: formulario de registro, cuenta regresiva, archivos y bloqueo."""
import os
import queue
import threading
import tkinter as tk
from tkinter import filedialog, messagebox, ttk

from common.utilidades import formato_tamano, formato_tiempo
from cliente.nucleo import NucleoCliente


class AppCliente:
    def __init__(self, root: tk.Tk, cfg: dict):
        self.root = root
        self.cfg = cfg
        self.q: queue.Queue = queue.Queue()
        self.nucleo = NucleoCliente(cfg, self.q.put)
        self.codigo = self.nombre = ""
        self.ventana_form = None
        self.ventana_bloqueo = None
        self.barra_tiempo = None

        root.title("Aula Control – Equipo")
        root.geometry("460x420")
        root.minsize(400, 360)
        self._construir()
        root.protocol("WM_DELETE_WINDOW", self._cerrar)
        threading.Thread(target=self.nucleo.ejecutar, daemon=True).start()
        root.after(100, self._procesar_cola)
        root.after(500, self._tic)

    # ------------------------------------------------------------ interfaz
    def _construir(self):
        try:
            ttk.Style().theme_use("clam")
        except tk.TclError:
            pass
        marco = ttk.Frame(self.root, padding=12)
        marco.pack(fill="both", expand=True)

        self.lbl_estado = ttk.Label(marco, text="Iniciando…", foreground="#666")
        self.lbl_estado.pack(anchor="w")
        self.lbl_identidad = ttk.Label(marco, text="Participante: (sin registrar)",
                                       font=("Segoe UI", 10, "bold"))
        self.lbl_identidad.pack(anchor="w", pady=(4, 8))

        caja = ttk.LabelFrame(marco, text=" Tiempo restante ", padding=8)
        caja.pack(fill="x")
        self.lbl_tiempo = ttk.Label(caja, text="Sin sesión activa", font=("Segoe UI", 22, "bold"),
                                    anchor="center")
        self.lbl_tiempo.pack(fill="x")
        self.lbl_grabando = ttk.Label(caja, text="", foreground="#b00020", anchor="center")
        self.lbl_grabando.pack(fill="x")

        arch = ttk.LabelFrame(marco, text=" Archivos enviados por el servidor ", padding=8)
        arch.pack(fill="both", expand=True, pady=(10, 0))
        self.lista = ttk.Treeview(arch, columns=("nombre", "tam", "estado"), show="headings", height=5)
        for c, t, w in (("nombre", "Archivo", 220), ("tam", "Tamaño", 70), ("estado", "Estado", 110)):
            self.lista.heading(c, text=t)
            self.lista.column(c, width=w)
        self.lista.pack(fill="both", expand=True)
        self.lista.bind("<Double-1>", lambda e: self._descargar())
        fila = ttk.Frame(arch)
        fila.pack(fill="x", pady=(6, 0))
        ttk.Button(fila, text="⬇  Descargar…", command=self._descargar).pack(side="left")
        ttk.Button(fila, text="Abrir carpeta de descargas",
                   command=self._abrir_descargas).pack(side="right")

    # -------------------------------------------------------- formulario
    def _mostrar_formulario(self, error=None):
        if self.ventana_form and self.ventana_form.winfo_exists():
            self.ventana_form.lift()
            if error:
                messagebox.showerror("Registro", error, parent=self.ventana_form)
            return
        self.root.deiconify()
        v = self.ventana_form = tk.Toplevel(self.root)
        v.title("Registro del participante")
        v.resizable(False, False)
        v.attributes("-topmost", True)
        v.protocol("WM_DELETE_WINDOW", lambda: None)      # obligatorio completarlo
        cont = ttk.Frame(v, padding=20)
        cont.pack()
        ttk.Label(cont, text="Identifíquese para continuar",
                  font=("Segoe UI", 13, "bold")).grid(row=0, column=0, columnspan=2, pady=(0, 12))
        ttk.Label(cont, text="Código:").grid(row=1, column=0, sticky="e", pady=4)
        e_cod = ttk.Entry(cont, width=32)
        e_cod.grid(row=1, column=1, pady=4)
        ttk.Label(cont, text="Nombre completo:").grid(row=2, column=0, sticky="e", pady=4)
        e_nom = ttk.Entry(cont, width=32)
        e_nom.grid(row=2, column=1, pady=4)
        e_cod.insert(0, self.codigo)
        e_nom.insert(0, self.nombre)
        lbl_err = ttk.Label(cont, text=error or "", foreground="#b00020")
        lbl_err.grid(row=3, column=0, columnspan=2)

        def enviar(_=None):
            codigo = e_cod.get().strip()
            nombre = " ".join(e_nom.get().split())
            if not codigo or not nombre:
                lbl_err.config(text="Complete el código y el nombre completo.")
                return
            if len(nombre.split()) < 2:
                lbl_err.config(text="Escriba nombre(s) y apellido(s).")
                return
            if not self.nucleo.enviar_registro(codigo, nombre):
                lbl_err.config(text="Sin conexión con el servidor. Intente de nuevo.")
                return
            self.codigo, self.nombre = codigo, nombre
            v.destroy()
            self.ventana_form = None

        ttk.Button(cont, text="Enviar", command=enviar).grid(row=4, column=0, columnspan=2,
                                                             pady=(12, 0), ipadx=20)
        v.bind("<Return>", enviar)
        v.update_idletasks()
        x = (v.winfo_screenwidth() - v.winfo_width()) // 2
        y = (v.winfo_screenheight() - v.winfo_height()) // 3
        v.geometry(f"+{x}+{y}")
        v.grab_set()
        e_cod.focus_force()

    # ------------------------------------------------- barra de tiempo
    def _mostrar_barra(self, mostrar: bool):
        if mostrar and not (self.barra_tiempo and self.barra_tiempo.winfo_exists()):
            b = self.barra_tiempo = tk.Toplevel(self.root)
            b.overrideredirect(True)
            b.attributes("-topmost", True)
            try:
                b.attributes("-alpha", 0.9)
            except tk.TclError:
                pass
            self.lbl_barra = tk.Label(b, text="", font=("Segoe UI", 11, "bold"), fg="white",
                                      bg="#1a73e8", padx=12, pady=4)
            self.lbl_barra.pack()
            b.update_idletasks()
            b.geometry(f"+{b.winfo_screenwidth() - 260}+8")
        elif not mostrar and self.barra_tiempo:
            self.barra_tiempo.destroy()
            self.barra_tiempo = None

    # ---------------------------------------------------------- bloqueo
    def _bloquear(self, activar: bool, texto: str):
        if activar:
            if self.ventana_bloqueo and self.ventana_bloqueo.winfo_exists():
                return
            v = self.ventana_bloqueo = tk.Toplevel(self.root)
            v.attributes("-fullscreen", True)
            v.attributes("-topmost", True)
            v.configure(bg="black")
            v.protocol("WM_DELETE_WINDOW", lambda: None)
            tk.Label(v, text=texto or "Pantalla bloqueada", fg="white", bg="black",
                     font=("Segoe UI", 28, "bold")).place(relx=0.5, rely=0.5, anchor="center")
            v.grab_set()
        elif self.ventana_bloqueo:
            self.ventana_bloqueo.destroy()
            self.ventana_bloqueo = None

    # --------------------------------------------------------- archivos
    def _descargar(self):
        sel = self.lista.selection()
        if not sel:
            messagebox.showinfo("Descargar", "Seleccione un archivo de la lista.")
            return
        id_ = sel[0]
        oferta = self.nucleo.ofertas.get(id_)
        if not oferta:
            return
        ruta = filedialog.asksaveasfilename(title="Guardar archivo como",
                                            initialdir=self.nucleo.carpeta_descargas(),
                                            initialfile=oferta["nombre"])
        if ruta and self.nucleo.descargar(id_, ruta):
            self.lista.set(id_, "estado", "Descargando…")

    def _abrir_descargas(self):
        ruta = self.nucleo.carpeta_descargas()
        try:
            if os.name == "nt":
                os.startfile(ruta)  # type: ignore[attr-defined]
            else:
                import subprocess
                import sys
                subprocess.Popen(["open" if sys.platform == "darwin" else "xdg-open", ruta])
        except OSError:
            messagebox.showinfo("Descargas", ruta)

    # ----------------------------------------------------------- eventos
    def _procesar_cola(self):
        for _ in range(100):
            try:
                ev, d = self.q.get_nowait()
            except queue.Empty:
                break
            self._evento(ev, d)
        self.root.after(100, self._procesar_cola)

    def _evento(self, ev, d):
        if ev == "estado":
            self.lbl_estado.config(text=d["texto"],
                                   foreground="#137333" if d.get("conectado") else "#b06000")
        elif ev == "formulario":
            self._mostrar_formulario(d.get("error"))
        elif ev == "registrado":
            self.codigo, self.nombre = d.get("codigo") or "", d.get("nombre") or ""
            self.lbl_identidad.config(text=f"Participante: {self.codigo} – {self.nombre}")
        elif ev == "sesion":
            self.lbl_grabando.config(text=f"● Sesión en curso – se registran capturas de pantalla "
                                          f"cada {d['intervalo']:g} s")
            self._mostrar_barra(True)
            if not d.get("reanudada"):
                self.root.deiconify()
                messagebox.showinfo("Sesión iniciada",
                                    f"La sesión ha comenzado.\nTiempo disponible: "
                                    f"{formato_tiempo(d.get('restante'))}.\n\n"
                                    "Durante la sesión se guardan capturas de su pantalla.")
        elif ev == "ampliado":
            messagebox.showinfo("Tiempo ampliado",
                                f"El servidor amplió el tiempo en {d['minutos']:g} minuto(s).")
        elif ev == "fin":
            self._mostrar_barra(False)
            self.lbl_tiempo.config(text="Sesión finalizada")
            self.lbl_grabando.config(text="")
            self.root.deiconify()
            messagebox.showinfo("Fin de la sesión", d.get("motivo", "La sesión ha terminado."))
        elif ev == "oferta":
            if not self.lista.exists(d["id"]):
                self.lista.insert("", 0, iid=d["id"],
                                  values=(d["nombre"], formato_tamano(int(d.get("tam", 0))), "Disponible"))
            self.root.deiconify()
            self.root.lift()
        elif ev == "descarga_progreso":
            if self.lista.exists(d["id"]):
                self.lista.set(d["id"], "estado", f"Descargando {d['pct']}%")
        elif ev == "descargado":
            if self.lista.exists(d["id"]):
                self.lista.set(d["id"], "estado", "✔ Descargado")
            messagebox.showinfo("Descarga completa", f"Archivo guardado en:\n{d['ruta']}")
        elif ev == "descarga_error":
            if self.lista.exists(d["id"]):
                self.lista.set(d["id"], "estado", "Error")
            messagebox.showerror("Descarga", d.get("texto", "Error"))
        elif ev == "mensaje":
            self.root.deiconify()
            messagebox.showinfo("Mensaje del servidor", d.get("texto", ""))
        elif ev == "bloquear":
            self._bloquear(d["activar"], d.get("texto", ""))

    def _tic(self):
        r = self.nucleo.restante()
        if r is not None:
            texto = formato_tiempo(r)
            self.lbl_tiempo.config(text=texto, foreground="#b00020" if r <= 300 else "#202124")
            if self.barra_tiempo and self.barra_tiempo.winfo_exists():
                self.lbl_barra.config(text=f"⏱ Tiempo restante  {texto}",
                                      bg="#d93025" if r <= 300 else "#1a73e8")
        self.root.after(500, self._tic)

    def _cerrar(self):
        if self.cfg.get("permitir_cerrar"):
            self.nucleo.detener()
            self.root.destroy()
        else:
            self.root.iconify()      # el cliente sigue activo en segundo plano
