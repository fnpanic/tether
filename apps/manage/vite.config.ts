import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// `--mode service`: the page of the service for a Linux server (dist-service, built into its program).
// It has no Tauri; lib/web-shell.ts takes its place.
const shell = "/src/lib/web-shell.ts";
/** What a build does not contain: the exe the service's pages, the service the preview's sample data. */
const leftOut = (mode: string) => ({
  name: "left-out",
  load: (id: string) =>
    mode === "service" ? (id.endsWith("/src/lib/mock.ts") ? "export const mockInvoke = null, mockListen = null;" : null) : id.endsWith("/src/pages/Service.tsx") ? "export const Service = null;" : null,
});

export default defineConfig(({ mode }) => ({
  plugins: [react(), tailwindcss(), leftOut(mode)],
  clearScreen: false,
  server: { port: 1430, strictPort: true },
  build: {
    target: "es2022",
    sourcemap: false,
    ...(mode === "service" && {
      outDir: "dist-service",
      // The service's policy allows files of its own only, no data: URLs.
      assetsInlineLimit: 0,
    }),
  },
  ...(mode === "service" && { resolve: { alias: { "@tauri-apps/api/core": shell, "@tauri-apps/api/event": shell, "@tauri-apps/plugin-dialog": shell } } }),
}));
