# Guía visual de Slipcast

Dos figuras de arcilla pulida colgadas de una pared clara: tu PC (azul) y tu celular (mandarina). Toda la app cuenta una sola cosa: cómo están y si se están tocando. Para verlo moverse: `design/muestras/arcilla-pulida.html`.

## Principios

1. **La escena manda.** Cada pantalla principal muestra a las figuras. Su cara es el estado; el texto de al lado lo confirma.
2. **Todo es de la misma arcilla:** figuras, iconos y botones comparten material, luz y pared. Con volumen, lo que se toca; hundido, los surcos y los sitios vacíos; plano, los textos y los paneles.
3. **Una sola luz**, arriba a la izquierda. Las imágenes ya la traen; `.arcilla` y `Modifier.arcilla` la respetan.
4. **Lisa.** Sin huellas ni bordes irregulares: caras planas, cantos redondos, detalles en crema.
5. **Un objeto viene de algún sitio y se va a algún sitio.** Nada aparece de la nada si puede llegar rodando, volando o creciendo.
6. **Nada espera a una animación**, y en reposo no se mueve nada. Una ventana se abre con todo ya en su sitio: lo que entra animado, entra después.
7. **Durante la sesión no hay interfaz.** La imagen ocupa todo y queda una pestaña en el borde.
8. **El color nunca informa solo.** Siempre hay palabras.

## El cable

Lo que une a las dos figuras es un cable de arcilla: sale del celular y se enchufa en el PC. Es el elemento propio de Slipcast y dice cómo está la conexión:

| Estado | Cable | Texto |
|---|---|---|
| Conectados en casa | grueso, menta, enchufado | Conexión directa en casa |
| Conectados fuera | algo más fino y suelto | Conexión directa |
| Por relé | fino y largo | Conexión por relé, algo más lenta |
| Buscando | el enchufe tantea hacia el PC y vuelve | Buscando tu PC |
| Interrumpida | el enchufe salta y cuelga gris | Se cortó. Volviendo a conectar |
| El PC duerme | enchufado, flojo y gris: por ahí se le despierta | según el caso |
| Sin conexión | cuelga junto al celular | según el caso |

Cuando algo viaja de uno a otro, un bulto recorre el cable por dentro.

## Figuras

Se modelan en `design/figuras/generar.py` y se reparten con `design/figuras/exportar.py`. En la escena van por piezas (cuerpo, ojos, boca, mejillas, luz), que mueve el motor (`desktop/src/lib/stage/engine.ts` y `ui/escena/Motor.kt`); `design/escena.json` dice dónde va cada una y con qué muelles. En avisos pequeños se usa la figura entera.

| Cara | Cuándo |
|---|---|
| despierto | encendido y disponible |
| feliz | alguien lo está usando, o acaba de conectar |
| dormido | apagado o suspendido |
| despertando | encendiéndose o reiniciando |
| ausente | no responde y no se sabe por qué |
| preocupado | algo falla o falta un permiso |

Con movimiento reducido cambian sin animación.

## Pantallas del celular

```
 Inicio                      Unir                        Sesión (horizontal)
┌──────────────────────┐   ┌──────────────────────┐   ┌────────────────────────────┐
│ Slipcast            ⚙  │   │                      │   │                            │
│                      │   │      [PC gris]       │   │      pantalla del PC      ┃│
│      [PC]            │   │        enchufe que   │   │                           ┃│ ← pestaña
│        ╲ cable       │   │        tantea        │   │                            │
│      [celular]       │   │      [celular]       │   │ Esc Tab Ctrl Alt Win ← ↑ ↓ │ ← al pedir
│                      │   │                      │   └────────────────────────────┘   el teclado
│ PC de la sala        │   │ Une tu PC con tu     │
│ Despierto, en casa   │   │ celular              │
│                      │   │ Despacho-PC está en  │
│ ╭──────────────────╮ │   │ tu red.              │
│ │      Entrar      │ │   │ ╭──────────────────╮ │
│ ╰──────────────────╯ │   │ │Unir con Despach…│ │
│ Bloquear  Reiniciar  │   │ ╰──────────────────╯ │
│ Apagar               │   │ Escanear el código   │
└──────────────────────┘   │ Usar el cable USB    │
                           └──────────────────────┘
```

