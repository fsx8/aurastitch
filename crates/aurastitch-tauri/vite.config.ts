import { readFileSync } from "node:fs";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { configDefaults, defineConfig } from "vite-plus";

// About dialog: the app version is read from tauri.conf.json at
// build/dev time so the About dialog can never drift from the packaged
// version (the E1-era literal in AboutWindow is superseded).
const tauriConf = JSON.parse(
  readFileSync(new URL("./src-tauri/tauri.conf.json", import.meta.url), "utf8"),
) as { version?: string };

// Vite+ runs the whole frontend toolchain: `vp` (dev, build, test, check)
// reads the app, lint and format settings from this file. Type-aware linting
// and type checking run on tsgolint.
export default defineConfig({
  plugins: [
    tailwindcss(),
    // Native (oxc-based) React Compiler.
    react({ compiler: true }),
  ],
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
    // Playwright specs (e2e/) run in real browsers via `pnpm e2e`; they are
    // not vitest suites and must stay outside vitest's default glob.
    exclude: [...configDefaults.exclude, "e2e/**"],
  },
  lint: {
    options: {
      typeAware: true,
      typeCheck: true,
    },
    plugins: ["react", "jsx-a11y", "typescript", "vitest"],
    categories: {
      correctness: "error",
    },
    rules: {
      "no-unused-vars": ["warn", { argsIgnorePattern: "^_", varsIgnorePattern: "^_" }],
      // Deliberate patterns of this codebase:
      // no-explicit-any — Tauri invoke boundary args are loosely typed;
      // only-export-components — hook/util modules share files with
      // components by design here; set-state-in-effect — URL/store-driven
      // editor state syncs in effects.
      "typescript/no-explicit-any": "off",
      "react/only-export-components": "off",
      "react-hooks/set-state-in-effect": "off",
      "react-hooks/exhaustive-deps": "warn",
      "no-empty": "off",
      // Mock factories keep untyped vi.fn()s on purpose;
      // conditional expects after narrowing are deliberate.
      "vitest/expect-expect": [
        "error",
        { assertFunctionNames: ["expect", "expectClose", "expectVecClose"] },
      ],
      // The second argument is the message a failing test shows.
      "vitest/valid-expect": ["error", { maxArgs: 2 }],
      "vitest/require-mock-type-parameters": "off",
      "vitest/no-conditional-expect": "off",
      // Invoke-boundary args (profile runtime, test doubles) are
      // deliberately stringified from unknown.
      "typescript/no-base-to-string": "off",
      // Backend string fields are modeled permissively (literal union
      // widened with string) by design.
      "typescript/no-redundant-type-constituents": "off",
      // One manual-memoization spot predates the compiler; it bails out
      // safely, keep visible as a warning.
      "react/preserve-manual-memoization": "warn",
      // JSX a11y (previously tolerated classes)
      "jsx-a11y/click-events-have-key-events": "warn",
      "jsx-a11y/no-static-element-interactions": "warn",
      "jsx-a11y/no-noninteractive-element-interactions": "warn",
      "jsx-a11y/label-has-associated-control": "warn",
      "jsx-a11y/no-noninteractive-tabindex": "warn",
      "jsx-a11y/no-autofocus": "warn",
      "jsx-a11y/anchor-has-content": "warn",
      "jsx-a11y/anchor-is-valid": "warn",
      "jsx-a11y/interactive-supports-focus": "warn",
      "jsx-a11y/prefer-tag-over-role": "off",
      "jsx-a11y/control-has-associated-label": "off",
      "jsx-a11y/no-noninteractive-element-to-interactive-role": "warn",
    },
    overrides: [
      {
        files: ["**/*.test.{ts,tsx}", "src/test/**"],
        rules: {
          "no-unused-vars": "off",
          "typescript/unbound-method": "off",
          // Event doubles are plain objects typed as events.
          "typescript/no-misused-spread": "off",
        },
      },
      // eslint-plugin-playwright (conformance-tested under oxlint
      // jsPlugins) — restores the old e2e lint coverage. Scoped to
      // e2e/**; jsPlugins don't process plugin preset configs, so the
      // flat/recommended rules are enumerated explicitly below.
      {
        files: ["e2e/**"],
        jsPlugins: ["eslint-plugin-playwright"],
        rules: {
          "playwright/consistent-spacing-between-blocks": "warn",
          "playwright/expect-expect": "warn",
          "playwright/max-nested-describe": "warn",
          "playwright/missing-playwright-await": "error",
          "playwright/no-conditional-expect": "warn",
          "playwright/no-conditional-in-test": "warn",
          "playwright/no-duplicate-hooks": "warn",
          "playwright/no-duplicate-slow": "warn",
          "playwright/no-element-handle": "warn",
          "playwright/no-eval": "warn",
          "playwright/no-focused-test": "error",
          "playwright/no-force-option": "warn",
          "playwright/no-identical-title": "warn",
          "playwright/no-nested-step": "warn",
          "playwright/no-networkidle": "error",
          "playwright/no-page-pause": "warn",
          "playwright/no-skipped-test": "warn",
          "playwright/no-standalone-expect": "error",
          "playwright/no-unnecessary-assertions": "error",
          "playwright/no-unsafe-references": "error",
          "playwright/no-unused-locators": "error",
          "playwright/no-useless-await": "warn",
          "playwright/no-useless-not": "warn",
          "playwright/no-wait-for-navigation": "error",
          "playwright/no-wait-for-selector": "warn",
          "playwright/no-wait-for-timeout": "warn",
          "playwright/prefer-hooks-in-order": "warn",
          "playwright/prefer-hooks-on-top": "warn",
          "playwright/prefer-locator": "warn",
          "playwright/prefer-to-have-count": "warn",
          "playwright/prefer-to-have-length": "warn",
          "playwright/prefer-web-first-assertions": "error",
          "playwright/valid-describe-callback": "error",
          "playwright/valid-expect": "error",
          "playwright/valid-expect-in-promise": "error",
          "playwright/valid-test-tags": "error",
        },
      },
    ],
    ignorePatterns: [
      "dist/**",
      "node_modules/**",
      "src-tauri/**",
      "test-results/**",
      "coverage/**",
    ],
  },
  fmt: {
    printWidth: 100,
    trailingComma: "all",
    sortImports: {
      partitionByNewline: true,
      newlinesBetween: false,
      ignoreCase: true,
    },
    sortTailwindcss: true,
    ignorePatterns: [
      // Written by the Rust fixture generators; keep them byte for byte.
      "e2e/__fixtures__/**",
      "src/workbench/math/euler-fixture.json",
      "src/workbench/renderer/math/golden/**",
      "dist/**",
      "node_modules/**",
      "src-tauri/**",
      "test-results/**",
      "coverage/**",
    ],
  },
});
