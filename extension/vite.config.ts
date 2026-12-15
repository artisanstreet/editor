import { defineConfig } from "vite-plus";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { carved } from "./src/design.ts";
import { write_zip } from "./scripts/zip.ts";

const root = fileURLToPath(new URL(".", import.meta.url));
const dist = fileURLToPath(new URL("./dist", import.meta.url));

export default defineConfig({
  root,
  publicDir: "public",
  base: "./",
  build: {
    outDir: dist,
    emptyOutDir: true,
    target: "chrome125",
    modulePreload: false,
    rolldownOptions: {
      input: {
        background: fileURLToPath(new URL("./src/background/index.ts", import.meta.url)),
        options: fileURLToPath(new URL("./src/options/options.html", import.meta.url)),
      },
      output: {
        entryFileNames: (chunk) => (chunk.name === "background" ? "background.js" : "assets/[name]-[hash].js"),
      },
    },
  },
  plugins: [
    {
      name: "artisan-design-tokens",
      enforce: "pre",
      transform(source, id) {
        if (id.split("?", 1)[0]?.endsWith("/editor-settings/src/settings/ui.css")) {
          return `${source}\n${carved}`;
        }
      },
    },
    {
      name: "artisan-font-licenses",
      generateBundle() {
        const licenses = ["spline-sans-OFL.txt", "spline-sans-mono-OFL.txt"];
        return Effect.runPromise(
          Effect.forEach(
            licenses,
            (file) =>
              Effect.tryPromise(() => readFile(new URL(`../crates/editor-assets/licenses/${file}`, import.meta.url))).pipe(
                Effect.tap((source) => Effect.sync(() => this.emitFile({ type: "asset", fileName: `licenses/${file}`, source }))),
              ),
            { discard: true },
          ),
        );
      },
    },
    {
      name: "artisan-extension-zip",
      apply: "build",
      closeBundle: () => Effect.runPromise(write_zip(dist, "artisan-extension.zip")),
    },
  ],
  test: {
    environment: "node",
    include: ["tests/**/*.test.ts"],
    testTimeout: 30_000,
    hookTimeout: 120_000,
  },
});
