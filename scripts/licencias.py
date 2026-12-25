"""Escribe las licencias de lo ajeno que se entrega en cada lado: de quién es cada cosa y con qué condiciones.

    python scripts/licencias.py pc        lo que instala Slipcast-Instalador.exe
    python scripts/licencias.py celular   lo que lleva dentro Slipcast.apk

Las escribe por la salida estándar, y las reúne de lo que ya se descargó para compilar: no usa la red ni instala
nada. Si algo tiene una licencia que no está permitida, o si le falta el texto, lo dice todo de una vez y no escribe
nada. «pc» compila la página y «celular» arranca Gradle, así que van por scripts/turno.sh.

Las pruebas:  python -m doctest scripts/licencias.py
"""

import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WINDOWS, ANDROID = "x86_64-pc-windows-msvc", "aarch64-linux-android"

# Las permitidas, con algo que solo dice su texto. Donde se pueda elegir, la que esté antes: con Apache-2.0 basta un
# texto para todos, y las demás piden también el nombre de cada autor.
ALLOWED = {
    "Apache-2.0": r"Apache License Version 2\.0, January 2004",
    "MIT": r"free of charge, to any person obtaining a copy of this software and .* The above copyright notice and this",
    "BSD-3-Clause": r"Redistribution and use in source and binary forms.* (Neither the name|The name of)",
    "BSD-2-Clause": r"Redistribution and use in source and binary forms",
    "ISC": r"Permission to use, copy, modify, and or distribute this software for any purpose .* provided that",
    "Zlib": r"Altered source versions must be plainly marked as such",
    "MIT-0": r"to deal in the Software without restriction, .* furnished to do so\. THE SOFTWARE",
    "0BSD": r"fee is hereby granted\. THE SOFTWARE IS PROVIDED",
    "Unlicense": r"free and unencumbered software released into the public domain",
    "CC0-1.0": r"CC0 1\.0 Universal",
    "Unicode-3.0": r"UNICODE LICENSE V3",
    "Unicode-DFS-2016": r"UNICODE, INC\. LICENSE AGREEMENT - DATA FILES AND SOFTWARE",
    "CDLA-Permissive-2.0": r"Community Data License Agreement - Permissive - Version 2\.0",
    "MPL-2.0": r"Mozilla Public License Version 2\.0",
    "OFL-1.1": r"SIL OPEN FONT LICENSE Version 1\.1",
}
APACHE = "Apache-2.0"
APACHE_TEXT = re.compile(
    r"Apache License\s+Version 2\.0, January 2004.*?END OF TERMS AND CONDITIONS"
    r"(\s+APPENDIX: How to apply.*?limitations under the License\.)?",
    re.DOTALL,
)
# Donde empiezan las condiciones. Lo de delante es de quién es cada una.
TERMS = re.compile(r"Permission is hereby granted|Permission to use, copy|Redistribution and use in source")
TITLE = re.compile(r"[#\s]*(The )?(MIT|ISC|BSD)[\w\s-]*Licen[cs]e( \(MIT\))?:?\s*")

BSD = """Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.

3. {} to endorse or promote products derived from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
"""


def standard(name):
    """El texto de una licencia corriente, sin cortes de línea: lo trae la distribución de Rust."""
    return (Path(run("rustc", "--print", "sysroot").strip()) / f"share/doc/rust/licenses/{name}.txt").read_text("utf-8")


def forgotten():
    """Los que no incluyeron su texto en lo que publican, con lo que dice su repositorio."""
    mit = TERMS.split(standard("MIT"), 1)[1]
    webview = f"Copyright (c) 2021 Bill Avery\n\nPermission is hereby granted{mit}"
    return {
        "alloc-stdlib": ["Copyright (c) 2016 Dropbox, Inc.\nAll rights reserved.\n\n"
                         + BSD.format("Neither the name of the copyright holder nor the names of its contributors may be used")],
        "webview2-com": [webview],
        # Lleva dentro el cargador de Microsoft.
        "webview2-com-sys": [webview, "Copyright (C) Microsoft Corporation. All rights reserved.\n\n"
                             + BSD.format("The name of Microsoft Corporation, or the names of its contributors may not be used")],
        # Lleva dentro libyuv.
        "androidx.camera:camera-core": ["Copyright 2011 The LibYuv Project Authors. All rights reserved.\n\n"
                                        + BSD.format("Neither the name of Google nor the names of its contributors may be used")],
    }


