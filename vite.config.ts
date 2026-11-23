import { defineConfig } from "vite";

// Dev-Server nur auf 127.0.0.1 – nichts ist von aussen erreichbar.
export default defineConfig({
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**", "**/vendor/**", "**/_downloads/**", "**/release/**", "**/daten/**"] },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    sourcemap: false,
  },
});
