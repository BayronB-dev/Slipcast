"""Modela y renderiza las figuras de Slipcast en arcilla pulida.

  blender --background --factory-startup --python generar.py -- --salida CARPETA
          [--solo pc,ic-bloquear] [--escala 200] [--muestras 96] [--lamina]

Todas las piezas están pegadas a la misma pared, vistas de frente, con la luz arriba a la izquierda. Así
las figuras, los iconos y los botones de la interfaz parecen del mismo material. Una unidad son `--escala`
píxeles. Cada pieza sale sola, con fondo transparente y sin sombra sobre la pared: las sombras y los tamaños
de las dos apps los pone design/figuras/exportar.py, y dónde va cada una lo dice design/escena.json.
"""
import argparse
import math
import os
import sys

import bpy
from mathutils import Vector

COLOR = {
    "azul": "#7B9BEC", "azul-hondo": "#5C7DDB",
    "mandarina": "#F8A272", "mandarina-honda": "#EC8350",
    "crema": "#FBF5EA", "crema-honda": "#E4DACB",
    "lavanda": "#AB9CE3", "lavanda-honda": "#8B7BCF",
    "menta": "#74CDB6", "menta-honda": "#45A892",
    "coral": "#F28C98", "coral-hondo": "#DC6C7C",
    "mantequilla": "#F9D58C", "mantequilla-honda": "#EDB65A",
    "gris": "#C9C7DA", "gris-hondo": "#A9A6C2",
    "tinta": "#34325A", "blanco": "#FFFFFF",
    "pantalla-pc": "#EDF1FB", "pantalla-celular": "#FBF1E4", "noche": "#8E84CC", "niebla": "#E3E1EC",
}


def lineal(hexa):
    c = [int(hexa[i:i + 2], 16) / 255 for i in (1, 3, 5)]
    return tuple(v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4 for v in c) + (1.0,)


_materiales = {}
_puntas = set()


def arcilla(color, brillo=0.0):
    """Lisa y satinada: sin huellas, con una luz ancha y algo de luz por dentro."""
    if (color, brillo) in _materiales:
        return _materiales[color, brillo]
    m = bpy.data.materials.new(f"arcilla-{color}")
    m.use_nodes = True
    n, l = m.node_tree.nodes, m.node_tree.links
    b, base = n["Principled BSDF"], lineal(COLOR[color])
    for entrada, valor in {
        "Roughness": 0.46 - 0.22 * brillo, "Specular IOR Level": 0.32 + 0.2 * brillo,
        "Coat Weight": 0.10 + 0.5 * brillo, "Coat Roughness": 0.34 - 0.2 * brillo,
        "Subsurface Weight": 0.30, "Subsurface Radius": (0.20, 0.13, 0.10), "Subsurface Scale": 0.35,
    }.items():
        b.inputs[entrada].default_value = valor
    # En los rincones el color se vuelve más hondo y más vivo, no gris.
    ao, rango, mezcla = n.new("ShaderNodeAmbientOcclusion"), n.new("ShaderNodeMapRange"), n.new("ShaderNodeMix")
    ao.samples, ao.inputs["Distance"].default_value = 12, 0.32
    rango.inputs["From Min"].default_value, rango.inputs["From Max"].default_value = 0.30, 0.95
    mezcla.data_type = "RGBA"
    hondo, claro = [e for e in mezcla.inputs if e.type == "RGBA"]
    hondo.default_value, claro.default_value = (*[v ** 1.45 for v in base[:3]], 1), base
    l.new(ao.outputs["AO"], rango.inputs["Value"])
    l.new(rango.outputs["Result"], mezcla.inputs[0])
    l.new(next(s for s in mezcla.outputs if s.type == "RGBA"), b.inputs["Base Color"])
    _materiales[color, brillo] = m
    return m


# --- Contornos ---

def suave(ancho, alto, radio, cx=0.0, cy=0.0, n=20, p=2.5):
    """Rectángulo con esquinas de curvatura continua, como un canto rodado."""
    pts, a, b = [], ancho / 2 - radio, alto / 2 - radio
    for sx, sy, cuarto in ((1, 1, 0), (-1, 1, 1), (-1, -1, 2), (1, -1, 3)):
        for i in range(n + 1):
            t = (cuarto + i / n) * math.pi / 2
            c, s = math.cos(t), math.sin(t)
            pts.append((cx + sx * a + radio * math.copysign(abs(c) ** (2 / p), c), cy + sy * b + radio * math.copysign(abs(s) ** (2 / p), s)))
    return pts


def disco(r, cx=0.0, cy=0.0, n=96, ry=None):
    return [(cx + r * math.cos(2 * math.pi * i / n), cy + (ry or r) * math.sin(2 * math.pi * i / n)) for i in range(n)]


def redondear(pts, r, n=8):
    out = []
    for i, b in enumerate(map(Vector, pts)):
        a, c = Vector(pts[i - 1]), Vector(pts[(i + 1) % len(pts)])
        u, v = a - b, c - b
        d = min(r, u.length * 0.49, v.length * 0.49)
        p, q = b + u.normalized() * d, b + v.normalized() * d
        for j in range(n + 1):
            t = j / n
            w = p * (1 - t) ** 2 + b * 2 * t * (1 - t) + q * t * t
            out.append((w.x, w.y))
    return out


