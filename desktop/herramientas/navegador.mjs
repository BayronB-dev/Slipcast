// Chrome sin ventana, manejado por su protocolo de depuración. Sin dependencias.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const CHROME = process.env.CHROME ?? "C:/Program Files/Google/Chrome/Application/chrome.exe";

export async function launch() {
  const profile = mkdtempSync(join(tmpdir(), "mirror-navegador-"));
  const child = spawn(CHROME, ["--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run",
    "--mute-audio", "--disable-extensions", "about:blank"], { stdio: "ignore" });
  const gone = new Promise((resolve) => child.once("exit", resolve));
  /** Con el equipo ocupado tarda en irse, y mientras tanto no suelta su carpeta. */
  const finish = async () => {
    await Promise.race([gone, sleep(5000)]);
    child.kill();
    await gone;
    for (let i = 0; i < 20; i++) {
      try { return rmSync(profile, { recursive: true, force: true }); } catch { await sleep(200); }
    }
  };
  const portFile = join(profile, "DevToolsActivePort");
  // También tarda en llegar: a veces, más de diez segundos.
  for (let i = 0; i < 300 && child.exitCode === null && !existsSync(portFile); i++) await sleep(100);
  if (!existsSync(portFile)) {
    child.kill();
    await finish();
    throw new Error("Chrome no arrancó");
  }
  await sleep(100);
  const port = readFileSync(portFile, "utf8").split("\n")[0];
  const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const socket = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });

  let last = 0;
  const waiting = new Map();
  /** Errores y avisos de la página desde la última vez que se vació. */
  const problems = [];
  socket.onmessage = ({ data }) => {
    const { id, result, error, method, params } = JSON.parse(data);
    if (id) {
      const { resolve, reject } = waiting.get(id);
      waiting.delete(id);
      return error ? reject(new Error(error.message)) : resolve(result);
    }
    if (method === "Runtime.exceptionThrown") problems.push(params.exceptionDetails.exception?.description ?? params.exceptionDetails.text);
    if (method === "Runtime.consoleAPICalled" && ["error", "warning"].includes(params.type)) problems.push(params.args.map((a) => a.value ?? a.description).join(" "));
    if (method === "Log.entryAdded" && ["error", "warning"].includes(params.entry.level)) problems.push(`${params.entry.text} ${params.entry.url ?? ""}`);
  };
  const send = (method, params = {}) => new Promise((resolve, reject) => {
    waiting.set(++last, { resolve, reject });
    socket.send(JSON.stringify({ id: last, method, params }));
  });
  for (const domain of ["Page", "Runtime", "Log"]) await send(`${domain}.enable`);
  // Con `LENTO=4`, como si el PC estuviera muy ocupado: así se ve qué prueba depende de que vaya deprisa.
  if (process.env.LENTO) await send("Emulation.setCPUThrottlingRate", { rate: Number(process.env.LENTO) });

  const evaluate = async (expression) => {
    const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  };

  return {
    send,
    problems,
    evaluate,
    /**
     * Cuántas cosas se están moviendo. Con movimiento reducido duran un milisegundo, y con el equipo
     * ocupado pueden seguir en la lista un rato: esas no cuentan.
     */
    moving: () => evaluate("document.getAnimations().filter((one) => one.effect.getComputedTiming().duration > 1).length"),
    /** Espera a que se cumpla, y dice si llegó a cumplirse. */
    async until(done, limit = 10_000) {
      for (const end = Date.now() + limit; !(await done());) {
        if (Date.now() > end) return false;
        await sleep(50);
      }
      return true;
    },
    /** `media`: lo demás que pide el equipo, como `{ "forced-colors": "active" }`. */
    async open(url, { width, height, scale = 1, dark = false, still = false, media = {} }) {
      await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: scale, mobile: false });
      await send("Emulation.setEmulatedMedia", { features: [
        { name: "prefers-color-scheme", value: dark ? "dark" : "light" },
        { name: "prefers-reduced-motion", value: still ? "reduce" : "no-preference" },
        ...Object.entries(media).map(([name, value]) => ({ name, value })),
      ] });
      await send("Page.navigate", { url });
      await sleep(300);
      // Con el equipo ocupado tarda más, y al cambiar de página la pregunta puede quedarse sin a quién.
      // Con la letra que Windows ponga mientras llega la nuestra, nada mide lo que tiene que medir.
      const drawn = () => evaluate("document.readyState === 'complete' && document.body.childElementCount > 0 && document.fonts.status === 'loaded'").catch(() => false);
      for (let i = 0; i < 200 && !(await drawn()); i++) await sleep(50);
    },
    async screenshot() {
      return Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64");
    },
    async close() {
      send("Browser.close").catch(() => {});
      await finish();
    },
  };
}
