#!/usr/bin/env bash
# Crea las dos claves que firman las versiones nuevas, la principal y la de repuesto. Lo hace su dueño, una sola vez, y
# se abre desde PowerShell con una orden:
#   & "C:\Program Files\Git\bin\bash.exe" C:/Users/Administrator/Desktop/Mirror/scripts/claves.sh
# Si se cierra a la mitad, la misma orden termina lo que falte. Nunca cambia una clave que ya exista: si están las dos,
# solo las prueba.
#
# Quedan cifradas en D:/dev/claves (con MIRROR_CLAVES, en otra carpeta, para probar) y las públicas se escriben en
# crates/mirror-setup/src/keys.rs. También junto a las claves, en versiones-publicas.txt: con eso sabe empaquetar.sh que
# el programa lleva estas y no otras. La contraseña y la clave sin cifrar solo pasan por tuberías: ni argumentos, ni
# archivos, ni variables que herede otro programa.
set -euo pipefail
cd "$(dirname "$0")/.."
# Git trae dos OpenSSL. El de /usr/bin es el que admite la contraseña por una tubería aparte.
PATH="/usr/bin:$PATH"

carpeta="${MIRROR_CLAVES:-D:/dev/claves}"
keys=crates/mirror-setup/src/keys.rs
nombres=("" "la clave principal" "la clave de repuesto")
archivos=("" "$carpeta/versiones-1-principal.pem" "$carpeta/versiones-2-repuesto.pem")

acaba() { echo; printf '%s\n' "$@"; exit 1; }
# El bash de Linux tomaría D:/dev/claves por una carpeta más dentro del proyecto.
command -v cygpath >/dev/null || acaba "Este no es el bash de Git. Ábrelo desde PowerShell con:" \
  '  & "C:\Program Files\Git\bin\bash.exe" C:/Users/Administrator/Desktop/Mirror/scripts/claves.sh'
ventana() { cygpath -w "$1"; }
sin_sitio() { acaba "No se pudo guardar en $(ventana "$1"). Mira si queda sitio en el disco y repite la orden."; }

# Tras un corte de luz, lo que no había llegado al disco vuelve lleno de ceros: se asegura antes de darle su nombre. Y
# también después, porque la clave y el programa están en discos distintos, y una pública sin su secreta no sirve.
al_disco() { dd if=/dev/null of="$1" conv=notrunc,fsync status=none 2>/dev/null; }

publica_de() { sed -nE "s/.*Key::new\($1, \"([0-9a-f]*)\"\).*/\1/p" "$keys"; }

anota() { # número y pública
  local publicas=("" "$(publica_de 1)" "$(publica_de 2)")
  publicas[$1]="$2"
  # Cada una en su línea, como las deja rustfmt.
  sed -zE "s/(KEYS: \[Key; 2\] = )\[[^]]*\]/\1[\n    Key::new(1, \"${publicas[1]}\"),\n    Key::new(2, \"${publicas[2]}\"),\n]/" \
    "$keys" > "$keys.a-medias" && al_disco "$keys.a-medias" && mv "$keys.a-medias" "$keys" && al_disco "$keys"
}

declare +x escrita= primera=
pide() {
  printf '  %s: ' "$1"
  IFS= read -rs escrita || acaba "Se quedó a medias. Repite la orden cuando quieras."
  echo
}
# OpenSSL con lo que se acaba de escribir.
abre() { openssl "$@" -passin fd:3 3< <(printf '%s\n' "$escrita") 2>/dev/null; }

