/** Lo que se oye en este PC del celular que se está viendo, y a qué volumen. No cambia el de Windows. */
export interface Volume {
  /** Sin esto está en silencio, aquí y en el celular. */
  on: boolean;
  /** De 10 a 100. */
  volume: number;
}

export const STEP = 10;
const FULL: Volume = { on: true, volume: 100 };
const KEY = "sonido";

export const louder = ({ on, volume }: Volume): Volume => ({ on: true, volume: on ? Math.min(FULL.volume, volume + STEP) : volume });

/** Por debajo del mínimo ya no se oye: es lo mismo que silenciar, y al subirlo vuelve por donde iba. */
export const quieter = ({ on, volume }: Volume): Volume => (on && volume > STEP ? { on, volume: volume - STEP } : { on: false, volume });

export const toggled = ({ on, volume }: Volume): Volume => ({ on: !on, volume });

/** Lo que suena de verdad. */
export const loudness = ({ on, volume }: Volume): number => (on ? volume : 0);

/** El de la última vez. La primera, o si no se puede saber, todo. */
export function recall(): Volume {
  try {
    const { on, volume } = JSON.parse(localStorage.getItem(KEY)!);
    if (typeof on === "boolean" && Number.isInteger(volume) && volume >= STEP && volume <= FULL.volume) return { on, volume };
  } catch {
    // Nunca se guardó, o no se deja leer.
  }
  return FULL;
}

export function keep(volume: Volume) {
  try {
    localStorage.setItem(KEY, JSON.stringify(volume));
  } catch {
    // La próxima vez empezará como la primera.
  }
}