def girado(pts, grados, cx=0.0, cy=0.0):
    c, s = math.cos(math.radians(grados)), math.sin(math.radians(grados))
    return [(cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c) for x, y in pts]


def arco(cx, cy, ancho, alto, n=9):
    """`alto` positivo cuelga, como una sonrisa."""
    return [(cx + ancho * (i / (n - 1) - 0.5), cy - alto * (1 - (2 * i / (n - 1) - 1) ** 2)) for i in range(n)]


def vuelta(cx, cy, r, desde, hasta, n=24):
    return [(cx + r * math.cos(math.radians(desde + (hasta - desde) * i / n)), cy + r * math.sin(math.radians(desde + (hasta - desde) * i / n))) for i in range(n + 1)]


# --- Piezas ---

def pulir(o, detalle):
    """Una sola piel fina y lisa: sin esto se marcan las líneas donde la cara plana se une al canto."""
    malla = bpy.data.meshes.new_from_object(o.evaluated_get(bpy.context.evaluated_depsgraph_get()))
    m = bpy.data.objects.new(o.name, malla)
    m.matrix_world = o.matrix_world
    bpy.context.scene.collection.objects.link(m)
    if not malla.materials:
        malla.materials.append(o.data.materials[0])
    bpy.data.objects.remove(o)
    piel, alisar = m.modifiers.new("piel", "REMESH"), m.modifiers.new("alisar", "SMOOTH")
    piel.mode, piel.voxel_size, piel.use_smooth_shade = "VOXEL", detalle, True
    alisar.factor, alisar.iterations = 0.5, 9
    return m


def losa(contornos, color, grosor=0.42, canto=0.15, z=0.0, brillo=0.0):
    """Pieza de cara plana y cantos redondos. El primer contorno es el de fuera; los demás, huecos."""
    if not isinstance(contornos[0][0], (list, tuple)):
        contornos = [contornos]
    c = bpy.data.curves.new("losa", "CURVE")
    c.dimensions, c.fill_mode = "2D", "BOTH"
    canto = min(canto, grosor / 2 - 0.001)
    c.bevel_depth, c.bevel_resolution, c.extrude, c.offset = canto, 8, grosor / 2 - canto, -canto
    for pts in contornos:
        s = c.splines.new("POLY")
        s.points.add(len(pts) - 1)
        for p, (x, y) in zip(s.points, pts):
            p.co = (x, y, 0, 1)
        s.use_cyclic_u, s.use_smooth = True, True
    o = bpy.data.objects.new("losa", c)
    o.data.materials.append(arcilla(color, brillo))
    o.location.z = z + grosor / 2
    bpy.context.scene.collection.objects.link(o)
    xs, ys = zip(*contornos[0])
    lado = max(max(xs) - min(xs), max(ys) - min(ys))
    return pulir(o, max(0.0045, min(0.016, lado / 170, grosor / 9)))


def cuenta(r, color, x=0.0, y=0.0, z=0.0, ry=None, rz=None, brillo=0.0):
    bpy.ops.mesh.primitive_uv_sphere_add(segments=64, ring_count=40, radius=1, location=(x, y, z))
    o = bpy.context.object
    o.scale = (r, ry or r, rz or r)
    bpy.ops.object.shade_smooth()
    o.data.materials.append(arcilla(color, brillo))
    return o


def rollo(puntos, radio, color, z=0.0, brillo=0.0):
    """Cordón de puntas redondas que pasa por los puntos."""
    c = bpy.data.curves.new("rollo", "CURVE")
    c.dimensions, c.bevel_depth, c.bevel_resolution, c.resolution_u = "3D", radio, 14, 18
    c.use_fill_caps = True  # sin tapas, donde se juntan dos se ve el hueco por dentro
    s = c.splines.new("BEZIER")
    s.bezier_points.add(len(puntos) - 1)
    for p, (x, y) in zip(s.bezier_points, puntos):
        p.co = (x, y, 0)
        p.handle_left_type = p.handle_right_type = "AUTO"
    o = bpy.data.objects.new("rollo", c)
    o.data.materials.append(arcilla(color, brillo))
    o.location.z = z
    bpy.context.scene.collection.objects.link(o)
    for x, y in (puntos[0], puntos[-1]):
        # Donde se juntan dos cordones basta una punta: dos iguales en el mismo sitio se tapan la luz.
        punta = tuple(round(v, 3) for v in (x, y, z, radio))
        if punta not in _puntas:
            _puntas.add(punta)
            cuenta(radio, color, x, y, z, brillo=brillo)
    return o


def recta(ax, ay, bx, by, radio, color, z=0.0, brillo=0.0):
    return rollo([(ax, ay), ((ax + bx) / 2, (ay + by) / 2), (bx, by)], radio, color, z, brillo)


# --- Las dos figuras ---

