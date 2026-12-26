#!/usr/bin/env bash
# Publica lo que dejó hecho empaquetar.sh, para que los PC que ya tienen Slipcast ofrezcan la versión nueva.
#   bash scripts/publicar.sh preparar --novedad "Qué trae, en una frase." --news "What's new, in one sentence."
#        La deja firmada en este PC, sin subir nada. Pide la contraseña de la clave principal. Caben tres novedades, y
#        --news son las mismas en inglés, en el mismo orden.
#   bash scripts/publicar.sh subir       la pone en internet: desde ese momento la ofrecen todos los PC
#   bash scripts/publicar.sh comprobar   baja lo que hay en internet, como lo haría un PC
#   bash scripts/publicar.sh pagina      pone solo la página de la que un celular descarga la app. Las versiones, igual
# Las cuatro se pueden repetir, también tras un corte. Desde PowerShell, en lugar de «bash scripts/publicar.sh»:
#   & "C:\Program Files\Git\bin\bash.exe" C:/Users/Administrator/Desktop/Mirror/scripts/publicar.sh
#
# Antes de subirla se puede probar: «preparar» deja en cloud/descargas/dist/publico justo lo que verán los PC.
#   python -m http.server 8797 --bind 127.0.0.1 --directory cloud/descargas/dist/publico
# Si se perdió la clave principal, «preparar --repuesto» y lo demás igual. Es para siempre: el PC que vea un aviso
# firmado con la de repuesto no vuelve a aceptar la principal.
# El aviso caduca a los 180 días. Para renovarlo, «preparar» a secas y «subir» otra vez, con lo mismo que haya en dist/:
# conserva lo que decía.
set -Eeuo pipefail
cd "$(dirname "$0")/.."
source scripts/entorno.sh
# Git trae dos OpenSSL. El de /usr/bin es el que admite la contraseña por una tubería aparte.
PATH="/usr/bin:$PATH"
trap 'echo "publicar.sh se detuvo en la línea $LINENO. Se puede repetir." >&2' ERR
acaba() { echo >&2; printf '%s\n' "$@" >&2; exit 1; }
# En PowerShell, «bash» a secas puede ser el de Linux.
command -v cygpath >/dev/null ||
  acaba "Este no es el bash de Git. En PowerShell, en lugar de «bash», escribe:" '  & "C:\Program Files\Git\bin\bash.exe"'
taller=$(cygpath -m "$(mktemp -d)")
limpia() { [ ! -t 0 ] || stty echo; rm -rf "$taller"; }
trap limpia EXIT

base="${MIRROR_DESCARGAS:-https://slipcast-descargas.folkdone.workers.dev}"
claves="${MIRROR_CLAVES:-D:/dev/claves}"
# «dist» no entra en el historial ni en las copias de trabajo.
salida=cloud/descargas/dist
publico="$salida/publico"           # lo que verá un PC: estable/aviso y partes/<huella>
publicado="$salida/aviso.publicado" # el aviso que hay en internet
subida="$salida/subida"             # lo que sube Wrangler cada vez

para_powershell() { echo "  & \"$(cygpath -w /)bin\bash.exe\" \"$(cygpath -m "$PWD")/scripts/$1\"${2:+ $2}"; }

# Dos a la vez se pisarían los archivos.
for otro in /proc/[0-9]*; do
  [ "$otro" != "/proc/$$" ] && [ "$otro/cwd" -ef . ] && mapfile -d '' -t suya 2>/dev/null < "$otro/cmdline" || continue
  [[ "${suya[1]:-}" != *publicar.sh ]] || acaba "Ya está abierto en otra ventana. Termina en esa, o ciérrala y repite la orden."
done

