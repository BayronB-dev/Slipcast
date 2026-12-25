"""Freno de las compilaciones: que el PC siga siendo de quien lo usa. Lo lanza turno.sh.

    python freno.py <proceso> <cargo|gradle|medir>

Mete ese proceso, y todo lo que lance, en un grupo de Windows con:
  - turno único: solo hay una tarea pesada a la vez, venga de donde venga. Si nadie toca el PC desde hace
    cinco minutos caben cinco, si hay memoria, salvo «medir», que siempre va sola;
  - prioridad baja de procesador, de disco y de memoria («medir» conserva la normal);
  - un tope de memoria para todo el grupo;
  - un fusible: si al PC le queda muy poca memoria libre, el grupo entero se detiene;
  - un tope de tiempo para cada prueba: la que se queda dando vueltas se detiene y cuenta como fallida.

Escribe «listo <tareas>» cuando se puede empezar y vigila hasta que el proceso termina. Después, «cortado» si tuvo
que detenerlo todo y «tope» si a una herramienta le faltó memoria por el tope del grupo. Si este guion muere,
Windows cierra el grupo: nunca quedan compilaciones huérfanas.
"""

import ctypes
import os
import re
import shutil
import sys
import threading
import time
from ctypes import wintypes as w

MB = 1 << 20
GB = 1 << 30

# La memoria que debe haber libre para empezar.
KINDS = {"cargo": 3 * GB, "gradle": 3.6 * GB, "medir": 3 * GB}
# El grupo puede usar la que haya libre menos esta, dentro de estos márgenes. Una prueba con una
# avería puesta a propósito llegó a pedir 290 MB por segundo sin parar, y colgó el PC.
SPARE, LEAST, MOST = 1.2 * GB, 1.8 * GB, 6 * GB
LIMIT = float(os.environ.get("FRENO_TOPE_MB", 0)) * MB
NEEDED = float(os.environ.get("FRENO_LIBRE_MB", 0)) * MB
# Por debajo de esto durante FUSE_S segundos, se detiene todo.
FUSE = float(os.environ.get("FRENO_FUSIBLE_MB", 700)) * MB
FUSE_S = 2
# Un SSD casi lleno escribe muy despacio y arrastra a todo el PC.
DISK = "D:/"
DISK_FREE = 12 * GB
PATIENCE_S = 540
# Con el PC sin usar caben varias a la vez. La última en llegar se detiene antes si falta memoria.
PLACES, ALONE_S, STEP = 5, 300, 200 * MB
MOST_SHARED = 4.5 * GB
# Mientras diga una hora que no ha pasado (en segundos desde 1970), el dueño del PC lo prestó entero: da igual que lo toque.
LENT = "D:/dev/tmp/pc-prestado"
# Una prueba que lleva esto en marcha ya no va a terminar. Una avería puesta a propósito dejó a otra dando
# vueltas, y a los demás un cuarto de hora sin turno.
TEST_S = {"cargo": 600, "gradle": 600, "medir": 1800}
TEST = re.compile(r"\\deps\\([^\\]+)-[0-9a-f]{16}\.exe$", re.IGNORECASE)
# Lo compilado aquí, a diferencia de las herramientas: si choca con el tope, la avería es suya.
OURS = re.compile(r"\\(debug|release)\\", re.IGNORECASE)

BELOW_NORMAL = 0x4000
JOB_PRIORITY, JOB_MEMORY, JOB_KILL_ON_CLOSE = 0x20, 0x200, 0x2000
SET_QUOTA, TERMINATE, SET_INFORMATION, QUERY, SYNCHRONIZE = 0x100, 0x1, 0x200, 0x400, 0x100000
QUERY_LIMITED = 0x1000
MSG_NEW_PROCESS, MSG_JOB_MEMORY = 6, 10

k = ctypes.WinDLL("kernel32", use_last_error=True)
nt = ctypes.WinDLL("ntdll")


class Memory(ctypes.Structure):
    _fields_ = [("size", w.DWORD), ("load", w.DWORD)] + [
        (n, ctypes.c_ulonglong) for n in ("total", "free", "total_commit", "free_commit", "tv", "av", "ax")
    ]


