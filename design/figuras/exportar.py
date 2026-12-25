"""Reparte las figuras y los iconos de arcilla en las dos apps.

Uso: python design/figuras/exportar.py   (requiere Pillow y numpy)
Antes hay que generarlas con design/figuras/generar.py.

- Piezas sueltas de la escena, para el motor: `figuras/` en la ventana y `pieza_*` en Android.
- Iconos: `iconos/` en la ventana y `arcilla_*` en Android.
- Figuras enteras con su cara, para avisos pequeños y el instalador: `personajes/` y `pc_*`, `celular_*`.
- Iconos de las apps y de la bandeja de Windows.
"""
import json
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

RAIZ = Path(__file__).resolve().parent.parent.parent
ORIGEN = RAIZ / "design/figuras/salida"
PUBLICO = RAIZ / "desktop/public"
DIBUJOS = RAIZ / "android/app/src/main/res/drawable-nodpi"
ICONOS_PC = RAIZ / "desktop/src-tauri/icons"
PIEZAS = json.loads((RAIZ / "design/escena.json").read_text(encoding="utf-8"))["piezas"]

U = 200  # píxeles por unidad con los que se renderizó
SOMBRA = (72, 62, 128)
# La sombra de una figura sale de su lienzo: el suyo es más grande por todos los lados.
MARGEN = 0.6
# Lo que en la ventana no sale nunca. Iría dentro del programa para nada.
SOLO_CELULAR = {
    "figuras": {"candado-arco", "candado-cuerpo", "sombra-candado-clara", "sombra-candado-oscura"},
    "iconos": {"bateria", "camara", "candado-arco", "candado-cuerpo", "disco-lavanda", "flecha", "girar", "qr", "teclado"},
    "personajes": {"pc-dormido"},
}


def abre(nombre):
    return Image.open(ORIGEN / f"{nombre}.png").convert("RGBA")


def sombra(img, dx, dy, difusa, fuerza, color=SOMBRA):
    """La silueta, corrida, difuminada y teñida. Medidas en unidades."""
    alfa = Image.new("L", img.size)
    alfa.paste(img.getchannel("A"), (round(dx * U), round(dy * U)))
    alfa = alfa.filter(ImageFilter.GaussianBlur(difusa * U)).point(lambda v: round(v * fuerza))
    capa = Image.new("RGBA", img.size, (*color, 0))
    capa.putalpha(alfa)
    return capa


def con_margen(img, margen):
    m = round(margen * U)
    lienzo = Image.new("RGBA", (img.width + 2 * m, img.height + 2 * m))
    lienzo.alpha_composite(img, (m, m))
    return lienzo


def pegada(img):
    """Un rasgo apoyado sobre la pantalla: su sombra corta viaja con él."""
    capa = sombra(img, 0.018, 0.030, 0.020, 0.36)
    capa.alpha_composite(img)
    return capa


def apoyada(img, margen=0.0, fuerza=1.0):
    """Una pieza sobre la pared: una sombra ancha y otra de contacto."""
    base = con_margen(img, margen) if margen else img
    capa = sombra(base, 0.09, 0.165, 0.13, 0.30 * fuerza)
    capa.alpha_composite(sombra(base, 0.016, 0.032, 0.030, 0.24 * fuerza))
    capa.alpha_composite(base)
    return capa


def guarda(img, ruta, calidad=90):
    ruta.parent.mkdir(parents=True, exist_ok=True)
    img.save(ruta, quality=calidad, method=6, alpha_quality=95)


def a_la_ventana(img, carpeta, nombre, calidad=90):
    if nombre not in SOLO_CELULAR[carpeta]:
        guarda(img, PUBLICO / carpeta / f"{nombre}.webp", calidad)


def limpia(carpeta, patron):
    for viejo in carpeta.glob(patron):
        viejo.unlink()


