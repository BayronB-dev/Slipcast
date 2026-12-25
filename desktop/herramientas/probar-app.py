"""Abre la app de verdad donde nadie la ve y la pone en las situaciones que ninguna otra prueba alcanza:
ventanas que se cruzan, se minimizan o se cierran a destiempo, Windows que cierra la sesión, un
servicio que se va y la preparación, por cable o por la red, con un adb de mentira.

  npm run build                                         (con «-- --mode ayudantes», también el televisor)
  cargo build -p mirror-desktop --bin Slipcast --example servicio_de_prueba
  cargo build -p mirror-cable --bin adb-de-mentira
  python herramientas/probar-app.py [caso...]          (respeta CARGO_TARGET_DIR)

Tarda unos tres minutos. Con el procesador lleno WebView2 se retrasa mucho: conviene esperar.
"""

import base64
import json
import os
import shutil
import sys
import tempfile
import threading
import time
from contextlib import contextmanager

import psutil

sys.dont_write_bytecode = True
import escritorio_oculto as oculto
from escritorio_oculto import ACCEPT, CANCEL, MINIMIZE, RESTORE, WM_CLOSE, WM_COMMAND, WM_ENDSESSION, App, HiddenDesktop, Service, wait

sys.stdout.reconfigure(encoding="utf-8", line_buffering=True)
PHONE = "aeaqcaibaeaqcaibaeaqcaibae"
desktop = HiddenDesktop()
cases, failures = [], []


def case(function):
    cases.append(function)
    return function


def check(name, ok, detail=""):
    print(("bien  " if ok else "FALLA ") + name + (f": {detail}" if detail != "" else ""))
    if not ok:
        failures.append(name)


def state(*names):
    phone = dict(screen_on=True, locked=False, can_control=True, can_capture=True, can_type=True, battery=82, charging=False)
    view = dict(kind="phone", online=True, last_seen_ms=0, viewing_pc=False, viewed_from_pc=False, path=None, rtt_us=None, phone=phone)
    settings = dict(lan_only=False, cloud_url=None, allow_control=True, share_audio=True, share_clipboard=True, max_fps=120, lock_after_session=False, allow_power=True)
    wake = dict(adapter=None, mac=None, armed="no", from_shutdown="no", fast_startup_off=False, wired=False, can_open_firmware=True,
                board="other", model="", sleep=dict(after_s=None, modern=False, battery=False))
    devices = [dict(view, id=PHONE, name=name) for name in names]
    return {"State": dict(id="a" * 26, name="PC", version="0", devices=devices, settings=settings, cloud_online=False, port_open=None, wake=wake)}


def stream(width, height):
    info = dict(stream="phone_screen", codec="h264", width=width, height=height, fps=60, source_width=1080, source_height=2460, monitor=0)
    return {"PhoneStream": dict(id=PHONE, info=info)}


def update(step, **more):
    """Cómo va la versión nueva. Ya avisada: si no, saldría un aviso de Windows en la pantalla de quien usa el PC."""
    return {"Update": dict(dict(step=step, version="0.5.0", news=["Conecta más rápido."], checked_at_ms=1, problem=None, told=True, later=False), **more)}


@contextmanager
def opened(*arguments, keep=False, phones=("moto g60",), **options):
    """Una app recién instalada, con su servicio y un celular."""
    if not keep:
        oculto.forget()
    service = Service()
    app = App(desktop, *arguments, **options)
    try:
        service.wait("Subscribe")
        service.tell(state(*phones))
        yield service, app
    finally:
        oculto.clean()


def open_viewer(service, app):
    before = len(service.asked)
    app.page().click("Ver celular")
    service.wait("OpenPhone", before)
    return app.window("moto g60")


def fits(page):
    """Si la ventana del visor calza con la imagen: sin aire alrededor, aparte del borde y los botones."""
    width, height, across, down = page.js(
        "(() => { const r = document.querySelector('canvas').getBoundingClientRect(); return [r.width, r.height, innerWidth, innerHeight]; })()"
    )
    return abs(across - width - 70) < 3 and abs(down - height - 20) < 3


