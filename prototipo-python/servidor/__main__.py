"""Punto de entrada del servidor:  python -m servidor"""
import os
import sys
import tkinter as tk

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from common.utilidades import cargar_config          # noqa: E402
from servidor.nucleo import CONFIG_POR_DEFECTO      # noqa: E402
from servidor.interfaz import AppServidor           # noqa: E402


def main():
    base = os.path.dirname(os.path.abspath(__file__))
    cfg = cargar_config(os.path.join(base, "config_servidor.json"), CONFIG_POR_DEFECTO)
    if not os.path.isabs(cfg["carpeta_grabaciones"]):
        cfg["carpeta_grabaciones"] = os.path.join(os.path.dirname(base), cfg["carpeta_grabaciones"])
    root = tk.Tk()
    AppServidor(root, cfg)
    root.mainloop()


if __name__ == "__main__":
    main()
