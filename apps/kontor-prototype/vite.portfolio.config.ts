// Independent synthetic preview build for Portfolio Delivery. Leave the existing studio entries and output intact.
// From apps/kontor-prototype, run `pnpm exec vite build --config vite.portfolio.config.ts`
// then `pnpm exec vite preview --config vite.portfolio.config.ts` and open /portfolio-delivery.html.
import { fileURLToPath } from "node:url";
import { defineConfig, mergeConfig } from "vite";
import studio from "./vite.config";

export default defineConfig(
  mergeConfig(studio, {
    build: {
      outDir: ".asma/local/ASMA-9901/portfolio-preview",
      sourcemap: false,
      emptyOutDir: false,
      rollupOptions: {
        input: fileURLToPath(new URL("./portfolio-delivery.html", import.meta.url)),
      },
    },
  }),
);
