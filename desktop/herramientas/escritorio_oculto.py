"""La app de verdad en un escritorio de Windows que nadie ve, para probarla sin molestar a quien
usa el PC. Con `MIRROR_PRUEBA`, que solo existe en desarrollo, la copia que se abre no comparte nada
con la instalada: ni tubería, ni datos, ni instancia única.

Las páginas se manejan por el protocolo de depuración de WebView2 y las ventanas, con mensajes de
Windows. El servicio es `src-tauri/examples/servicio_de_prueba.rs`. Necesita `pip install psutil`.
"""

import base64
import ctypes
import json
import os
import queue
import re
import shutil
import socket
import struct
import subprocess
import threading
import time
import urllib.request
from ctypes import wintypes

import psutil

BUILT = os.environ.get("CARGO_TARGET_DIR", "D:/dev/cargo-target/principal") + "/debug"
# Con el mismo nombre, la segunda copia le cedería el paso a la primera: para probar dos a la vez, cada
# una con su MIRROR_PRUEBA.
NAME = os.environ.get("MIRROR_PRUEBA", "prueba")
with socket.create_server(("127.0.0.1", 0)) as free:
    DEBUG_PORT = free.getsockname()[1]
PATIENCE = 60

user32 = ctypes.WinDLL("user32", use_last_error=True)
kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
HWND, UINT, LPARAM = wintypes.HWND, wintypes.UINT, wintypes.LPARAM
EnumProc = ctypes.WINFUNCTYPE(wintypes.BOOL, HWND, LPARAM)
for function, arguments, result in [
    (user32.CreateDesktopW, [wintypes.LPCWSTR, wintypes.LPCWSTR, ctypes.c_void_p, wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p], wintypes.HANDLE),
    (user32.SetThreadDesktop, [wintypes.HANDLE], wintypes.BOOL),
    (user32.EnumDesktopWindows, [wintypes.HANDLE, EnumProc, LPARAM], wintypes.BOOL),
    (user32.SendMessageW, [HWND, UINT, wintypes.WPARAM, ctypes.c_void_p], ctypes.c_ssize_t),
    (user32.SendMessageTimeoutW, [HWND, UINT, wintypes.WPARAM, LPARAM, UINT, UINT, ctypes.c_void_p], ctypes.c_ssize_t),
    (user32.PostMessageW, [HWND, UINT, wintypes.WPARAM, LPARAM], wintypes.BOOL),
    (user32.SetWindowPos, [HWND, HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, UINT], wintypes.BOOL),
    (user32.ShowWindowAsync, [HWND, ctypes.c_int], wintypes.BOOL),
    (user32.SetActiveWindow, [HWND], HWND),
    (user32.SetFocus, [HWND], HWND),
    (user32.GetDlgItemTextW, [HWND, ctypes.c_int, wintypes.LPWSTR, ctypes.c_int], UINT),
    (user32.EnumChildWindows, [HWND, EnumProc, LPARAM], wintypes.BOOL),
]:
    function.argtypes, function.restype = arguments, result

WM_SETTEXT, WM_CLOSE, WM_COPYDATA, WM_COMMAND, WM_ENDSESSION = 0xC, 0x10, 0x4A, 0x111, 0x16
# La persona agarra la ventana, y la suelta.
WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE = 0x231, 0x232
ACCEPT, CANCEL = 1, 2
MAXIMIZE, MINIMIZE, RESTORE = 3, 6, 9
NO_SIZE, NO_ZORDER, NO_ACTIVATE, ASYNC = 0x1, 0x4, 0x10, 0x4000
NO_WINDOW = 0x08000000

running = []


def clean():
    """Termina solo lo que inició este programa."""
    while running:
        running.pop().kill()


def wait(check, what, limit=PATIENCE):
    end = time.time() + limit
    while time.time() < end:
        found = check()
        if found:
            return found
        time.sleep(0.03)
    raise TimeoutError(what)


class StartupInfo(ctypes.Structure):
    _fields_ = [
        ("size", wintypes.DWORD), ("reserved", wintypes.LPWSTR), ("desktop", wintypes.LPWSTR), ("title", wintypes.LPWSTR),
        ("unused", wintypes.DWORD * 7), ("flags", wintypes.DWORD), ("show", wintypes.WORD), ("more", wintypes.WORD),
        ("bytes", ctypes.c_void_p), ("handles", wintypes.HANDLE * 3),
    ]


class ProcessInfo(ctypes.Structure):
    _fields_ = [("process", wintypes.HANDLE), ("thread", wintypes.HANDLE), ("pid", wintypes.DWORD), ("tid", wintypes.DWORD)]