@case
def bandeja():
    with opened("--bandeja") as (_, app):
        time.sleep(3)
        webviews = [p for p in app.tree() if "webview" in p.name().lower()]
        check("con --bandeja no hay ventana ni WebView2", not app.windows("Slipcast") and not webviews)
        load = app.load(8)
        check("y no gasta procesador", load <= 1, f"{load} %")
        app.reopen("--bandeja")
        time.sleep(1)
        check("otra copia con --bandeja no abre nada", not app.windows("Slipcast"))
        app.reopen()
        check("y sin él abre la ventana", app.window("Slipcast"))


@case
def reposo():
    with opened() as (_, app):
        window, page = app.window("Slipcast"), app.page()
        # La escena cuenta cómo se conectan; después solo parpadea.
        time.sleep(5)
        load = app.load(painting=True)
        check("en reposo casi no gasta", load < 3, f"{load} % de un núcleo")
        desktop.focus(window, False)
        time.sleep(1)
        load = app.load(painting=True)
        check("y sin el foco, nada", page.js("document.documentElement.className") == "calma" and load <= 1, f"{load} %")


@case
def ventanas_que_se_cruzan():
    """Guardar la posición de una mientras la otra se mueve llegó a colgar la app para siempre."""
    with opened() as (service, app):
        viewer, stop = open_viewer(service, app), threading.Event()

        def shake():
            oculto.user32.SetThreadDesktop(desktop.handle)
            flags = oculto.ASYNC | oculto.NO_SIZE | oculto.NO_ZORDER | oculto.NO_ACTIVATE
            for step in iter(lambda: int(time.time() * 500) % 400, None):
                if stop.is_set():
                    return
                oculto.user32.SetWindowPos(viewer, None, 300 + step, 40, 0, 0, flags)
                time.sleep(0.002)

        threading.Thread(target=shake, daemon=True).start()
        alive = True
        for _ in range(12):
            desktop.post(app.window("Slipcast"), WM_CLOSE)
            time.sleep(0.25)
            alive = alive and desktop.send(viewer, 0, limit_ms=3000)
            if not alive:
                break
            app.reopen()
        stop.set()
        check("cerrar una ventana mientras otra se mueve no cuelga la app", alive)


@case
def visor():
    with opened() as (service, app):
        viewer, page = open_viewer(service, app), app.page("viewer.html")
        service.tell(stream(720, 1640))
        time.sleep(1)
        before = desktop.rect(viewer)
        check("la ventana toma la forma del celular", fits(page))
        desktop.show(viewer, MINIMIZE)
        time.sleep(0.5)
        service.tell(stream(1640, 720))
        time.sleep(0.5)
        desktop.show(viewer, RESTORE)
        time.sleep(1)
        check("si gira mientras está minimizada, al volver calza", fits(page), desktop.rect(viewer))
        for turn in range(20):
            service.tell(stream(1640, 720) if turn % 2 else stream(720, 1640))
        service.tell(stream(720, 1640))
        moved = lambda: max(abs(a - b) for a, b in zip(before, desktop.rect(viewer)))
        wait(lambda: moved() <= 3, "tras muchos giros no volvió a su sitio", 15)
        check("tras muchos giros sigue en su sitio", True, f"{moved()} px")


def record(page, width, height):
    """Un segundo de pantalla en movimiento, codificado por el navegador de la propia app. Devuelve su archivo."""
    video = page.js("""(async () => {
      const parts = [], canvas = new OffscreenCanvas(%d, %d), g = canvas.getContext("2d");
      const encoder = new VideoEncoder({ error: console.error, output(chunk) {
        const part = new Uint8Array(5 + chunk.byteLength);
        new DataView(part.buffer).setUint32(0, chunk.byteLength, true);
        part[4] = chunk.type === "key" ? 1 : 0;
        chunk.copyTo(part.subarray(5));
        parts.push(part);
      } });
      encoder.configure({ codec: "avc1.42E033", width: canvas.width, height: canvas.height, bitrate: 4e6, framerate: 60, latencyMode: "realtime", avc: { format: "annexb" } });
      for (let i = 0; i < 60; i++) {
        g.fillStyle = `hsl(${i * 6} 60%% 60%%)`;
        g.fillRect(0, 0, canvas.width, canvas.height);
        const frame = new VideoFrame(canvas, { timestamp: i * 16667 });
        encoder.encode(frame, { keyFrame: i === 0 });
        frame.close();
      }
      await encoder.flush();
      return btoa(parts.map((part) => Array.from(part, (byte) => String.fromCharCode(byte)).join("")).join(""));
    })()""" % (width, height))
    # Junto a sus datos, que se borran al terminar.
    path = oculto.folders()[0] + "/video.bin"
    with open(path, "wb") as file:
        file.write(base64.b64decode(video))
    return path


