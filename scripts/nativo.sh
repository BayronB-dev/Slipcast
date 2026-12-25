#!/usr/bin/env bash
# Compila el núcleo del celular y lo deja donde Gradle lo recoge.
#   bash scripts/nativo.sh             optimizado (release)
#   bash scripts/nativo.sh depurar     rápido de compilar y sin optimizar lo propio
#   bash scripts/nativo.sh probar      carga el puente en una JVM del PC y lo ejercita
#   bash scripts/nativo.sh historias   la app entera, sobre Android simulado, contra un PC de prueba
#                                      (con MIRROR_HOST=ruta/slipcast-host.exe, también contra el servicio)
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/entorno.sh
modo="${1:-release}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-D:/dev/cargo-target/principal}"
herramientas=D:/dev/android-sdk/ndk/30.0.16248370/toolchains/llvm/prebuilt/windows-x86_64/bin

# Las demás copias compilan en la misma carpeta: lo recién hecho se aparta antes de soltar el turno.
compila_y_aparta() { # destino, archivos separados por espacios, y lo que se pasa a cargo build
  local destino="$1" archivos="$2"; shift 2
  mkdir -p "$destino"
  bash scripts/turno.sh cargo bash -c 'destino="$1"; archivos="$2"; shift 2
    cargo build -p mirror-android --lib "$@" || exit
    for archivo in $archivos; do cp "$CARGO_TARGET_DIR/$archivo" "$destino/" || exit; done' _ "$destino" "$archivos" "$@"
}

if [ "$modo" = probar ] || [ "$modo" = historias ]; then
  puente="$(pwd -W)/android/build/puente"
  compila_y_aparta "$puente" "debug/mirror.dll debug/examples/pc.exe" --examples
  # Gradle no siempre pasa a las pruebas el entorno de quien lo llama. Va en esta copia y no en la
  # carpeta compartida: otra que esperase turno a la vez lo cambiaría, y las pruebas se saltarían en verde.
  ajustes="$(pwd -W)/android/build/puente.init.gradle"
  mkdir -p android/build
  if [ "$modo" = probar ]; then
    # Con Xcheck, la JVM vigila que cada llamada JNI respete las reglas.
    propio="environment 'MIRROR_PUENTE', '1'; jvmArgs '-Xcheck:jni'"
    cuales=(--tests '*.Core*Test' --tests '*.ContractTest')
  else
    propio="environment 'MIRROR_PC', '$puente/pc.exe'; environment 'MIRROR_HOST', '${MIRROR_HOST:-}'"
    cuales=("-Pcapturas=$CARGO_TARGET_DIR/capturas" --tests '*HistoriasCompletas*')
  fi
  cat > "$ajustes" <<FIN
allprojects {
    tasks.withType(Test).configureEach {
        timeout = java.time.Duration.ofMinutes(12)
        jvmArgs '-Djava.library.path=$puente'
        $propio
        testLogging { events 'passed', 'failed', 'skipped' }
    }
}
FIN
  exec bash scripts/turno.sh gradle gradle -p android -I "$ajustes" :app:testDebugUnitTest "${cuales[@]}" --rerun --console=plain
fi

case "$modo" in
  release) perfil=(--release); carpeta=release ;;
  depurar) perfil=(); carpeta=debug ;;
  *) sed -n 2,7p "$0"; exit 2 ;;
esac
compila_y_aparta android/build/nativo "aarch64-linux-android/$carpeta/libmirror.so" --target aarch64-linux-android "${perfil[@]}"
origen=android/build/nativo/libmirror.so

# Un nombre mal escrito solo se vería en el celular, al llamarlo.
declaradas=$(grep -oP 'external fun \K\w+' android/app/src/main/java/dev/mirror/app/core/NativeCore.kt | sort)
exportadas=$("$herramientas/llvm-nm" -D --defined-only "$origen" | grep -oP 'Java_dev_mirror_app_core_NativeCore_\K[A-Za-z0-9]+(?=__)' | sort)
if [ "$declaradas" != "$exportadas" ]; then
  echo "NativeCore.kt y la biblioteca no declaran las mismas funciones:" >&2
  diff <(echo "$declaradas") <(echo "$exportadas") >&2 || true
  exit 1
fi

# Android 15 y posteriores pueden usar páginas de 16 KB: cada segmento debe estar alineado.
if "$herramientas/llvm-readelf" -lW "$origen" | awk '$1 == "LOAD" && strtonum($NF) < 16384 { mal = 1 } END { exit !mal }'; then
  echo "la biblioteca no está alineada a 16 KB" >&2
  exit 1
fi

destino=android/app/src/main/jniLibs/arm64-v8a/libmirror.so
mkdir -p "$(dirname "$destino")"
"$herramientas/llvm-strip" --strip-all -o "$destino" "$origen"
echo "$destino: $(( $(stat -c %s "$destino") / 1024 )) KB, $(echo "$exportadas" | wc -l) funciones"
