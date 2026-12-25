# Uso en PowerShell:  . .\scripts\entorno.ps1
$env:JAVA_HOME = 'D:\dev\jdk-21'
$env:ANDROID_HOME = 'D:\dev\android-sdk'; $env:ANDROID_SDK_ROOT = 'D:\dev\android-sdk'
$env:ANDROID_USER_HOME = 'D:\dev\android-user'
$env:GRADLE_USER_HOME = 'D:\dev\gradle-home'
$env:npm_config_cache = 'D:\dev\npm-cache'
# Java no puede abrir su canal interno en la carpeta temporal de este equipo:
# sin esto Gradle falla con "Unable to establish loopback connection".
$env:JAVA_TOOL_OPTIONS = '-Djdk.net.unixdomain.tmpdir=D:\dev\tmp'
$env:PATH = "D:\dev\jdk-21\bin;D:\dev\gradle-9.8.1\bin;D:\dev\android-sdk\platform-tools;$env:PATH"