@case
def visor_con_video():
    """La primera imagen sale de la pantalla del celular de arcilla y crece. Nada espera a que acabe."""
    with opened() as (service, app):
        path = record(app.page(), 720, 1640)
        viewer, page = open_viewer(service, app), app.page("viewer.html")
        desktop.focus(viewer)
        time.sleep(1)
        image = "document.querySelector('canvas:not([aria-hidden])')"
        # Crece en unas décimas: se anota en la página, que no se pierde nada. Y qué punto de la imagen se
        # toca, porque entre preguntar dónde está y pulsar ya creció un poco más.
        page.js(
            "((image) => { new MutationObserver(() => (window.grew ||= image.style.transform !== '')).observe(image, { attributes: true });"
            " image.addEventListener('pointerdown', (e) => { const r = image.getBoundingClientRect();"
            " window.tapped = [(e.clientX - r.x) / r.width, (e.clientY - r.y) / r.height]; }, true); })(%s)" % image
        )
        before = len(service.asked)
        service.tell(stream(720, 1640))
        service.tell({"video": dict(id=PHONE, file=path, fps=60)})
        wait(lambda: page.js("window.grew"), "la imagen no crece", 10)
        x, y = page.js(f"(() => {{ const r = {image}.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; }})()")
        for kind in ("mousePressed", "mouseReleased"):
            page.command("Input.dispatchMouseEvent", type=kind, x=x, y=y, button="left", clickCount=1)
        time.sleep(1.5)
        asked = service.asked[before:]
        touches = [event["Touch"]["pos"] for name, body in asked if name == "PhoneInput" for event in body["events"] if "Touch" in event]
        tapped = page.js("window.tapped")
        there = len(touches) == 2 and all(abs(touches[0][axis] / 65535 - at) < 0.01 for axis, at in zip("xy", tapped))
        check("un toque mientras la imagen crece llega a su sitio", there, f"{tapped} {touches}")
        dropped = [body["report"]["frames_dropped"] for name, body in asked if name == "PhoneReport"]
        check("y mientras tanto no se pierde ningún cuadro", len(dropped) > 5 and not sum(dropped), dropped)
        settled = page.js(f"{image}.style.transform === '' && !document.querySelector('.cover')")
        check("al acabar, la imagen llena la ventana", settled and fits(page))
        service.tell({"video": None})


@case
def visor_minimizado():
    with opened() as (service, app):
        viewer, before = open_viewer(service, app), len(service.asked)
        desktop.show(viewer, MINIMIZE)
        time.sleep(20)
        check("minimizar un momento el visor no lo corta", "ClosePhone" not in service.names(before))
        service.wait("ClosePhone", before)
        check("a la larga el celular descansa", True)
        before, start = len(service.asked), time.time()
        desktop.show(viewer, RESTORE)
        service.wait("OpenPhone", before)
        check("y al volver se le llama enseguida, sin tocar nada", time.time() - start < 1, f"{(time.time() - start) * 1000:.0f} ms")


@case
def cerrar_mientras_nace():
    """Si se cierra antes de que la app la vigile, ese aviso se perdía y no se volvía a abrir ninguna."""
    with opened() as (service, app):
        page = app.page()
        for _ in range(4):
            before = len(service.asked)
            page.click("Ver celular")

            def shut():
                for window, _ in app.windows("moto g60"):
                    desktop.post(window, WM_CLOSE)
                return "ClosePhone" in service.names(before)

            wait(shut, "la app no se enteró de que se cerró el visor", 20)
        check("cerrar el visor mientras nace no impide volver a abrirlo", open_viewer(service, app))