- Alineación: la escena al centro; el nombre y el estado, a la izquierda bajo ella; el botón, a todo el ancho.
- Con el PC apagado el botón es "Despertar", en mandarina. Con el PC ausente es "Reintentar".
- Las acciones que acompañan van en fila, con su icono de arcilla y la palabra debajo.
- **Unir** es la misma pantalla en la bienvenida y desde Ajustes, y toda la unión pasa en ella. Mientras busca, el PC está ausente y gris; cuando aparece en la red toma color, y el botón pasa a ser «Unir con» su nombre. El número son seis fichas que salen del celular. Al faltar el sí de Windows, el enchufe espera junto al PC.

- **Permisos** enseña los pasos como fichas numeradas: verde lo hecho, azul lo que toca, hueco lo que falta. Su botón se queda abajo y a la vista, también en la pantalla más pequeña y con la letra al doble.
- **Lo que se ofrece una sola vez,** como manejar también el celular, es un aviso del inicio con dos respuestas. Nunca un diálogo que se abre solo.
- **Compartir** es una hoja pequeña sobre la app de la que viene: a qué PC va, el bulto que recorre el cable hacia él y Cancelar. Se quita sola al terminar, y con **Ocultar** lo que falte sigue en un aviso de Android.

## Ventana del PC (880 × 580, mínimo 720 × 520)

```
┌───────────────────────────────────────────────────────────┐
│                                                           │
│        [celular]━━━━━━━━ cable ━━━━━━━━━[PC]              │
│                                                           │
│  moto g60                                                 │
│  Conectado en casa, batería 82 %                          │
│  ╭───────────────╮   Enviar archivo   Desconectar         │
│  │  Ver celular  │                                        │
│  ╰───────────────╯                                        │
├───────────────────────────────────────────────────────────┤
│  Añadir dispositivo   Ajustes                 Este PC: …  │
└───────────────────────────────────────────────────────────┘
```

Sin ningún equipo unido, el inicio ofrece primero lo que no pide nada: «Une tu PC con tu celular», **Unir sin cable** y, debajo, «Preparar por cable». Al pulsar lo segundo, los pasos para activar la depuración salen antes de conectar nada; con el celular enchufado, los de su marca. «Añadir dispositivo» no sale hasta que haya uno.

**Unir un celular.** El código manda: ocupa todo el alto, para leerlo desde un metro. A su lado, el PC del que sale y una sola cosa que hacer.

```
┌───────────────────────────────────────────────────────────┐
│  ╭───────────────────────────╮                            │
│  │                           │      [PC]                  │
│  │                           │                            │
│  │        código QR          ├─▷  enchufe que tantea      │
│  │                           │                            │
│  │                           │  “moto g(60)”              │
│  │                           │  quiere unirse             │
│  │                           │  Escribe el número que ves │
│  │                           │  en él.                    │
│  ╰───────────────────────────╯  [0][4][8]  [ ][ ][ ]      │
├───────────────────────────────────────────────────────────┤
│  ← Volver                      Este PC se llama Despach… │
└───────────────────────────────────────────────────────────┘
```