@dataclass
class Thing:
    """Algo que se entrega y no es de Slipcast. `texts` son los de su licencia; `inner`, los de lo que él mismo lleva
    dentro, y `notices`, los avisos que Apache-2.0 pide conservar."""

    name: str
    version: str
    license: str
    texts: list = field(default_factory=list)
    inner: list = field(default_factory=list)
    notices: list = field(default_factory=list)
    code: str = ""
    note: str = ""

    def __str__(self):
        return f"{self.name} {self.version}".strip()


def flat(text):
    """Para comparar dos textos sin que cuente cómo están cortadas las líneas, ni si van en un comentario."""
    text = text.translate(str.maketrans("“”‘’", "\"\"''")).replace("https:", "http:")
    return re.sub(r"[\s/#*]+", " ", text).strip()


def listed(names):
    """
    >>> listed({"MIT", "ISC", "BSD-3-Clause"}), listed({"MIT"})
    ('BSD-3-Clause, ISC y MIT', 'MIT')
    """
    *most, last = sorted(names)
    return f"{', '.join(most)} y {last}" if most else last


def kinds(text):
    """Las licencias que hay en un texto.

    >>> sorted(kinds("The MIT License. " + BSD.format("Neither the name of X may be used")))
    ['BSD-3-Clause']
    """
    text = flat(text)
    found = {name for name, sign in ALLOWED.items() if re.search(sign, text)}
    return found - {"BSD-2-Clause"} if "BSD-3-Clause" in found else found


def choose(expression, at_hand=ALLOWED):
    """Con qué licencias se usa algo, de lo que declara y de lo que hay texto a mano.

    >>> sorted(choose("MIT OR Apache-2.0")), sorted(choose("Unlicense/MIT"))
    (['Apache-2.0'], ['MIT'])
    >>> sorted(choose("ISC AND (Apache-2.0 OR ISC) AND MIT"))
    ['Apache-2.0', 'ISC', 'MIT']
    >>> sorted(choose("BSD-3-Clause/MIT", {"BSD-3-Clause"}))
    ['BSD-3-Clause']
    >>> sorted(choose("GPL-2.0 OR MIT")), sorted(choose("GPL-2.0 AND MIT"))
    (['MIT'], ['GPL-2.0', 'MIT'])
    >>> sorted(choose("Apache-2.0 WITH LLVM-exception OR MIT"))
    ['MIT']
    """
    words = re.findall(r"[()]|[^\s()]+", expression.replace("/", " OR "))
    order = list(ALLOWED)

    def cost(names):
        return max(order.index(name) if name in order and name in at_hand else len(order) for name in names)

    def one():
        word = words.pop(0)
        if word == "(":
            names = either()
            words.pop(0)
            return names
        if words[:1] == ["WITH"]:
            word = " ".join([word, words.pop(0), words.pop(0)])
        return {word}

    def both():
        names = one()
        while words[:1] == ["AND"]:
            words.pop(0)
            names = names | one()
        return names

    def either():
        options = [both()]
        while words[:1] == ["OR"]:
            words.pop(0)
            options.append(both())
        return min(options, key=cost)

    return either()


def needs(thing):
    """Con qué licencias se usa y los textos que hay que enseñar. Apache-2.0 va una sola vez, para todos.

    >>> mit = "Permission is hereby granted, free of charge, to any person obtaining a copy of this software and x. " \\
    ...       "The above copyright notice and this permission notice shall be included"
    >>> needs(Thing("a", "1", "MIT OR Apache-2.0", [mit]))
    ({'Apache-2.0'}, [])
    >>> needs(Thing("a", "1", "MIT", ["Copyright A. " + mit]))[1] == ["Copyright A. " + mit]
    True
    >>> needs(Thing("a", "1", "MIT"))
    Traceback (most recent call last):
    ValueError: a 1: falta el texto de MIT
    >>> needs(Thing("a", "1", "GPL-3.0-only OR SSPL-1.0"))
    Traceback (most recent call last):
    ValueError: a 1: la licencia «GPL-3.0-only OR SSPL-1.0» no está permitida
    >>> needs(Thing("a", "1", ""))
    Traceback (most recent call last):
    ValueError: a 1: no dice qué licencia tiene
    >>> needs(Thing("a", "1", "Apache-2.0", inner=["All rights reserved."]))
    Traceback (most recent call last):
    ValueError: a 1: no se reconoce la licencia de algo que lleva dentro: All rights reserved.
    """
    if not thing.license:
        raise ValueError(f"{thing}: no dice qué licencia tiene")
    chosen = choose(thing.license, {APACHE}.union(*map(kinds, thing.texts)))
    if chosen - set(ALLOWED):
        raise ValueError(f"{thing}: la licencia «{thing.license}» no está permitida")
    shown = [text for text in thing.texts if kinds(text) & chosen - {APACHE}]
    missing = chosen - {APACHE}.union(*map(kinds, shown))
    if missing:
        raise ValueError(f"{thing}: falta el texto de {listed(missing)}")
    for text in thing.inner:
        if not kinds(text):
            raise ValueError(f"{thing}: no se reconoce la licencia de algo que lleva dentro: {flat(text)[:60]}")
    return chosen, shown + [text for text in thing.inner if kinds(text) != {APACHE}]


