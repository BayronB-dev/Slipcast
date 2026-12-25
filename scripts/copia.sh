#!/usr/bin/env bash
# Copias de trabajo para construir varias partes a la vez sin estorbarse.
#   bash scripts/copia.sh nueva    <id>             crea D:/dev/copias/<id> con el estado actual
#   bash scripts/copia.sh publicar <id> <ruta>...   de la copia al proyecto (rutas relativas)
#   bash scripts/copia.sh traer    <id> <ruta>...   del proyecto a la copia
# publicar y traer reflejan cada carpeta entera: lo que falta en el origen se borra en el destino.
set -eo pipefail
export LC_ALL=C
proyecto=C:/Users/Administrator/Desktop/Mirror
accion="$1"; id="$2"; shift 2 || { sed -n 2,6p "$0"; exit 2; }
case "$id" in ''|*[!a-z0-9-]*) echo "id no válido" >&2; exit 2 ;; esac
copia="D:/dev/copias/$id"
aparte=(target node_modules build .gradle .kotlin .wrangler dist salida .git)

# Qué lleva cada archivo de una carpeta, sin lo que se aparta.
huellas() (
  cd "$1" && find . -type d \( -false $(printf -- '-o -name %s ' "${aparte[@]}") \) -prune -o -type f -print0 |
    xargs -0r sha1sum -b | sort
)

# Se copia solo lo que es distinto, y se queda con la hora de ahora. Cargo no mira otra cosa: con la hora que tuviera en
# el origen, daba por compilado lo que se acababa de traer y las pruebas corrían con lo de antes.
reflejar() { # origen destino
  local aqui alli
  if [ -d "$1" ]; then
    mkdir -p "$2"
    aqui=$(huellas "$1")
    alli=$(huellas "$2")
    # El nombre va detrás de las cuarenta cifras, un espacio y un asterisco.
    comm -23 <(printf %s "$aqui") <(printf %s "$alli") | cut -c43- | (cd "$1" && xargs -rd '\n' cp --parents -t "$2")
    comm -13 <(printf %s "$aqui" | cut -c43- | sort) <(printf %s "$alli" | cut -c43- | sort) | while read -r sobra; do
      rm "$2/$sobra"
      (cd "$2" && rmdir -p --ignore-fail-on-non-empty "$(dirname "$sobra")" 2>/dev/null) || true
    done
  elif [ -f "$1" ]; then
    mkdir -p "$(dirname "$2")"
    cmp -s "$1" "$2" || cp "$1" "$2"
  else
    echo "no existe: $1" >&2; return 1
  fi
}

# Todas las copias compilan en la misma carpeta, y cargo distingue los paquetes propios por su nombre y su
# versión: con la misma, una puede enlazar lo que compiló otra. Cada copia lleva la suya, que nunca se publica.
version_de() { sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$1/Cargo.toml"; }
poner_version() { # carpeta versión
  sed -i '/^\[workspace.package\]/,/^\[/s/^version = ".*"/version = "'"$2"'"/' "$1/Cargo.toml"
  sed -i '/^name = "mirror-/{n;s/^version = ".*"/version = "'"$2"'"/}' "$1/Cargo.lock"
}
version=$(version_de "$proyecto")
propia="${version%.*}.$(($(printf %s "$id" | cksum | cut -d' ' -f1) % 800 + 100))"

case "$accion" in
  nueva) reflejar "$proyecto" "$copia"; poner_version "$copia" "$propia"; echo "$copia" ;;
  publicar|traer)
    [ $# -gt 0 ] || { echo "faltan las rutas" >&2; exit 2; }
    for ruta in "$@"; do
      case "$ruta" in /*|*:*|*..*|.|'') echo "ruta no válida: $ruta" >&2; exit 2 ;; esac
      ruta="${ruta%/}"
      if [ "$accion" = publicar ]; then reflejar "$copia/$ruta" "$proyecto/$ruta"
      else reflejar "$proyecto/$ruta" "$copia/$ruta"; fi
      case "$ruta" in Cargo.toml|Cargo.lock)
        if [ "$accion" = publicar ]; then poner_version "$proyecto" "$version"; else poner_version "$copia" "$propia"; fi ;;
      esac
      echo "$accion $ruta"
    done ;;
  *) sed -n 2,6p "$0"; exit 2 ;;
esac