@case
def monitor_que_ya_no_esta():
    place = lambda x, y, width, height: dict(
        width=width, height=height, x=x, y=y, prev_x=0, prev_y=0, maximized=False, visible=True, decorated=True, fullscreen=False
    )
    for name, main, viewer in [
        ("en otro monitor", place(3600, 300, 880, 580), place(-1800, 200, 441, 866)),
        ("con el título por encima de la pantalla", place(300, -400, 880, 580), place(200, -700, 441, 866)),
        ("más grande que la pantalla", place(100, 100, 3400, 1900), place(100, 20, 1100, 3100)),
    ]:
        oculto.forget()
        folder = oculto.folders()[1]
        os.makedirs(folder)
        with open(folder + "/.window-state.json", "w") as file:
            json.dump({"main": main, "viewer-": viewer}, file)
        with opened(keep=True) as (service, app):
            width, height = (oculto.user32.GetSystemMetrics(which) for which in (0, 1))
            for window in (app.window("Slipcast"), open_viewer(service, app)):
                left, top, right, bottom = desktop.rect(window)
                inside = -10 <= left and -10 <= top and right <= width + 10 and bottom <= height + 10
                check(f"lo recordado {name} vuelve a la pantalla", inside, (left, top, right, bottom))


@case
def cerrar_sesion():
    with opened() as (service, app):
        window = app.window("Slipcast")
        open_viewer(service, app)
        flags = oculto.NO_SIZE | oculto.NO_ZORDER | oculto.NO_ACTIVATE
        desktop.do(lambda: oculto.user32.SetWindowPos(window, None, 333, 77, 0, 0, flags))
        time.sleep(0.5)
        start = time.time()
        desktop.send(app.helper("Thread Event Target"), WM_ENDSESSION, 1, 0x80000000)
        code = app.wait_exit(5)
        check("al cerrar la sesión de Windows termina enseguida", code == 0, f"{time.time() - start:.1f} s")
        with open(oculto.folders()[1] + "/.window-state.json") as file:
            check("y recuerda dónde estaba", json.load(file)["main"]["x"] == 333)


@case
def servicio():
    with opened() as (service, app):
        page = app.page()
        page.wait("moto g60")
        service.tell("away")
        page.wait("Slipcast no está funcionando en este PC", 15)
        before = len(service.asked)
        service.tell("back")
        service.wait("Subscribe", before)
        # Acepta la conexión y se queda callado.
        time.sleep(3)
        check("un servicio que no dice nada no se da por bueno", page.shows("Slipcast no está funcionando en este PC"))
        service.tell(state("moto g60"))
        page.wait("Disponible", 10)
        check("y en cuanto contesta, la ventana vuelve", True)


@case
def unir():
    """Desde que lo abre el instalador hasta que un celular se une de cerca."""
    with opened("--unir", phones=()) as (service, app):
        page, window = app.page(), app.window("Slipcast")
        page.wait("Slipcast se instala solo en él")
        still = page.js("document.activeElement === document.body && !document.querySelector('.moved')")
        check("con --unir sale ya donde se une el primero, sin moverse ni poner el foco en nada", still and "BeginPairing" not in service.names())
        page.click("Ya tiene Slipcast")
        page.wait("lee este código")
        time.sleep(3)
        desktop.focus(window, False)
        time.sleep(1)
        load = app.load(painting=True)
        check("con el código a la vista y sin el foco no gasta", load <= 1, f"{load} %")
        desktop.focus(window)
        service.tell({"PairingAsk": {"name": "tableta", "left": 3}})
        page.wait("quiere unirse")
        numbers = lambda: [body["digits"] for name, body in service.asked if name == "PairingNumber"]
        page.press("048290")
        wait(numbers, "la app no envió el número")
        service.tell({"PairingAsk": {"name": "tableta", "left": 2}})
        page.wait("No coincide. Te quedan 2 intentos.", 10)
        page.press("048291")
        wait(lambda: len(numbers()) > 1, "la app no envió el segundo número")
        page.press("7")
        time.sleep(0.5)
        check("cada número llega al servicio una vez, y entero", numbers() == ["048290", "048291"], numbers())
        service.tell({"PairingConfirm": {"name": "tableta"}})
        page.wait("Acepta el aviso de Windows", 10)
        service.tell(state("tableta"))
        service.tell({"PairingEnded": {"paired": "tableta"}})
        page.wait("tableta ya está unido a este PC", 10)
        check("al unirse vuelve al inicio y lo dice", True)
        before = len(service.asked)
        page.click("Añadir dispositivo")
        page.wait("lee este código")
        page.click("Volver")
        service.wait("CancelPairing", before)
        check("y al salir de la pantalla de unir ya no se atiende a nadie", True)
        page.click("Añadir dispositivo")
        page.wait("lee este código")
        service.tell({"PairingAsk": {"name": "Otra tableta", "left": 3}})
        page.wait("quiere unirse")
        before = len(service.asked)
        service.tell("hang_up")
        service.wait("Subscribe", before)
        service.tell(state("tableta"))
        service.wait("BeginPairing", before)
        page.wait("lee este código")
        check("si el servicio se reinicia pide otro código, y del número no queda nada", not page.shows("quiere unirse"))


