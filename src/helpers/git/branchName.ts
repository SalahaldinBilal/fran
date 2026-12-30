import { IS_MAC, IS_WINDOWS } from "@core/helpers/platform";

// What git refuses anywhere in a name. Branches are files, so on Windows also what a file name can't have.
const REFUSED = `(?:[\\x00-\\x20\\x7f~^:?*[\\\\${IS_WINDOWS ? "\"<>|" : ""}]|\\.{2,}|@\\{)`;
const AT_THE_EDGES = new RegExp(`^${REFUSED}+|${REFUSED}+$`, "g");
const INSIDE = new RegExp(`-*${REFUSED}(?:${REFUSED}|-)*`, "g");

function partFrom(typed: string): string {
  return typed.replace(AT_THE_EDGES, "").replace(INSIDE, "-").replace(/^\.+/, "").replace(/(\.lock)+$/, "");
}

// The closest name git takes. One it takes already comes back as it is.
export function branchNameFrom(typed: string): string {
  const name = typed.split("/").map(partFrom).filter(Boolean).join("/");
  return name.replace(/^[-./]+/, "").replace(/(\.lock|\.)+$/, "");
}

// "main" for "refs/heads/main", "origin/main" for "refs/remotes/origin/main".
export function nameOfRef(fullName: string): string {
  return fullName.replace(/^refs\/(heads|remotes|tags)\//, "");
}

// Why a name from `branchNameFrom` can't be used, next to the branches there are.
export function branchNameProblem(name: string, branches: string[]): string | null {
  if (!name) return "Nothing is left of this name without the characters git refuses";
  if (name === "HEAD" || name === "@") return `A branch can't be called ${name}`;
  const asFile = (branch: string) => (IS_WINDOWS || IS_MAC ? branch.toLowerCase() : branch);
  const wanted = asFile(name);
  const same = branches.find(branch => asFile(branch) === wanted);
  if (same) return `There's already a branch called ${same}`;
  const inTheWay = branches.find(branch => asFile(branch).startsWith(`${wanted}/`) || wanted.startsWith(`${asFile(branch)}/`));
  return inTheWay ? `There's a branch called ${inTheWay}, and git can't have both` : null;
}
