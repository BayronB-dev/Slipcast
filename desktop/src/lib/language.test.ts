import { readdirSync, readFileSync } from "node:fs";
import { parse } from "svelte/compiler";
import { afterEach, describe, expect, it } from "vitest";
import { language, say, speak } from "./language.svelte";

afterEach(() => speak("es"));

it("empieza en español y dice lo que toque", () => {
  expect([language(), say("Ajustes", "Settings")]).toEqual(["es", "Ajustes"]);
  speak("en");
  expect([language(), say("Ajustes", "Settings"), say(["a"], ["b"])]).toEqual(["en", "Settings", ["b"]]);
});

// --- Que no se escape ningún texto

type Node = { type: string; [key: string]: unknown };
interface Found {
  /** Lo que la persona leería en un solo idioma. */
  loose: string[];
  /** Lo que no parece estar en el idioma que dice. */
  mixed: string[];
  /** `say` donde solo se evalúa una vez. */
  frozen: string[];
}

/** De un atributo escrito tal cual, los que se leen o se oyen. */
const VISIBLE = /^(title|label|help|alt|placeholder|text|aria-(label|description|placeholder|roledescription|valuetext))$/;
/** Donde un texto con espacios no es para nadie: clases, estilos y animaciones. */
const HIDDEN = new Set(["class", "style", "css", "cssText", "transform", "clipPath", "inset", "d", "viewBox"]);
/** Lo que es igual en los dos idiomas: nombres propios, ejemplos de lo que hay que escribir y cómo se llama a sí mismo cada idioma. */
const SAME = /^(Slipcast|Español|English|SLIPCAST\d|https:\/\/|[\d.:]+|bytes|[KMG]B|AM|PM)$/;
/** Lo que reciben tampoco se lee: selectores de la página, trozos con los que se compara, y errores que solo van a la consola. */
const UNREAD = /^(closest|matches|querySelector(All)?|MediaQuery|matchMedia|getContext|startsWith|endsWith|\w*Error)$/;
/** Teclas y órdenes para el celular, por su nombre en el teclado y en el contrato. */
const CODES: Record<string, RegExp> = { "lib/keyboard.ts": /^(Control|Shift|Alt|AltGraph|Meta|ReleaseAll)$/, "lib/touch.ts": /^ReleaseAll$/ };
const SPANISH = /[áéíóúñ¿¡«»]|\b(el|la|los|las|un|una|que|para|por|con|sin|este|esta|desde|celular|equipo|red|vez|ya|hay)\b/i;
const ENGLISH = /\b(the|you|your|this|with|from|and|it|its|is|are|isn't|can't|phone)\b/i;

const isNode = (value: unknown): value is Node => typeof (value as Node | null)?.type === "string";
/** `name(…)`, `name.algo(…)` o `algo.name(…)`. */
const calls = (node: Node, name: string | RegExp): boolean => {
  if (!/^(Call|New)Expression$/.test(node.type)) return false;
  const callee = node.callee as Node, names = callee.type === "MemberExpression" ? [callee.object as Node, callee.property as Node] : [callee];
  return names.some((one) => (typeof name === "string" ? one.name === name : name.test(String(one.name))));
};
const words = (node: Node): string | null =>
  node.type === "Literal" && typeof node.value === "string" ? node.value
    : node.type === "TemplateElement" ? (node.value as { cooked: string }).cooked : null;
/**
 * Dos palabras, una con mayúscula o algo que solo se escribe en español. Una suelta en minúsculas es un código, como «alerta» o «start», y lo que
 * lleva `px)` o `deg)`, un trozo de estilo.
 */
const reads = (text: string) =>
  !/(px|deg)\)/.test(text) && (/\p{L}{2}\P{L}*\s\P{L}*\p{L}{2}/u.test(text) || /^\s*\p{Lu}\p{Ll}/u.test(text) || /[áéíóúñ¿¡«»“”]/i.test(text));

