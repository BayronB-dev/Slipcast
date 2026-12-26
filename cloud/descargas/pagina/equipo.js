// Qué equipo abrió la página: cada uno ve lo suyo. Un iPad dice que es un Mac, pero se toca con varios dedos. Una tableta
// grande con Android dice que es un Linux.
{
  const { userAgent, maxTouchPoints } = navigator;
  const apple = /iPhone|iPad|iPod/.test(userAgent) || (/Macintosh/.test(userAgent) && maxTouchPoints > 1);
  document.documentElement.dataset.equipo = apple ? "iphone" : /Android|Linux/.test(userAgent) ? "android" : "pc";
  // El código para unirse solo le sirve a la app. Fuera de la dirección, no queda en el historial ni se comparte con ella.
  const forget = () => location.hash.startsWith("#SLIPCAST") && history.replaceState(null, "", location.pathname);
  forget();
  addEventListener("hashchange", forget);
}
