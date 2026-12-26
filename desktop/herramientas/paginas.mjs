// Sirve la página compilada igual que la app: mismos archivos y misma CSP.
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { extname } from "node:path";

const root = new URL("..", import.meta.url);
const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2", ".webp": "image/webp", ".svg": "image/svg+xml" };
/** La página del instalador, en `/instalador/`: lo suyo y lo que comparte con la app, como lo junta su build.rs. */
const INSTALLER = [["/instalador/estilo/", "src/estilo/"], ["/instalador/personajes/", "public/personajes/"], ["/instalador/iconos/", "public/iconos/"], ["/instalador/", "instalador/ui/"]];
const file = (path) => {
  const [from, to] = INSTALLER.find(([from]) => path.startsWith(from)) ?? ["/", "dist/"];
  return to + path.slice(from.length);
};
/** Con `PUERTO`, otro: para probar a la vez dos copias del proyecto. */
export const PORT = Number(process.env.PUERTO ?? 4175);

/** `asked` recibe la ruta de cada cosa que pide la página. */
export function servePages(asked = () => {}) {
  const { csp } = JSON.parse(readFileSync(new URL("src-tauri/tauri.conf.json", root), "utf8")).app.security;
  const policy = Object.entries(csp).map(([name, value]) => `${name} ${value}`).join("; ");
  return createServer((request, response) => {
    const { pathname } = new URL(request.url, "http://x");
    asked(pathname);
    // Lo pide el navegador por su cuenta.
    if (pathname === "/favicon.ico") return void response.writeHead(204).end();
    try {
      const body = readFileSync(new URL(file(pathname), root));
      response.writeHead(200, { "content-type": types[extname(pathname)] ?? "application/octet-stream", "content-security-policy": policy });
      response.end(body);
    } catch {
      response.writeHead(404).end();
    }
  }).listen(PORT, "127.0.0.1");
}

/** Lleva la cuenta de lo que se comprueba. */
export function checklist() {
  let failures = 0;
  return {
    check(name, ok, detail = "") {
      if (!ok) failures++;
      console.log(`${ok ? "bien " : "FALLA"} ${name}${detail === "" ? "" : `: ${detail}`}`);
    },
    finish() {
      console.log(failures ? `${failures} fallos` : "todo bien");
      process.exit(failures ? 1 : 0);
    },
  };
}