function look(source: string, name: string): Found {
  const found: Found = { loose: [], mixed: [], frozen: [] };
  const tree = parse(name.endsWith(".svelte") ? source : `<script lang="ts">\n${source}\n</script>`, { modern: true }) as unknown as Node;
  /** `path`: de fuera adentro, los nodos que lo contienen. */
  const visit = (node: Node, path: Node[], script: boolean): void => {
    const above = path.at(-1);
    if (/^TS(Type|Literal|Interface|Union)|^(ImportDeclaration|StyleDirective)$/.test(node.type) || calls(node, UNREAD)) return;
    // Un atributo, el campo de un objeto o a lo que se le da un valor: `style.transform = …`.
    const into = (node.key ?? (node.left as Node | undefined)?.property) as Node | undefined;
    if (HIDDEN.has(String(into?.name ?? node.name ?? ""))) return;
    if (calls(node, "say")) {
      const live = path.some((one) => /Function/.test(one.type) || calls(one, "$derived"));
      if (script && !live) found.frozen.push(source.slice(node.start as number, node.end as number));
      const sides = node.arguments as Node[], [es, en] = sides.map((side) => spoken(side).join(" "));
      if (SPANISH.test(en) || ENGLISH.test(es) || (es === en && reads(es)) || sides.some((side) => words(side)?.trim() === "")) found.mixed.push(`${es} / ${en}`);
      // Dentro solo puede haber datos y otros `say`, que ya se miran como parte de este.
      return;
    }
    if (node.type === "Text") {
      const attribute = path.findLast((one) => one.type === "Attribute");
      const text = String(node.data).trim();
      // Un atributo también puede nombrar a otro elemento, por su `id`.
      const seen = attribute ? VISIBLE.test(String(attribute.name)) && !source.includes(`id="${text}"`) : true;
      if (/\p{L}/u.test(text) && !SAME.test(text) && seen) found.loose.push(text);
      return;
    }
    const text = words(node);
    // Lo que se compara es un código, como «Escape»; la clave de un objeto, un nombre.
    const code = above && (above.type === "BinaryExpression" || above.type === "SwitchCase" || (above.type === "Property" && above.key === node && above.value !== node));
    if (text !== null && !code && reads(text) && !SAME.test(text.trim()) && !CODES[name]?.test(text)) found.loose.push(text);
    for (const value of Object.values(node)) {
      for (const child of Array.isArray(value) ? value : [value]) if (isNode(child)) visit(child, [...path, node], script);
    }
  };
  /** Todo lo que se diría en uno de los dos lados, sin lo que va dentro de otro `say`. */
  const spoken = (node: Node): string[] => {
    if (calls(node, "say")) return visit(node, [node, { type: "Function" }], false), [];
    const text = words(node), inside: string[] = text === null ? [] : [text];
    for (const value of Object.values(node)) {
      for (const child of Array.isArray(value) ? value : [value]) if (isNode(child)) inside.push(...spoken(child));
    }
    return inside;
  };
  for (const part of ["instance", "module"]) if (isNode(tree[part])) visit((tree[part] as Node).content as Node, [], true);
  visit(tree.fragment as Node, [], false);
  return found;
}

describe("ningún texto se queda en un solo idioma", () => {
  const from = new URL("..", import.meta.url);
  // Los de ejemplo no salen de un navegador, y en inglés los recorre `probar-ventana.mjs`.
  const files = readdirSync(from, { recursive: true, encoding: "utf8" }).map((path) => path.replaceAll("\\", "/"))
    .filter((path) => /\.(svelte|ts)$/.test(path) && !/^demo\/|\.(test|examples)\.ts$/.test(path));

  const nothing: Found = { loose: [], mixed: [], frozen: [] };
  const found = (path: string) => look(readFileSync(new URL(path, from), "utf8"), path);

  it.each(files)("%s", (path) => expect(found(path)).toEqual(nothing));

  it("y si se escapara uno, se vería", () => {
    const all = (source: string, name = "a.svelte") => { const { loose, mixed, frozen } = look(source, name); return [loose, mixed, frozen]; };
    expect(all(`<p class="nota large" title={name}>{name}</p><Icon name="alerta" /><b>Slipcast</b>`)).toEqual([[], [], []]);
    expect(all(`<p>Volver</p>`)).toEqual([["Volver"], [], []]);
    expect(all(`<button aria-label="volver">x{on ? "En uso" : "libre"}</button>`)[0]).toEqual(["volver", "x", "En uso"]);
    expect(all(`<p title="Ver {name}">{say(\`Ver \${name}\`, \`View \${name}\`)}</p>`)).toEqual([["Ver"], [], []]);
    expect(all(`{#if a}<Row help={bad ? "No se pudo." : say("Listo.", "Done.")} />{/if}`)[0]).toEqual(["No se pudo."]);
    expect(all(`const a = () => ({ title: "Nadie contestó" });`, "a.ts")[0]).toEqual(["Nadie contestó"]);
    expect(all(`const a = () => say("Volver", "Volver al inicio con el celular");`, "a.ts")[1]).toHaveLength(1);
    expect(all(`const a = () => say("Back to the start", "Volver");`, "a.ts")[1], "al revés").toHaveLength(1);
    expect(all(`const a = say("Volver", "Back");`, "a.ts")[2]).toHaveLength(1);
    expect(all(`<script>const a = $derived(say("Volver", "Back")), b = say("Sí", "Yes");</script>{say("No", "Not")}`)[2]).toEqual([`say("Sí", "Yes")`]);
  });
});
