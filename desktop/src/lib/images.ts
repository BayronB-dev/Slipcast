/**
 * Las imágenes que ya salieron se quedan cargadas. Cuando nadie las enseña, el navegador las suelta, y al
 * volver a su vista las pide, las decodifica y las sube a la tarjeta gráfica como si fueran otras: yendo y
 * viniendo por los ajustes, el proceso de la tarjeta pasaba de 190 a 550 MB.
 */
export function keepImages(): void {
  const kept = new Map<string, HTMLImageElement>();
  // «load» no sube por el documento, pero al bajar pasa por él.
  document.addEventListener("load", ({ target }) => {
    if (!(target instanceof HTMLImageElement) || kept.has(target.currentSrc)) return;
    kept.set(target.currentSrc, Object.assign(new Image(), { src: target.currentSrc }));
  }, true);
}
