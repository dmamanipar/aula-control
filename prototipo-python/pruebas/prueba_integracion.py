"""
Prueba de extremo a extremo sin interfaz gráfica:
registro -> sesión cronometrada con capturas -> ampliación -> fin automático,
envío/descarga de archivo, vista remota, rechazo por clave incorrecta.

Uso (desde la carpeta aula_control):  python pruebas/prueba_integracion.py
Requiere una sesión gráfica (o Xvfb en Linux) para capturar la pantalla.
"""
import hashlib
import json
import os
import queue
import shutil
import sys
import tempfile
import threading
import time

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from cliente.nucleo import NucleoCliente                      # noqa: E402
from servidor.nucleo import EN_SESION, FINALIZADO, NucleoServidor  # noqa: E402

PUERTO = 9600
CLAVE = "clave-de-prueba"


def esperar(cond, seg=10, paso=0.05):
    fin = time.time() + seg
    while time.time() < fin:
        if cond():
            return True
        time.sleep(paso)
    return False


def eventos_de(q):
    out = []
    while True:
        try:
            out.append(q.get_nowait())
        except queue.Empty:
            return out


def main():
    tmp = tempfile.mkdtemp(prefix="aula_")
    ev_srv, ev_cli = queue.Queue(), queue.Queue()
    srv = NucleoServidor({"puerto": PUERTO, "clave": CLAVE, "anunciar_en_red": False,
                          "carpeta_grabaciones": os.path.join(tmp, "grabaciones"),
                          "intervalo_miniaturas_s": 1},
                         lambda e, eq, d=None: ev_srv.put((e, eq, d or {})))
    srv.arrancar()

    cli = NucleoCliente({"servidor_ip": "127.0.0.1", "puerto": PUERTO, "clave": CLAVE,
                         "carpeta_descargas": os.path.join(tmp, "descargas")}, ev_cli.put)
    threading.Thread(target=cli.ejecutar, daemon=True).start()
    ok = lambda m: print("  ✔", m)

    # 1. Conexión
    assert esperar(lambda: any(r["conectado"] for r in srv.instantanea())), "no conectó"
    equipo = srv.instantanea()[0]["equipo"]
    ok(f"cliente conectado y autenticado ({equipo})")

    # 2. No se puede iniciar sin registro
    probl = srv.iniciar_sesion([equipo], 1, 1)
    assert probl and "registrado" in probl[0], probl
    ok("sesión bloqueada hasta completar el formulario")

    # 3. Formulario
    srv.pedir_registro([equipo])
    assert esperar(lambda: any(e == "formulario" for e, _ in eventos_de(ev_cli))), "sin formulario"
    cli.enviar_registro("A-2024-017", "María José Pérez Quispe")
    assert esperar(lambda: srv.instantanea()[0]["codigo"] == "A-2024-017")
    ok("formulario mostrado en el cliente y registro recibido en el servidor")

    # 4. Sesión de 0.1 min (6 s) con capturas cada 1 s, ampliada 0.05 min (3 s)
    t0 = time.time()
    assert srv.iniciar_sesion([equipo], 0.1, 1) == []
    assert esperar(lambda: cli.sesion_activa)
    time.sleep(2)
    assert srv.ampliar([equipo], 0.05) == []
    assert esperar(lambda: srv.instantanea()[0]["estado"] == FINALIZADO, seg=15)
    duracion = time.time() - t0
    assert 8.5 <= duracion <= 10.5, duracion
    assert esperar(lambda: not cli.sesion_activa)
    r = srv.instantanea()[0]
    ok(f"sesión de 6 s + 3 s ampliados terminó sola a los {duracion:.1f} s; "
       f"el cliente dejó de grabar")
    capturas = sorted(f for f in os.listdir(r["carpeta"]) if f.endswith(".jpg"))
    meta = json.load(open(os.path.join(r["carpeta"], "sesion.json"), encoding="utf-8"))
    assert len(capturas) >= 8 and meta["capturas"] == len(capturas), (len(capturas), meta)
    assert meta["motivo_fin"] == "Tiempo cumplido" and len(meta["ampliaciones"]) == 1
    assert os.path.exists(os.path.join(r["carpeta"], "registro_capturas.csv"))
    ok(f"{len(capturas)} capturas guardadas en {os.path.relpath(r['carpeta'], tmp)}")
    n_antes = r["capturas"]
    time.sleep(2)
    assert srv.instantanea()[0]["capturas"] == n_antes
    ok("no se graban capturas fuera de la sesión")

    # 5. Envío y descarga de archivo (3 MB, varios trozos)
    origen = os.path.join(tmp, "practica.bin")
    with open(origen, "wb") as f:
        f.write(os.urandom(3 * 1024 * 1024 + 123))
    srv.ofrecer_archivo([equipo], origen)
    assert esperar(lambda: len(cli.ofertas) == 1)
    id_ = next(iter(cli.ofertas))
    destino = os.path.join(cli.carpeta_descargas(), "practica.bin")
    cli.descargar(id_, destino)
    assert esperar(lambda: os.path.exists(destino) and not os.path.exists(destino + ".parcial"))
    h = lambda p: hashlib.sha256(open(p, "rb").read()).hexdigest()
    assert h(origen) == h(destino)
    ok("archivo de 3 MB ofrecido, descargado a petición del cliente y verificado (SHA-256)")

    # 6. Vista remota
    eventos_de(ev_srv)
    srv.iniciar_stream(equipo, fps=10)
    time.sleep(1.5)
    srv.detener_stream(equipo)
    frames = [d for e, _, d in eventos_de(ev_srv) if e == "frame"]
    assert len(frames) >= 5, len(frames)
    ok(f"vista en vivo: {len(frames)} fotogramas en 1.5 s")
    srv.enviar_entrada(equipo, {"tipo": "mover", "x": 0.5, "y": 0.5})
    time.sleep(0.3)
    if cli.entrada.disponible:
        pos = cli.entrada.raton.position
        izq, arr, w, hh = cli.capt.geometria()
        assert abs(pos[0] - (izq + w // 2)) <= 1 and abs(pos[1] - (arr + hh // 2)) <= 1, pos
        ok(f"control remoto: el puntero se movió al centro {pos}")

    # 7. Clave incorrecta
    ev_malo = queue.Queue()
    malo = NucleoCliente({"servidor_ip": "127.0.0.1", "puerto": PUERTO, "clave": "otra"}, ev_malo.put)
    threading.Thread(target=malo.ejecutar, daemon=True).start()
    assert esperar(lambda: any("Rechazado" in d.get("texto", "") for e, d in list(ev_malo.queue)))
    malo.detener()
    ok("cliente con clave incorrecta rechazado")

    # 8. Reconexión durante una sesión
    srv.iniciar_sesion([equipo], 0.5, 1)
    assert esperar(lambda: cli.sesion_activa)
    cli.conn.cerrar()                                  # corte de red simulado
    assert esperar(lambda: not srv.instantanea()[0]["conectado"])
    assert srv.instantanea()[0]["estado"] == EN_SESION
    assert esperar(lambda: srv.instantanea()[0]["conectado"], seg=10)
    antes = srv.instantanea()[0]["capturas"]
    assert esperar(lambda: srv.instantanea()[0]["capturas"] > antes + 1, seg=6)
    srv.finalizar([equipo])
    ok("tras un corte de red el cliente se reconecta y la sesión/grabación continúa")

    cli.detener()
    srv.detener()
    shutil.rmtree(tmp, ignore_errors=True)
    print("\nTODAS LAS PRUEBAS SUPERADAS")


if __name__ == "__main__":
    main()