class HiddenDesktop:
    """Solo puede tocar sus ventanas un hilo atado a él: todo pasa por `do`."""

    def __init__(self):
        self.handle = user32.CreateDesktopW("mirror-" + NAME, None, None, 0, 0x10000000, None)
        self.work = queue.Queue()
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        user32.SetThreadDesktop(self.handle)
        while True:
            action, answer = self.work.get()
            try:
                answer.put((action(), None))
            except Exception as error:
                answer.put((None, error))

    def do(self, action):
        answer = queue.Queue()
        self.work.put((action, answer))
        value, error = answer.get(timeout=PATIENCE)
        if error:
            raise error
        return value

    def start(self, command, extra):
        info, process = StartupInfo(), ProcessInfo()
        info.size, info.desktop = ctypes.sizeof(info), "winsta0\\mirror-" + NAME
        pairs = sorted({**os.environ, **extra}.items(), key=lambda pair: pair[0].upper())
        block = ctypes.create_unicode_buffer("".join(f"{name}={value}\0" for name, value in pairs) + "\0")
        line = ctypes.create_unicode_buffer(subprocess.list2cmdline(command))
        flags = 0x400 | NO_WINDOW
        if not kernel32.CreateProcessW(None, line, None, None, False, flags, block, None, ctypes.byref(info), ctypes.byref(process)):
            raise ctypes.WinError(ctypes.get_last_error())
        return psutil.Process(process.pid)

    def windows(self):
        """(ventana, clase, título, a la vista, proceso) de cada una."""

        def look():
            found = []

            def note(window, _):
                name, title, pid = ctypes.create_unicode_buffer(100), ctypes.create_unicode_buffer(100), wintypes.DWORD()
                user32.GetClassNameW(window, name, 100)
                user32.GetWindowTextW(window, title, 100)
                user32.GetWindowThreadProcessId(window, ctypes.byref(pid))
                found.append((window, name.value, title.value, bool(user32.IsWindowVisible(window)), pid.value))
                return True

            user32.EnumDesktopWindows(self.handle, EnumProc(note), 0)
            return found

        return self.do(look)

    def post(self, window, message, first=0, second=0):
        self.do(lambda: user32.PostMessageW(window, message, first, second))

    def send(self, window, message, first=0, second=0, limit_ms=5000):
        """`False` si la ventana no contestó a tiempo."""
        return bool(self.do(lambda: user32.SendMessageTimeoutW(window, message, first, second, 0, limit_ms, None)))

    def text(self, dialog):
        """Lo que dice un aviso de Windows."""

        def read():
            text = ctypes.create_unicode_buffer(1000)
            user32.GetDlgItemTextW(dialog, 0xFFFF, text, 1000)
            return text.value

        return self.do(read)

    def fill(self, dialog, text):
        """Escribe en el único campo a la vista de un diálogo de Windows."""

        def write():
            fields = []

            def note(child, _):
                name = ctypes.create_unicode_buffer(100)
                user32.GetClassNameW(child, name, 100)
                if name.value == "Edit" and user32.IsWindowVisible(child):
                    fields.append(child)
                return True

            user32.EnumChildWindows(dialog, EnumProc(note), 0)
            if len(fields) != 1:
                return False
            buffer = ctypes.create_unicode_buffer(text)
            return bool(user32.SendMessageTimeoutW(fields[0], WM_SETTEXT, 0, ctypes.addressof(buffer), 0, 5000, None))

        wait(lambda: self.do(write), "el diálogo no tiene un campo donde escribir")

    def rect(self, window):
        rect = wintypes.RECT()
        self.do(lambda: user32.GetWindowRect(window, ctypes.byref(rect)))
        return rect.left, rect.top, rect.right, rect.bottom

    def move(self, window, x, y):
        self.do(lambda: user32.SetWindowPos(window, None, x, y, 0, 0, NO_SIZE | NO_ZORDER | NO_ACTIVATE))

    def show(self, window, how):
        self.do(lambda: user32.ShowWindowAsync(window, how))

    def focus(self, window, gained=True):
        """Le da o le quita el foco: en un escritorio que no se ve, Windows no lo reparte solo."""

        def act():
            own, thread = kernel32.GetCurrentThreadId(), user32.GetWindowThreadProcessId(window, None)
            user32.AttachThreadInput(own, thread, True)
            user32.SetActiveWindow(window if gained else None)
            user32.SetFocus(window if gained else None)
            user32.AttachThreadInput(own, thread, False)

        self.do(act)