class Limits(ctypes.Structure):
    _fields_ = [
        ("process_time", ctypes.c_longlong), ("job_time", ctypes.c_longlong), ("flags", w.DWORD),
        ("min_set", ctypes.c_size_t), ("max_set", ctypes.c_size_t), ("processes", w.DWORD),
        ("affinity", ctypes.c_size_t), ("priority", w.DWORD), ("scheduling", w.DWORD),
        ("io", ctypes.c_ulonglong * 6),
        ("process_memory", ctypes.c_size_t), ("job_memory", ctypes.c_size_t),
        ("peak_process", ctypes.c_size_t), ("peak_job", ctypes.c_size_t),
    ]


class Port(ctypes.Structure):
    _fields_ = [("key", w.LPVOID), ("port", w.HANDLE)]


for name, result, args in (
    ("CreateMutexW", w.HANDLE, [w.LPVOID, w.BOOL, w.LPCWSTR]),
    ("CreateJobObjectW", w.HANDLE, [w.LPVOID, w.LPCWSTR]),
    ("SetInformationJobObject", w.BOOL, [w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD]),
    ("QueryInformationJobObject", w.BOOL, [w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD, w.LPVOID]),
    ("AssignProcessToJobObject", w.BOOL, [w.HANDLE, w.HANDLE]),
    ("OpenProcess", w.HANDLE, [w.DWORD, w.BOOL, w.DWORD]),
    ("WaitForSingleObject", w.DWORD, [w.HANDLE, w.DWORD]),
    ("WaitForMultipleObjects", w.DWORD, [w.DWORD, w.LPVOID, w.BOOL, w.DWORD]),
    ("ReleaseMutex", w.BOOL, [w.HANDLE]),
    ("SetProcessInformation", w.BOOL, [w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD]),
    ("TerminateProcess", w.BOOL, [w.HANDLE, w.UINT]),
    ("QueryFullProcessImageNameW", w.BOOL, [w.HANDLE, w.DWORD, w.LPWSTR, w.LPDWORD]),
    ("GetProcessTimes", w.BOOL, [w.HANDLE] + [w.LPFILETIME] * 4),
    ("CreateIoCompletionPort", w.HANDLE, [w.HANDLE, w.HANDLE, ctypes.c_size_t, w.DWORD]),
    ("GetQueuedCompletionStatus", w.BOOL, [w.HANDLE, w.LPDWORD, w.LPVOID, w.LPVOID, w.DWORD]),
    ("CloseHandle", w.BOOL, [w.HANDLE]),
):
    function = getattr(k, name)
    function.restype, function.argtypes = result, args
nt.NtSetInformationProcess.argtypes = [w.HANDLE, ctypes.c_int, w.LPVOID, w.ULONG]


def say(text):
    print(f"freno: {text}", file=sys.stderr, flush=True)


def memory():
    m = Memory(ctypes.sizeof(Memory))
    k.GlobalMemoryStatusEx(ctypes.byref(m))
    return m


def check(done, what):
    if not done:
        raise SystemExit(f"freno: no se pudo {what} (error {ctypes.get_last_error()})")
    return done


class LastInput(ctypes.Structure):
    _fields_ = [("size", w.UINT), ("at", w.DWORD)]


def lent():
    try:
        with open(LENT) as until:
            return time.time() < float(until.read())
    except (OSError, ValueError):
        return False


def places():
    """Cuántas tareas caben ahora: una sola con alguien delante del PC."""
    if lent():
        return PLACES
    last = LastInput(ctypes.sizeof(LastInput))
    ctypes.windll.user32.GetLastInputInfo(ctypes.byref(last))
    idle_ms = (k.GetTickCount() - last.at) & 0xFFFFFFFF
    return PLACES if idle_ms > ALONE_S * 1000 else 1


