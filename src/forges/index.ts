import { ForgeKind } from "@core/types";
import github from "./github";

// What a forge calls things, so generic UI never asks which forge it is.
export type ForgeModule = {
  kind: ForgeKind,
  label: string,
  // "Pull requests", "pull request", and what goes before a number.
  changesTitle: string,
  changeWord: string,
  numberPrefix: string,  // Where a change request is shown on the forge's site.
  changeUrl: (host: string, owner: string, name: string, number: number) => string,
  branchUrl: (host: string, owner: string, name: string, branch: string) => string,
};

const MODULES: Record<ForgeKind, ForgeModule> = { github };

export function withForgeModule<T>(kind: ForgeKind, use: (module: ForgeModule) => T): T {
  return use(MODULES[kind]);
}

export function forgeModule(kind: ForgeKind): ForgeModule {
  return MODULES[kind];
}
