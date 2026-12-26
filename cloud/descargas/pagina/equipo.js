// Qué equipo abrió la página y en qué idioma: cada uno ve lo suyo. Corre antes de que se dibuje nada, así que no se ve
// primero una cosa y luego otra. Un iPad dice que es un Mac, pero se toca con varios dedos. Una tableta grande con
// Android dice que es un Linux.
{
  const page = document.documentElement;
  const { userAgent, maxTouchPoints, languages, language } = navigator;
  const apple = /iPhone|iPad|iPod/.test(userAgent) || (/Macintosh/.test(userAgent) && maxTouchPoints > 1);
  page.dataset.equipo = apple ? "iphone" : /Android|Linux/.test(userAgent) ? "android" : "pc";

  const speak = (chosen) => {
    page.lang = page.dataset.idioma = chosen;
    document.title = chosen === "es" ? "Descargar Slipcast" : "Download Slipcast";
  };
  // El que pida la dirección o, si no, el primero de los que entiende la persona. Quien no usa ninguno lee el inglés.
  const wanted = [location.hash.slice(1), ...(languages ?? [language])].map((tag) => tag.split("-")[0].toLowerCase());
  speak(wanted.find((tag) => tag === "es" || tag === "en") ?? "en");
  // El enlace que lo cambia se va con su idioma: el foco pasa al del otro.
  addEventListener("click", (event) => {
    const link = event.target.closest?.("nav a");
    if (!link) return;
    event.preventDefault();
    speak(link.hreflang);
    document.querySelector(`nav .${link.hreflang}`).focus();
  });

  // El código para unirse solo le sirve a la app. Fuera de la dirección, no queda en el historial ni se comparte con ella.
  const forget = () => location.hash.startsWith("#SLIPCAST") && history.replaceState(null, "", location.pathname);
  forget();
  addEventListener("hashchange", forget);
}