- La ficha del código **sale del PC y vuelve a él**; deja un hueco en la pared. Al renovarse se da la vuelta una vez, en 300 ms, sin cuenta atrás. Lo que se está escribiendo no se entera.
- El código es un enlace: leído con la cámara del celular abre la página de la que se descarga la app (`cloud/descargas/pagina`), y leído desde la app, une. Por eso lleva 41 × 41 cuadros, y cada uno mide 7,5 px o más también en la ventana más pequeña. Va con los menos posibles y la corrección que quepa sin añadir ninguno.
- **Las cifras** son fichas que caen en su hueco, de tres en tres, y el PC las sigue con la mirada. Si no eran, se sacuden y se caen; si eran, se hunden en la pared.
- Cuando falta aceptar en Windows no hay ningún botón: desde la ventana no se puede, y no se insinúa.
- Al unirse, el celular llega por delante, ocupa el sitio del código y se enchufa. Por cable ya estaba ahí, y en el inicio sigue enchufado: «Unidos».
- Si hay un celular enchufado, «Preparar por cable» pasa a ser el botón principal.

**Ver el celular** ocurre en la misma ventana, que toma su forma: el celular del inicio es el que se convierte en la imagen.

- **Entrar.** Las palabras se funden donde están. Las figuras van a su sitio nuevo con sus muelles, sin cruzarse, y la ventana se cierra a su alrededor en 300 ms, sin moverse de su centro. Con la primera imagen, la pantalla del celular de arcilla crece hasta ser ella.
- **Volver.** Lo mismo al revés: la imagen se recoge en el celular de arcilla y la ventana recupera la forma, el tamaño y el sitio del inicio.
- **Lo que llega se coloca una sola vez,** ya para el tamaño final y contado desde el centro. Lo que va junto a un borde sale cuando el borde llega a su lado.
- **Lo que la página aún no pintó** al crecer es del material de la barra de título de Windows, no negro.
- **Con otro a medio unir,** pedirlo desde la bandeja solo trae la ventana, que ya cuenta en qué está.
- **Al girar el celular,** la imagen llena la ventana mientras esta gira con él.
- Se puede cambiar de idea a mitad. Si la persona agarra la ventana, manda ella; moverla, también a otro monitor, no le cambia el tamaño. Maximizada o acoplada a un lado, no cambia de forma. Con movimiento reducido, o si alguien está mirando este PC, va directo al resultado.

`herramientas/paso.mjs` lo fotografía paso a paso.

Con el celular a la vista solo hay imagen, con esquinas redondas, y una columna fina de botones (Atrás, Inicio, Recientes, Teclado, Sonido, Captura de pantalla, Grabar video, Enviar archivo, Volver). Sonido despliega una tira sobre la imagen con silenciar, bajar, el nivel en un surco y subir. Grabar video queda pulsado mientras graba, en el color de los errores, con el icono de detener y el tiempo dentro de su ficha: nada tapa la imagen que se está grabando. Con el celular tumbado los botones se aplanan hasta caber todos, si hace falta de dos en dos y nunca a menos de 24 px, y las palabras van al lado de las figuras. Ningún aviso tapa la imagen mientras se usa: o se quita, o se aparta al tocarla. Cuando ya no hay imagen van arriba, y las figuras encogen para hacerles sitio: abajo taparían lo que hay que leer y pulsar. Solo la cuenta atrás de apagado la cubre entera, sin cortarla. Si el celular corta o no contesta se ofrece reintentar y, al lado, volver.

## Avisos de Windows

- Dicen quién y qué, en una frase cada cosa. Lo de un celular lleva debajo «WhatsApp · moto g60».
- Al pulsar uno se llega a aquello de lo que habla: la carpeta, con el archivo elegido, si algo llegó o se grabó; si no, Slipcast. El botón dice lo mismo con palabras: **Abrir carpeta**, **Ver celular**.
- Lo que ya se ve en la ventana no se avisa. Las notificaciones de un celular esperan a que se desbloquee Windows, y con alguien mirando este PC van sin cartel ni sonido.
- Lo que cuenta la propia app deja de ser verdad enseguida, y se quita a los cinco minutos. Lo demás espera doce horas.

## Componentes

