// Builds a program Fran ships next to itself and puts it where Tauri's externalBin looks: src-tauri/binaries/<name>-<target triple>.

import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
export const binaries = join(root, "src-tauri", "binaries");
const release = process.argv.includes("--release") || (process.env.TAURI_ENV_DEBUG !== undefined && process.env.TAURI_ENV_DEBUG !== "true");

// `built` is the program in target/, next to where a dev build of Fran runs.
export type Sidecar = { triple: string, built: string };

function hostTriple(): string {
  const info = execFileSync("rustc", ["-vV"], { encoding: "utf-8" });
  const host = info.split("\n").find(line => line.startsWith("host: "));
  if (!host) throw new Error("rustc -vV didn't say the host target");
  return host.slice("host: ".length).trim();
}

function build(crate: string, name: string, target: string | null): string {
  const args = ["build", "-p", crate];
  if (release) args.push("--release");
  if (target) args.push("--target", target);
  execFileSync("cargo", args, { cwd: root, stdio: "inherit" });
  const profile = release ? "release" : "debug";
  const windows = (target ?? hostTriple()).includes("windows");
  return join(root, "target", ...(target ? [target] : []), profile, windows ? `${name}.exe` : name);
}

export function buildSidecar(crate: string, name: string): Sidecar {
  const triple = process.env.TAURI_ENV_TARGET_TRIPLE ?? hostTriple();
  mkdirSync(binaries, { recursive: true });

  if (triple === "universal-apple-darwin") {
    const arm = build(crate, name, "aarch64-apple-darwin");
    const intel = build(crate, name, "x86_64-apple-darwin");
    execFileSync("lipo", ["-create", "-output", join(binaries, `${name}-${triple}`), arm, intel], { stdio: "inherit" });
    // Tauri builds the app once per architecture, and each build checks for its own copy.
    copyFileSync(arm, join(binaries, `${name}-aarch64-apple-darwin`));
    copyFileSync(intel, join(binaries, `${name}-x86_64-apple-darwin`));
    return { triple, built: arm };
  }

  const built = build(crate, name, triple === hostTriple() ? null : triple);
  copyFileSync(built, join(binaries, `${name}-${triple}${triple.includes("windows") ? ".exe" : ""}`));
  return { triple, built };
}