def take_turn(process, needed, alone):
    """Cada sitio es un cerrojo de Windows: se libera solo si quien lo tiene muere o se reinicia el PC.

    La memoria se espera sin tener el turno, para no parar a otra tarea que necesite menos. Devuelve el sitio.
    """
    names = ["", *(f"-{n}" for n in range(2, PLACES + 1))]
    locks = [check(k.CreateMutexW(None, False, f"Local\\mirror-compilacion{name}"), "pedir turno") for name in names]
    told = False

    def wait(some):
        """El que se consiguió, o nada si en un segundo no quedó ninguno libre."""
        nonlocal told
        handles = (w.HANDLE * len(some))(*(locks[i] for i in some))
        got = k.WaitForMultipleObjects(len(some), handles, False, 1000)
        if got != 0x102:
            return some[got & 0x7F]
        if k.WaitForSingleObject(process, 0) == 0:
            raise SystemExit(0)
        if not told:
            say("hay otra compilación en marcha; espero mi turno")
            told = True
        return None

    while True:
        wait_for_room(process, needed)
        if alone:
            # Uno tras otro y en orden: dos que midan no se quedan esperándose entre sí.
            for i in range(PLACES):
                while wait([i]) is None:
                    pass
            place = 0
        else:
            while (place := wait(list(range(places())))) is None:
                pass
        if memory().free >= needed:
            return place
        for lock in locks if alone else [locks[place]]:
            check(k.ReleaseMutex(lock), "devolver el turno")


def wait_for_room(process, needed):
    until = time.monotonic() + PATIENCE_S
    told = False
    while memory().free < needed:
        if k.WaitForSingleObject(process, 0) == 0:
            raise SystemExit(0)
        if time.monotonic() > until:
            raise SystemExit(f"freno: solo quedan {memory().free / GB:.1f} GB de memoria libre; no empiezo")
        if not told:
            say(f"quedan {memory().free / GB:.1f} GB de memoria libre; espero a que haya {needed / GB:.1f}")
            told = True
        time.sleep(3)


def keep_low(process):
    """Disco y memoria con prioridad baja. Lo que lance este proceso lo hereda."""
    low = ctypes.c_ulong(1)
    nt.NtSetInformationProcess(process, 33, ctypes.byref(low), 4)
    k.SetProcessInformation(process, 0, ctypes.byref(ctypes.c_ulong(2)), 4)


class Members(ctypes.Structure):
    _fields_ = [("assigned", w.DWORD), ("listed", w.DWORD), ("ids", ctypes.c_size_t * 512)]


def members_of(job):
    members = Members()
    k.QueryInformationJobObject(job, 3, ctypes.byref(members), ctypes.sizeof(members), None)
    return members.ids[: members.listed]


def stop_stuck_tests(job, longest_s):
    """Detiene solo la prueba que no termina: cargo la da por fallida y sigue con lo demás."""
    for pid in members_of(job):
        handle = k.OpenProcess(QUERY_LIMITED | TERMINATE, False, pid)
        if not handle:
            continue
        test = TEST.search(path_of(handle))
        if test and age_s(handle) > longest_s:
            say(f"la prueba «{test[1]}» lleva {longest_s / 60:.0f} minutos sin terminar: la detengo")
            k.TerminateProcess(handle, 124)
        k.CloseHandle(handle)


def path_of(process):
    path = ctypes.create_unicode_buffer(1024)
    k.QueryFullProcessImageNameW(process, 0, path, ctypes.byref(w.DWORD(len(path))))
    return path.value


def watch_ceiling(port):
    """Escribe «tope» la primera vez que a una herramienta se le niega memoria.

    Windows avisa en el momento y dice a quién. Al terminar ya sería tarde para preguntar, y el máximo usado no
    distingue un compilador sin sitio de una prueba que pide memoria sin parar, que es un fallo de verdad.
    """
    message, key, pid = w.DWORD(), ctypes.c_size_t(), ctypes.c_size_t()
    ours = set()
    while k.GetQueuedCompletionStatus(port, ctypes.byref(message), ctypes.byref(key), ctypes.byref(pid), 0xFFFFFFFF):
        if message.value == MSG_NEW_PROCESS:
            ours.discard(pid.value)
            handle = k.OpenProcess(QUERY_LIMITED, False, pid.value)
            if handle:
                if OURS.search(path_of(handle)):
                    ours.add(pid.value)
                k.CloseHandle(handle)
        elif message.value == MSG_JOB_MEMORY and pid.value not in ours:
            print("tope", flush=True)
            return say("la compilación llegó a su tope de memoria; si falla, es por eso: repítela")