ASPECTO = {  # marco, marco hondo, pantalla del PC, pantalla del celular
    "despierto": (None, None, "pantalla-pc", "pantalla-celular"),
    "dormido": ("lavanda", "lavanda-honda", "noche", "noche"),
    "ausente": ("gris", "gris-hondo", "niebla", "niebla"),
}


def pc(aspecto="despierto"):
    """Monitor: marco con la pantalla hundida, barbilla, cuello y base. El centro es el del marco."""
    marco, hondo, pantalla, _ = ASPECTO[aspecto]
    marco, hondo = marco or "azul", hondo or "azul-hondo"
    losa(suave(2.05, 0.40, 0.19, 0, -1.86), hondo, 0.62, 0.17)
    losa(suave(0.70, 0.80, 0.16, 0, -1.45), "crema", 0.40, 0.14)
    losa([suave(3.60, 2.60, 0.50), suave(3.00, 1.78, 0.30, 0, 0.17)], marco, 0.66, 0.17, 0.10)
    losa(suave(3.10, 1.90, 0.32, 0, 0.17), pantalla, 0.40, 0.04, 0.10)
    losa(suave(0.62, 0.105, 0.05, 0, -0.98), hondo, 0.10, 0.045, 0.72)


def celular(aspecto="despierto"):
    marco, hondo, _, pantalla = ASPECTO[aspecto]
    marco, hondo = marco or "mandarina", hondo or "mandarina-honda"
    for s in (-1, 1):
        losa(suave(0.46, 0.34, 0.165, s * 0.34, -1.52), hondo, 0.56, 0.16)
    losa(suave(0.13, 0.46, 0.06, 0.86, 0.62), hondo, 0.24, 0.06, 0.18)
    losa([suave(1.66, 2.96, 0.44), suave(1.28, 2.42, 0.28)], marco, 0.62, 0.16, 0.08)
    losa(suave(1.36, 2.52, 0.30), pantalla, 0.38, 0.04, 0.08)
    losa(suave(0.42, 0.13, 0.062, 0, 1.02), marco, 0.10, 0.045, 0.44)


# Rasgos al tamaño de la cara del PC; la del celular los usa a escala.
E = 1.42


def ojo(x=0.0, y=0.0, e=E, z=0.02):
    cuenta(0.115 * e, "tinta", x, y, z, ry=0.155 * e, rz=0.075 * e, brillo=1.0)
    cuenta(0.034 * e, "blanco", x - 0.036 * e, y + 0.062 * e, z + 0.066 * e, rz=0.014 * e, brillo=0.6)


def ojo_feliz(x=0.0, y=0.0, e=E, z=0.06):
    rollo(arco(x, y - 0.05 * e, 0.25 * e, -0.12 * e), 0.040 * e, "tinta", z, 0.8)


def ojo_cerrado(x=0.0, y=0.0, e=E, z=0.06):
    rollo(arco(x, y + 0.05 * e, 0.25 * e, 0.09 * e), 0.040 * e, "tinta", z, 0.8)


def ceja(lado, x=0.0, y=0.0, e=E, z=0.06):
    rollo([(x + lado * 0.10 * e, y - 0.040 * e), (x, y + 0.012 * e), (x - lado * 0.095 * e, y + 0.050 * e)], 0.032 * e, "tinta", z, 0.8)


def boca(tipo, x=0.0, y=0.0, e=E, z=0.05):
    if tipo == "sonrisa":
        rollo(arco(x, y + 0.05 * e, 0.27 * e, 0.10 * e), 0.036 * e, "tinta", z, 0.8)
    elif tipo == "triste":
        rollo(arco(x, y - 0.045 * e, 0.23 * e, -0.075 * e), 0.036 * e, "tinta", z, 0.8)
    elif tipo == "recta":
        recta(x - 0.085 * e, y, x + 0.085 * e, y, 0.036 * e, "tinta", z, 0.8)
    elif tipo == "o":
        cuenta(0.055 * e, "tinta", x, y, z - 0.03, ry=0.066 * e, rz=0.04 * e, brillo=0.8)
    elif tipo == "bostezo":
        cuenta(0.088 * e, "tinta", x, y, z - 0.03, ry=0.112 * e, rz=0.05 * e, brillo=0.6)
        cuenta(0.052 * e, "coral", x, y - 0.050 * e, z + 0.030 * e, ry=0.036 * e, rz=0.018 * e)
    elif tipo == "abierta":
        borde = [(x + 0.15 * e * math.cos(math.pi + math.pi * i / 30), y + 0.08 * e + 0.17 * e * math.sin(math.pi + math.pi * i / 30)) for i in range(31)]
        losa(redondear(borde, 0.03 * e, 3), "tinta", 0.07, 0.03, z - 0.05, 0.5)
        cuenta(0.075 * e, "coral", x, y - 0.025 * e, z + 0.005, ry=0.045 * e, rz=0.022 * e)


def mejilla(x=0.0, y=0.0, e=E, z=0.0):
    losa(disco(0.105 * e, x, y, 72, ry=0.072 * e), "coral", 0.06, 0.028, z)


