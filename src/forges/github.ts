import type { ForgeModule } from "./index";

const github: ForgeModule = {
  kind: "github",
  label: "GitHub",
  changesTitle: "Pull requests",
  changeWord: "pull request",
  numberPrefix: "#",  changeUrl: (host, owner, name, number) => `https://${host}/${owner}/${name}/pull/${number}`,
  branchUrl: (host, owner, name, branch) => `https://${host}/${owner}/${name}/tree/${branch.split("/").map(encodeURIComponent).join("/")}`,
};

export default github;
