import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const apiHost = process.env.VITE_API_HOST ?? "127.0.0.1";
const apiPort = process.env.VITE_API_PORT ?? "3030";
const apiOrigin = `http://${apiHost}:${apiPort}`;

export default defineConfig({
  plugins: [react()],
  server: {
    proxy: {
      "/api": apiOrigin,
      "/health": apiOrigin,
    },
  },
});
