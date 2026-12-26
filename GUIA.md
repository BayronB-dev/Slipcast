# Guía de Slipcast

Todo lo que se puede hacer, con detalle. Para instalarlo y empezar basta con el [README](README.md).

## Unir los dos equipos

Se hace una sola vez, con los dos en la misma red. En el PC abre Slipcast; tras instalarlo por primera vez, se abre solo. Si aún no tiene ningún equipo, ofrece **Unir sin cable** y, debajo, **Preparar por cable**. Para unir otro más, elige **Añadir dispositivo**. Usa la forma que prefieras:

| Forma | Qué hacer |
|---|---|
| **Con el código** | Si el celular aún no tiene Slipcast, escanea el código del PC con su cámara: abre la página para descargarla. Después abre Slipcast, toca **Escanear el código** y apunta otra vez al PC. |
| **Sin código** | Toca tu PC cuando aparezca en el celular y escribe en el PC las seis cifras que te enseña. |
| **Con el cable USB** | Es la única que deja listos todos los permisos y, si hace falta, instala la app. Mira abajo. |

Al final, Windows pregunta si ese celular puede unirse: pulsa **Sí** solo si lo acabas de pedir tú y el celular dice que falta aceptar. Sin el cable, nadie puede unirse desde fuera de tu red, tampoco con una foto del código.

Si el PC tiene varias cuentas de Windows, solo se puede unir un celular desde una de administrador, porque ese celular maneja también los avisos de administrador. En las demás se siguen usando los que ya están unidos.

Un celular nuevo puede manejar el PC. Para que el PC maneje el celular, acéptalo en el celular cuando lo pida, o en sus Ajustes, **Desde el PC**. Si falta algo para manejarlo o escribir en él, está en los Ajustes del celular, **Permisos**. Con el cable queda todo dado.

**Con el cable USB**

1. En el celular: Ajustes, Acerca del teléfono, y toca siete veces *Número de compilación*.
2. En Opciones para desarrolladores, activa *Depuración por USB*.
3. Conecta el cable, elige en el PC **Preparar por cable** y acepta el aviso del celular y el de Windows.

Los nombres de los menús son los de Motorola. En otras marcas, el PC enseña los suyos y lo que hace falta de más.

Después ya no hace falta el cable, y puedes apagar la depuración por USB.

**Manejar el celular si lo uniste sin cable**

Al unirlo, el celular ofrece manejarlo también desde el PC: toca **Prepararlo**. Desde Android 13 hay que quitar antes, una sola vez, un bloqueo que Android pone a las apps que no vienen de Google Play. En los Ajustes del celular, **Permisos**, Slipcast señala el paso que toca:

1. Toca el botón e intenta activar Slipcast. Si no lo ves, mira en **Aplicaciones instaladas** o **descargadas**. Si Android dice que está restringido, cierra ese aviso y vuelve.
2. En la información de Slipcast, toca ⋮ o baja hasta el final, y elige **Permitir configuración restringida**. Si no sale esa opción, vuelve e intenta activarlo primero.
3. Vuelve a intentarlo: ahora ya deja activarlo.

Sin el cable, Android vuelve a preguntar si se puede ver la pantalla, como mínimo después de cada reinicio.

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

El celular muestra un aviso mientras el PC lo está viendo, y desde ahí se puede **Cortar**. Si lo uniste sin cable, activa **Avisos** en sus Ajustes, Permisos. Las aplicaciones bancarias y el video protegido se ven en negro: es una protección de Android que Slipcast no salta.

El sonido del celular se oye en el PC mientras lo ves, y el celular se calla para no oírlo dos veces. La primera vez, Slipcast pide permiso al abrirlo en el celular. Android lo llama grabar audio, pero Slipcast no usa el micrófono. Si dijiste que no, se activa en **Ajustes**, **Permisos**, **Oírlo en el PC**. En la columna de botones, **Sonido** sube y baja el volumen o lo silencia. Algunas aplicaciones no dejan que su sonido salga del celular: Slipcast lo avisa y esas se siguen oyendo en él.

**Captura de pantalla** guarda lo que se ve del celular en Imágenes, en la carpeta Slipcast.

**Grabar video** guarda lo que se ve y se oye en Videos, en la carpeta Slipcast. Se pulsa otra vez para parar, y mientras tanto la ventana se puede minimizar. Si el celular gira, sigue en otro archivo. También se guarda si cierras la ventana, dejas de ver el celular o se corta la conexión más de un minuto. Si bloqueas el PC, graba medio minuto más y ahí termina, porque el celular deja de verse; si el PC se duerme, termina en ese momento.

Lo que copias en un equipo se puede pegar en el otro mientras están conectados. Lo del PC pasa solo. Para llevar al PC lo que copiaste en el celular, abre **Atajos** en la barra de teclas y toca **Pegar del celular**. Si estás viendo el celular desde el PC, cópialo con Ctrl+C. Se apaga en Ajustes.

## Enviar al PC lo que tienes en el celular

En cualquier app del celular, toca **Compartir** y elige **Slipcast**. Los archivos quedan en el PC, en Descargas, carpeta Slipcast; un texto o un enlace queda copiado, listo para pegar. No hace falta abrir Slipcast ni aceptar nada en el PC. Puedes cerrar la hoja con **Ocultar**: lo que falte sigue en un aviso, y desde ahí se puede cancelar. La primera vez, Android pregunta si Slipcast puede enviarte avisos; sin ellos, la hoja se queda abierta hasta que termine.