def split(text):
    """De quién es y las condiciones, por separado: así las que son iguales salen una sola vez.

    >>> terms = BSD.format("Neither the name of X may be used")
    >>> split("The BSD License\\n\\nCopyright 2015 Ana, Inc.\\nCopyright 2020 Beto,\\n  Caro\\nAll rights reserved.\\n\\n" + terms) == (
    ...     "Copyright 2015 Ana, Inc. Copyright 2020 Beto, Caro. All rights reserved.", terms)
    True
    >>> split("Mozilla Public License Version 2.0\\n1. Definitions")
    ('', 'Mozilla Public License Version 2.0\\n1. Definitions')
    """
    start = TERMS.search(text)
    # Las demás van enteras, y también las que reúnen varias.
    if not start or not any(kinds(text) == {short} for short in ("MIT", "ISC", "BSD-2-Clause", "BSD-3-Clause")):
        return "", text
    lines = [line.strip(" #\t") for line in text[: start.start()].splitlines()]
    owner = " ".join(line for line in lines if line.strip("-=") and not TITLE.fullmatch(line))
    return re.sub(r"(?<![:.]) (?=Copyright|All rights)", ". ", owner), text[start.start():]


def compose(things, apache):
    """El texto entero: primero la lista de lo que hay y después cada licencia, una sola vez.

    >>> ana, beto = ("Copyright %s\\n\\n" % who + BSD.format("Neither the name of X may be used") for who in ("Ana", "Beto"))
    >>> text = compose([Thing("b", "2", "BSD-3-Clause", [beto]), Thing("a", "1", "BSD-3-Clause", [ana]),
    ...                 Thing("c", "3", "MIT OR Apache-2.0")], "Apache License")
    >>> text.count("Redistribution and use"), text.count("Apache License")
    (1, 1)
    >>> "a 1, BSD-3-Clause\\n\\nb 2, BSD-3-Clause\\n\\nc 3, Apache-2.0\\n" in text
    True
    >>> "a 1: Copyright Ana\\nb 2: Copyright Beto\\n" in text
    True
    >>> compose([Thing("a", "1", "MIT"), Thing("b", "2", "AGPL-3.0")], "")
    Traceback (most recent call last):
    SystemExit: No se pueden reunir las licencias:
      - a 1: falta el texto de MIT
      - b 2: la licencia «AGPL-3.0» no está permitida
    """
    index, sections, problems = [], {}, []
    for thing in sorted(things, key=lambda thing: str(thing).lower()):
        try:
            chosen, texts = needs(thing)
        except ValueError as problem:
            problems.append(str(problem))
            continue
        where = f" Su código está en {thing.code}." if "MPL-2.0" in chosen else ""
        dot = "." if where or thing.note else ""
        index.append(f"{thing}, {listed(chosen)}{dot}{where}{thing.note}")
        for text in texts + thing.notices:
            owner, terms = split(text)
            title = f"Licencia {listed(kinds(text))}" if text in texts else f"Aviso de {thing.name}"
            # Alguno repite dentro del suyo la de Apache, que ya está.
            terms = APACHE_TEXT.sub("(El texto de Apache-2.0 está más arriba.)", terms)
            section = sections.setdefault(flat(terms), [title, {}, terms])
            section[1].setdefault(owner, {})[str(thing)] = None
            # Del mismo texto, el que tenga las líneas menos cortadas: se lee mejor en el celular.
            section[2] = min(section[2], terms, key=lambda text: text.count("\n"))
    if problems:
        raise SystemExit("\n  - ".join(["No se pueden reunir las licencias:", *problems]))

    parts = ["Slipcast lleva dentro el trabajo de otras personas. Aquí está de quién es cada parte y con qué condiciones "
             "la comparte."]
    # Por letras: en el celular cada párrafo es una pieza, y una lista entera sería demasiado larga.
    for before, line in zip([" ", *index], index):
        parts.append(f"{parts.pop()}\n{line}" if before[0].lower() == line[0].lower() else line)
    parts += [f"Licencia {APACHE}", apache]
    # Primero las que valen para más cosas.
    for title, owners, terms in sorted(sections.values(), key=lambda section: -sum(map(len, section[1].values()))):
        whose = [f"{', '.join(those)}: {owner}" if owner else ", ".join(those) for owner, those in owners.items()]
        parts += [title, "\n".join(whose), terms]
    return "\n\n".join(part.strip("\r\n") for part in parts) + "\n"