@case
def sin_webview2():
    """Como en un Windows al que le falta. La página de donde se instala no se abre: saldría en la pantalla de quien usa el PC."""
    empty = tempfile.mkdtemp(prefix="mirror-sin-webview-")
    missing = dict(extra=dict(WEBVIEW2_BROWSER_EXECUTABLE_FOLDER=empty))
    try:
        with opened(**missing) as (_, app):
            dialog = app.dialog("Slipcast")
            text = desktop.text(dialog)
            check("sin WebView2 lo dice en español, y qué hacer", text.startswith("A este Windows le falta WebView2") and text.endswith("vuelve a abrir Slipcast."), text)
            desktop.post(dialog, WM_COMMAND, CANCEL)
            # Tauri mira una sola vez si está: para que sirva instalarlo, la app tiene que empezar de nuevo.
            check("y termina, para que al volver a abrirla se mire otra vez", app.wait_exit(10) == 0)
        with opened("--bandeja", **missing) as (_, app):
            time.sleep(2)
            check("al iniciar sesión no molesta", app.process.is_running() and not app.dialogs("Slipcast"))
            app.reopen()
            desktop.post(app.dialog("Slipcast"), WM_COMMAND, CANCEL)
            check("lo dice cuando alguien quiere ver la ventana", app.wait_exit(10) == 0)
    finally:
        shutil.rmtree(empty, ignore_errors=True)


@case
def version_nueva():
    with opened() as (service, app):
        page, orders = app.page(), lambda: [order for name, order in service.asked if name == "Update"]
        service.tell(update("available"))
        page.wait("Slipcast 0.5.0 está lista")
        # El aviso todavía está entrando, y su botón se mueve con él.
        time.sleep(0.5)
        page.click("Actualizar")
        wait(orders, "la app no pidió la versión nueva")
        service.tell(update(dict(downloading=dict(done=12_000_000, total=23_000_000)), news=[]))
        page.wait("12 de 23 MB", 10)
        page.click("Cancelar")
        wait(lambda: len(orders()) > 1, "la app no la canceló")
        check("lo que se decide llega al servicio", orders() == ["install", "cancel"], orders())
        desktop.post(app.window("Slipcast"), WM_CLOSE)
        wait(lambda: not app.windows("Slipcast"), "la ventana no se cierra")
        app.reopen()
        app.page().wait("12 de 23 MB", 20)
        check("y quien abre la ventana a mitad ve cómo va", True)


@case
def informe():
    folder = tempfile.mkdtemp(prefix="mirror-informe-")
    path = os.path.join(folder, "Informe.txt")
    try:
        with opened() as (service, app):
            page = app.page()
            page.click("Ajustes")
            page.click("Diagnóstico")
            page.click("Guardar informe")
            dialog = app.dialog("Guardar informe")
            desktop.fill(dialog, path)
            desktop.post(dialog, WM_COMMAND, ACCEPT)
            service.wait("Report")
            window = [body["window"] for name, body in service.asked if name == "Report"][0]
            service.tell({"Report": {"text": "Informe de Slipcast\n"}})
            page.wait("Guardado", 10)
            with open(path, encoding="utf-8") as file:
                check("el informe queda donde dijo la persona, tal como lo escribió el servicio", file.read() == "Informe de Slipcast\n")
            check("y el servicio recibe lo que anotó la ventana", isinstance(window, str) and len(window.encode()) <= 64 * 1024, f"{len(window)} letras")
            service.tell("away")
            page.wait("Slipcast no está respondiendo en este PC", 15)
            page.click("Volver")
            page.click("Guardar informe")
            dialog = app.dialog("Guardar informe")
            desktop.fill(dialog, path + "2.txt")
            desktop.post(dialog, WM_COMMAND, ACCEPT)
            page.wait("Guardado", 10)
            with open(path + "2.txt", encoding="utf-8") as file:
                own = file.read()
            check("sin el servicio también sale, y dice cómo está", "Servicio: " in own and "sin servicio" in own, own.split("Ventana")[0].replace("\n", " | "))
            page.click("Ajustes")
            page.click("Licencias")
            page.wait("No se pudo abrir el archivo de licencias", 10)
            check("si faltan las licencias, lo dice", True)
    finally:
        shutil.rmtree(folder, ignore_errors=True)