# Lo que dejó hecho empaquetar.sh, entero y para repartir.
mira_dist() {
  [ -f dist/version.txt ] || acaba "Falta la versión que se va a publicar. Hazla con:" "$(para_powershell empaquetar.sh)"
  ! grep -q ENSAYO dist/version.txt ||
    acaba "Lo que hay en dist/ es de ensayo, y eso no se publica. Haz la versión de verdad:" "$(para_powershell empaquetar.sh)"
  [ "$(cd dist && LC_ALL=C sha256sum -c version.txt 2>/dev/null | grep -cE '^(slipcast\.paquete|publicar\.exe): OK$')" = 2 ] ||
    acaba "Lo que hay en dist/ no es lo que se empaquetó. Vuelve a hacerlo:" "$(para_powershell empaquetar.sh)"
}

# Lo que dice un aviso: el número de la clave que lo firmó, el suyo, su versión más nueva y las partes que nombra.
clave_de() { sed -nE '1s/^[^ ]+ ([0-9]+) .*/\1/p' "$1"; }
serie_de() { grep -aoPm1 '"series":\K[0-9]+' "$1" | head -1; }
version_de() { grep -aoPm1 '"version":"\K[0-9.]+' "$1" | head -1; }
partes_de() { grep -aoP '"sha256":"\K[0-9a-f]{64}(?="\})' "$1" | sort -u; }
lleva_lo_de_dist() { grep -qaF "$(sha256sum < dist/slipcast.paquete | cut -c1-64)" "$1"; }

# Deja en una carpeta un aviso ya firmado, solo si un PC lo aceptaría con las partes que hay en ella.
sella() { # el aviso y la carpeta
  local numero firma
  read -r _ numero firma < "$1"
  { echo mirror-aviso-1; tail -n +2 "$1"; } > "$taller/leido"
  basenc -d --base64url <<<"$firma==" > "$taller/leida"
  dist/publicar.exe sellar "$taller/leido" "$taller/leida" "$numero" "$2" >/dev/null 2>&1
}

# Tras un corte de luz, lo que no había llegado al disco vuelve lleno de ceros: se asegura antes de darle su nombre.
pone() { # de dónde y a dónde
  cp "$1" "$salida/a-medias"
  dd if=/dev/null of="$salida/a-medias" conv=notrunc,fsync status=none
  mv "$salida/a-medias" "$2"
}

# Una parte se llama como su huella: ponerla no cambia nada de lo que ya había, salvo que estuviera estropeada.
pone_partes() {
  local parte
  for parte in "$taller"/publico/partes/*; do
    cmp -s "$parte" "$publico/partes/${parte##*/}" || pone "$parte" "$publico/partes/${parte##*/}"
  done
}

# Quita las partes que no nombra ni lo publicado ni lo preparado.
poda() {
  local parte
  for parte in "$publico"/partes/*; do
    grep -qsaF "${parte##*/}" "$publicado" "$publico/estable/aviso" || rm "$parte"
  done
}

declare +x escrita=
firma() { # la clave y cómo se llama
  local intento
  echo "Escribe la contraseña de $2 y pulsa Enter. Mientras la escribes no se ve nada: es normal."
  for intento in 1 2 3; do
    printf '  Contraseña: '
    IFS= read -rs escrita || acaba "Se quedó a medias. No se cambió nada."
    echo
    ! openssl pkeyutl -sign -rawin -inkey "$1" -in "$taller/aviso" -out "$taller/firma" \
      -passin fd:3 3< <(printf '%s\n' "$escrita") 2>/dev/null || return 0
    [ "$intento" = 3 ] || echo "  No es esa. Mira que no estén puestas las mayúsculas y escríbela otra vez."
  done
  acaba "No se pudo abrir $2 con esa contraseña. No se cambió nada."
}

