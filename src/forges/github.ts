import type { ForgeModule } from "./index";

function branchPath(branch: string): string {
  return branch.split("/").map(encodeURIComponent).join("/");
}

const github: ForgeModule = {
  kind: "github",
  label: "GitHub",
  changesTitle: "Pull requests",
  changeWord: "pull request",
  numberPrefix: "#",
  changeUrl: (host, owner, name, number) => `https://${host}/${owner}/${name}/pull/${number}`,
  branchUrl: (host, owner, name, branch) => `https://${host}/${owner}/${name}/tree/${branchPath(branch)}`,
  newChangeUrl: (host, owner, name, base, branch, fork) => `https://${host}/${owner}/${name}/compare/${branchPath(base)}...${fork ? `${encodeURIComponent(fork)}:` : ""}${branchPath(branch)}?expand=1`,
};

export default github;