@case
def bios():
    with opened() as (service, app):
        page = app.page()
        page.click("Ajustes")
        page.click("Encendido")
        page.click("Reiniciar y abrir el BIOS")
        page.click("Ahora no")
        check("arrepentirse no pide nada", "RestartToFirmware" not in service.names())
        page.click("Reiniciar y abrir el BIOS")
        page.click("Reiniciar")
        service.wait("RestartToFirmware")
        for seconds in (10, 9):
            service.tell({"PowerCountdown": dict(action="restart", seconds=seconds, firmware=True)})
        page.wait("y abrirá el BIOS", 10)
        check("la cuenta atrás dice que se abrirá el BIOS, y no echa la culpa a nadie", not page.shows("uno de tus dispositivos"))
        page.click("No reiniciar")
        service.wait("CancelPower")
        check("y se puede cancelar", True)


@contextmanager
def with_adb(world):
    """La app con un adb de mentira al lado, en un mundo dado."""
    # Con su nombre largo: así lo enseña Windows en la lista de procesos.
    folder = tempfile.mkdtemp(prefix="mirror-app-", dir=os.path.realpath(tempfile.gettempdir()))
    shutil.copy(oculto.BUILT + "/Slipcast.exe", folder)
    shutil.copy(oculto.BUILT + "/adb-de-mentira.exe", folder + "/adb.exe")
    with open(folder + "/mundo.json", "w") as file:
        json.dump(dict(dict(phones=[], rules=[], deaf=False), **world), file)
    with open(folder + "/Slipcast.apk", "w") as file:
        file.write("propia 1")

    def calls():
        """Lo que anota el adb de mentira cada vez que empieza y termina."""
        try:
            with open(folder + "/ordenes.jsonl", encoding="utf-8") as file:
                return [json.loads(line) for line in file]
        except OSError:
            return []

    def adbs():
        ours = os.path.normcase(os.path.abspath(folder + "/adb.exe"))
        return [p for p in psutil.process_iter(["exe"]) if os.path.normcase(p.info["exe"] or "") == ours]

    try:
        with opened(folder=folder) as (service, app):
            page = app.page()
            page.click("Añadir dispositivo")
            yield service, app, page, calls, adbs
    finally:
        shutil.rmtree(folder, ignore_errors=True)


def handset(**changes):
    return dict(dict(serial="ZY22", state="device", model="moto g(60)", sdk=31, app=None, battery=False, accessibility=None, keyboards=[], wifi=True, slow_pairing=0), **changes)


@contextmanager
def by_cable(*rules):
    """Con un celular conectado y la preparación empezada."""
    with with_adb(dict(phones=[handset()], rules=rules)) as (service, app, page, calls, adbs):
        page.click("Preparar por cable")
        yield service, app, page, calls, adbs


def reached(calls, order):
    return any(order in " ".join(call["Started"]["args"]) for call in calls() if "Started" in call)


SLOW = dict(on="install", times=1, out="", err="", code=0, delay_ms=20000, done=False)


@case
def cable():
    with by_cable() as (service, _, page, calls, adbs):
        wait(lambda: reached(calls, "EMPAREJAR"), "no llegó a emparejar")
        # El servicio se entera antes de que termine la preparación.
        service.tell({"PairingEnded": {"paired": "moto g60"}})
        page.wait("El celular está listo", 15)
        check("la preparación por cable termina contando cómo quedó", True)
        wait(lambda: not adbs(), "queda un adb", 8)
        page.click("Terminar")
        page.wait("Unidos", 10)
        check("y en el inicio están unidos", True)


