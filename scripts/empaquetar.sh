#!/usr/bin/env bash
# Compila todo en release y deja en dist/ lo que se entrega: Slipcast-Instalador.exe y Slipcast.apk. Y lo que usa
# scripts/publicar.sh para quien ya tiene Slipcast: slipcast.paquete y publicar.exe, que lleva las mismas claves.
#   bash scripts/empaquetar.sh
#   bash scripts/empaquetar.sh --ensayo          aunque falten las claves de firma: para probar, no para repartir
#   MIRROR_TAREAS=1 bash scripts/empaquetar.sh   de una en una: con poca memoria libre, la biblioteca de
#                                                Windows no cabe junto a otra
# Primero comprueba que no falte nada: si falta, lo dice todo de una vez y no empieza a compilar. Y no da nada por
# bueno sin mirar que no lleve dentro lo que no puede salir de aquí.
set -euo pipefail
cd "$(dirname "$0")/.."
case "$*" in
  '') ensayo= ;;
  --ensayo) ensayo=1 ;;
  *) sed -n 2,9p "$0" >&2; exit 2 ;;
esac
source scripts/entorno.sh
trap 'echo "empaquetar.sh se detuvo en la línea $LINENO; dist/ queda como estaba." >&2' ERR

# Dos a la vez en la misma carpeta se borrarían uno a otro lo que llevan hecho.
for otro in /proc/[0-9]*; do
  [ "$otro" != "/proc/$$" ] && [ "$otro/cwd" -ef . ] && mapfile -d '' -t suya 2>/dev/null < "$otro/cmdline" || continue
  [[ "${suya[1]:-}" != *empaquetar.sh ]] || { echo "Ya está en marcha en otra ventana. Espera a que termine." >&2; exit 1; }
done

sdk=/d/dev/android-sdk
adb="$sdk/platform-tools"
# Lo que no puede estar en el proyecto. La firma de la app la lee también android/app/build.gradle.kts.
prestadas="${MIRROR_CLAVES:-}${MIRROR_FIRMA:-}"
claves="${MIRROR_CLAVES:-D:/dev/claves}"
export MIRROR_FIRMA="${MIRROR_FIRMA:-$claves/mirror.properties}"
# Los dos servidores van dentro del servicio, sin ninguna clave: el punto de encuentro y el de las versiones nuevas.
export MIRROR_NUBE=https://slipcast-encuentro.folkdone.workers.dev
export MIRROR_DESCARGAS=https://slipcast-descargas.folkdone.workers.dev

faltan=(); avisos=()
exige() { # qué es, y la orden que solo se cumple si está
  local que="$1"; shift
  "$@" >/dev/null 2>&1 || faltan+=("$que")
}
# Un ensayo sigue sin lo que solo hace falta para repartirlo.
exige_al_repartir() {
  local que="$1"; shift
  "$@" >/dev/null 2>&1 || if [ "$ensayo" ]; then avisos+=("falta: $que"); else faltan+=("$que"); fi
}
# Que haya dos no basta: con las de una prueba, su dueño no podría firmar nada para quien instale esto.
sus_claves() {
  local lleva
  lleva=$(grep -oE 'Key::new\([12], "[0-9a-f]{64}"\)' crates/mirror-setup/src/keys.rs)
  [ "$(wc -l <<<"$lleva")" = 2 ] && [ "$lleva" = "$(<"$claves/versiones-publicas.txt")" ]
}
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
sin_publicar() {
  local ultima
  ultima=$(grep -aoPm1 '"version":"\K[0-9.]+' cloud/descargas/dist/aviso.publicado | head -1)
  [ -z "$ultima" ] || { [ "$version" != "$ultima" ] && printf '%s\n' "$ultima" "$version" | sort -CV; }
}
cerrado() { [ ! -f dist/Slipcast-Instalador.exe ] || : >> dist/Slipcast-Instalador.exe; }

exige "el servicio del PC: la orden «servicio» en crates/mirror-host/src/main.rs" \
  grep -q '"servicio"' crates/mirror-host/src/main.rs
