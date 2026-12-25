import { isTauri } from "@tauri-apps/api/core";
import { mount } from "svelte";
import Viewer from "./Viewer.svelte";
import { keepImages } from "./lib/images";
import { tauriPort } from "./lib/port";
import "./estilo/base.css";

const target = document.body;
keepImages();

if (isTauri()) {
  mount(Viewer, { target, props: { port: tauriPort } });
} else {
  void import("./demo/viewer").then(({ demoPort }) => mount(Viewer, { target, props: { port: demoPort(location.search) } }));
}
