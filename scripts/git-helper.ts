// Builds fran-git, the program git calls back into. Tauri runs this before build, and scripts/dev.ts next to Vite in dev.
// By hand: node scripts/git-helper.ts [--release]

import { buildSidecar } from "./sidecar.ts";

buildSidecar("git-helper", "fran-git");
