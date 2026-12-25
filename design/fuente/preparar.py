"""Reduce Google Sans Flex (OFL) a lo que usa Slipcast: redondez máxima, solo el
eje de peso y los caracteres latinos. Se renombra porque es una versión modificada.

Uso: python preparar.py GoogleSansFlex.ttf RAIZ_DEL_PROYECTO
"""
import io
import sys
from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

origen, raiz = sys.argv[1:3]
f = instancer.instantiateVariableFont(TTFont(origen), {"opsz": 18, "wdth": 100, "slnt": 0, "ROND": 100, "wght": (400, 750)})
# El recorte necesita releer las tablas ya instanciadas.
memoria = io.BytesIO()
f.save(memoria)
memoria.seek(0)
f = TTFont(memoria)
op = subset.Options(layout_features=["*"], name_IDs=["*"], notdef_outline=True, drop_tables=["DSIG"])
s = subset.Subsetter(op)
s.populate(unicodes=[*range(0x20, 0x7F), *range(0xA0, 0x180), 0x2010, 0x2011, 0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2026, 0x202F, 0x20AC, 0x2190, 0x2191, 0x2192, 0x2193, 0x21E7, 0x2212])
s.subset(f)
for n in f["name"].names:
    if n.nameID in (1, 16):
        n.string = "Slipcast Redonda"
    elif n.nameID == 4:
        n.string = "Slipcast Redonda"
    elif n.nameID == 6:
        n.string = "MirrorRedonda"
f.save(f"{raiz}/android/app/src/main/res/font/mirror_redonda.ttf")
try:
    f.flavor = "woff2"
    f.save(f"{raiz}/desktop/src/estilo/mirror-redonda.woff2")
    print("woff2 listo")
except ImportError:
    f.flavor = None
    f.save(f"{raiz}/desktop/src/estilo/mirror-redonda.ttf")
    print("sin brotli: se usa ttf en la web")
falta = [c for c in "áéíóúüñÁÉÍÓÚÜÑ¿¡«»—…€°" if ord(c) not in TTFont(f"{raiz}/android/app/src/main/res/font/mirror_redonda.ttf").getBestCmap()]
print("faltan en español:", falta or "ninguno")