CARAS = {  # ojo izquierdo, ojo derecho, boca, cejas, hacia dónde mira
    "despierto": ("abierto", "abierto", "sonrisa", False, 0), "feliz": ("feliz", "feliz", "abierta", False, 0),
    "dormido": ("cerrado", "cerrado", "o", False, 0), "despertando": ("abierto", "cerrado", "bostezo", False, 0),
    "ausente": ("abierto", "abierto", "recta", False, 0.07), "preocupado": ("abierto", "abierto", "triste", True, 0),
}


def entera(quien, cara):
    """La figura con su cara puesta: para avisos pequeños, el instalador y los iconos."""
    aspecto = cara if cara in ASPECTO else "despierto"
    if quien == "pc":
        pc(aspecto)
        e, dx, yo, yb, mx, z, luz = E, 0.525, 0.298, -0.043, 0.852, 0.50, (1.32, -0.98, 0.76)
    else:
        celular(aspecto)
        e, dx, yo, yb, mx, z, luz = 1.0, 0.25, 0.21, -0.03, 0.42, 0.46, None
    izq, der, b, cejas, mira = CARAS[cara]
    for lado, tipo in ((-1, izq), (1, der)):
        x = lado * dx + mira * e
        {"abierto": ojo, "feliz": ojo_feliz, "cerrado": ojo_cerrado}[tipo](x, yo, e, z + (0.02 if tipo == "abierto" else 0.05))
        if cejas:
            ceja(lado, lado * dx, yo + 0.245 * e, e, z + 0.05)
        mejilla(lado * mx, yb, e, z)
    boca(b, 0, yb, e, z + 0.05)
    if luz:
        color = {"dormido": "gris", "ausente": "gris", "despertando": "mantequilla", "preocupado": "coral"}.get(cara, "menta")
        cuenta(0.085, color, *luz, rz=0.06, brillo=0.6)


# --- El cable y el candado ---

def enchufe(lado=-1):
    """`lado`: hacia dónde mira la punta."""
    losa(suave(0.16, 0.20, 0.05, lado * 0.26, 0), "gris", 0.16, 0.05, 0.09)
    losa(suave(0.42, 0.34, 0.12), "crema", 0.34, 0.12)


def candado_arco():
    rollo([(-0.33, -0.10), (-0.33, 0.34), (-0.20, 0.61), (0, 0.69), (0.20, 0.61), (0.33, 0.34), (0.33, -0.10)], 0.135, "crema", 0.22)


def candado_cuerpo():
    losa(suave(1.26, 0.98, 0.26, 0, -0.28), "menta", 0.54, 0.17)
    losa(disco(0.125, 0, -0.20, 48), "menta-honda", 0.06, 0.028, 0.515)
    losa(suave(0.12, 0.30, 0.058, 0, -0.40), "menta-honda", 0.06, 0.028, 0.514)


# --- Iconos ---

def ficha(color):
    losa(disco(0.80, n=140), color, 0.46, 0.17)


CIMA = 0.50  # altura de los signos sobre una ficha
TRAZO = 0.085


def flecha(z=CIMA):
    """Una vuelta como las agujas del reloj, con la punta arriba a la derecha."""
    rollo(vuelta(0, 0, 0.38, 330, 46, 22), TRAZO, "crema", z)
    a = math.radians(46)
    p, t, n = Vector((0.38 * math.cos(a), 0.38 * math.sin(a))), Vector((math.sin(a), -math.cos(a))), Vector((math.cos(a), math.sin(a)))
    punta = p + t * 0.12
    for lado in (1, -1):
        cola = punta - t * 0.22 + n * 0.23 * lado
        recta(punta.x, punta.y, cola.x, cola.y, TRAZO, "crema", z)


def ic_apagar():
    ficha("coral")
    rollo(vuelta(0, -0.04, 0.38, 130, 410), TRAZO, "crema", CIMA)
    recta(0, 0.08, 0, 0.44, TRAZO, "crema", CIMA + 0.02)


def ic_mas():
    ficha("menta")
    recta(-0.37, 0, 0.37, 0, TRAZO, "crema", CIMA), recta(0, -0.37, 0, 0.37, TRAZO, "crema", CIMA)


def ic_ok():
    ficha("menta")
    recta(-0.35, 0.00, -0.09, -0.26, 0.095, "crema", CIMA), recta(-0.09, -0.26, 0.38, 0.27, 0.095, "crema", CIMA)


def ic_alerta():
    ficha("mantequilla")
    recta(0, 0.38, 0, -0.04, 0.095, "tinta", CIMA, 0.3), cuenta(0.105, "tinta", 0, -0.37, CIMA, rz=0.09, brillo=0.3)


def ic_puntero():
    ficha("azul")
    punta = [(-0.30, 0.50), (-0.30, -0.38), (-0.09, -0.19), (0.06, -0.52), (0.24, -0.44), (0.10, -0.12), (0.38, -0.09)]
    losa(redondear(punta, 0.07), "crema", 0.20, 0.07, 0.40)


def ic_ajustes():
    pts = []
    for i in range(8):
        for da, r in ((-0.31, 0.60), (-0.205, 0.84), (0.205, 0.84), (0.31, 0.60)):
            a = 2 * math.pi * i / 8 + da
            pts.append((r * math.cos(a), r * math.sin(a)))
    losa([redondear(pts, 0.11), disco(0.27, n=72)], "azul", 0.44, 0.105)
    losa(disco(0.32, n=72), "azul-hondo", 0.16, 0.03)


