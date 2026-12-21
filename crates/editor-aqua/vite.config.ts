import { defineConfig } from "vite-plus";

export default defineConfig({
  build: {
    target: "es2022",
    outDir: "../../target/integration/editor-worker",
    emptyOutDir: true,
    lib: {
      entry: "src/web/sw.ts",
      name: "editor",
      formats: ["iife"],
      fileName: () => "sw.js",
    },
  },
});
