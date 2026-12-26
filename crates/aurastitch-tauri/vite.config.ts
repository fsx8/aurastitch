import { readFileSync } from "node:fs";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { configDefaults } from "vitest/config";

// About dialog: the app version is read from tauri.conf.json at
// build/dev time so the About dialog can never drift from the packaged
// version (the E1-era literal in AboutWindow is superseded).
const tauriConf = JSON.parse(
  readFileSync(new URL("./src-tauri/tauri.conf.json", import.meta.url), "utf8")
) as { version?: string };

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  define: {
    __APP_VERSION__: JSON.stringify(tauriConf.version ?? "0.0.0"),
  },
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes("node_modules/react")) return "react-vendor";
          if (id.includes("node_modules/@tauri-apps")) return "tauri-vendor";
        },
      },
    },
  },
  server: {
    // Pin the IPv4 loopback so the canonical browser-mock URL
    // (http://127.0.0.1:1420, see AGENTS.md) and the Playwright webServer
    // probe hit a deterministic interface; plain "localhost" can bind ::1-only.
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
    // Backend rebuilds and generated sidecar files must not reload the
    // WebView and discard its in-memory project session during native dev.
    watch: { ignored: ["**/src-tauri/**"] },
    fs: {
      allow: [".."],
    },
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    // Playwright specs (e2e/) run in real browsers via `npm run e2e`; they are
    // not vitest suites and must stay outside vitest's default glob.
    exclude: [...configDefaults.exclude, "e2e/**"],
  },
});