def ic_despertar():
    for i in range(8):
        losa(girado(suave(0.17, 0.30, 0.08, 0, 0.70), i * 45), "mantequilla-honda", 0.24, 0.08, 0.06)
    losa(disco(0.46), "mantequilla", 0.50, 0.17)


def ic_archivo():
    losa(redondear([(-0.78, -0.58), (-0.78, 0.62), (-0.20, 0.62), (-0.04, 0.42), (0.74, 0.42), (0.74, -0.58)], 0.16), "mantequilla", 0.30, 0.12)
    losa(suave(1.12, 0.80, 0.12, 0, 0.10), "crema", 0.16, 0.07, 0.26)
    for i, w in enumerate((0.72, 0.50)):
        losa(suave(w, 0.07, 0.034, -0.36 + w / 2, 0.32 - i * 0.15), "lavanda", 0.07, 0.033, 0.39)
    losa(suave(1.62, 0.86, 0.20, 0, -0.26), "mandarina", 0.30, 0.14, 0.34)


def hoja():
    losa(redondear([(-0.50, -0.64), (-0.50, 0.64), (0.22, 0.64), (0.50, 0.36), (0.50, -0.64)], 0.13), "crema", 0.24, 0.10)
    losa(redondear([(0.20, 0.66), (0.20, 0.34), (0.52, 0.34)], 0.07), "lavanda", 0.12, 0.045, 0.20)
    for i, w in enumerate((0.62, 0.62, 0.40)):
        losa(suave(w, 0.085, 0.04, -0.31 + w / 2, 0.10 - i * 0.20), "lavanda", 0.08, 0.038, 0.21)


