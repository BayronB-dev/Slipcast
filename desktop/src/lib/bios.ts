import type { Board } from "./contract";

/** Con qué tecla se entra en el BIOS y qué se toca en él para que la red pueda encender el PC. Entre asteriscos, lo que se pulsa o se busca. */
export const BIOS: Record<Board, { enter: string; steps: string[] }> = {
  asus: {
    enter: "*Supr*",
    steps: [
      "Abre *Advanced Mode* > *Advanced* > *APM Configuration*.",
      "Pon *Power On By PCI-E* en Enabled y comprueba que *ErP Ready* esté en Disabled.",
      "Pulsa *F10* para guardar y salir.",
    ],
  },
  msi: {
    enter: "*Supr*",
    steps: [
      "Pulsa *F7* si ves la pantalla sencilla y abre *Settings* > *Advanced*.",
      "En *Power Management Setup*, pon *ErP Ready* en Disabled.",
      "En *Wake Up Event Setup*, activa las opciones que empiecen por *Resume By* y nombren PCI-E o LAN.",
      "Pulsa *F10* para guardar y salir.",
    ],
  },
  gigabyte: {
    enter: "*Supr*",
    steps: [
      "Abre *Settings* > *Platform Power*.",
      "Pon *ErP* en Disabled y, si aparece *Wake on LAN*, ponlo en Enabled.",
      "Pulsa *F10* para guardar y salir.",
    ],
  },
  asrock: {
    enter: "*Supr* o *F2*",
    steps: [
      "Abre *Advanced* > *ACPI Configuration*.",
      "Pon *PCIE Devices Power On* en Enabled y *Deep Sleep* en Disabled.",
      "Pulsa *F10* para guardar y salir.",
    ],
  },
  hp: {
    enter: "*F10*",
    steps: [
      "Abre *Advanced* > *Built-In Device Options* y pon *Wake On LAN* en Boot to Hard Drive.",
      "En *Advanced* > *Power Management Options*, deja *S5 Maximum Power Savings* sin marcar.",
      "Pulsa *F10* para guardar y salir.",
    ],
  },
  lenovo: {
    enter: "*F1*",
    steps: [
      "Abre *Power* > *Automatic Power On* y activa *Wake on LAN*.",
      "En *Power*, pon *Enhanced Power Saving Mode* en Disabled.",
      "Pulsa *F10* para guardar y salir.",
    ],
  },
  other: {
    enter: "*Supr* o *F2*",
    steps: [
      "Busca las páginas de energía: suelen llamarse *Power*, *APM* o *ACPI*.",
      "Activa la opción de encender por la red: *Wake on LAN*, *Power On By PCI-E* o *Resume By PCI-E*.",
      "Si ves *ErP* o *Deep Sleep*, desactívalo.",
      "Guarda y sal.",
    ],
  },
};

/** Un paso en trozos: `label` son los que van en negrita. */
export const pieces = (step: string) =>
  step.split("*").map((text, i) => ({ text, label: i % 2 === 1 })).filter(({ text }) => text);
