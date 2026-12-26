import type { Board } from "./contract";
import { say } from "./language.svelte";

const saveAndExit = () => say("Pulsa *F10* para guardar y salir.", "Press *F10* to save and exit.");
const deleteKey = () => say("*Supr*", "*Del*");

/**
 * Con qué tecla se entra en el BIOS y qué se toca en él para que la red pueda encender el PC. Entre asteriscos, lo que se pulsa o se busca:
 * los menús del BIOS están en inglés en los dos idiomas.
 */
export const biosGuides = (): Record<Board, { enter: string; steps: string[] }> => ({
  asus: {
    enter: deleteKey(),
    steps: [
      say("Abre *Advanced Mode* > *Advanced* > *APM Configuration*.", "Open *Advanced Mode* > *Advanced* > *APM Configuration*."),
      say(
        "Pon *Power On By PCI-E* en Enabled y comprueba que *ErP Ready* esté en Disabled.",
        "Set *Power On By PCI-E* to Enabled and make sure *ErP Ready* is Disabled.",
      ),
      saveAndExit(),
    ],
  },
  msi: {
    enter: deleteKey(),
    steps: [
      say("Pulsa *F7* si ves la pantalla sencilla y abre *Settings* > *Advanced*.", "Press *F7* if you see the simple screen, and open *Settings* > *Advanced*."),
      say("En *Power Management Setup*, pon *ErP Ready* en Disabled.", "In *Power Management Setup*, set *ErP Ready* to Disabled."),
      say(
        "En *Wake Up Event Setup*, activa las opciones que empiecen por *Resume By* y nombren PCI-E o LAN.",
        "In *Wake Up Event Setup*, turn on the options that start with *Resume By* and mention PCI-E or LAN.",
      ),
      saveAndExit(),
    ],
  },
  gigabyte: {
    enter: deleteKey(),
    steps: [
      say("Abre *Settings* > *Platform Power*.", "Open *Settings* > *Platform Power*."),
      say("Pon *ErP* en Disabled y, si aparece *Wake on LAN*, ponlo en Enabled.", "Set *ErP* to Disabled and, if *Wake on LAN* appears, set it to Enabled."),
      saveAndExit(),
    ],
  },
  asrock: {
    enter: say("*Supr* o *F2*", "*Del* or *F2*"),
    steps: [
      say("Abre *Advanced* > *ACPI Configuration*.", "Open *Advanced* > *ACPI Configuration*."),
      say("Pon *PCIE Devices Power On* en Enabled y *Deep Sleep* en Disabled.", "Set *PCIE Devices Power On* to Enabled and *Deep Sleep* to Disabled."),
      saveAndExit(),
    ],
  },
  hp: {
    enter: "*F10*",
    steps: [
      say(
        "Abre *Advanced* > *Built-In Device Options* y pon *Wake On LAN* en Boot to Hard Drive.",
        "Open *Advanced* > *Built-In Device Options* and set *Wake On LAN* to Boot to Hard Drive.",
      ),
      say(
        "En *Advanced* > *Power Management Options*, deja *S5 Maximum Power Savings* sin marcar.",
        "In *Advanced* > *Power Management Options*, leave *S5 Maximum Power Savings* unchecked.",
      ),
      saveAndExit(),
    ],
  },
  lenovo: {
    enter: "*F1*",
    steps: [
      say("Abre *Power* > *Automatic Power On* y activa *Wake on LAN*.", "Open *Power* > *Automatic Power On* and turn on *Wake on LAN*."),
      say("En *Power*, pon *Enhanced Power Saving Mode* en Disabled.", "In *Power*, set *Enhanced Power Saving Mode* to Disabled."),
      saveAndExit(),
    ],
  },
  other: {
    enter: say("*Supr* o *F2*", "*Del* or *F2*"),
    steps: [
      say("Busca las páginas de energía: suelen llamarse *Power*, *APM* o *ACPI*.", "Look for the power pages: they are usually called *Power*, *APM*, or *ACPI*."),
      say(
        "Activa la opción de encender por la red: *Wake on LAN*, *Power On By PCI-E* o *Resume By PCI-E*.",
        "Turn on the option to power on over the network: *Wake on LAN*, *Power On By PCI-E*, or *Resume By PCI-E*.",
      ),
      say("Si ves *ErP* o *Deep Sleep*, desactívalo.", "If you see *ErP* or *Deep Sleep*, turn it off."),
      say("Guarda y sal.", "Save and exit."),
    ],
  },
});

/** Un paso en trozos: `label` son los que van en negrita. */
export const pieces = (step: string) =>
  step.split("*").map((text, i) => ({ text, label: i % 2 === 1 })).filter(({ text }) => text);