class Page:
    """Una página de la app, por su protocolo de depuración."""

    def __init__(self, address):
        host, port, path = re.match(r"ws://([^:]+):(\d+)(/.*)", address).groups()
        self.socket = socket.create_connection((host, int(port)), 10)
        key = base64.b64encode(os.urandom(16)).decode()
        self.socket.sendall(
            f"GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode()
        )
        self.stream = self.socket.makefile("rb")
        while self.stream.readline().strip():
            pass
        self.socket.settimeout(PATIENCE)
        self.last = 0
        wait(self._ready, "la página no termina de cargar")

    def _ready(self):
        """Cargada y con su primera imagen: Chromium tira los clics que llegan antes."""
        try:
            self.js("new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 120))))")
            return self.js("document.readyState === 'complete' && document.body.childElementCount > 0")
        except RuntimeError:
            # Todavía era la página en blanco del principio.
            return False

    def _read(self):
        text = b""
        while True:
            first, size = self.stream.read(2)
            size = struct.unpack(">H", self.stream.read(2))[0] if size == 126 else struct.unpack(">Q", self.stream.read(8))[0] if size == 127 else size
            text += self.stream.read(size)
            if first & 0x80:
                return json.loads(text)

    def command(self, method, **params):
        self.last += 1
        body = json.dumps({"id": self.last, "method": method, "params": params}).encode()
        size = struct.pack(">BH", 0xFE, len(body)) if len(body) > 125 else bytes([0x80 | len(body)])
        # Con la máscara a cero los datos viajan tal cual.
        self.socket.sendall(b"\x81" + size + bytes(4) + body)
        while (answer := self._read()).get("id") != self.last:
            pass
        if "error" in answer:
            raise RuntimeError(answer["error"]["message"])
        return answer["result"]

    def js(self, expression):
        answer = self.command("Runtime.evaluate", expression=expression, awaitPromise=True, returnByValue=True)
        if "exceptionDetails" in answer:
            raise RuntimeError(answer["exceptionDetails"]["exception"]["description"])
        return answer["result"].get("value")

    def shows(self, text):
        return text in self.js("document.body.innerText")

    def wait(self, text, limit=PATIENCE):
        wait(lambda: self.shows(text), f"no aparece «{text}»", limit)

    def click(self, label):
        """Pulsa con el ratón el botón que dice `label`."""
        find = (
            "(() => { const b = [...document.querySelectorAll('button')].find((b) => (b.innerText.trim() || b.ariaLabel) === %s && !b.disabled && !b.closest('[inert]'));"
            " b?.scrollIntoView({ block: 'nearest' }); const r = b?.getBoundingClientRect(); return r && [r.x + r.width / 2, r.y + r.height / 2]; })()"
            % json.dumps(label)
        )
        x, y = wait(lambda: self.js(find), f"no hay ningún botón «{label}»")
        for kind in ("mousePressed", "mouseReleased"):
            self.command("Input.dispatchMouseEvent", type=kind, x=x, y=y, button="left", clickCount=1)

    def tap(self, label):
        """Lo mismo sin el ratón: vale aunque el botón se esté moviendo o todavía quede fuera de la ventana."""
        find = "[...document.querySelectorAll('button')].find((b) => (b.innerText.trim() || b.ariaLabel) === %s && !b.disabled && !b.closest('[inert]'))" % json.dumps(label)
        wait(lambda: self.js(f"(() => {{ const b = {find}; b?.click(); return !!b; }})()"), f"no hay ningún botón «{label}»")

    def press(self, keys):
        """Pulsa esas teclas, una a una, donde esté el foco."""
        for key in keys:
            for kind in ("keyDown", "keyUp"):
                text = {"text": key} if kind == "keyDown" else {}
                self.command("Input.dispatchKeyEvent", type=kind, key=key, windowsVirtualKeyCode=ord(key), **text)

    def write(self, label, text):
        """Escribe en el campo que acompaña a `label`, en lugar de lo que hubiera."""
        find = (
            "(() => { const l = [...document.querySelectorAll('label')].find((l) => l.innerText.trim() === %s);"
            " l?.querySelector('input').select(); return !!l; })()" % json.dumps(label)
        )
        wait(lambda: self.js(find), f"no hay ningún campo «{label}»")
        self.command("Input.insertText", text=text)


class Service:
    """El servicio de mentira: se le dice qué contar y se lee lo que pide la app."""

    def __init__(self):
        command = [BUILT + "/examples/servicio_de_prueba.exe", r"\\.\pipe\slipcast-" + NAME]
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8", creationflags=NO_WINDOW)
        self.asked = []
        running.append(self)
        threading.Thread(target=self._listen, daemon=True).start()

    def _listen(self):
        for line in self.process.stdout:
            asked = json.loads(line).get("asked")
            if asked:
                self.asked.append((asked, None) if isinstance(asked, str) else next(iter(asked.items())))

    def tell(self, order):
        self.process.stdin.write(json.dumps(order) + "\n")
        self.process.stdin.flush()

    def names(self, since=0):
        return [name for name, _ in self.asked[since:]]

    def wait(self, name, since=0):
        wait(lambda: name in self.names(since), f"la app no pidió {name}")

    def kill(self):
        self.process.kill()
        self.process.wait()