crea() { # número
  local nueva="${archivos[$1]}.a-medias"
  while true; do
    pide "Elige su contraseña"
    if [ ${#escrita} -lt 12 ]; then
      echo "  Es muy corta. Usa al menos 12 letras, números o espacios."
      continue
    fi
    # Según la consola, una eñe se escribe de una manera o de otra, y la clave no se podría volver a abrir.
    if [[ "$escrita" == *[!\ -~]* ]]; then
      echo "  Usa solo letras sin tildes ni eñes, números, signos y espacios."
      continue
    fi
    primera="$escrita"
    pide "Escríbela otra vez"
    [ "$escrita" != "$primera" ] || break
    echo "  No son iguales. Empieza otra vez."
  done
  { openssl genpkey -algorithm ED25519 |
    openssl pkcs8 -topk8 -scrypt -out "$nueva" -passout fd:3 3< <(printf '%s\n' "$escrita"); } 2>/dev/null || true
  abre pkey -in "$nueva" -noout || sin_sitio "$carpeta"
  echo "  Creada."
}

prueba() { # número
  local archivo="${archivos[$1]}" nueva= publica= intento
  [ -f "$archivo" ] || { nueva=1; archivo+=.a-medias; }
  for intento in 1 2 3; do
    pide "Contraseña de ${nombres[$1]}"
    publica=$(abre pkey -in "$archivo" -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n') && break
    publica=
    [ "$intento" = 3 ] || echo "  No es esa. Mira que no estén puestas las mayúsculas y escríbela otra vez."
  done
  if [ -z "$publica" ] && [ "$nueva" ]; then
    acaba "No es la que elegiste antes. Esa clave se descarta, porque todavía no la usa nadie." \
      "Repite la orden y elige otra contraseña."
  elif [ -z "$publica" ]; then
    acaba "No se pudo abrir ${nombres[$1]} con esa contraseña. No se cambió nada." \
      "Repite la orden cuando la encuentres."
  fi

  if [ "$nueva" ]; then
    al_disco "$archivo" || sin_sitio "$carpeta"
    mv -n "$archivo" "${archivos[$1]}" || true
    [ ! -e "$archivo" ] || acaba "Ya había otra en $(ventana "${archivos[$1]}"). No se cambió nada."
    al_disco "${archivos[$1]}" || sin_sitio "$carpeta"
  fi
  # Se prueba con su nombre definitivo, y antes de que la pública entre en el programa: la que entra es la de este archivo.
  printf "$(sed 's/../\\x&/g' <<<"302a300506032b6570032100$publica")" > "$taller/publica"
  abre pkeyutl -sign -rawin -inkey "${archivos[$1]}" -in "$taller/texto" -out "$taller/firma" &&
    openssl pkeyutl -verify -pubin -keyform DER -inkey "$taller/publica" -rawin -in "$taller/texto" -sigfile "$taller/firma" \
      >/dev/null 2>&1 || acaba "${nombres[$1]^} no firma bien. Cuéntaselo a quien programa Slipcast antes de usarla."
  [ "$publica" != "$(publica_de $((3 - $1)))" ] ||
    acaba "Los dos archivos llevan la misma clave: si se pierde, no queda otra. No se cambió nada." \
      "Pon en $(ventana "$carpeta") los que guardaste en tu memoria USB y repite la orden."
  [ "$(publica_de "$1")" ] || anota "$1" "$publica" || sin_sitio "$keys"
  [ "$(publica_de "$1")" = "$publica" ] ||
    acaba "${nombres[$1]^} no es la que lleva el programa. No se cambió nada." \
      "Pon en $(ventana "$carpeta") la que guardaste en tu memoria USB y repite la orden."
  echo "  Funciona."
}

# Dos a la vez se pisarían los archivos, y podría guardarse una clave que no es la que se probó.
for otro in /proc/[0-9]*; do
  [ "$otro" != "/proc/$$" ] && [ "$otro/cwd" -ef . ] && mapfile -d '' -t suya 2>/dev/null < "$otro/cmdline" || continue
  [[ "${suya[1]:-}" != *claves.sh ]] ||
    acaba "Ya está abierto en otra ventana. Termina en esa, o ciérrala y repite la orden."
done

for n in 1 2; do
  grep -qE "Key::new\($n, \"([0-9a-f]{64})?\"\)" "$keys" || acaba "No se entiende $(ventana "$keys"). No se cambió nada."
  if [ ! -f "${archivos[$n]}" ] && [ "$(publica_de "$n")" ]; then
    acaba "Falta ${nombres[$n]}, que ya se había creado: $(ventana "${archivos[$n]}")" \
      "Cópiala ahí desde tu memoria USB y repite la orden. No se creó otra."
  fi
  [ ! -f "${archivos[$n]}" ] || grep -q 'BEGIN ENCRYPTED PRIVATE KEY' "${archivos[$n]}" ||
    acaba "${nombres[$n]^} no está cifrada, y con ese archivo cualquiera podría firmar: $(ventana "${archivos[$n]}")" \
      "Cuéntaselo a quien programa Slipcast antes de seguir. No se cambió nada."
done
mkdir -p "$carpeta" || acaba "No se puede escribir en $carpeta."
taller=$(mktemp -d 2>/dev/null) && echo "Prueba de las claves de Slipcast" > "$taller/texto" || sin_sitio "${TMPDIR:-/tmp}"
limpia() {
  [ ! -t 0 ] || stty echo
  rm -rf "$taller"
  rm -f "${archivos[1]}.a-medias" "${archivos[2]}.a-medias" "$keys.a-medias"
}
trap limpia EXIT
# Tampoco se ve lo que se teclee antes de que se pida, mientras se crea la anterior.
[ ! -t 0 ] || stty -echo

faltan=()
for n in 1 2; do [ -f "${archivos[$n]}" ] || faltan+=("$n"); done
if [ ${#faltan[@]} = 0 ]; then
  echo "Las dos claves ya existen. Escribe sus contraseñas para probarlas. Mientras escribes no se ve nada: es normal."
else
  echo "Vas a crear las claves con las que se firman las versiones nuevas de Slipcast. Se hace una sola vez."
  echo
  echo "Cada una lleva su contraseña, de 12 letras o más. Sirve una frase que recuerdes, sin tildes ni eñes."
  echo "Mientras la escribes no se ve nada: es normal. Al terminar, pulsa Enter."
  for n in "${faltan[@]}"; do
    echo
    echo "${nombres[$n]^}"
    [ "$n" = 1 ] || echo "  Mejor con otra contraseña: si olvidas una, te queda la otra."
    crea "$n"
  done
  echo
  echo "Ahora se prueban. Escribe cada contraseña una vez más."
fi
for n in 1 2; do prueba "$n"; done

grep -o 'Key::new([12], "[0-9a-f]*")' "$keys" > "$carpeta/versiones-publicas.txt" || sin_sitio "$carpeta"

cat <<FIN

Listo: las dos claves funcionan.

Copia esta carpeta entera a una memoria USB y guárdala lejos de este PC:
  $(ventana "$carpeta")
Apunta las dos contraseñas en un papel y guárdalo en otro sitio. Nadie las puede recuperar.

Si pierdes una clave, u olvidas su contraseña, se sigue con la otra.
Si pierdes las dos, los PC con Slipcast no recibirán más versiones nuevas: habría que instalarlas a mano en cada uno.
FIN