@case
def cuenta_corriente():
    """Solo un administrador une un celular. Se dice antes de enseñar un código o de tocar el celular."""
    with with_adb(dict(phones=[handset()])) as (service, _, page, calls, _):
        page.wait("lee este código")
        service.tell("standard")
        page.click("Preparar por cable")
        page.wait("Hace falta un administrador")
        check("por cable lo dice, y no hay nada que repetir", not page.shows("Reintentar") and not page.shows("Instalar Slipcast"))
        page.click("Volver")
        page.click("Añadir dispositivo")
        page.wait("Hace falta un administrador")
        check("con el código también, sin código ni otra forma", not page.shows("Otro código") and not page.shows("Preparar por cable"))
        check("y al celular no se le tocó", not calls(), calls())
        page.click("Volver")
        service.tell("hang_up")
        service.wait("Subscribe", len(service.asked))
        service.tell(state())
        page.wait("Une tu PC con tu celular")
        check("sin ninguno unido, el inicio lo dice antes de ofrecer nada", page.shows("entra en Windows con una cuenta de administrador")
              and not page.shows("Preparar por cable") and not page.shows("Ya tiene Slipcast"))


@case
def cable_a_medias():
    with by_cable(SLOW) as (_, _, page, calls, _):
        wait(lambda: reached(calls, " install "), "no llegó a instalar")
        page.click("Usar el código")
        page.click("Preparar por cable")
        page.wait("El celular está listo")
        servers = [(at, call["Started"]["pid"]) for at, call in enumerate(calls()) if "nodaemon" in call.get("Started", {}).get("args", [])]
        ended = [at for at, call in enumerate(calls()) if call.get("Ended", {}).get("pid") == servers[0][1]]
        check("repetir enseguida no pone dos adb a pelearse por el celular", ended and ended[0] < servers[1][0], (servers, ended))
    with by_cable(SLOW) as (_, app, _, calls, adbs):
        wait(lambda: reached(calls, " install "), "no llegó a instalar")
        desktop.post(app.window("Slipcast"), WM_CLOSE)
        wait(lambda: not adbs(), "queda un adb", 8)
        app.reopen()
        app.page().wait("quedó a medio preparar", 10)
        check("cerrar la ventana a mitad lo corta, y al volver lo dice", True)
    with by_cable(SLOW) as (_, app, _, calls, adbs):
        wait(lambda: reached(calls, " install "), "no llegó a instalar")
        desktop.send(app.helper("Thread Event Target"), WM_ENDSESSION, 1, 0x80000000)
        app.wait_exit(5)
        check("salir a mitad retira del celular lo copiado y no deja adb", reached(calls, "rm -f") and not adbs())


@case
def cable_y_version_nueva():
    """Cambiar de versión cierra la app, y dejaría a medias el celular."""
    with by_cable(SLOW) as (service, _, page, calls, _):
        wait(lambda: reached(calls, " install "), "no llegó a instalar")
        before = len(service.asked)
        service.tell(update(dict(waiting=dict(by=None))))
        service.wait("Update", before)
        check("mientras se prepara un celular no se espera para cambiar de versión", service.asked[before] == ("Update", "cancel"), service.asked[before:])
        before = len(service.asked)
        page.click("Usar el código")
        page.wait("lee este código")
        service.tell(update(dict(waiting=dict(by=None))))
        time.sleep(1)
        check("al dejarlo, sí", "Update" not in service.names(before))


@case
def cable_con_guia():
    """Lo que hay que hacer depende de la marca, y se acuerda de ello hasta que todo sale bien."""
    blocked = dict(on=" install ", times=1, out="Failure [INSTALL_FAILED_USER_RESTRICTED: Install canceled by user]\n", err="", code=1, delay_ms=0, done=False)
    phone = handset(manufacturer="samsung", brand="samsung", sdk=34)
    with with_adb(dict(phones=[phone], rules=[blocked])) as (service, _, page, calls, _):
        page.click("Preparar por cable")
        page.wait("El celular bloqueó la instalación. Haz esto:")
        steps = page.js("[...document.querySelector('main [aria-live]').querySelectorAll('li')].map((step) => step.innerText)")
        check("a un Samsung se le dice qué apagar", len(steps) == 2 and "«Bloqueador automático»" in steps[1], steps)
        page.click("Reintentar")
        wait(lambda: reached(calls, "EMPAREJAR"), "no llegó a emparejar")
        service.tell({"PairingEnded": {"paired": "moto g60"}})
        page.wait("El celular está listo", 15)
        check("y al terminar, en otro intento, que ya puede encenderlo", page.shows("ya puedes encenderlo otra vez"))