- **Botón principal:** `.arcilla` con `--d-boton`. Al pulsar baja 3 px y se reduce a 0,97; al soltar vuelve con rebote. Alto de 60 px en el celular y 50 px en el PC. Uno por pantalla.
- **Acción con icono:** pieza de arcilla (`IconoArcilla`, `ClayIcon`) y su palabra debajo. Si la pieza sale de su sitio, queda el hueco.
- **Acción menor:** texto, con icono de línea si ayuda. Al pulsar, fondo `hundido`.
- **Ajuste:** fila plana sobre `velada` con radio `fila`; el interruptor es una ficha dentro de un surco.
- **Cifras:** fichas crema dentro de huecos, tres y tres. Debajo hay un solo campo: se puede pegar, borrar y corregir, y un lector de pantalla las dice una a una.
- **Aviso:** panel `velada` con la figura pequeña a la izquierda. Dice qué pasó y qué hacer. Se ve uno solo, el más importante: el orden está en el diseño de la 0.4.0, «Orden de los avisos».
- **Foco visible:** contorno de 3 px en tinta, separado 3 px.
- **Zonas táctiles:** 48 dp como mínimo.
- **Iconos de línea:** trazo redondo de 2 px, 22 px. En la web, Tabler; en Android, vectores equivalentes.

## Palabras

Español neutro, de tú, frases cortas, sin signos de exclamación. Un celular y un PC se **unen**, no se emparejan. El nombre de otro equipo va entre comillas (“moto g(60)”) si lo está pidiendo, porque lo escribe él. Los botones dicen lo que hacen: "Entrar", "Despertar", "Ver celular". Los errores dicen qué pasó y cómo arreglarlo, sin disculparse.

Todo se lee también en inglés, igual de llano: solo la primera palabra con mayúscula y las comillas “así”. Los dos textos se escriben a la vez y juntos, porque el inglés suele ser más corto y un botón tiene que caber en los dos. Cada idioma se llama como en él: Español, English.

| Situación | Texto |
|---|---|
| Sin unir | Une tu PC con tu celular. |
| Código a la vista, en el PC | Escanea este código con la cámara del celular y descarga Slipcast. Si ya la tiene, ábrela y escanéalo desde ella. |
| Buscando, en el celular | En el PC, abre Slipcast y elige «Unir sin cable» o «Añadir dispositivo». |
| Se pide el número | PC: “moto g(60)” quiere unirse. Escribe el número que ves en él. Celular: Escribe este número en Despacho-PC. |
| El número no era | PC: No coincide. Te quedan 2 intentos. Celular: No coincidió. Escríbelo otra vez. |
| Falta el sí de Windows | PC: Acepta el aviso de Windows. Celular: Falta aceptar en el PC. |
| La unión terminó mal | El motivo y qué hacer: «El celular dejó de responder», «En Windows se contestó que no», «Dos celulares usaron el mismo código»… |
| Cuenta de Windows sin permiso, al ir a unir uno | Hace falta un administrador. Para unir un celular, entra en Windows con una cuenta de administrador. Después podrás usarlo también en esta. |
| Unidos | Unidos |
| Un PC sin permiso quiere ver el celular | Despacho-PC quiere ver y manejar este celular. |
| PC sin respuesta, ayudante activo | Tu PC no responde, pero hay corriente en casa. Puede estar apagado de golpe. |
| PC y ayudante sin respuesta | No hay señal de tu casa. Puede faltar internet o corriente. |
| Apagar sin ayudante, fuera de casa | Si lo apagas ahora, no podrás encenderlo hasta volver a casa. |
| Unido sin cable, una sola vez | ¿Manejar también este celular desde Despacho-PC? |
| Llegan archivos del celular | moto g60 envió 3 archivos. Están en Descargas, carpeta Slipcast. |
| Llega un texto del celular | moto g60 envió un texto. Ya está copiado: pégalo donde quieras. |
| Falta accesibilidad, en el PC | Para manejar este celular desde el PC, abre Slipcast en él y entra en Ajustes > Permisos. |
| El celular dejó de mostrarse, en el PC | La detuvieron en el celular, o Android la cortó al bloquearse. |
