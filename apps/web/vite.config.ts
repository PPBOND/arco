import { fileURLToPath, URL } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";

const coreUrl = process.env.ARCO_CORE_URL ?? "http://127.0.0.1:47600";

/** Strips legacy .woff and .ttf fallbacks from KaTeX CSS so only .woff2 is embedded into arco-core. */
function katexWoff2Only(): Plugin {
  return {
    name: "arco:katex-woff2-only",
    enforce: "pre",
    transform(code, id) {
      const cleanId = id.split("?", 1)[0]?.replace(/\\/g, "/") ?? "";
      if (!cleanId.endsWith("/katex.min.css") && !cleanId.endsWith("/katex.css")) return null;
      return {
        code: code.replace(/,\s*url\([^)]*\.(?:woff|ttf)\)\s*format\(["'](?:woff|truetype)["']\)/g, ""),
        map: null,
      };
    },
  };
}

export default defineConfig(({ mode }) => ({
  publicDir: mode === "relay" ? ".relay-static" : "public",
  plugins: [katexWoff2Only(), react(), tailwindcss()],
  resolve: {
    alias: { "~": fileURLToPath(new URL("./src", import.meta.url)) },
  },
  server: {
    host: "127.0.0.1",
    port: 5733,
    strictPort: false,
    proxy: {
      "/api": { target: coreUrl, changeOrigin: false, ws: true },
    },
  },
  preview: { host: "127.0.0.1" },
  build: {
    rolldownOptions: mode === "relay" ? { input: { relay: "relay.html" } } : undefined,
    target: "es2022",
    chunkSizeWarningLimit: 900,
  },
}));
