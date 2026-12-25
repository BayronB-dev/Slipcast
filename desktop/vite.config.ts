import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: { port: 4174, strictPort: true, host: "127.0.0.1", watch: { ignored: ["**/src-tauri/**"] } },
  build: {
    // El único navegador es WebView2, que se actualiza solo.
    target: "chrome139",
    rollupOptions: { input: ["index.html", "viewer.html"] },
    // La CSP no admite estilos ni imágenes incrustados.
    assetsInlineLimit: 0,
  },
  test: { include: ["src/**/*.test.ts"] },
});
