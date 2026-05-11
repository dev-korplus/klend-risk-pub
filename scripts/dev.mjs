#!/usr/bin/env node
/**
 * Repo root only: allocates a free TCP port for the Rust API, runs `cargo run -p web`,
 * waits for /health, then starts Vite with VITE_API_PORT so the proxy stays in sync.
 */
import { existsSync } from "node:fs";
import { spawn } from "node:child_process";
import { createServer } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const frontendDir = join(repoRoot, "frontend");

function freePort(host = "127.0.0.1") {
  return new Promise((resolve, reject) => {
    const s = createServer();
    s.once("error", reject);
    s.listen(0, host, () => {
      const a = s.address();
      const p = typeof a === "object" && a?.port != null ? a.port : null;
      s.close((err) =>
        err
          ? reject(err)
          : p == null
            ? reject(new Error("no port"))
            : resolve(p),
      );
    });
  });
}

async function waitHealth(port, host = "127.0.0.1") {
  const url = `http://${host}:${port}/health`;
  const deadline = Date.now() + 180_000;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(url);
      if (r.ok) return;
    } catch {}
    await new Promise((r) => setTimeout(r, 400));
  }
  throw new Error(`API never became ready at ${url}`);
}

if (!existsSync(join(frontendDir, "node_modules"))) {
  console.error(
    `[dev] Install frontend deps first (from repo root):\n  npm install --prefix frontend\n`,
  );
  process.exit(1);
}

const host = process.env.RISK_WEB_BIND ?? "127.0.0.1";
const port = await freePort(host);
const addr = `${host}:${port}`;
process.stderr.write(`[dev] RISK_WEB_ADDR=${addr}\n`);

const kids = [];
let down = false;

function killkids(sig = "SIGTERM") {
  for (const k of kids) {
    try {
      if (!k.killed && k.pid) k.kill(sig);
    } catch {}
  }
}

const web = spawn("cargo", ["run", "-p", "web"], {
  cwd: repoRoot,
  stdio: "inherit",
  env: { ...process.env, RISK_WEB_ADDR: addr },
});
kids.push(web);

web.on("exit", (code, sig) => {
  if (!down) {
    down = true;
    killkids();
    process.exit(Number(code ?? (sig ? 1 : 0)));
  }
});

try {
  await waitHealth(port, host);
} catch (e) {
  killkids();
  console.error(e);
  process.exit(1);
}

process.stderr.write(`[dev] Vite → proxy http://${host}:${port}\n`);

const vite = spawn("npm", ["run", "dev", "--"], {
  cwd: frontendDir,
  stdio: "inherit",
  shell: process.platform === "win32",
  env: {
    ...process.env,
    VITE_API_PORT: String(port),
    VITE_API_HOST: host,
  },
});
kids.push(vite);

vite.on("exit", (code) => {
  if (!down) {
    down = true;
    killkids();
    process.exit(code ?? 0);
  }
});

function quit() {
  if (down) return;
  down = true;
  process.stderr.write("[dev] stopping…\n");
  killkids();
}

process.on("SIGINT", quit);
process.on("SIGTERM", quit);
