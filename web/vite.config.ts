import { defineConfig } from "vite";
import { visage } from "@epoch32/visage/vite";

export default defineConfig({
  plugins: [
    visage({
      devtools: false,
      hmr: true,
      compiler: {
        importSource: "@epoch32/visage",
        mode: "client",
        autoImport: true,
        delegateEvents: true
      }
    })
  ],
  resolve: {
    alias: {
      "visage/ui": "@epoch32/visage/ui"
    }
  },
  server: {
    port: 5173,
    proxy: {
      "/v1": "http://127.0.0.1:8080",
      "/auth": "http://127.0.0.1:8080",
      "/healthz": "http://127.0.0.1:8080"
    }
  },
  build: {
    outDir: "dist",
    emptyOutDir: true,
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            {
              name: "xterm",
              test: /node_modules\/@xterm\//
            },
            {
              name: "visage",
              test: /node_modules\/@epoch32\/visage\//
            },
            {
              name: "icons",
              test: /node_modules\/lucide\//
            }
          ]
        }
      }
    }
  }
});
