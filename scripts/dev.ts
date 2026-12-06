// Tauri's beforeDevCommand. Vite starts right away, so Tauri doesn't give up waiting for it while fran-vpn and fran-git build,
// and the app's own cargo build waits on the target/ lock until theirs are done.

import { ChildProcess, spawn } from "node:child_process";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));

function run(...script: string[]): ChildProcess {
  return spawn(process.execPath, [join(root, ...script)], { cwd: root, stdio: "inherit" });
}

const vite = run("node_modules", "vite", "bin", "vite.js");
const sidecars = [run("scripts", "vpn-worker.ts"), run("scripts", "git-helper.ts")];

function stop(code: number) {
  for (const child of [vite, ...sidecars]) {
    if (child.exitCode === null) child.kill();
  }
  process.exit(code);
}

for (const sidecar of sidecars) {
  sidecar.on("exit", code => {
    if (code !== 0) stop(code ?? 1);
  });
}
vite.on("exit", code => stop(code ?? 0));
process.on("SIGINT", () => stop(0));
process.on("SIGTERM", () => stop(0));
