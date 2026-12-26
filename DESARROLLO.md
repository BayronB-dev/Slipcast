# Para desarrollar Slipcast

| Carpeta | Contenido |
|---|---|
| `crates/mirror-core` | Unión, conexión, cifrado y sesiones. Lo usan los dos lados. |
| `crates/mirror-proto` | Mensajes entre equipos y entre procesos |
| `crates/mirror-host` | Servicio de Windows y agente: captura, sonido, ratón y teclado |
| `crates/mirror-sound` | Comprimir el sonido y tocarlo sin cortes. Lo usan los dos lados. |
| `crates/mirror-android` | Biblioteca nativa de la app Android |
| `crates/mirror-cable` | Preparar el celular por USB |
| `crates/mirror-sim` | Celular simulado para las pruebas |
| `android` | App Android (Kotlin y Compose) |
| `desktop` | Ventana del PC (Tauri y Svelte) e instalador |
| `crates/mirror-setup` | Instalar, actualizar, volver atrás y quitar Slipcast en Windows |
| `cloud` | Punto de encuentro para conectarse fuera de casa (Cloudflare Workers) |
| `cloud/descargas` | Espacio público con las versiones, ya firmadas, y la página de la que un celular descarga la app |

```bash
bash scripts/turno.sh cargo cargo test -p mirror-core -j 4
bash scripts/turno.sh gradle gradle -p android :app:testDebugUnitTest
bash scripts/empaquetar.sh
```

- `scripts/empaquetar.sh` deja en `dist/` el instalador y el APK, y lo que usa `publicar.sh`: `slipcast.paquete` y `publicar.exe`. Con `--ensayo` no exige las claves de las versiones.
- `scripts/claves.sh` crea, una sola vez, las dos claves que firman las versiones. `scripts/publicar.sh` firma una versión y la pone en internet. Con `pagina` pone solo la página de descarga, que es adonde lleva el código QR del PC.
- Lo que lee la persona va en español y en inglés, uno junto al otro donde se usa: `say!` o `Language::pick` en Rust y `say` en las ventanas. Los registros, solo en español. Al publicar, `--novedad` y `--news` son las mismas frases en cada idioma. Lo que Windows enseña a todas las cuentas (el servicio y los accesos directos) está en `crates/mirror-setup/src/shown.rs`: si cambia una frase, lleva otro número.
- `node desktop/herramientas/probar-pagina.mjs` prueba la página de descarga en los dos idiomas, con JavaScript y sin él. Con una carpeta detrás, deja en ella las capturas.
- Con `LENTO=4`, `probar-ventana.mjs` y `probar-visor.mjs` van como en un PC cuatro veces más lento: así se ve si una comprobación depende de la prisa. Con `PUERTO`, dos copias del proyecto se prueban a la vez.
- `desktop/instalador/examples/foco.rs` comprueba, con alguien delante, que el instalador no se queda detrás de otras ventanas tras el permiso de administrador. No instala nada.
- `scripts/prueba.sh` deja `Prueba de Slipcast.exe`, para comprobar el video en otros PC sin instalar nada.
- `scripts/turno.sh` ejecuta lo pesado con un tope de memoria y, con alguien usando el PC, de uno en uno.
- Por dentro, los paquetes de Rust y las clases de Kotlin se siguen llamando `mirror`, el primer nombre de la app. Lo que ven la persona, Windows y Android es siempre Slipcast.
- Las claves viven fuera del proyecto, en la carpeta que diga `MIRROR_CLAVES`: la firma del APK y las dos de las versiones. Sin ellas, lo nuevo no puede actualizar a lo instalado.
- Hacen falta Rust, Node, Python, el JDK 21, Gradle, el SDK y el NDK de Android y CMake. Los guiones son para Git Bash y llevan las rutas de un equipo concreto: ajusta las tuyas en `scripts/entorno.sh` y las que empiezan por `D:/dev` en los demás. En PowerShell, en lugar de `bash` escribe `& "C:\Program Files\Git\bin\bash.exe"`.
- `scripts/empaquetar.sh` y `cloud/wrangler.jsonc` señalan el servidor de Slipcast. Para una copia propia, publica el tuyo con `cloud` y cambia ahí las direcciones y el `id` del almacén.
