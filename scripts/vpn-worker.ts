// Builds fran-vpn. On Windows it also fetches Wintun's signed wintun.dll, which the VPN service needs, checked against its published hash.
// Wintun's license allows shipping that DLL unmodified with an app that only uses wintun.h.
// Tauri runs this before build, and scripts/dev.ts next to Vite in dev. By hand: node scripts/vpn-worker.ts [--release]

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { binaries, buildSidecar } from "./sidecar.ts";

const WINTUN_URL = "https://www.wintun.net/builds/wintun-0.14.1.zip";
const WINTUN_SHA256 = "07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51";

async function fetchWintun(arch: string) {
  const out = join(binaries, "wintun.dll");
  if (existsSync(out)) return;
  const response = await fetch(WINTUN_URL);
  if (!response.ok) throw new Error(`Couldn't download Wintun: ${response.status} ${response.statusText}`);
  const zip = Buffer.from(await response.arrayBuffer());
  const hash = createHash("sha256").update(zip).digest("hex");
  if (hash !== WINTUN_SHA256) throw new Error(`Wintun's zip has SHA-256 ${hash}, expected ${WINTUN_SHA256}`);
  const dir = mkdtempSync(join(tmpdir(), "wintun-"));
  try {
    writeFileSync(join(dir, "wintun.zip"), zip);
    execFileSync(join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe"), ["-xf", join(dir, "wintun.zip"), "-C", dir], { stdio: "inherit" });
    copyFileSync(join(dir, "wintun", "bin", arch, "wintun.dll"), out);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

async function main() {
  const { triple, built } = buildSidecar("vpn-worker", "fran-vpn");
  if (triple.includes("windows")) {
    await fetchWintun(triple.startsWith("aarch64") ? "arm64" : "amd64");
    // Setting up the service copies it from beside fran-vpn, also in a dev build.
    copyFileSync(join(binaries, "wintun.dll"), join(dirname(built), "wintun.dll"));
  }
}

main().catch(error => {
  console.error(error instanceof Error ? error.message : error);
  process.exit(1);
});