exige "la ventana del PC: desktop/src/main.ts" test -f desktop/src/main.ts
exige "la bandeja del PC: el argumento --bandeja en desktop/src-tauri/src" grep -rq -- '--bandeja' desktop/src-tauri/src
exige "el núcleo del celular: scripts/nativo.sh" test -f scripts/nativo.sh
exige "la app del celular: android/app/src/main/java/dev/mirror/app/core/NativeCore.kt" \
  test -f android/app/src/main/java/dev/mirror/app/core/NativeCore.kt
exige "la misma dirección de descargas en scripts/publicar.sh" grep -qF "$MIRROR_DESCARGAS" scripts/publicar.sh
for archivo in adb.exe AdbWinApi.dll AdbWinUsbApi.dll NOTICE.txt; do exige "$adb/$archivo" test -f "$adb/$archivo"; done
for orden in cargo node npm gradle java python; do exige "la orden $orden" command -v "$orden"; done
exige "cerrar dist/Slipcast-Instalador.exe, que está abierto" cerrado
exige_al_repartir "las dos claves de su dueño, que firman las versiones nuevas: las crea o las prueba con scripts/claves.sh" \
  sus_claves
exige_al_repartir "la clave que firma la app del celular: $MIRROR_FIRMA" test -f "$MIRROR_FIRMA"
exige_al_repartir "usar las claves de siempre: MIRROR_CLAVES o MIRROR_FIRMA señalan otras, para probar" test -z "$prestadas"
exige_al_repartir "un número nuevo en Cargo.toml: la $version no es mayor que la última que se publicó" sin_publicar
if [ ${#faltan[@]} -gt 0 ]; then
  echo "No se puede empaquetar todavía. Falta:" >&2
  printf '  - %s\n' "${faltan[@]}" >&2
  exit 1
fi
[ -z "$ensayo" ] || echo "ESTO ES UN ENSAYO: lo que salga no se reparte ni se publica."

# La versión se sube solo en Cargo.toml. Las licencias se niegan si Cargo.lock dice otra.
cargo update --workspace --offline --quiet
destino=$(cargo metadata --no-deps --format-version 1 | sed 's/.*"target_directory":"\([^"]*\)".*/\1/; s/\\\\/\//g')
# Las copias de trabajo compilan todas en la misma carpeta. Cada una lleva su versión, así que esta es solo suya.
obra="$destino/empaquetar-$version"
paquete="$obra/paquete"
rm -rf "$obra"; mkdir -p "$paquete"
paso() { echo; echo "== $*"; }
no_vale() { echo "No se da por bueno: $*. dist/ queda como estaba." >&2; exit 1; }
tareas="${MIRROR_TAREAS:-4}"
turno="$PWD/scripts/turno.sh"
# Sin sitio en la memoria (75) espera y repite, y cargo sigue donde iba: empezar otra vez sería compilarlo todo de nuevo.
# Otro fallo se intenta otra vez, una sola: Windows no garantiza el aviso de que algo no cupo en el tope de memoria.
insiste() {
  local codigo fallo=
  until "$@"; do
    codigo=$?
    if [ "$codigo" != 75 ]; then
      [ -z "$fallo" ] || return "$codigo"
      fallo=1
      echo "Falló. Se intenta otra vez en un minuto, por si fue falta de memoria." >&2
    fi
    sleep 60
  done
}
compila() { insiste bash "$turno" cargo "$@"; }
# Lo recién hecho se aparta antes de soltar el turno: otra copia podría dejar el suyo en el mismo sitio.
compila_y_aparta() { # a dónde, programas separados por espacios, y la orden
  compila bash -c 'a_donde="$1" salida="$2" programas="$3"; shift 3
    "$@" || exit
    for programa in $programas; do cp "$salida/$programa" "$a_donde" || exit; done' _ "$1" "$destino/release" "${@:2}"
}

# Cada biblioteca lleva las rutas de quien la compila, para decir dónde falla algo. En Rust son las mismas opciones de
# prueba.sh: con otras, cargo volvería a hacerlas todas. Las que están en C las pide su compilador, y la del cifrado se
# compila con los nombres cortos de Windows.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$(cygpath -w ~/.cargo)=cargo"
larga=$(cygpath -m ~/.cargo) corta=$(cygpath -ms ~/.cargo)
export CFLAGS_x86_64_pc_windows_msvc="-d1trimfile:$larga -d1trimfile:$corta"
export CFLAGS_aarch64_linux_android="-ffile-prefix-map=$larga=cargo -ffile-prefix-map=$corta=cargo"

paso "Licencias"
# npm deja esa copia al instalar: si es más vieja que la lista, falta algo por instalar.
[ desktop/node_modules/.package-lock.json -nt desktop/package-lock.json ] ||
  (cd desktop && npm ci --prefer-offline --no-audit --no-fund)
compila bash -c 'python scripts/licencias.py pc > "$1"' _ "$paquete/Licencias.txt"
insiste bash "$turno" gradle bash -c 'python scripts/licencias.py celular > "$1"' _ "$obra/licencias.txt"
# Entre los recursos de la app solo están mientras se empaqueta: en desarrollo no se ofrecen.
trap 'rm -f android/app/src/main/assets/licencias.txt' EXIT
mkdir -p android/app/src/main/assets
cp "$obra/licencias.txt" android/app/src/main/assets/

# Cargo solo mira la hora de los archivos: sin esto podría entregar algo sin los últimos arreglos. Y a la biblioteca del
# sonido, que está en C, no le consta que cambien sus opciones.
compila cargo clean --release --workspace -p opusic-sys
compila cargo clean --release --workspace -p opusic-sys --target aarch64-linux-android

paso "Servicio del PC"
# Con el entorno de ejecución de Visual C++ dentro: un Windows recién instalado no lo trae.
estatico=()
for lib in vcruntime msvcrt libucrt; do estatico+=(-C "link-arg=/NODEFAULTLIB:$lib.lib"); done
for lib in libcmt libvcruntime ucrt; do estatico+=(-C "link-arg=/DEFAULTLIB:$lib.lib"); done
MSYS2_ARG_CONV_EXCL='link-arg=' compila_y_aparta "$paquete/" slipcast-host.exe \
  cargo rustc --release -j "$tareas" -p mirror-host --bin slipcast-host -- "${estatico[@]}"
[ "$("$paquete/slipcast-host.exe" version)" = "$version" ] || no_vale "el servicio no dice que es la $version"

paso "Ventana del PC"
(cd desktop && compila_y_aparta "$paquete/" Slipcast.exe npm run tauri -- build --no-bundle -- -j "$tareas")

paso "App del celular"
insiste bash scripts/nativo.sh
# Sin dejar Gradle en marcha después: retendría más de un giga de memoria.
insiste bash "$turno" gradle gradle -p android :app:assembleRelease --console=plain --no-daemon
cp android/app/build/outputs/apk/release/app-release.apk "$paquete/Slipcast.apk"
apk=$(cygpath -m "$paquete/Slipcast.apk")
ficha=$("$sdk/build-tools/36.0.0/aapt2.exe" dump badging "$apk")
grep -qF " versionName='$version' " <<<"$ficha" || no_vale "la app del celular no es la $version"
firmante=$("$sdk/build-tools/36.0.0/apksigner.bat" verify --print-certs "$apk")
if grep -q 'CN=Android Debug' <<<"$firmante"; then
  [ "$ensayo" ] || no_vale "la app va firmada con la clave de depuración, y después no se podría actualizar"
  avisos+=("la app va firmada con la clave de depuración: no se puede poner encima de la que ya tenga un celular")
fi

paso "Instalador"
cp "$adb"/{adb.exe,AdbWinApi.dll,AdbWinUsbApi.dll} "$paquete/"
cp "$adb/NOTICE.txt" "$paquete/adb.NOTICE.txt" # su licencia pide que viaje con él
# Sin «custom-protocol», que a la ventana se lo pone Tauri, el programa lleva la ruta de esta carpeta.
instalador=(cargo build --release -j "$tareas" -p mirror-instalador --bin Slipcast-Instalador --features tauri/custom-protocol)
# Sin paquete dentro, el mismo ejecutable es el desinstalador que se queda en el PC.
compila_y_aparta "$paquete/Desinstalar.exe" Slipcast-Instalador.exe env -u MIRROR_PAQUETE "${instalador[@]}"
compila_y_aparta "$obra/" "empaquetar.exe publicar.exe" cargo build --release -j "$tareas" -p mirror-setup --bins
"$obra/empaquetar.exe" "$obra/slipcast.paquete" "$version" "$paquete"/*
MIRROR_PAQUETE="$obra/slipcast.paquete" compila_y_aparta "$obra/" Slipcast-Instalador.exe "${instalador[@]}"

paso "Lo que lleva dentro"
lector="$sdk/ndk/30.0.16248370/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-readobj.exe"
for exe in "$paquete"/{slipcast-host,Slipcast,Desinstalar}.exe; do
  bibliotecas=$("$lector" --coff-imports "$(cygpath -m "$exe")")
  if grep -qiE 'Name: (vcruntime|msvcp)' <<<"$bibliotecas"; then
    no_vale "$(basename "$exe") necesita el Visual C++ Redistributable, que otro PC puede no tener"
  fi
  # A un Windows «N» le falta: solo se puede cargar al usarla.
  if awk '/^DelayImport/ { tarde = 1 } /^Import/ { tarde = 0 } /Name: mfplat/ && !tarde { mal = 1 } END { exit !mal }' <<<"$bibliotecas"; then
    no_vale "$(basename "$exe") no arrancaría sin mfplat.dll"
  fi
done
# Mira también en lo comprimido: el paquete, la app y las páginas, que los programas llevan apretadas. La clave vieja del
# punto de encuentro sale de su archivo y no se enseña nunca, ni nada de lo que vaya detrás de un servidor. Y que las
# licencias estén en los dos lados.
rutas=$(ENSAYO="$ensayo" PYTHONIOENCODING=utf-8 python - "$claves/nube.properties" "$obra/slipcast.paquete" \
  "$obra/Slipcast-Instalador.exe" desktop/dist desktop/instalador/dist <<'FIN'
import io, os, re, sys, zipfile, zlib
from pathlib import Path

sys.stdout.reconfigure(newline="\n")  # lo lee bash
nube, paquete, instalador, *paginas = map(Path, sys.argv[1:])
nuestros = {os.environ[nombre].split("//")[1] for nombre in ("MIRROR_NUBE", "MIRROR_DESCARGAS")}
clave = ""
if nube.is_file():
    direccion = re.search(r"(?m)^\s*url\s*=\s*\w+://[^/\s]+/+([^/\s]+)", nube.read_text("utf-8", errors="replace"))
    clave = direccion[1] if direccion else ""
    if not clave:
        sys.exit(f"No se da por bueno: no se entiende {nube}, así que no se puede buscar la clave vieja.")


def del_paquete(datos):
    """Magia, huella, largo del índice, índice y los archivos comprimidos: crates/mirror-setup/src/package.rs."""
    lector = io.BytesIO(datos)

    def numero():
        total = lugar = 0
        while True:
            byte = lector.read(1)[0]
            total |= (byte & 127) << lugar
            lugar += 7
            if byte < 128:
                return total

    def texto():
        return lector.read(numero()).decode()

    lector.seek(40)
    indice = int.from_bytes(lector.read(4), "little")
    texto()  # la versión
    archivos = [(texto(), numero(), numero()) for _ in range(numero())]
    lector.seek(44 + indice)
    for nombre, tamano, comprimido in archivos:
        contenido = zlib.decompress(lector.read(comprimido), -15)
        assert len(contenido) == tamano, nombre
        yield nombre, contenido


def todo():
    datos, entero = paquete.read_bytes(), instalador.read_bytes()
    if datos not in entero:
        sys.exit("No se da por bueno: el instalador no lleva el paquete que se acaba de hacer.")
    yield instalador.name, entero
    for nombre, contenido in del_paquete(datos):
        yield nombre, contenido
        if nombre.endswith(".apk"):
            with zipfile.ZipFile(io.BytesIO(contenido)) as app:
                for pieza in app.namelist():
                    yield f"{nombre}, {pieza}", app.read(pieza)
    for pagina in paginas:
        for archivo in pagina.rglob("*"):
            if archivo.is_file():
                yield archivo.as_posix(), archivo.read_bytes()


malo, servidores, mirados = [], {}, 0
licencias = paquete.with_name("licencias.txt").read_bytes()
sin_licencias = {"Licencias.txt": "el programa", "Slipcast.apk, assets/licencias.txt": "la app"}
RUTA = {"utf-8": rb"(?i)[a-z]:[\\/]+(users|dev)[\\/]", "utf-16-le": rb"(?i)[a-z]\0:\0([\\/]\0)+(u\0s\0e\0r\0s|d\0e\0v)\0[\\/]\0"}
for nombre, datos in todo():
    mirados += 1
    if datos.strip() and (nombre == "Licencias.txt" or datos == licencias):
        sin_licencias.pop(nombre, None)
    minusculas = datos.lower()
    # Como texto corriente y como los de Windows, con dos bytes por letra.
    for letras, ruta in RUTA.items():
        if clave and clave.encode(letras) in datos:
            malo.append(f"{nombre} lleva la clave vieja del punto de encuentro")
        ancho, fin = len("w".encode(letras)), "workers.dev".encode(letras)
        donde = minusculas.find(fin)
        while donde >= 0:
            inicio = donde
            while inicio and re.fullmatch(r"[a-z0-9.-]", minusculas[inicio - ancho:inicio].decode(letras, "replace")):
                inicio -= ancho
            servidor = minusculas[inicio:donde + len(fin)].decode(letras).strip(".")
            if servidor != "workers.dev":
                servidores.setdefault(servidor, set()).add(nombre)
            donde = minusculas.find(fin, donde + 1)
        halladas = [hallada.start() for hallada in re.finditer(ruta, datos)]
        if halladas:
            ejemplo = datos[halladas[0]:halladas[0] + 100 * ancho].decode(letras, "replace")
            ejemplo = re.match(r"[\w\\/:.~ -]*", ejemplo)[0]
            print(f"{nombre} lleva rutas de este equipo ({len(halladas)}), como {ejemplo}")
for servidor, donde in sorted(servidores.items()):
    print(f"  {servidor}: {', '.join(sorted(donde))}", file=sys.stderr)
    if servidor not in nuestros:
        malo.append(f"{', '.join(sorted(donde))} lleva otra dirección: {servidor}")
for servidor in sorted(nuestros):
    if "slipcast-host.exe" not in servidores.get(servidor, ()):
        (print if os.environ["ENSAYO"] else malo.append)(f"slipcast-host.exe no lleva {servidor}")
malo += [f"{lado} no lleva las licencias" for lado in sin_licencias.values()]
if malo:
    sys.exit("No se da por bueno:\n" + "\n".join(f"  - {cosa}" for cosa in dict.fromkeys(malo)))
if not clave:
    print(f"la clave vieja del punto de encuentro no se buscó, porque no está {nube}")
print(f"  {mirados} archivos mirados: ninguna otra dirección{', ni la clave vieja' if clave else ''}", file=sys.stderr)
FIN
)
while read -r ruta; do [ -z "$ruta" ] || avisos+=("$ruta"); done <<<"$rutas"

mkdir -p dist
cerrado 2>/dev/null || no_vale "dist/Slipcast-Instalador.exe está abierto; ciérralo y repite"
# La lista se quita antes y vuelve la última: si se corta a la mitad, nada de lo que haya en dist/ pasa por bueno.
trap 'echo "empaquetar.sh se detuvo en la línea $LINENO; lo de dist/ no sirve hasta que se repita." >&2' ERR
rm -f dist/version.txt
cp "$obra/Slipcast-Instalador.exe" "$paquete/Slipcast.apk" "$obra/slipcast.paquete" "$obra/publicar.exe" dist/
(
  cd dist
  [ -z "$ensayo" ] || echo "ENSAYO: solo para probar. No se reparte ni se publica."
  echo "Slipcast $version, $(date +%F)"
  sha256sum Slipcast-Instalador.exe Slipcast.apk slipcast.paquete publicar.exe
) > dist/version.txt
rm -rf "$obra"

paso "Listo en $(pwd)/dist"
cat dist/version.txt
ls -l dist | awk 'NR > 1 { printf "%6.1f MB  %s\n", $5 / 1e6, $NF }'
[ ${#avisos[@]} -eq 0 ] || { echo; echo "Atención:"; printf '  - %s\n' "${avisos[@]}"; }