def cuadrada(img, lado, ocupa=1.0, fondo=(0, 0, 0, 0)):
    """Recortada al ras y centrada en un cuadrado; `ocupa`, qué parte llena."""
    x0, y0, x1, y1 = img.getchannel("A").point(lambda v: 255 if v > 2 else 0).getbbox()
    img = img.crop((x0, y0, x1, y1))
    k = lado * ocupa / max(img.size)
    chica = img.resize((max(1, round(img.width * k)), max(1, round(img.height * k))), Image.LANCZOS)
    lienzo = Image.new("RGBA", (lado, lado), fondo)
    lienzo.alpha_composite(chica, ((lado - chica.width) // 2, (lado - chica.height) // 2))
    return lienzo


def piezas():
    limpia(PUBLICO / "figuras", "*.webp")
    limpia(DIBUJOS, "pieza_*.webp")
    apoyadas = {"pc", "pc-dormido", "pc-ausente", "celular", "celular-dormido", "celular-ausente", "enchufe-izq", "enchufe-der", "candado-arco", "candado-cuerpo", "zeta"}
    for nombre, (ancho, alto, *_) in PIEZAS.items():
        img = abre(nombre)
        assert abs(img.width - ancho * U) < 2 and abs(img.height - alto * U) < 2, f"{nombre}: el lienzo no mide lo que dice escena.json"
        final = img if nombre in apoyadas else pegada(img)
        a_la_ventana(final, "figuras", nombre)
        guarda(final, DIBUJOS / f"pieza_{nombre.replace('-', '_')}.webp")
    # Las sombras van aparte: en claro son lavanda y suaves; en oscuro, casi negras y más fuertes.
    candado = abre("candado-arco")
    candado.alpha_composite(abre("candado-cuerpo"))
    for nombre, img in {"pc": abre("pc"), "celular": abre("celular"), "enchufe-izq": abre("enchufe-izq"), "enchufe-der": abre("enchufe-der"), "candado": candado}.items():
        base = con_margen(img, MARGEN)
        for tema, color, k in (("clara", SOMBRA, 1.0), ("oscura", (6, 4, 18), 1.9)):
            capa = sombra(base, 0.09, 0.165, 0.13, min(1, 0.30 * k), color)
            capa.alpha_composite(sombra(base, 0.016, 0.032, 0.030, min(1, 0.24 * k), color))
            chica = capa.resize((capa.width // 2, capa.height // 2), Image.LANCZOS)
            a_la_ventana(chica, "figuras", f"sombra-{nombre}-{tema}", 80)
            guarda(chica, DIBUJOS / f"pieza_sombra_{nombre.replace('-', '_')}_{tema}.webp", 80)


def iconos():
    limpia(PUBLICO / "iconos", "*.webp")
    limpia(DIBUJOS, "arcilla_*.webp")
    for ruta in sorted([*ORIGEN.glob("ic-*.png"), ORIGEN / "disco-lavanda.png", ORIGEN / "flecha.png", ORIGEN / "candado-arco.png", ORIGEN / "candado-cuerpo.png", ORIGEN / "hoja.png"]):
        nombre = ruta.stem.removeprefix("ic-")
        img = Image.open(ruta).convert("RGBA")
        img = (pegada(img) if nombre == "flecha" else img).resize((256, 256), Image.LANCZOS)
        a_la_ventana(img, "iconos", nombre)
        guarda(img, DIBUJOS / f"arcilla_{nombre.replace('-', '_')}.webp")


def enteras():
    limpia(PUBLICO / "personajes", "*.webp")
    for ruta in sorted([*ORIGEN.glob("entera-*.png"), ORIGEN / "pareja.png"]):
        nombre = ruta.stem.removeprefix("entera-")
        img = cuadrada(apoyada(Image.open(ruta).convert("RGBA"), 0.3), 512, 0.98)
        a_la_ventana(img, "personajes", nombre)
        if nombre != "pareja":
            # En los avisos mide 60 px o menos, y reducida por el navegador desde 512 se le rompe la boca.
            a_la_ventana(img.resize((120, 120), Image.LANCZOS), "personajes", f"{nombre}-chica")
        guarda(img, DIBUJOS / f"{nombre.replace('-', '_')}.webp")


def de_las_apps():
    ICONOS_PC.mkdir(parents=True, exist_ok=True)
    marca = abre("icono")
    # En tamaños mínimos solo se distingue una cara: la del PC, sin el pie.
    rostro = abre("entera-pc-feliz").crop((0, 0, round(3.9 * U), round((3.7 - 0.88) * U)))
    tamanos = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    capas = [cuadrada(rostro if t <= 32 else marca, t) for t in tamanos]
    capas[-1].save(ICONOS_PC / "icon.ico", sizes=[(t, t) for t in tamanos], append_images=capas[:-1])
    cuadrada(marca, 512, 0.96).save(ICONOS_PC / "icon.png")
    cuadrada(rostro, 32).save(ICONOS_PC / "32x32.png")
    cuadrada(marca, 128, 0.96).save(ICONOS_PC / "128x128.png")
    # Android: primer plano dentro de la zona segura (66 de 108).
    guarda(cuadrada(apoyada(marca, 0.3), 432, 0.60), DIBUJOS / "icono_primer_plano.webp", 92)

    def bandeja(cara, punto=None):
        lado = 256
        cuerpo = cuadrada(abre(f"entera-pc-{cara}").crop((0, 0, round(3.9 * U), round((3.7 - 0.88) * U))), lado)
        if punto:
            # Con un borde vacío alrededor se distingue sobre cualquier barra de tareas.
            d = ImageDraw.Draw(cuerpo)
            d.ellipse((lado - 122, lado - 122, lado + 6, lado + 6), fill=(0, 0, 0, 0))
            d.ellipse((lado - 108, lado - 108, lado - 6, lado - 6), fill=punto)
        return cuerpo.resize((32, 32), Image.LANCZOS)

    bandeja("despierto").save(ICONOS_PC / "bandeja-disponible.png")
    bandeja("feliz", "#45A892").save(ICONOS_PC / "bandeja-en-uso.png")
    bandeja("ausente").save(ICONOS_PC / "bandeja-sin-servicio.png")


def main():
    piezas(), iconos(), enteras(), de_las_apps()
    for nombre, carpeta, patron in (("piezas", PUBLICO / "figuras", "*"), ("iconos", PUBLICO / "iconos", "*"), ("figuras enteras", PUBLICO / "personajes", "*"), ("en Android", DIBUJOS, "*.webp")):
        todos = list(carpeta.glob(patron))
        print(f"{nombre}: {len(todos)}, {sum(f.stat().st_size for f in todos) / 1024:.0f} KB")


if __name__ == "__main__":
    main()
