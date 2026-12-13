import requestStyles from "./Requests.module.scss";
import selectStyles from "@core/components/Select/Select.module.scss";
import { Show, createEffect, createMemo, createSignal } from "solid-js";
import { ChevronDown, ExternalLink, GitBranch } from "@core/icons";
import useGitState from "@core/states/gitState";
import useChangeRequestState from "@core/states/changeRequestState";
import useToastState from "@core/states/toastState";
import { forgeModule } from "@core/forges";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { plainRemote } from "@core/helpers/git/forge";
import { formatAgo, plural } from "@core/helpers";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import PickerPopover, { PickerGroup, PickerItem } from "./PickerPopover";
import ComparePane from "./ComparePane";

// Tried in this order when the remote doesn't say what its default branch is.
export const DEFAULT_BASES = ["main", "master", "develop", "trunk"];
export const RECENT_SHOWN = 5;

// Like GitHub Desktop's preview: what the pushed branch would bring into the base, and the forge's own page to open it.
function CreateRequestModal() {
  const git = useGitState;
  const requests = useChangeRequestState;
  const tabId = createMemo(() => requests.createFor());
  const info = createMemo(() => (tabId() ? requests.tab(tabId()!)?.info ?? null : null));
  const words = createMemo(() => (info() ? forgeModule(info()!.kind) : null));
  const tab = createMemo(() => (tabId() ? git.tab(tabId()!) : undefined));
  const upstream = createMemo(() => (tabId() ? requests.upstreamOf(tabId()!) : null));
  const [picked, setPicked] = createSignal<string | null>(null);
  const [choosing, setChoosing] = createSignal(false);
  let anchor!: HTMLDivElement;

  // The branches on the remote the change requests are on, newest first.
  const bases = createMemo(() => {
    const remote = info()?.remote;
    if (!remote) return [];
    return (tab()?.branches ?? [])
      .filter(branch => branch.remote && branch.name.startsWith(`${remote}/`) && !branch.name.endsWith("/HEAD"))
      .map(branch => ({ name: branch.name.slice(remote.length + 1), committedAt: branch.committedAt, isDefault: branch.isDefault }))
      .filter(branch => branch.name !== upstream()?.branch)
      .sort((a, b) => b.committedAt - a.committedAt);
  });
  const defaultBase = createMemo(() => bases().find(branch => branch.isDefault)?.name ?? DEFAULT_BASES.find(name => bases().some(branch => branch.name === name)) ?? bases()[0]?.name ?? "");
  const base = createMemo(() => picked() ?? defaultBase());
  const compare = createMemo(() => tab()?.incoming ?? null);
  const ahead = createMemo(() => compare()?.result?.aheadTotal ?? 0);

  const summary = createMemo(() => {
    const head = upstream();
    if (!head) return "This branch isn't pushed yet";
    if (compare()?.error) return compare()!.error!;
    if (!compare()?.result) return "";
    if (ahead() === 0) return `${base()} already has every commit of ${head.branch}`;
    return `${plural(ahead(), "commit")} from ${head.branch} into ${base()}`;
  });

  const groups = createMemo<PickerGroup[]>(() => {
    function item(branch: { name: string, committedAt: number }): PickerItem {
      return { id: branch.name, label: branch.name, icon: GitBranch, current: branch.name === base(), hint: () => formatAgo(branch.committedAt * 1000), onSelect: () => setPicked(branch.name) };
    }
    const others = bases().filter(branch => branch.name !== defaultBase());
    const fallback = bases().find(branch => branch.name === defaultBase());
    return [
      ...(fallback ? [{ title: "Default branch", items: [item(fallback)] }] : []),
      { title: "Recent", items: others.slice(0, RECENT_SHOWN).map(item) },
      { title: "Other branches", items: others.slice(RECENT_SHOWN).map(item) },
    ];
  });

  createEffect(tabId, opened => {
    if (!opened) return;
    setPicked(null);
    git.clearIncoming(opened);
    void git.loadBranches(opened);
  });

  // A string, so a status refresh that hands out a new `upstream` object doesn't start the comparison over.
  const range = createMemo(() => {
    const opened = tabId();
    const remote = info()?.remote;
    const head = upstream();
    return opened && remote && base() && head ? [opened, `${remote}/${base()}`, `${head.remote}/${head.branch}`].join("\n") : null;
  });

  // Since they split, like the forge shows it.
  createEffect(range, value => {
    if (!value) return;
    const [opened, into, from] = value.split("\n");
    git.showIncoming(opened, into, from);
  });

  function openOnForge() {
    const where = info();
    const module = words();
    const head = upstream();
    if (!where || !module || !head) return;
    const url = tab()?.remotes?.remotes.find(remote => remote.name === head.remote)?.url;
    const owner = url ? plainRemote(url)?.path.split("/")[0] ?? null : null;
    const fork = owner && owner !== where.owner ? owner : null;
    void safeInvoke("open_link", { url: module.newChangeUrl(where.host, where.owner, where.name, base(), head.branch, fork) })
      .then(requests.closeCreate)
      .catch(useToastState.pushError);
  }

  return (
    <Modal
      show={tabId() !== null}
      onHide={requests.closeCreate}
      title={`New ${words()?.changeWord ?? "change request"}`}
      width={1180}
      footer={
        <>
          <Button variant="subtle" onClick={requests.closeCreate}>Cancel</Button>
          <Button variant="primary" onClick={openOnForge} disabled={!upstream() || ahead() === 0}>
            <ExternalLink size={14} />
            Create on {words()?.label ?? "the forge"}
          </Button>
        </>
      }
    >
      <div class={requestStyles.CreateBar}>
        <span class={requestStyles.CreateLabel}>Into</span>
        <div
          ref={anchor}
          tabindex={0}
          role="combobox"
          aria-expanded={choosing() ? "true" : "false"}
          class={[selectStyles.Select, requestStyles.CreateBase, { [selectStyles.Open]: choosing() }]}
          onClick={() => setChoosing(open => !open)}
        >
          <span class={selectStyles.Label}>{base() || "Pick a branch"}</span>
          <ChevronDown class={selectStyles.Chevron} size={14} />
        </div>
        <span class={requestStyles.CreateSummary}>{summary()}</span>
      </div>
      <div class={requestStyles.CreatePreview}>
        <div class={requestStyles.CreatePreviewInner}>
          <Show when={tabId()}>{opened => <ComparePane tabId={opened()} of="incoming" />}</Show>
        </div>
      </div>
      <Show when={choosing()}>
        <PickerPopover
          anchor={anchor}
          groups={groups()}
          placeholder="Find a branch"
          empty="No branch matches"
          loading={tab()?.branches === null}
          onClose={() => setChoosing(false)}
        />
      </Show>
    </Modal>
  );
}

export default CreateRequestModal;
