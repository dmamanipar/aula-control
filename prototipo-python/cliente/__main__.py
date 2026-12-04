"""Punto de entrada del cliente:  python -m cliente"""
import os
import sys
import tkinter as tk

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from common.utilidades import cargar_config       # noqa: E402
from cliente.nucleo import CONFIG_POR_DEFECTO    # noqa: E402
from cliente.interfaz import AppCliente          # noqa: E402


def main():
    base = os.path.dirname(os.path.abspath(__file__))
    cfg = cargar_config(os.path.join(base, "config_cliente.json"), CONFIG_POR_DEFECTO)
    root = tk.Tk()
    AppCliente(root, cfg)
    root.mainloop()


if __name__ == "__main__":
    main()