def ic_teclado():
    losa(suave(1.74, 1.10, 0.26), "crema", 0.42, 0.16)
    for i, color in enumerate(("azul", "azul", "coral", "azul", "azul", "menta", "azul", "azul")):
        losa(suave(0.265, 0.235, 0.075, -0.525 + i % 4 * 0.35, 0.27 - i // 4 * 0.31), color, 0.14, 0.06, 0.38)
    losa(suave(0.86, 0.20, 0.09, 0, -0.33), "azul", 0.14, 0.06, 0.38)


def ic_cable():
    rollo([(0, -0.30), (0.02, -0.60), (0.26, -0.80), (0.62, -0.74)], 0.105, "menta", 0.18)
    losa(suave(0.44, 0.42, 0.07, 0, 0.60), "gris", 0.20, 0.06, 0.10)
    for s in (-1, 1):
        losa(suave(0.085, 0.10, 0.03, s * 0.10, 0.66), "gris-hondo", 0.04, 0.018, 0.29)
    losa(suave(0.74, 0.86, 0.20, 0, 0.03), "crema", 0.42, 0.16)
    losa(suave(0.30, 0.10, 0.048, 0, -0.10), "azul", 0.08, 0.038, 0.40)


def ic_desconectar():
    rollo([(-0.52, 0.02), (-0.74, -0.06), (-0.80, -0.36), (-0.56, -0.62)], 0.10, "gris", 0.18)
    for s in (-1, 1):
        losa(suave(0.22, 0.10, 0.045, -0.02, 0.02 + s * 0.11), "gris-hondo", 0.12, 0.045, 0.14)
    losa(suave(0.46, 0.56, 0.17, -0.32, 0.02), "crema", 0.40, 0.15)
    losa(suave(0.42, 0.90, 0.17, 0.54, 0.02), "coral", 0.44, 0.16)
    for a, l in ((68, 0.24), (90, 0.28), (112, 0.24)):
        c, s = math.cos(math.radians(a)), math.sin(math.radians(a))
        recta(0.12 + 0.44 * c, 0.10 + 0.44 * s, 0.12 + (0.44 + l) * c, 0.10 + (0.44 + l) * s, 0.052, "mantequilla", 0.16)


def ic_qr():
    losa(suave(1.60, 1.60, 0.30), "crema", 0.42, 0.16)
    for x, y in ((-0.40, 0.40), (0.40, 0.40), (-0.40, -0.40)):
        losa([suave(0.50, 0.50, 0.13, x, y), suave(0.27, 0.27, 0.07, x, y)], "tinta", 0.11, 0.045, 0.39)
        losa(suave(0.15, 0.15, 0.05, x, y), "coral" if x > 0 else "tinta", 0.11, 0.045, 0.39)
    for x, y, color in ((0.24, -0.24, "azul"), (0.55, -0.24, "tinta"), (0.395, -0.395, "menta"), (0.24, -0.55, "tinta"), (0.55, -0.55, "azul")):
        losa(suave(0.145, 0.145, 0.045, x, y), color, 0.11, 0.045, 0.39)


def ic_girar():
    losa([girado(suave(0.68, 1.16, 0.20), -32), girado(suave(0.46, 0.88, 0.11), -32)], "mandarina", 0.42, 0.105)
    losa(girado(suave(0.52, 0.94, 0.13), -32), "pantalla-celular", 0.24, 0.03, 0.04)
    for medio in (0, 180):
        a = math.radians(medio + 96)
        rollo(vuelta(0, 0, 0.74, medio + 98, medio + 158, 12), 0.068, "azul", 0.20)
        p, t, n = Vector((0.74 * math.cos(a), 0.74 * math.sin(a))), Vector((math.sin(a), -math.cos(a))), Vector((math.cos(a), math.sin(a)))
        punta = p + t * 0.06
        for lado in (1, -1):
            cola = punta - t * 0.15 + n * 0.13 * lado
            recta(punta.x, punta.y, cola.x, cola.y, 0.068, "azul", 0.20)


def ic_sonido():
    losa(redondear([(-0.74, -0.26), (-0.74, 0.26), (-0.42, 0.26), (0.02, 0.62), (0.02, -0.62), (-0.42, -0.26)], 0.13), "azul", 0.46, 0.15)
    for r in (0.34, 0.66):
        rollo(vuelta(0.10, 0, r, -46, 46, 14), 0.082, "lavanda", 0.20)


def ic_permisos():
    borde = [(0, 0.80), (0.36, 0.66), (0.68, 0.58), (0.66, 0.04), (0.44, -0.46), (0, -0.82), (-0.44, -0.46), (-0.66, 0.04), (-0.68, 0.58), (-0.36, 0.66)]
    losa(redondear(borde, 0.24, 10), "menta", 0.48, 0.17)
    recta(-0.29, 0.02, -0.07, -0.20, 0.085, "crema", 0.51), recta(-0.07, -0.20, 0.32, 0.26, 0.085, "crema", 0.51)


def ic_camara():
    losa(suave(0.56, 0.36, 0.12, -0.18, 0.46), "lavanda-honda", 0.34, 0.12)
    losa(suave(1.66, 1.12, 0.28, 0, -0.08), "lavanda", 0.48, 0.17)
    losa([disco(0.42, 0, -0.08), disco(0.27, 0, -0.08, 72)], "crema", 0.20, 0.075, 0.42)
    cuenta(0.27, "tinta", 0, -0.08, 0.46, rz=0.09, brillo=1.0), cuenta(0.065, "blanco", -0.09, 0.02, 0.545, rz=0.02, brillo=0.6)
    cuenta(0.07, "coral", 0.60, 0.26, 0.48, rz=0.05, brillo=0.5)


def ic_wifi():
    for r in (0.42, 0.76, 1.10):
        rollo(vuelta(0, -0.56, r, 46, 134, 18), 0.115, "azul", 0.18)
    cuenta(0.17, "azul-hondo", 0, -0.54, 0.16, rz=0.16, brillo=0.2)


def ic_internet():
    ficha("azul")
    for pts in ([(0.40 * math.cos(math.radians(a)) * 0.62, 0.52 * math.sin(math.radians(a))) for a in range(-90, 91, 15)],
                [(-0.40 * math.cos(math.radians(a)) * 0.62, 0.52 * math.sin(math.radians(a))) for a in range(-90, 91, 15)]):
        rollo(pts, 0.050, "crema", 0.48)
    rollo(vuelta(0, 0, 0.52, 0, 180, 24), 0.050, "crema", 0.48), rollo(vuelta(0, 0, 0.52, 180, 360, 24), 0.050, "crema", 0.48)
    recta(-0.50, 0, 0.50, 0, 0.050, "crema", 0.48)


def ic_olvidar():
    losa(redondear([(-0.54, 0.36), (0.54, 0.36), (0.43, -0.80), (-0.43, -0.80)], 0.17), "coral", 0.42, 0.15)
    for x in (-0.20, 0.0, 0.20):
        recta(x, 0.06, x * 0.88, -0.50, 0.047, "crema", 0.42)
    losa([suave(0.52, 0.34, 0.13, 0, 0.62), suave(0.28, 0.18, 0.06, 0, 0.62)], "crema", 0.26, 0.055, 0.06)
    losa(suave(1.36, 0.27, 0.12, 0, 0.45), "crema", 0.46, 0.13)


def ic_lapiz():
    g = lambda pts: girado(pts, -45)
    losa(g(redondear([(-0.20, -0.60), (0.20, -0.60), (0.04, -0.98), (-0.04, -0.98)], 0.045)), "crema-honda", 0.32, 0.10, 0.02)
    losa(g(redondear([(-0.075, -0.82), (0.075, -0.82), (0.03, -1.00), (-0.03, -1.00)], 0.03)), "tinta", 0.24, 0.06, 0.07)
    losa(g(suave(0.46, 1.10, 0.10, 0, -0.04)), "mantequilla", 0.38, 0.13)
    losa(g(suave(0.46, 0.20, 0.06, 0, 0.54)), "gris", 0.40, 0.09), losa(g(suave(0.46, 0.32, 0.15, 0, 0.78)), "coral", 0.38, 0.14)


def ic_campana():
    cuenta(0.17, "crema-honda", 0, -0.66, 0.16, rz=0.14)
    lado = [(0.17, 0.62), (0.40, 0.42), (0.47, 0.08), (0.52, -0.26), (0.62, -0.46)]
    losa(redondear([*lado, *[(-x, y) for x, y in reversed(lado)]], 0.20, 10), "coral", 0.48, 0.17)
    losa(suave(1.52, 0.30, 0.145, 0, -0.46), "coral", 0.54, 0.145), cuenta(0.13, "coral", 0, 0.70, 0.22, rz=0.12)


def ic_bateria():
    losa(suave(0.20, 0.44, 0.09, 0.80, 0), "crema-honda", 0.26, 0.09, 0.04)
    losa([suave(1.52, 0.96, 0.24, -0.06, 0), suave(1.20, 0.64, 0.13, -0.06, 0)], "crema", 0.46, 0.12)
    losa(suave(1.26, 0.70, 0.15, -0.06, 0), "gris-hondo", 0.18, 0.03)
    for i in range(3):
        losa(suave(0.32, 0.54, 0.10, -0.44 + i * 0.38, 0), "menta", 0.26, 0.09, 0.14)


def ic_calidad():
    for y, x, color in ((0.52, 0.22, "coral"), (0.0, -0.30, "azul"), (-0.52, 0.34, "menta")):
        recta(-0.76, y, 0.76, y, 0.085, "crema-honda", 0.10), cuenta(0.215, color, x, y, 0.18, rz=0.17, brillo=0.2)


def ic_datos():
    for x, h, color in ((-0.50, 0.66, "lavanda"), (0.0, 1.22, "azul"), (0.50, 0.92, "menta")):
        losa(suave(0.38, h, 0.11, x, -0.56 + h / 2), color, 0.42, 0.11)
    losa(suave(1.70, 0.19, 0.09, 0, -0.66), "crema", 0.50, 0.09)


def zeta():
    recta(-0.24, 0.26, 0.24, 0.26, 0.075, "lavanda", 0.1), recta(0.24, 0.26, -0.24, -0.26, 0.075, "lavanda", 0.1), recta(-0.24, -0.26, 0.24, -0.26, 0.075, "lavanda", 0.1)


def poner(hacer, x, y, escala=1.0, z=0.0):
    """Hace una pieza y la coloca en otro sitio."""
    antes = set(bpy.data.objects)
    hacer()
    ancla = bpy.data.objects.new("ancla", None)
    bpy.context.scene.collection.objects.link(ancla)
    for o in set(bpy.data.objects) - antes - {ancla}:
        o.parent = ancla
    ancla.location, ancla.scale = (x, y, z), (escala,) * 3


def pareja():
    """Los dos juntos y unidos: bienvenida."""
    poner(lambda: entera("pc", "feliz"), -1.15, 0.42), poner(lambda: entera("celular", "feliz"), 2.02, -0.10)
    rollo([(0.25, -1.44), (0.52, -1.47), (0.84, -2.05), (1.42, -2.32), (1.94, -2.05), (2.02, -1.50)], 0.118, "menta", 0.2)
    poner(lambda: enchufe(-1), 0.05, -1.44, z=0.06)


def icono():
    """El de la app: la cara del PC con el celular delante."""
    marco = [suave(3.60, 2.86, 0.62), suave(2.94, 2.20, 0.40)]
    losa(marco, "azul", 0.66, 0.19, 0.10), losa(suave(3.06, 2.32, 0.42), "pantalla-pc", 0.40, 0.04, 0.10)
    for s in (-1, 1):
        ojo_feliz(s * 0.56 - 0.24, 0.32, 1.75, 0.55)
        mejilla(s * 0.94 - 0.24, -0.10, 1.6, 0.50)
    boca("abierta", -0.24, -0.12, 1.75, 0.55)
    poner(lambda: entera("celular", "feliz"), 1.42, -0.92, 0.74, 0.62)


def en_ficha(color, signo):
    return lambda: (ficha(color), signo())


ICONO = (1.9, 1.9, 0.0, 0.0)
FIGURA = {"pc": (3.9, 3.7, 0.0, -0.40), "celular": (2.1, 3.4, 0.0, -0.12)}
# nombre -> (cómo se hace, ancho, alto y centro de su lienzo en unidades)
PIEZAS = {
    **{f"pc{'' if a == 'despierto' else '-' + a}": (lambda a=a: pc(a), *FIGURA["pc"]) for a in ASPECTO},
    **{f"celular{'' if a == 'despierto' else '-' + a}": (lambda a=a: celular(a), *FIGURA["celular"]) for a in ASPECTO},
    "ojo": (ojo, 0.50, 0.60, 0, 0), "ojo-feliz": (ojo_feliz, 0.60, 0.50, 0, 0), "ojo-cerrado": (ojo_cerrado, 0.60, 0.50, 0, 0),
    "ceja-izq": (lambda: ceja(-1), 0.50, 0.34, 0, 0), "ceja-der": (lambda: ceja(1), 0.50, 0.34, 0, 0),
    **{n: (lambda t=t: boca(t), 0.60, 0.50, 0, 0) for n, t in (("boca-sonrisa", "sonrisa"), ("boca-abierta", "abierta"), ("boca-o", "o"), ("boca-triste", "triste"), ("boca-recta", "recta"), ("boca-bostezo", "bostezo"))},
    "mejilla": (mejilla, 0.44, 0.34, 0, 0),
    **{n: (lambda c=c: cuenta(0.085, c, 0, 0, 0, rz=0.06, brillo=0.6), 0.26, 0.26, 0, 0) for n, c in (("luz", "menta"), ("luz-apagada", "gris"), ("luz-ambar", "mantequilla"), ("luz-coral", "coral"))},
    "enchufe-izq": (lambda: enchufe(-1), 0.90, 0.60, -0.06, 0), "enchufe-der": (lambda: enchufe(1), 0.90, 0.60, 0.06, 0),
    "candado-arco": (candado_arco, *ICONO), "candado-cuerpo": (candado_cuerpo, *ICONO), "zeta": (zeta, 0.80, 0.80, 0, 0),
    "disco-lavanda": (lambda: ficha("lavanda"), *ICONO), "flecha": (lambda: flecha(0.10), *ICONO), "hoja": (hoja, *ICONO),
    "ic-bloquear": (lambda: (candado_arco(), candado_cuerpo()), *ICONO), "ic-reiniciar": (en_ficha("lavanda", flecha), *ICONO),
    **{"ic-" + n: (globals()["ic_" + n], *ICONO) for n in (
        "apagar", "mas", "ok", "alerta", "puntero", "ajustes", "despertar", "archivo", "teclado", "cable", "desconectar", "qr", "girar",
        "sonido", "permisos", "camara", "wifi", "internet", "olvidar", "lapiz", "campana", "bateria", "calidad", "datos")},
    "pareja": (pareja, 6.6, 5.0, 0, 0), "icono": (icono, 4.9, 4.9, 0.16, -0.36),
    **{f"entera-pc-{c}": (lambda c=c: entera("pc", c), *FIGURA["pc"]) for c in CARAS},
    **{f"entera-celular-{c}": (lambda c=c: entera("celular", c), *FIGURA["celular"]) for c in CARAS if c != "despertando"},
}


def escena(ancho, alto, cx, cy, escala, muestras):
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    _materiales.clear(), _puntas.clear()
    sc = bpy.context.scene
    sc.render.engine = "CYCLES"
    sc.cycles.samples, sc.cycles.use_denoising, sc.cycles.max_bounces = muestras, True, 8
    try:
        prefs = bpy.context.preferences.addons["cycles"].preferences
        prefs.compute_device_type = "OPTIX"
        prefs.get_devices()
        for d in prefs.devices:
            d.use = d.type == "OPTIX"
        sc.cycles.device = "GPU"
    except Exception as error:
        print("Sin GPU, se usa la CPU:", error)
    sc.render.resolution_x, sc.render.resolution_y = round(ancho * escala), round(alto * escala)
    sc.render.film_transparent = True
    sc.render.image_settings.file_format, sc.render.image_settings.color_mode = "PNG", "RGBA"
    sc.view_settings.view_transform, sc.view_settings.look, sc.view_settings.exposure = "Standard", "None", -0.10
    sc.world = bpy.data.worlds.new("mundo")
    sc.world.use_nodes = True
    fondo = sc.world.node_tree.nodes["Background"]
    fondo.inputs[0].default_value, fondo.inputs[1].default_value = (0.92, 0.91, 1.0, 1), 0.60

    def luz(sitio, energia, tamano, color, sombra):
        d = bpy.data.lights.new("luz", "AREA")
        d.energy, d.size, d.color, d.use_shadow = energia, tamano, color, sombra
        o = bpy.data.objects.new("luz", d)
        sc.collection.objects.link(o)
        # La luz viaja con la pieza: todas quedan iluminadas igual.
        o.location = (cx + sitio[0], cy + sitio[1], sitio[2])
        o.rotation_euler = (Vector((cx, cy, 0)) - o.location).to_track_quat("-Z", "Y").to_euler()

    luz((-10, 12, 17), 3700, 13, (1.0, 0.975, 0.94), True)
    luz((12, -10, 9), 420, 12, (1.0, 0.86, 0.92), False)
    cam = bpy.data.cameras.new("camara")
    cam.type, cam.ortho_scale, cam.clip_end = "ORTHO", max(ancho, alto), 100
    o = bpy.data.objects.new("camara", cam)
    sc.collection.objects.link(o)
    o.location, sc.camera = (cx, cy, 30), o


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--salida", required=True)
    p.add_argument("--solo", default="")
    p.add_argument("--escala", type=float, default=200)
    p.add_argument("--muestras", type=int, default=96)
    a = p.parse_args(sys.argv[sys.argv.index("--") + 1:])
    os.makedirs(a.salida, exist_ok=True)
    for nombre in a.solo.split(",") if a.solo else PIEZAS:
        hacer, ancho, alto, cx, cy = PIEZAS[nombre]
        escena(ancho, alto, cx, cy, a.escala, a.muestras)
        hacer()
        bpy.context.scene.render.filepath = os.path.join(a.salida, nombre + ".png")
        bpy.ops.render.render(write_still=True)
        print("LISTO", nombre)


main()