El PC tiene que estar encendido y con la sesión iniciada en Windows, aunque esté bloqueada. Si tiene varias cuentas, llega a la que esté abierta en ese momento. **Cancelar**, en la ventana del PC, detiene también lo que falte.

Windows trata esos archivos como los que se descargan de internet: puede avisar antes de abrir un programa, y Office abre los documentos en Vista protegida.

## Ver en el PC las notificaciones del celular

Vienen apagadas. En los Ajustes del celular, **Desde el PC**, enciende **Notificaciones en el PC** y deja que Slipcast las lea. Si lo uniste sin cable, Android puede pedir los mismos tres pasos de arriba.

Salen como cualquier aviso de Windows, con un botón para **Ver celular**. Avisan todas las apps menos las que apagues en **Qué apps avisan**. Si descartas una notificación en el celular, desaparece también del PC. Con Windows bloqueado no se ve ninguna: salen al desbloquearlo. Las que lleguen con el PC apagado se quedan solo en el celular.

Lo que dicen viaja cifrado de un equipo al otro. Si el PC tiene varias cuentas, solo las ve la de administrador que esté delante. En el PC se apagan en Ajustes, **Este PC**.

## Encender el PC desde el celular

En casa, con el celular en tu Wi-Fi, abre Slipcast y toca **Despertar**. Desde fuera se puede apagar el PC, pero no encenderlo: Slipcast lo avisa antes.

Antes hay que preparar el PC una sola vez. Debe estar conectado al router con un cable de red. En el PC, abre Slipcast, **Ajustes**, **Encendido**: dice si falta algo en Windows y los pasos del BIOS de tu marca, con un botón para reiniciar y abrirlo.

Slipcast no necesita que el PC se encienda solo cuando vuelve la luz. A cambio, después de un corte puede que tengas que encenderlo una vez con su botón.

## Cambiar el idioma

Slipcast habla español e inglés. Usa el de cada equipo, y si no es ninguno de los dos, sale en inglés. Se cambia en Ajustes, **Idioma**, en cada uno por separado; en el PC, dentro de **Este PC**.

## Actualizar y quitar

En el PC, Slipcast deja un icono en el escritorio, arranca con Windows y queda junto al reloj. Funciona incluso antes de iniciar sesión y muestra también los avisos de administrador.

Cuando hay una versión nueva, el PC lo dice en su inicio y junto al reloj: pulsa **Actualizar**. Hasta entonces no descarga nada, y no la pone mientras alguien use Slipcast. Si la nueva falla, vuelve sola la anterior. Después, el celular la ofrece al abrir Slipcast: toca **Actualizar**. La primera vez, Android puede pedir un permiso. Los equipos siguen unidos.

Para quitarlo del PC, usa Configuración, Aplicaciones, Slipcast.

## Si algo no va bien

| Qué pasa | Qué revisar |
|---|---|
| El instalador no se abre | Un antivirus o un PC de empresa pueden bloquearlo, porque todavía no lleva firma digital de pago. |
| El celular no deja instalar Slipcast | Android puede bloquear lo que no viene de Google Play. Conéctalo al PC con un cable USB y elige **Preparar por cable**. En un Samsung puede ser el **Bloqueador automático**: apágalo en Ajustes, Seguridad y privacidad, instala Slipcast y vuelve a encenderlo. |
| El celular no encuentra el PC | Que el PC esté encendido y con internet. En el PC: Ajustes, Diagnóstico. |
| El PC no despierta | Que tenga corriente y el cable de red puesto, que el celular esté en el Wi-Fi de tu casa, y los pasos del BIOS de Ajustes, Encendido. Si hubo un corte de luz, enciéndelo una vez con su botón. |
| Va lento en casa | Usa el Wi-Fi de 5 GHz y conecta el PC al router con cable. |
| El PC no puede ver el celular | Abre Slipcast en el celular: dice qué permiso falta y cómo darlo. |
| Android dice que un ajuste está restringido | En los Ajustes del celular, **Permisos**, sigue los tres pasos. O conéctalo al PC y elige **Preparar por cable**: así se hace solo. |
| Las notificaciones no llegan al PC | En el celular: Ajustes, Desde el PC. **Notificaciones en el PC** tiene que estar encendido y no pedir nada más. Pon también en hora los dos equipos. En el PC, que Windows no esté en No molestar ni tenga apagados los avisos de Slipcast. |
| El celular no puede enviar algo al PC | El celular dice por qué. Hace falta la 0.5.0 en los dos, espacio en el disco y que alguien haya iniciado sesión en Windows. |
| El video se graba sin sonido | A un Windows «N» le falta una pieza: en Configuración, busca «Características opcionales», agrega **Media Feature Pack** y reinicia el PC. |
| Se desconecta al rato | Añade Slipcast a las excepciones de la app que ahorre batería o cierre otras apps. |
| Fuera de casa no conecta | En el PC, Ajustes, Conexión: dice qué pasa con tu router y qué hacer. |
| El PC se duerme solo | En el PC: Ajustes, Encendido, **Mantener este PC disponible**. |
| En el celular no se ve la pantalla del PC | En el PC: Ajustes, Diagnóstico, **Probar el video**. |
| Quieres contar un problema | Ajustes, Diagnóstico, **Guardar informe**; en el celular, al final de Ajustes. No lleva nombres, direcciones ni lo que ves o escribes. |
