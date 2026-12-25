#!/usr/bin/env bash
# Compila «Prueba de Slipcast.exe», el programa para voluntarios, y lo deja en D:/dev/entregas/prueba/.
#   bash scripts/prueba.sh
#   MIRROR_TAREAS=1 bash scripts/prueba.sh   de una en una, con poca memoria libre
# Lo recibe cualquiera: no puede llevar dentro la dirección del punto de encuentro, ni rutas de este equipo.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/entorno.sh
trap 'echo "prueba.sh se detuvo en la línea $LINENO; no se entregó nada." >&2' ERR

entrega=D:/dev/entregas/prueba
destino=$(cargo metadata --no-deps --format-version 1 | sed 's/.*"target_directory":"\([^"]*\)".*/\1/; s/\\\\/\//g')
hecho="$destino/release/slipcast-prueba.exe"

# Igual que en empaquetar.sh: con el entorno de Visual C++ dentro, porque a un Windows recién instalado le falta.
estatico=()
for lib in vcruntime msvcrt libucrt; do estatico+=(-C "link-arg=/NODEFAULTLIB:$lib.lib"); done
for lib in libcmt libvcruntime ucrt; do estatico+=(-C "link-arg=/DEFAULTLIB:$lib.lib"); done
# Cada biblioteca lleva las rutas de quien la compila, para decir dónde falla algo. Son las mismas opciones de
# empaquetar.sh, también las de C: con otras, cargo volvería a hacerlas todas al pasar de un guion al otro.
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$(cygpath -w ~/.cargo)=cargo"
larga=$(cygpath -m ~/.cargo) corta=$(cygpath -ms ~/.cargo)
export CFLAGS_x86_64_pc_windows_msvc="-d1trimfile:$larga -d1trimfile:$corta"
estatico+=(-C "link-arg=/PDBALTPATH:%_PDB%")

# Las copias de trabajo compilan en la misma carpeta y cargo solo mira la hora de los archivos: sin tocarlos
# podría entregar lo que compiló otra. Sin sitio en la memoria (75), espera y repite.
touch crates/mirror-host/src/lib.rs crates/mirror-host/src/bin/prueba.rs
until MSYS2_ARG_CONV_EXCL='link-arg=' env -u MIRROR_NUBE bash scripts/turno.sh cargo \
  cargo rustc --release -j "${MIRROR_TAREAS:-2}" -p mirror-host --bin slipcast-prueba -- "${estatico[@]}"; do
  [ $? = 75 ] || exit 1
  sleep 60
done

# Si lo que se busca está en el programa, como texto normal o como los de Windows, con un cero tras cada letra.
lleva() { LC_ALL=C grep -qaiP "$(sed 's/\(\\.\|.\)/\1\\x00?/g' <<<"$1")" "$hecho"; }
if lleva 'workers\.dev'; then
  echo "el programa lleva dentro una dirección de workers.dev" >&2
  exit 1
fi
if lleva ':\\users\\' || lleva ':\\dev\\'; then
  echo "el programa lleva dentro rutas de este equipo" >&2
  exit 1
fi
lector="$ANDROID_HOME/ndk/30.0.16248370/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-readobj.exe"
bibliotecas=$("$lector" --coff-imports "$(cygpath -m "$hecho")")
if grep -qiE 'Name: (vcruntime|msvcp)' <<<"$bibliotecas"; then
  echo "el programa necesita el Visual C++ Redistributable, que otro PC puede no tener" >&2
  exit 1
fi
# Un Windows «N» no la trae: solo se puede cargar al usarla.
if ! awk '/^DelayImport/ { tarde = 1 } /^Import/ { tarde = 0 } /Name: mfplat/ { visto = 1; if (!tarde) mal = 1 } END { exit mal || !visto }' <<<"$bibliotecas"; then
  echo "el programa no arrancaría sin mfplat.dll" >&2
  exit 1
fi

mkdir -p "$entrega"
cp "$hecho" "$entrega/Prueba de Slipcast.exe"
ls -l "$entrega" | awk 'NR > 1 { printf "%6.1f MB  ", $5 / 1e6; for (i = 9; i <= NF; i++) printf "%s ", $i; print "" }'
