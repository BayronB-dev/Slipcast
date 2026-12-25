/** Si la persona ya leyó por qué no se oye el celular: quien no quiere dar ese permiso no tiene que leerlo cada vez. */
const KEY = "sonido-avisado";

export function wasWarned(): boolean {
  try {
    return localStorage.getItem(KEY) !== null;
  } catch {
    return false;
  }
}

export function rememberWarned() {
  try {
    localStorage.setItem(KEY, "1");
  } catch {
    // Lo leerá otra vez.
  }
}