# --- Lo que se entrega ---


def run(*command, folder=ROOT):
    program = shutil.which(command[0])
    if not program:
        raise SystemExit(f"No se pueden reunir las licencias: falta la orden {command[0]}")
    done = subprocess.run([program, *map(str, command[1:])], cwd=folder, stdout=subprocess.PIPE, encoding="utf-8")
    if done.returncode:
        raise SystemExit(f"No se pueden reunir las licencias: falló «{' '.join(map(str, command[:4]))}»")
    return done.stdout


def read(path):
    # Alguno viene escrito como un comentario de código.
    return re.sub(r"(?m)^// ?", "", path.read_text("utf-8", errors="replace"))


def of_folder(name, version, license, folder, code=""):
    """Una biblioteca ya descargada, con los textos que haya en su carpeta."""
    if not folder or not folder.is_dir():
        raise SystemExit(f"No se pueden reunir las licencias: no está descargada {name} {version}")
    thing = Thing(name, version, license, code=code)
    for place, folders, files in os.walk(folder):
        folders[:] = [each for each in folders if each not in ("tests", "examples", "benches", "docs", "node_modules")]
        for file in files:
            if re.fullmatch(r"(?i)(un)?licen[cs]e([-_. ].*)?|copying([-_. ].*)?", file) and not file.endswith(".rs"):
                (thing.texts if Path(place) == folder else thing.inner).append(read(Path(place, file)))
            elif Path(place) == folder and re.fullmatch(r"(?i)notice([-_. ].*)?", file):
                thing.notices.append(read(folder / file))
    return thing


