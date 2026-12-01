import { defineConfig } from "vite-plus";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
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
