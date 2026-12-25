# Slipcast

Ve y maneja tu PC con Windows desde tu celular Android, y tu celular desde el PC. Funciona en la misma red Wi-Fi y también fuera de casa. La imagen, el sonido y todo lo que escribes viajan cifrados de un equipo al otro.

Hace falta un PC de 64 bits con Windows 11, o Windows 10 de 2020 o posterior, y un celular con Android 11 o posterior, también de 64 bits. No hay versión para iPhone, Mac ni Linux.

## Instalar

Descarga las dos piezas de la [última versión](https://github.com/BayronB-dev/Slipcast/releases/latest). Para empezar basta con la del PC: lleva dentro la del celular.

| Equipo | Archivo | Qué hacer |
|---|---|---|
| PC | `Slipcast-Instalador.exe` | Ábrelo, pulsa **Instalar** y acepta el permiso de Windows. |
| Celular | `Slipcast.apk` | Lo instala el PC por el cable, en el paso siguiente. |

Slipcast todavía no lleva una firma digital de pago, así que Windows dirá «editor desconocido». Si antes sale «Windows protegió su PC», pulsa **Más información** y **Ejecutar de todas formas**, solo si lo descargaste de aquí. Un antivirus o un PC de empresa pueden bloquearlo.

En el PC, Slipcast deja un icono en el escritorio, arranca con Windows y queda junto al reloj. Funciona incluso antes de iniciar sesión y muestra también los avisos de administrador.

Cuando hay una versión nueva, el PC lo dice en su inicio y junto al reloj: pulsa **Actualizar**. Hasta entonces no descarga nada, y no la pone mientras alguien use Slipcast. Si la nueva falla, vuelve sola la anterior. Después, el celular la ofrece al abrir Slipcast: toca **Actualizar**. La primera vez, Android puede pedir un permiso. Los equipos siguen unidos.

Para quitarlo del PC, usa Configuración, Aplicaciones, Slipcast.

## Unir los dos equipos

Se hace una sola vez, con los dos en la misma red. En el PC abre Slipcast; tras instalarlo por primera vez, se abre solo. Si aún no tiene ningún equipo, ofrece **Preparar por cable** y, debajo, **Ya tiene Slipcast**, que enseña el código. Para unir otro más, elige **Añadir dispositivo**. Usa la forma que prefieras:

| Forma | Qué hacer |
|---|---|
| **Con el código** | En el celular, toca **Escanear el código** y apunta al que muestra el PC. |
| **Sin código** | Toca tu PC cuando aparezca en el celular y escribe en el PC las seis cifras que te enseña. |
| **Con el cable USB** | Es la única que deja listos todos los permisos y, si hace falta, instala la app. Mira abajo. |

Al final, Windows pregunta si ese celular puede unirse: pulsa **Sí** solo si lo acabas de pedir tú y el celular dice que falta aceptar. Nadie puede unirse desde fuera de tu red, tampoco con una foto del código.

Si el PC tiene varias cuentas de Windows, solo se puede unir un celular desde una de administrador, porque ese celular maneja también los avisos de administrador. En las demás se siguen usando los que ya están unidos.

Un celular nuevo puede manejar el PC. Para que el PC maneje el celular, acéptalo en el celular cuando lo pida, o en sus Ajustes, **Desde el PC**. Con el cable quedan dados los dos permisos.

**Con el cable USB**

1. En el celular: Ajustes, Acerca del teléfono, y toca siete veces *Número de compilación*.
2. En Opciones para desarrolladores, activa *Depuración por USB*.
3. Conecta el cable, elige en el PC **Preparar por cable** y acepta el aviso del celular y el de Windows.

Los nombres de los menús son los de Motorola. En otras marcas, el PC enseña los suyos y lo que hace falta de más.

Después ya no hace falta el cable, y puedes apagar la depuración por USB.

## Entrar con un toque

Además de **Entrar** en la app, puedes entrar desde el aviso de Slipcast, desde un botón en los ajustes rápidos de Android, manteniendo pulsado el icono de la app o con un widget que muestra cómo está tu PC. Se añaden en Ajustes, **Entrar con un toque**. Ahí también puedes pedir que entre solo al abrir la app.

## Manejar el PC desde el celular

Abre Slipcast y toca **Entrar**. El celular es un panel táctil:

| Gesto | Qué hace |
|---|---|
| Deslizar un dedo | Mueve el cursor |
| Un toque | Clic; dos seguidos, doble clic |
| Tocar con dos dedos | Clic derecho |
| Tocar y, enseguida, arrastrar | Arrastra: mover ventanas, seleccionar texto |
| Deslizar dos dedos | Rueda del ratón |
| Pellizcar | Acerca la imagen |
| Tocar con tres dedos | Muestra u oculta el teclado |

La pestaña del borde derecho abre el menú: teclado con teclas especiales (Ctrl, Alt, Win, F1 a F12), girar la pantalla, sonido y su volumen, calidad, bloquear el PC y desconectar. En **Puntero** puedes cambiar a *Toque directo*: ahí tocas las cosas donde están y un dedo desplaza la página.

- **Calidad automática** se adapta a la red. *Fluida* prefiere el movimiento y *Nítida*, el detalle.
- **Atrás** en Android cierra el teclado o abre el menú, para no salir sin querer. Se sale con **Desconectar**.

## Manejar el celular desde el PC

Abre Slipcast en el PC y pulsa **Ver celular**. La ventana toma la forma de tu celular; con **Volver**, el último de sus botones, regresa al inicio. Si cambias su tamaño, Slipcast lo recuerda para la próxima vez.

| Con el PC | En el celular |
|---|---|
| Botón izquierdo | Un dedo |
| Ctrl y botón izquierdo | Dos dedos, para pellizcar |
| Rueda | Desplazar |
| Botón derecho o Esc | Atrás |
| Botón central | Inicio |
| Teclado | Escribe en el campo elegido, también tildes y emojis |
| Soltar un archivo en la ventana | Lo guarda en Descargas, en la carpeta Slipcast |

Al escribir desde el PC, el teclado de la pantalla del celular se aparta para no tapar la imagen. Si dejas de usar el PC unos segundos y tocas un campo en el celular, sale como siempre.

El celular avisa siempre que el PC lo está viendo, y desde ese aviso se puede **Cortar**. Las aplicaciones bancarias y el video protegido se ven en negro: es una protección de Android que Slipcast no salta.

El sonido del celular se oye en el PC mientras lo ves, y el celular se calla para no oírlo dos veces. La primera vez, Slipcast pide permiso al abrirlo en el celular. Android lo llama grabar audio, pero Slipcast no usa el micrófono. Si dijiste que no, se activa en **Ajustes**, **Permisos**, **Oírlo en el PC**. En la columna de botones, **Sonido** sube y baja el volumen o lo silencia. Algunas aplicaciones no dejan que su sonido salga del celular: Slipcast lo avisa y esas se siguen oyendo en él.

**Captura de pantalla** guarda lo que se ve del celular en Imágenes, en la carpeta Slipcast.

Lo que copias en un equipo se puede pegar en el otro mientras están conectados. Se apaga en Ajustes.

## Encender el PC desde el celular

En casa, con el celular en tu Wi-Fi, abre Slipcast y toca **Despertar**. Desde fuera se puede apagar el PC, pero no encenderlo: Slipcast lo avisa antes.

Antes hay que preparar el PC una sola vez. Debe estar conectado al router con un cable de red. En el PC, abre Slipcast, **Ajustes**, **Encendido**: dice si falta algo en Windows y los pasos del BIOS de tu marca, con un botón para reiniciar y abrirlo.

Slipcast no necesita que el PC se encienda solo cuando vuelve la luz. A cambio, después de un corte puede que tengas que encenderlo una vez con su botón.

## Si algo no va bien

| Qué pasa | Qué revisar |
|---|---|
| El celular no encuentra el PC | Que el PC esté encendido y con internet. En el PC: Ajustes, Diagnóstico. |
| El PC no despierta | Que tenga corriente y el cable de red puesto, que el celular esté en el Wi-Fi de tu casa, y los pasos del BIOS de Ajustes, Encendido. Si hubo un corte de luz, enciéndelo una vez con su botón. |
| Va lento en casa | Usa el Wi-Fi de 5 GHz y conecta el PC al router con cable. |
| El PC no puede ver el celular | Abre Slipcast en el celular: dice qué permiso falta y cómo darlo. |
| Se desconecta al rato | Añade Slipcast a las excepciones de la app que ahorre batería o cierre otras apps. |
| Fuera de casa no conecta | En el PC, Ajustes, Conexión: dice qué pasa con tu router y qué hacer. |
| El PC se duerme solo | En el PC: Ajustes, Encendido, **Mantener este PC disponible**. |
| En el celular no se ve la pantalla del PC | En el PC: Ajustes, Diagnóstico, **Probar el video**. |
| Quieres contar un problema | Ajustes, Diagnóstico, **Guardar informe**; en el celular, al final de Ajustes. No lleva nombres, direcciones ni lo que ves o escribes. |

## Para desarrollar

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
| `cloud/descargas` | Espacio público con las versiones, ya firmadas |

```bash
bash scripts/turno.sh cargo cargo test -p mirror-core -j 4
bash scripts/turno.sh gradle gradle -p android :app:testDebugUnitTest
bash scripts/empaquetar.sh
```

- `scripts/empaquetar.sh` deja en `dist/` el instalador y el APK, y lo que usa `publicar.sh`: `slipcast.paquete` y `publicar.exe`. Con `--ensayo` no exige las claves de las versiones.
- `scripts/claves.sh` crea, una sola vez, las dos claves que firman las versiones. `scripts/publicar.sh` firma una versión y la pone en internet. Desde PowerShell, con la ruta completa del bash de Git: `& "C:\Program Files\Git\bin\bash.exe" <proyecto>/scripts/claves.sh`.
- `scripts/prueba.sh` deja `Prueba de Slipcast.exe`, para comprobar el video en otros PC sin instalar nada.
- `scripts/turno.sh` es obligatorio para todo lo pesado: pone tope de memoria y hace cola. Con alguien usando el PC, una sola tarea a la vez.
- Por dentro, los paquetes de Rust y las clases de Kotlin se siguen llamando `mirror`, el primer nombre de la app. Lo que ven la persona, Windows y Android es siempre Slipcast.
- Las claves viven fuera del proyecto, en la carpeta que diga `MIRROR_CLAVES`: la firma del APK y las dos de las versiones. Sin ellas, lo nuevo no puede actualizar a lo instalado.
- Hacen falta Rust, Node, Python, el JDK 21, Gradle, el SDK y el NDK de Android y CMake. Los guiones son para Git Bash y llevan las rutas de un equipo concreto: ajusta las tuyas en `scripts/entorno.sh` y las que empiezan por `D:/dev` en los demás.
- `scripts/empaquetar.sh` y `cloud/wrangler.jsonc` señalan el servidor de Slipcast. Para una copia propia, publica el tuyo con `cloud` y cambia ahí las direcciones y el `id` del almacén.

## Licencia

Todavía no se ha elegido una licencia para el código de Slipcast: por ahora se puede ver, pero no copiar ni repartir sin permiso de su autor.

Lo ajeno conserva la suya. En este repositorio están los trazos de [Tabler Icons](https://tabler.io/icons) (MIT, `design/terceros`) y Slipcast Redonda, que es [Google Sans Flex](https://github.com/googlefonts/googlesans-flex) reducida y renombrada (OFL 1.1, `design/fuente/OFL.txt`). Las licencias de todo lo que llevan los programas se leen en Slipcast: Ajustes, Diagnóstico, **Licencias**.
