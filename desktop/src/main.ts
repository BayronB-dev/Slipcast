import { isTauri } from "@tauri-apps/api/core";
import { mount } from "svelte";
import App from "./App.svelte";
import { tauriBridge } from "./lib/bridge";
import { keepImages } from "./lib/images";
import "./estilo/base.css";

const target = document.body;
keepImages();

if (isTauri()) {
  mount(App, { target, props: { bridge: tauriBridge } });
} else {
  // En un navegador cualquiera: datos de ejemplo para revisar el diseño sin instalar nada.
  void import("./demo/app").then(({ demoProps }) => mount(App, { target, props: demoProps(location.search) }));
}