# Prepara el taller con lo último que se publicó. Manda lo que haya en internet: puede que la última subida se cortara
# antes de apuntarla aquí, o que se hiciera desde otra copia del proyecto. Y solo vale si lo firmó una de las claves: lo
# de aquí se vuelve a firmar, y quien controle el servidor no puede colar nada suyo.
ultimo=
trae_lo_publicado() {
  local codigo parte
  mkdir -p "$publico"/{partes,estable} "$taller"/publico/{partes,estable}
  ! serie_de "$publicado" >/dev/null 2>&1 || ultimo="$publicado"
  codigo=$(curl -s -o "$taller/visto" -w '%{http_code}' "$base/estable/aviso") || codigo=
  if [ "$codigo" = 200 ] && serie_de "$taller/visto" >/dev/null; then
    [ "$ultimo" ] && [ "$(serie_de "$taller/visto")" -le "$(serie_de "$ultimo")" ] || ultimo="$taller/visto"
  elif [ "$codigo" != 404 ]; then
    acaba "No se pudo mirar qué hay publicado. Comprueba que haya internet y repite la orden."
  fi
  [ "$ultimo" ] || return 0

  for parte in $(partes_de "$ultimo"); do
    if [ "$(sha256sum 2>/dev/null < "$publico/partes/$parte" | cut -c1-64)" = "$parte" ]; then
      cp "$publico/partes/$parte" "$taller/publico/partes/"
    else
      curl -fsS -o "$taller/publico/partes/$parte" "$base/partes/$parte" 2>/dev/null || true
    fi
  done
  if sella "$ultimo" "$taller/publico"; then
    pone_partes
    [ "$ultimo" = "$publicado" ] || pone "$ultimo" "$publicado"
  else
    rm -rf "$taller"/publico/partes/*
    echo "Lo último que se publicó ya caducó, o no se pudo comprobar: esta versión irá sola en el aviso."
  fi
}

# Las novedades y las condiciones que ya tenía este mismo paquete.
lo_que_decia() {
  python - "$taller/publico/estable/aviso" "$(sha256sum < dist/slipcast.paquete | cut -c1-64)" <<'FIN'
import json, sys
aviso = json.loads(open(sys.argv[1], "rb").read().split(b"\n", 1)[1])
for version in aviso["releases"]:
    if version["package"]["sha256"] == sys.argv[2]:
        for opcion, dice in ("--novedad", "news"), ("--news", "news_en"), ("--requiere", "requires"):
            for frase in version.get(dice, []):
                sys.stdout.buffer.write(f"{opcion}\0{frase}\0".encode())
FIN
}

preparar() {
  local numero=1 nombre="la clave principal" pem="$claves/versiones-1-principal.pem" version antes iguales
  if [ "${1:-}" = --repuesto ]; then
    numero=2 nombre="la clave de repuesto" pem="$claves/versiones-2-repuesto.pem"
    shift
  fi
  # Tampoco se ve la contraseña de quien la teclee antes de que se le pida.
  [ ! -t 0 ] || stty -echo
  mira_dist
  [ -f "$pem" ] || acaba "Falta $nombre: $(cygpath -w "$pem")" "Cópiala ahí desde tu memoria USB y repite la orden."
  # Todo se hace en el taller: si algo falla o se corta, aquí no cambia nada.
  trae_lo_publicado
  version=$(sed -nE 's/^[^ ]+ ([0-9.]+), .*/\1/p' dist/version.txt)
  if [ "$ultimo" ]; then
    [ "$(clave_de "$ultimo")" -le "$numero" ] ||
      acaba "Lo último se publicó con la clave de repuesto, y los PC ya no aceptan la principal." \
        "Repite la orden con «preparar --repuesto»."
    # El mismo paquete solo renueva la fecha. Otro con el mismo número no le llegaría a quien ya tiene el primero.
    antes=$(version_de "$ultimo")
    if [ "$version" != "$antes" ] || ! lleva_lo_de_dist "$ultimo"; then
      [ "$version" != "$antes" ] && printf '%s\n' "$antes" "$version" | sort -CV ||
        acaba "Ya está publicada la $antes, y esta es la $version. Sube el número en Cargo.toml y vuelve a hacerla:" \
          "$(para_powershell empaquetar.sh)"
    elif [ $# = 0 ]; then
      [ -f "$taller/publico/estable/aviso" ] ||
        acaba "Lo que decía la $version no se puede volver a usar. Repite la orden con sus --novedad y sus --requiere."
      lo_que_decia > "$taller/decia"
      mapfile -d '' -t iguales < "$taller/decia"
      set -- "${iguales[@]}"
    fi
  fi

  # Sin que Git Bash tome por una ruta algo de lo que digan las novedades.
  MSYS2_ARG_CONV_EXCL='*' dist/publicar.exe preparar dist/slipcast.paquete "$taller/publico" "$taller/aviso" "$@" >/dev/null ||
    exit 1
  echo "Se va a firmar la $version. Esto es lo que verán los PC:"
  [ $# = 0 ] && echo "  (sin novedades)" || printf '  %s: %s\n' "${@/#--/}"
  [[ " $* " != *" --novedad "* || " $* " == *" --news "* ]] ||
    echo "Sin --news, quien use Slipcast en inglés no verá qué trae."
  [ "$numero" = 1 ] || echo "Con la de repuesto es para siempre: los PC que la vean no vuelven a aceptar la principal."
  firma "$pem" "$nombre"
  dist/publicar.exe sellar "$taller/aviso" "$taller/firma" "$numero" "$taller/publico" >/dev/null || exit 1

  # El aviso, lo último.
  pone_partes
  pone "$taller/publico/estable/aviso" "$publico/estable/aviso"
  poda
  echo
  echo "Lista la $version, con su firma. Todavía no la ve nadie."
  echo "Para ponerla en internet:"
  para_powershell publicar.sh subir
}

# La página de descarga. Lo que comparte con la app sale de su sitio, para que no haya dos copias.
pone_pagina() { # la carpeta
  cp cloud/descargas/_headers cloud/descargas/pagina/* "$1/"
  cp desktop/src/estilo/tokens.css "$1/colores.css"
  cp desktop/src/estilo/mirror-redonda.woff2 "$1/letra.woff2"
  cp design/fuente/OFL.txt "$1/letra-licencia.txt"
  cp desktop/public/personajes/pareja.webp "$1/pareja.webp"
  cp desktop/src-tauri/icons/128x128.png "$1/icono.png"
}

pagina_a_la_vista() {
  curl -fsS -o "$taller/pagina" "$base/" 2>/dev/null && cmp -s "$taller/pagina" cloud/descargas/pagina/index.html
}

# Cada subida reemplaza todo lo que hay: con la página va también la versión publicada, que no cambia.
pagina() {
  local intento
  mira_dist
  # Lo que dejó una subida a medias puede estar ya en internet sin que desde aquí se vea: no se pisa con lo de antes.
  cmp -s "$publico/estable/aviso" "$publicado" || ! cmp -s "$publico/estable/aviso" "$subida/estable/aviso" ||
    acaba "La última subida no terminó. Termínala antes:" "$(para_powershell publicar.sh subir)"
  [ -d cloud/node_modules/wrangler ] || (cd cloud && npm ci --prefer-offline --no-audit --no-fund)
  trae_lo_publicado
  if [ "$ultimo" ]; then
    [ -f "$taller/publico/estable/aviso" ] ||
      acaba "No se subió nada: la versión publicada no se pudo comprobar, y se perdería. Publica antes una:" \
        "$(para_powershell publicar.sh preparar)"
    cp "$ultimo" "$taller/publico/estable/aviso"
  fi
  rm -rf "$subida"
  cp -r "$taller/publico" "$subida"
  pone_pagina "$subida"
  echo "Subiendo la página de descarga."
  despliega
  for intento in {1..40}; do
    ! pagina_a_la_vista || break
    [ "$intento" != 40 ] || acaba "Está subida, pero desde aquí todavía no se ve. Repite la orden en unos minutos."
    sleep 3
  done
  [ -z "$ultimo" ] || dist/publicar.exe comprobar "$base" || acaba "La página está, pero la versión publicada no. Repite la orden."
  rm -rf "$subida"
  echo
  echo "La página de descarga está en $base/"
}

a_la_vista() {
  curl -fsS -o "$taller/visto" "$base/estable/aviso" 2>/dev/null && cmp -s "$taller/visto" "$publico/estable/aviso"
}

despliega() {
  (cd cloud && WRANGLER_HIDE_BANNER=true npx --no-install wrangler deploy --config descargas/wrangler.jsonc) ||
    acaba "No se pudo subir: arriba dice por qué. Los PC siguen viendo lo de antes, y la orden se puede repetir."
}

subir() {
  local parte intento version otra_vez
  otra_vez=$(para_powershell publicar.sh preparar)
  mira_dist
  [ -f "$publico/estable/aviso" ] && ! cmp -s "$publico/estable/aviso" "$publicado" ||
    acaba "No hay nada nuevo que subir. Primero se prepara:" "$otra_vez"
  lleva_lo_de_dist "$publico/estable/aviso" || acaba "Lo que hay en dist/ no es lo que se preparó. Prepáralo:" "$otra_vez"
  version=$(version_de "$publico/estable/aviso")
  [ -d cloud/node_modules/wrangler ] || (cd cloud && npm ci --prefer-offline --no-audit --no-fund)

  if ! a_la_vista; then
    # Lo que se sube no aparece en todas partes en el mismo instante. Primero van las partes, con el aviso de antes, y
    # el nuevo solo cuando ya están: ningún PC ve un aviso cuyas partes falten.
    [ ! -s "$taller/visto" ] || [ "$(serie_de "$taller/visto")" -lt "$(serie_de "$publico/estable/aviso")" ] ||
      acaba "Después de preparar la $version se publicó otra. Prepárala otra vez:" "$otra_vez"
    rm -rf "$subida"
    mkdir -p "$subida/estable"
    cp -r "$publico/partes" "$subida/"
    pone_pagina "$subida"
    # Nada que un PC no aceptaría: ni con una parte estropeada aquí, ni preparado hace medio año.
    sella "$publico/estable/aviso" "$subida" ||
      acaba "No se subió nada: lo preparado se estropeó o ya caducó. Prepáralo otra vez:" "$otra_vez"
    echo "Subiendo las partes de la $version."
    rm "$subida/estable/aviso"
    [ ! -f "$publicado" ] || cp "$publicado" "$subida/estable/aviso"
    despliega
    for parte in "$publico"/partes/*; do
      curl -fsI --retry 10 --retry-delay 3 --retry-all-errors -o /dev/null "$base/partes/${parte##*/}" ||
        acaba "Las partes todavía no se ven en $base. Los PC siguen viendo lo de antes. Repite la orden en unos minutos."
    done
    echo "Subiendo el aviso."
    cp "$publico/estable/aviso" "$subida/estable/aviso"
    despliega
  fi
  for intento in {1..40}; do
    ! a_la_vista || break
    [ "$intento" != 40 ] || acaba "Está subida, pero desde aquí todavía no se ve. Repite la orden en unos minutos."
    sleep 3
  done
  comprobar || acaba "Está subida, pero no se pudo comprobar. Repite la orden."
  pone "$publico/estable/aviso" "$publicado"
  poda
  rm -rf "$subida"
  echo
  echo "Publicada la $version. Los PC con Slipcast la ofrecerán la próxima vez que pregunten, una vez al día."
}

comprobar() {
  mira_dist
  dist/publicar.exe comprobar "$base" || return 1
}

case "${1:-} $#" in
  preparar\ *) shift; preparar "$@" ;;
  'subir 1') subir ;;
  'comprobar 1') comprobar || exit 1 ;;
  'pagina 1') pagina ;;
  *) sed -n 2,17p "$0" >&2; exit 2 ;;
esac