def television():
    phone = handset(model="onn. Full HD", sdk=34, television=True)
    return dict(pairing="127.0.0.1:37205", code="482924", address="127.0.0.1:41235", name="adb-X-Y", trusted=False, phone=phone)


def offers_television(page):
    """Los ayudantes están ocultos si la página no se compiló con ellos."""
    page.wait("lee este código")
    offered = page.shows("Preparar un televisor")
    if not offered:
        print("      esta compilación no los ofrece: npm run build -- --mode ayudantes")
    return offered


@case
def televisor():
    # También hay un celular enchufado, que no tiene nada que ver.
    with with_adb(dict(phones=[handset()], wireless=television())) as (service, _, page, calls, adbs):
        if not offers_television(page):
            return
        page.click("Preparar un televisor")
        page.write("Dirección IP y puerto", "127.0.0.1:37205")
        page.write("Código", "111111")
        page.click("Preparar")
        page.wait("El televisor no aceptó el código")
        check("con un código equivocado se dice y se puede corregir", True)
        page.write("Código", "482 924")
        page.click("Preparar")
        # En esta red nadie contesta por dónde seguir: hay que copiar el otro número.
        page.wait("Falta un número", 30)
        check("si el televisor no dice por dónde seguir, se pide solo eso", not page.shows("Código\n"))
        page.write("Dirección IP y puerto", "127.0.0.1:41235")
        page.click("Seguir")
        page.wait("El televisor está listo", 30)
        check("el televisor queda listo", page.shows("depuración inalámbrica"))
        orders = [" ".join(call["Started"]["args"]) for call in calls() if "Started" in call]
        check("sin tocar el celular enchufado", not any("ZY22" in order for order in orders), len(orders))
        check("ni pedirle lo que no necesita", not any(word in order for order in orders for word in ("PROJECT_MEDIA", "settings put", "WRITE_SECURE")))
        wait(lambda: not adbs(), "queda un adb", 8)
        service.tell({"State": dict(state("moto g60")["State"], devices=[dict(state("Televisor")["State"]["devices"][0], kind="watcher", phone=None)])})
        page.click("Terminar")
        page.click("Ajustes")
        page.wait("Enciende este PC cuando estás fuera de casa", 10)
        check("y en la lista se sabe para qué sirve", page.shows("En línea"))


@case
def televisor_que_no_deja_entrar():
    forgot = dict(on=" pair ", times=1, out="Successfully paired to 127.0.0.1:37205 [guid=adb-X-Y]\n", err="", code=0, delay_ms=0, done=False)
    with with_adb(dict(rules=[forgot], wireless=television())) as (_, _, page, _, _):
        if not offers_television(page):
            return
        page.click("Preparar un televisor")
        page.write("Dirección IP y puerto", "127.0.0.1:37205")
        page.write("Código", "482924")
        page.click("Preparar")
        page.wait("Falta un número", 30)
        page.write("Dirección IP y puerto", "127.0.0.1:41235")
        page.click("Seguir")
        page.wait("no dejó entrar a este PC", 30)
        # Sin esto no habría forma de seguir: solo pediría la dirección, una y otra vez.
        page.write("Dirección IP y puerto", "127.0.0.1:37205")
        page.write("Código", "482924")
        page.click("Preparar")
        page.wait("Falta un número", 30)
        check("si el televisor ya no acepta a este PC, se puede empezar de nuevo", True)


wanted = sys.argv[1:]
try:
    for function in cases:
        if wanted and function.__name__ not in wanted:
            continue
        print(f"--- {function.__name__}")
        try:
            function()
        except Exception as error:
            check(function.__name__, False, repr(error))
finally:
    oculto.clean()
    oculto.forget()
print(f"{len(failures)} fallos" if failures else "todo bien")
sys.stdout.flush()
os._exit(1 if failures else 0)