def crates(target, *packages):
    """Las bibliotecas de Rust que acaban dentro de esos programas. Las macros solo corren al compilar."""
    sources = list(Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"), "registry", "src").iterdir())
    found = {}
    for package in packages:
        tree = run("cargo", "tree", "-p", package, "--target", target, "-e", "normal,no-proc-macro", "--prefix", "none",
                   "--format", "{p}|{l}", "--offline", "--locked")
        for line in tree.splitlines():
            crate, license = line.removesuffix(" (*)").rsplit("|", 1)
            name, version, *origin = crate.split(" ", 2)
            # Con una carpeta detrás, es de Slipcast.
            if not origin or "://" in origin[0]:
                found[name, version.removeprefix("v")] = license
    for (name, version), license in found.items():
        folder = next((place / f"{name}-{version}" for place in sources if (place / f"{name}-{version}").is_dir()), None)
        yield of_folder(name, version, license, folder, f"https://crates.io/crates/{name}/{version}")
    yield Thing("Biblioteca estándar de Rust", run("rustc", "--version").split()[1], "MIT OR Apache-2.0")


def page():
    """Lo de npm que queda dentro de la página. Lo dicen los mapas de una compilación hecha aparte."""
    desktop, packages = ROOT / "desktop", set()
    with tempfile.TemporaryDirectory(prefix="mirror-licencias-") as folder:
        run("node", "node_modules/vite/bin/vite.js", "build", "--sourcemap", "--logLevel", "error", "--outDir", folder,
            folder=desktop)
        for file in Path(folder).rglob("*.map"):
            for source in json.loads(read(file))["sources"]:
                packages.update(re.findall(r"/node_modules/((?:@[^/]+/)?[^/]+)/", source))
    if not packages:
        raise SystemExit("No se pueden reunir las licencias: la página no dice qué lleva dentro")
    for name in packages:
        about = json.loads(read(desktop / "node_modules" / name / "package.json"))
        yield of_folder(name, about["version"], about.get("license", ""), desktop / "node_modules" / name)


def modules():
    """Los módulos de Android que entran en el APK, con la licencia que declara su ficha en la caché de Gradle."""
    cache = Path(os.environ.get("GRADLE_USER_HOME", Path.home() / ".gradle"), "caches", "modules-2", "files-2.1")
    tree = run("gradle", "-p", "android", ":app:dependencies", "--configuration", "releaseRuntimeClasspath", "--offline",
               "--no-daemon", "--quiet", "--console=plain")
    found = {}
    for line in tree.splitlines():
        module = re.search(r"--- ([\w.-]+):([\w.-]+)(?::(\S+))?(?: -> (\S+))?", line)
        # «(c)» solo pone una condición a la versión; no trae nada.
        if module and not line.endswith("(c)"):
            found[module[1], module[2]] = module[4] or module[3]
    if not found:
        raise SystemExit("No se pueden reunir las licencias: Gradle no dice qué lleva la app")

    def declared(group, name, version):
        sheet = next((cache / group / name / version).glob("*/*.pom"), None)
        if not sheet:
            raise SystemExit(f"No se pueden reunir las licencias: falta la ficha de {group}:{name} {version}")
        text = read(sheet)
        names = re.findall(r"<license>\s*<name>(.*?)</name>", text, re.DOTALL)
        parent = re.search(r"<parent>(.*?)</parent>", text, re.DOTALL)
        if names or not parent:
            return names
        return declared(*(re.search(rf"<{tag}>(.*?)</{tag}>", parent[1])[1] for tag in ("groupId", "artifactId", "version")))

    spdx = {"apache": APACHE, "mit": "MIT", "bsd-3-clause": "BSD-3-Clause"}
    for (group, name), version in found.items():
        files = [file for file in (cache / group / name / version).glob("*/*") if file.suffix in (".aar", ".jar")]
        # Sin archivos solo reúne a otros, que ya están en la lista.
        if not files:
            continue
        names = [next((spdx[word] for word in re.findall(r"[\w.-]+", each.lower()) if word in spdx), each)
                 for each in declared(group, name, version)]
        thing = Thing(f"{group}:{name}", version, " AND ".join(names))
        for file in files:
            with zipfile.ZipFile(io.BytesIO(file.read_bytes())) as inside:
                for entry in inside.namelist():
                    kind = re.search(r"(?i)(?:^|/)(license|notice)[^/]*$", entry)
                    if kind:
                        text = inside.read(entry).decode("utf-8", errors="replace")
                        (thing.texts if kind[1].lower() == "license" else thing.notices).append(text)
        yield thing


def drawn():
    """La tipografía y los iconos, que están en los dos lados."""
    yield Thing("Google Sans Flex", "", "OFL-1.1", [read(ROOT / "design/fuente/OFL.txt")],
                note=" Va reducida y con otro nombre.")
    owner = "Copyright (c) 2020-2026 Paweł Kuna\n\n"
    yield Thing("Tabler Icons", "3.61", "MIT", [owner + standard("MIT")[standard("MIT").index("Permission is"):]])


def adb():
    tools = Path(os.environ.get("ANDROID_HOME", "D:/dev/android-sdk"), "platform-tools")
    if not (tools / "NOTICE.txt").is_file():
        raise SystemExit(f"No se pueden reunir las licencias: falta {tools / 'NOTICE.txt'}")
    version = re.search(r"Pkg\.Revision=(\S+)", read(tools / "source.properties"))[1]
    yield Thing("adb", version, APACHE, note=" Lo que lleva dentro está en adb.NOTICE.txt, junto a este archivo. Entre otras "
                "cosas, libusb (LGPL 2.1), cuyo código está en https://android.googlesource.com/platform/external/libusb.")


SIDES = {
    "pc": lambda: [*crates(WINDOWS, "mirror-host", "mirror-desktop", "mirror-instalador"), *page(), *drawn(), *adb()],
    "celular": lambda: [*crates(ANDROID, "mirror-android"), *modules(), *drawn()],
}


def main():
    side = SIDES.get(" ".join(sys.argv[1:]))
    if not side:
        raise SystemExit(__doc__)
    things, texts = side(), forgotten()
    for thing in things:
        thing.texts += texts.get(thing.name, [])
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    sys.stdout.write(compose(things, standard(APACHE)))


if __name__ == "__main__":
    sys.stderr.reconfigure(encoding="utf-8")
    main()