def age_s(process):
    born, *others = (w.FILETIME * 4)()
    k.GetProcessTimes(process, ctypes.byref(born), *map(ctypes.byref, others))
    # Windows cuenta en décimas de microsegundo desde 1601.
    return time.time() - ((born.dwHighDateTime << 32 | born.dwLowDateTime) / 1e7 - 11_644_473_600)


def stop_all_but(job, pid):
    """Queda vivo quien pidió el turno, para que pueda decir que la orden no terminó."""
    for _ in range(20):
        others = [other for other in members_of(job) if other != pid]
        if not others:
            return
        for other in others:
            handle = k.OpenProcess(TERMINATE, False, other)
            if handle:
                k.TerminateProcess(handle, 75)
                k.CloseHandle(handle)
        time.sleep(0.1)


def main():
    # Bash no quita el retorno de carro que Windows pone al final de cada línea.
    sys.stdout.reconfigure(newline="\n")
    pid, kind = int(sys.argv[1]), sys.argv[2]
    if kind not in KINDS:
        raise SystemExit(f"freno: tipo desconocido: {kind}")
    process = check(k.OpenProcess(SET_QUOTA | TERMINATE | SET_INFORMATION | QUERY | SYNCHRONIZE, False, pid), "abrir el proceso")
    place = take_turn(process, NEEDED or KINDS[kind], kind == "medir")
    shared = places() > 1 and kind != "medir"
    fuse = FUSE + place * STEP
    if shutil.disk_usage(DISK).free < DISK_FREE:
        raise SystemExit(f"freno: a {DISK} le quedan menos de {DISK_FREE // GB} GB libres; no empiezo")
    free = memory().free

    job = check(k.CreateJobObjectW(None, None), "crear el grupo")
    limits = Limits(flags=JOB_MEMORY | JOB_KILL_ON_CLOSE, job_memory=int(LIMIT or min(max(free - SPARE, LEAST), MOST_SHARED if shared else MOST)))
    if kind != "medir":
        limits.flags |= JOB_PRIORITY
        limits.priority = BELOW_NORMAL
        keep_low(process)
    check(k.SetInformationJobObject(job, 9, ctypes.byref(limits), ctypes.sizeof(limits)), "poner los topes")
    port = check(k.CreateIoCompletionPort(w.HANDLE(-1), None, 0, 1), "crear el buzón del grupo")
    check(k.SetInformationJobObject(job, 7, ctypes.byref(Port(None, port)), ctypes.sizeof(Port)), "poner el buzón")
    check(k.AssignProcessToJobObject(job, process), "meter el proceso en el grupo")

    jobs = 4 if free > 7 * GB else 3 if free > 5 * GB else 2
    print("listo", jobs, flush=True)
    threading.Thread(target=watch_ceiling, args=(port,), daemon=True).start()

    low_since = None
    lowest = free
    started = time.monotonic()
    looked = started
    while k.WaitForSingleObject(process, 250) == 0x102:
        if time.monotonic() - looked > 5:
            looked = time.monotonic()
            stop_stuck_tests(job, TEST_S[kind])
        free = memory().free
        lowest = min(lowest, free)
        if free > fuse:
            low_since = None
        elif low_since is None:
            low_since = time.monotonic()
        elif time.monotonic() - low_since > FUSE_S:
            say(f"quedaban {free / MB:.0f} MB de memoria libre: detengo la compilación para no bloquear el PC")
            print("cortado", flush=True)
            stop_all_but(job, pid)
            k.WaitForSingleObject(process, 5000)
            break
    k.QueryInformationJobObject(job, 9, ctypes.byref(limits), ctypes.sizeof(limits), None)
    if time.monotonic() - started > 20:
        say(f"usó como mucho {limits.peak_job / GB:.1f} GB; al PC le quedaron al menos {lowest / GB:.1f} GB libres")


main()
