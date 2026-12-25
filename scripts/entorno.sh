# Uso en Git Bash:  source scripts/entorno.sh
export JAVA_HOME='D:\dev\jdk-21'
export ANDROID_HOME='D:\dev\android-sdk' ANDROID_SDK_ROOT='D:\dev\android-sdk'
export ANDROID_USER_HOME='D:\dev\android-user'
export GRADLE_USER_HOME='D:\dev\gradle-home'
export npm_config_cache='D:\dev\npm-cache'
# Java no puede abrir su canal interno en la carpeta temporal de este equipo:
# sin esto Gradle falla con "Unable to establish loopback connection".
export JAVA_TOOL_OPTIONS='-Djdk.net.unixdomain.tmpdir=D:\dev\tmp'
export PATH="/d/dev/jdk-21/bin:/d/dev/gradle-9.8.1/bin:/d/dev/android-sdk/platform-tools:$PATH"
