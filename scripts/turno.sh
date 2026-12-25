#!/usr/bin/env bash
# Toda compilación pesada pasa por aquí: el equipo comparte 16 GB y su disco con otras aplicaciones.
# Uso:  bash scripts/turno.sh cargo  cargo test -p mirror-core -j 4
#       bash scripts/turno.sh gradle gradle -p android :app:assembleDebug
#       bash scripts/turno.sh medir  cargo test -p mirror-host --test measure   (sin bajar la prioridad)
# Una sola a la vez (cinco si nadie está usando el PC), con poca prioridad y con tope de memoria: lo impone freno.py. Espera su turno y
# devuelve el resultado de la orden; 75 si no había sitio, si hubo que detenerla o si falló porque a una herramienta
# no le alcanzó el tope de memoria. Una prueba que pase de diez minutos (treinta con «medir») se detiene y cuenta
# como fallida, igual que la que agota la memoria por su cuenta.
tipo="$1"; shift
aqui="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec {freno}< <(PYTHONIOENCODING=utf-8 python "$aqui/freno.py" "$(cat /proc/$$/winpid)" "$tipo")
read -r listo trabajos <&"$freno" || true
[ "$listo" = listo ] || exit 75
export CARGO_BUILD_JOBS="$trabajos"
orden=("$@")
for i in "${!orden[@]}"; do
  siguiente="${orden[i + 1]}"
  if [ "${orden[i]}" = -j ] && [[ "$siguiente" =~ ^[0-9]+$ ]] && [ "$siguiente" -gt "$trabajos" ]; then
    orden[i + 1]="$trabajos"
  fi
done
"${orden[@]}"
resultado=$?
while read -t 0.2 -r aviso <&"$freno"; do
  [ "$aviso" = cortado ] && exit 75
  [ "$aviso" = tope ] && [ "$resultado" != 0 ] && exit 75
done
exit $resultado
