// Generado desde design/escena.json. No editar a mano.
export const STAGE = {
  "piezas": {
    "pc": [
      3.9,
      3.7,
      0,
      0.4
    ],
    "pc-dormido": [
      3.9,
      3.7,
      0,
      0.4
    ],
    "pc-ausente": [
      3.9,
      3.7,
      0,
      0.4
    ],
    "celular": [
      2.1,
      3.4,
      0,
      0.12
    ],
    "celular-dormido": [
      2.1,
      3.4,
      0,
      0.12
    ],
    "celular-ausente": [
      2.1,
      3.4,
      0,
      0.12
    ],
    "ojo": [
      0.5,
      0.6,
      0,
      0
    ],
    "ojo-feliz": [
      0.6,
      0.5,
      0,
      0
    ],
    "ojo-cerrado": [
      0.6,
      0.5,
      0,
      0
    ],
    "ceja-izq": [
      0.5,
      0.34,
      0,
      0
    ],
    "ceja-der": [
      0.5,
      0.34,
      0,
      0
    ],
    "boca-sonrisa": [
      0.6,
      0.5,
      0,
      0
    ],
    "boca-abierta": [
      0.6,
      0.5,
      0,
      0
    ],
    "boca-o": [
      0.6,
      0.5,
      0,
      0
    ],
    "boca-triste": [
      0.6,
      0.5,
      0,
      0
    ],
    "boca-recta": [
      0.6,
      0.5,
      0,
      0
    ],
    "boca-bostezo": [
      0.6,
      0.5,
      0,
      0
    ],
    "mejilla": [
      0.44,
      0.34,
      0,
      0
    ],
    "luz": [
      0.26,
      0.26,
      0,
      0
    ],
    "luz-apagada": [
      0.26,
      0.26,
      0,
      0
    ],
    "luz-ambar": [
      0.26,
      0.26,
      0,
      0
    ],
    "luz-coral": [
      0.26,
      0.26,
      0,
      0
    ],
    "enchufe-izq": [
      0.9,
      0.6,
      -0.06,
      0
    ],
    "enchufe-der": [
      0.9,
      0.6,
      0.06,
      0
    ],
    "candado-arco": [
      1.9,
      1.9,
      0,
      0
    ],
    "candado-cuerpo": [
      1.9,
      1.9,
      0,
      0
    ],
    "zeta": [
      0.8,
      0.8,
      0,
      0
    ]
  },
  "figuras": {
    "pc": {
      "rasgos": 1,
      "ojo": [
        0.525,
        -0.298
      ],
      "ceja": -0.646,
      "boca": 0.043,
      "mejilla": 0.852,
      "luz": [
        1.32,
        0.98
      ],
      "pantalla": [
        3,
        1.78,
        0,
        -0.17,
        0.3
      ],
      "puerto": [
        1.2,
        1.86
      ],
      "cable": 0
    },
    "celular": {
      "rasgos": 0.704,
      "ojo": [
        0.25,
        -0.21
      ],
      "ceja": -0.455,
      "boca": 0.03,
      "mejilla": 0.42,
      "luz": null,
      "pantalla": [
        1.28,
        2.42,
        0,
        0,
        0.28
      ],
      "puerto": null,
      "cable": 1.45
    }
  },
  "caras": {
    "despierto": {
      "cuerpo": "",
      "izq": "ojo",
      "der": "ojo",
      "boca": "sonrisa",
      "luz": "luz"
    },
    "feliz": {
      "cuerpo": "",
      "izq": "ojo-feliz",
      "der": "ojo-feliz",
      "boca": "abierta",
      "luz": "luz"
    },
    "dormido": {
      "cuerpo": "-dormido",
      "izq": "ojo-cerrado",
      "der": "ojo-cerrado",
      "boca": "o",
      "luz": "luz-apagada"
    },
    "despertando": {
      "cuerpo": "",
      "izq": "ojo",
      "der": "ojo-cerrado",
      "boca": "bostezo",
      "luz": "luz-ambar"
    },
    "ausente": {
      "cuerpo": "-ausente",
      "izq": "ojo",
      "der": "ojo",
      "boca": "recta",
      "luz": "luz-apagada",
      "mira": 0.1
    },
    "preocupado": {
      "cuerpo": "",
      "izq": "ojo",
      "der": "ojo",
      "boca": "triste",
      "luz": "luz-coral",
      "cejas": true
    },
    "asombrado": {
      "cuerpo": "",
      "izq": "ojo",
      "der": "ojo",
      "boca": "o",
      "luz": "luz-ambar"
    },
    "bosteza": {
      "cuerpo": "",
      "izq": "ojo-cerrado",
      "der": "ojo-cerrado",
      "boca": "bostezo",
      "luz": "luz-ambar"
    },
    "bloqueado": {
      "cuerpo": "",
      "izq": "ojo-cerrado",
      "der": "ojo-cerrado",
      "boca": "sonrisa",
      "luz": "luz"
    }
  },
  "sitios": {
    "vertical": {
      "ancho": 6.65,
      "alto": 5.35,
      "pc": [
        2.12,
        1.42
      ],
      "celular": [
        5.53,
        2.92
      ],
      "puerto": "der",
      "holgura": {
        "local": 1.62,
        "directo": 1.78,
        "rele": 1.95,
        "flojo": 2
      }
    },
    "horizontal": {
      "ancho": 11.4,
      "alto": 4.35,
      "pc": [
        8.35,
        1.42
      ],
      "celular": [
        2.75,
        1.66
      ],
      "puerto": "izq",
      "holgura": {
        "local": 1.1,
        "directo": 1.16,
        "rele": 1.22,
        "flojo": 1.25
      }
    }
  },
  "cable": {
    "nudos": 22,
    "minimo": 1.7,
    "gravedad": 24,
    "freno": 0.965,
    "vueltas": 14,
    "radio": {
      "local": 0.118,
      "directo": 0.1,
      "rele": 0.078,
      "flojo": 0.1
    },
    "bulto": {
      "alto": 0.85,
      "ancho": 0.035
    }
  },
  "color": {
    "cable": {
      "vivo": [
        "#BAF0E0",
        "#70CBB2",
        "#42A08A"
      ],
      "quieto": [
        "#E8E4F6",
        "#BEB8D6",
        "#948CB4"
      ]
    },
    "cuentas": [
      "#74CDB6",
      "#F9D58C",
      "#F28C98",
      "#FBF5EA",
      "#A9C0F6"
    ]
  },
  "muelles": {
    "x": [
      130,
      15
    ],
    "y": [
      170,
      13
    ],
    "escala": [
      120,
      17
    ],
    "aplasta": [
      420,
      16
    ],
    "giro": [
      150,
      13
    ],
    "mirada": [
      120,
      16
    ],
    "enchufe": [
      150,
      15
    ],
    "enchufar": [
      420,
      26
    ],
    "holgura": [
      60,
      13
    ],
    "vida": [
      60,
      14
    ],
    "candado-x": [
      150,
      17
    ],
    "candado-y": [
      150,
      15
    ],
    "candado-escala": [
      170,
      14
    ],
    "candado-arco": [
      260,
      13
    ],
    "candado-giro": [
      160,
      11
    ]
  }
} as const;

export type Piece = keyof typeof STAGE.piezas;
export type StageFace = keyof typeof STAGE.caras;
