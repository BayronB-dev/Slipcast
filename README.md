# Slipcast

Ve y maneja tu PC con Windows desde tu celular Android, y tu celular desde el PC. En la misma red Wi-Fi o fuera de casa, y con todo cifrado de un equipo al otro.

![Slipcast abierto en el PC y en el celular](design/fotos/portada.webp)

**[Descargar la última versión](https://github.com/BayronB-dev/Slipcast/releases/latest)** para PC de 64 bits con procesador Intel o AMD y Windows 10 (2020 o posterior) u 11, y celulares de 64 bits con Android 11 o posterior. No hay versión para iPhone, Mac ni Linux.

## Qué puedes hacer

| Usar el PC desde el celular | Usar el celular desde el PC |
|---|---|
| ![El escritorio del PC en un celular](design/fotos/desde-celular.webp) | ![El celular en una ventana del PC](design/fotos/desde-pc.webp) |
| La pantalla del celular es un panel táctil, con teclado, teclas especiales y el sonido del PC. | Con el ratón y el teclado, oyendo su sonido. También puedes hacer capturas, grabarlo en video y soltar archivos en la ventana. |

- **Encender el PC** desde el celular, si estás en el Wi-Fi de tu casa y el PC va al router con cable. Bloquearlo, reiniciarlo o apagarlo, desde cualquier sitio.
- **Copiar en un equipo y pegar en el otro** mientras están conectados.
- **Enviar al PC** fotos, archivos y enlaces con el botón Compartir de cualquier app del celular.
- **Ver en el PC las notificaciones** del celular, si las enciendes en él.
- **Entrar con un toque**, con un widget o desde los ajustes rápidos de Android.

![Unir el celular, despertar el PC y el modo oscuro](design/fotos/pantallas.webp)

## Empezar

1. **En el PC**, descarga `Slipcast-Instalador.exe`, ábrelo, pulsa **Instalar** y acepta el permiso de Windows.
2. **Une el celular** de una de estas formas, con los dos en la misma red:
   - **Sin cable:** pulsa **Unir sin cable** y escanea el código con la cámara del celular. Se abre una página para descargar Slipcast; instálala (Android te pedirá permitirlo), ábrela y toca tu PC o escanea el código otra vez. Con eso ya manejas el PC. Para ver y manejar también el celular desde el PC, toca **Prepararlo** en el celular y sigue sus pasos.
   - **Con cable USB:** pulsa **Preparar por cable** y sigue los pasos. Es lo más completo: instala Slipcast en el celular y deja listos los permisos. Hay que activar antes la depuración por USB, y ahí te dice cómo.
3. **En el celular**, abre Slipcast y toca **Entrar**. Para verlo desde el PC, pulsa **Ver celular**.

Si al abrir el instalador sale «Windows protegió su PC», pulsa **Más información** y **Ejecutar de todas formas**, solo si lo descargaste de aquí. Después, Windows dirá «editor desconocido». Pasa porque Slipcast todavía no lleva una firma digital de pago.

Slipcast está en español y en inglés, según el idioma de cada equipo. Los gestos, las teclas, cómo preparar el encendido y qué hacer si algo falla están en la **[guía](GUIA.md)**.

## Seguridad

- Un celular solo se puede unir desde tu misma red o por cable, y Windows pide confirmarlo.
- El celular muestra un aviso mientras el PC lo está viendo, y desde ahí se puede cortar. Si lo uniste sin cable, activa **Avisos** en Ajustes, Permisos.
- Las aplicaciones bancarias y el video protegido se ven en negro: es una protección de Android que Slipcast no salta.

## Código y licencia

Cómo está hecho y cómo se compila: [DESARROLLO.md](DESARROLLO.md).

Slipcast se puede descargar y usar, y su código se puede leer, pero no copiar, modificar ni repartir sin permiso de su autor. Todos los derechos reservados: [LICENSE](LICENSE).

Lo ajeno conserva la suya. En este repositorio están los trazos de [Tabler Icons](https://tabler.io/icons) (MIT, `design/terceros`) y Slipcast Redonda, que es [Google Sans Flex](https://github.com/googlefonts/googlesans-flex) reducida y renombrada (OFL 1.1, `design/fuente/OFL.txt`). Las licencias de todo lo que llevan los programas se leen en Slipcast: en el PC, Ajustes, Diagnóstico, **Licencias**; en el celular, al final de Ajustes.
