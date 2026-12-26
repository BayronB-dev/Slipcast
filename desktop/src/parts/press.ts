/**
 * `<button {...atOnce(act)}>`: con el ratón obedece al pulsar, sin esperar a que se suelte. Para «Cancelar» cuando llegan muchas fotos
 * seguidas: la tira cambia con cada una, y si lo hace entre pulsar y soltar el navegador no da el clic.
 */
export const atOnce = (act: () => void) => ({
  onmousedown: (event: MouseEvent) => {
    // El teclado se queda donde lo deje `act`: este botón puede no existir un instante después.
    event.preventDefault();
    if (event.button === 0) act();
  },
  // Sin ratón ni dedo: con el teclado, o quien lea la pantalla.
  onclick: (event: MouseEvent) => {
    if (event.detail === 0) act();
  },
});