class App:
    def __init__(self, desktop, *arguments, folder=BUILT, extra={}):
        self.desktop = desktop
        flags = f"--remote-debugging-port={DEBUG_PORT} --disable-features=CalculateNativeWinOcclusion"
        extra = {"MIRROR_PRUEBA": NAME, "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": flags, **extra}
        self.process = desktop.start([folder + "/Slipcast.exe", *arguments], extra)
        running.append(self)

    def windows(self, title):
        """Las de la app con ese título, a la vista o no."""
        found = self.desktop.windows()
        return [(w, seen) for w, kind, name, seen, pid in found if pid == self.process.pid and name == title and kind == "Tauri Window"]

    def window(self, title):
        return wait(lambda: [w for w, seen in self.windows(title) if seen], f"no aparece la ventana «{title}»")[0]

    def dialogs(self, title):
        """Los avisos y diálogos de Windows que abrió la app."""
        return [w for w, kind, name, seen, pid in self.desktop.windows() if pid == self.process.pid and kind == "#32770" and name == title and seen]

    def dialog(self, title):
        return wait(lambda: self.dialogs(title), f"no aparece el diálogo «{title}»")[0]

    def helper(self, kind):
        """Una de sus ventanas internas, que nunca se ven."""
        return [w for w, name, _, _, pid in self.desktop.windows() if pid == self.process.pid and name.endswith(kind)][0]

    def page(self, address="tauri.localhost/"):
        def look():
            try:
                targets = json.load(urllib.request.urlopen(f"http://127.0.0.1:{DEBUG_PORT}/json", timeout=5))
            except OSError:
                return None
            return [t["webSocketDebuggerUrl"] for t in targets if t["type"] == "page" and t["url"].endswith(address)]

        return Page(wait(look, f"no aparece la página {address}")[0])

    def reopen(self, *arguments):
        """Lo que hace una segunda copia al abrirse: le pasa sus argumentos a la primera."""

        class CopyData(ctypes.Structure):
            _fields_ = [("kind", ctypes.c_size_t), ("size", wintypes.DWORD), ("data", ctypes.c_char_p)]

        text = "\0".join(["C:\\", "Slipcast.exe", *arguments]).encode()
        data, window = CopyData(1543, len(text), text), self.helper("-sic")
        self.desktop.do(lambda: user32.SendMessageW(window, WM_COPYDATA, 0, ctypes.byref(data)))

    def tree(self):
        try:
            return [self.process, *self.process.children(recursive=True)]
        except psutil.NoSuchProcess:
            return []

    def load(self, seconds=5, painting=False):
        """Procesador que gasta, con todo lo que abrió, en tanto por ciento de un núcleo. `painting`:
        solo lo que pinta, porque los demás procesos de WebView2 hacen sus tareas un rato al abrirse."""
        painters = {"--type=gpu-process", "--type=renderer"}

        def spent():
            total = 0
            for process in self.tree():
                try:
                    if painting and not painters & set(process.cmdline()):
                        continue
                    times = process.cpu_times()
                    total += times.user + times.system
                except psutil.NoSuchProcess:
                    pass
            return total

        before, start = spent(), time.perf_counter()
        time.sleep(seconds)
        return round((spent() - before) / (time.perf_counter() - start) * 100, 1)

    def wait_exit(self, limit):
        return self.process.wait(limit)

    def kill(self):
        tree = self.tree()
        for process in reversed(tree):
            try:
                process.kill()
            except psutil.NoSuchProcess:
                pass
        # Hasta que terminan no sueltan sus archivos.
        psutil.wait_procs(tree, 10)


def folders():
    return [os.environ[base] + "/com.getslipcast.app." + NAME for base in ("LOCALAPPDATA", "APPDATA")]


def speak(language):
    """El idioma en que empieza a hablar la copia de prueba, como si la persona lo hubiera elegido. Sin esto dependería del Windows donde corra."""
    folder = folders()[1]
    os.makedirs(folder, exist_ok=True)
    with open(folder + "/idioma", "w") as file:
        file.write(language)


def spoken():
    """El que quedó elegido; `None` si es el de Windows."""
    try:
        with open(folders()[1] + "/idioma") as file:
            return file.read()
    except FileNotFoundError:
        return None


def forget():
    """Borra lo que dejó una copia de prueba. WebView2 tarda un momento en soltar sus archivos."""
    for folder in folders():
        for _ in range(50):
            shutil.rmtree(folder, ignore_errors=True)
            if not os.path.exists(folder):
                break
            time.sleep(0.1)
