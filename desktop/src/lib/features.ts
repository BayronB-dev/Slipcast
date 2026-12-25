/**
 * Los ayudantes: equipos que se quedan en casa para encender este PC desde fuera. Está hecho y probado,
 * pero ninguna pantalla lo ofrece, por decisión del usuario: hoy no tiene ningún aparato siempre
 * encendido. Para verlo y probarlo: `npm run build -- --mode ayudantes`.
 */
export const HELPERS = import.meta.env.MODE === "ayudantes";
