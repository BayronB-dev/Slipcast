# El núcleo nativo llama a estos métodos por su nombre.
-keep class dev.mirror.app.core.NativeCore { *; }
-keep interface dev.mirror.app.core.NativeCore$Listener { *; }
-keep class * implements dev.mirror.app.core.NativeCore$Listener { *; }
