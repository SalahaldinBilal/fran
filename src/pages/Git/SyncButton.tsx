import styles from "./Git.module.scss";
import { Show, createMemo, createSignal, onCleanup } from "solid-js";
import { Dynamic } from "@solidjs/web";
import { ArrowDown, ArrowUp, ChevronDown, GitPullRequest, RefreshCw, Tag, Upload, X } from "@core/icons";
import useGitState, { canStop } from "@core/states/gitState";
import useChangeRequestState from "@core/states/changeRequestState";
import useSettingsState from "@core/states/settingsState";
import { MenuItem } from "@core/states/contextMenuState";
import { forgeModule } from "@core/forges";
import { formatAgo, plural } from "@core/helpers";
import Spinner from "@core/components/Spinner/Spinner";
import { cutsOff, fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import { openMenuBelow } from "./RepoPicker";

type Action = "fetch" | "pull" | "push" | "publish";

const ICONS = { fetch: RefreshCw, pull: ArrowDown, push: ArrowUp, publish: Upload };
const TICK_MS = 30_000;
const NO_COMMITS = "Make a commit first";

// What the button does is what the branch needs most: publish it, pull what's new, push what's yours, or look for news.
function SyncButton(props: { tabId: string }) {
  const git = useGitState;
  const requests = useChangeRequestState;
  const tab = createMemo(() => git.tab(props.tabId));
  const branch = createMemo(() => tab()?.status?.branch ?? null);
  const remote = createMemo(() => tab()?.remotes?.default ?? null);
  const syncing = createMemo(() => tab()?.syncing ?? null);
  const nothingToPush = createMemo(() => Boolean(branch()?.name) && !branch()?.commit);
  const [now, setNow] = createSignal(Date.now());
  const ticker = setInterval(() => setNow(Date.now()), TICK_MS);
  onCleanup(() => clearInterval(ticker));

  // Tags the remote lacks and tags deleted here that it still has, which a push changes like commits.
  const tagChanges = createMemo(() => {
    const current = tab();
    if (!useSettingsState.settings.git.pushTags || !current) return 0;
    const sent = (current.tags ?? []).filter(tag => tag.onRemote === false && !tag.keptLocal).length;
    return sent + current.tagDeletions.length;
  });
  const tagTip = createMemo(() => `${plural(tagChanges(), "tag change")} to push`);

  const action = createMemo<Action>(() => {
    const current = branch();
    if (!current?.name) return "fetch";
    if (!current.upstream || nothingToPush()) return "publish";
    if ((current.behind ?? 0) > 0) return "pull";
    if ((current.ahead ?? 0) > 0 || tagChanges() > 0) return "push";
    return "fetch";
  });
  // The remote of what the branch follows, like `origin` in `origin/main`.
  const followed = createMemo(() => branch()?.upstream?.split("/")[0] ?? remote() ?? "");

  const label = createMemo(() => {
    const running = syncing();
    if (running) return running.label;
    switch (action()) {
      case "publish":
        return "Publish branch";
      case "pull":
        return `Pull ${followed()}`;
      case "push":
        return `Push ${followed()}`;
      default:
        return `Fetch ${remote() ?? ""}`;
    }
  });

  const stoppable = createMemo(() => {
    const running = syncing();
    return running !== null && canStop(running);
  });
  const stopTip = createMemo(() => {
    const running = syncing();
    if (!running || running.stopping) return null;
    return stoppable() ? `Stop ${running.label.toLowerCase()}` : "A merge or rebase that started runs to its end";
  });

  const caption = createMemo(() => {
    if (syncing()?.stopping) return "Stopping";
    const progress = syncing()?.progress;
    if (progress) return `${progress.phase} ${progress.percent}%`;
    if (syncing()) return "Starting";
    if (nothingToPush()) return NO_COMMITS;
    if (action() === "publish") return `Push this branch to ${remote()}`;
    if (tab()?.fetchError) return "Couldn't fetch";
    const fetched = tab()?.remotes?.lastFetched;
    return fetched ? `Last fetched ${formatAgo(fetched, now())}` : "Never fetched";
  });
  const captionTip = createMemo(() => (syncing() || nothingToPush() ? null : tab()?.fetchError ?? null));
  const percent = createMemo(() => syncing()?.progress?.percent ?? 0);
  const ahead = createMemo(() => branch()?.ahead ?? 0);
  const behind = createMemo(() => branch()?.behind ?? 0);
  const ActionIcon = createMemo(() => ICONS[action()]);

  function runAction() {
    if (syncing()) return;
    switch (action()) {
      case "publish":
      case "push":
        void git.push(props.tabId);
        break;
      case "pull":
        void git.pull(props.tabId);
        break;
      default:
        void git.fetch(props.tabId);
    }
  }

  function openMenu(event: MouseEvent) {
    event.stopPropagation();
    void git.loadRemotes(props.tabId);
    const followsOne = Boolean(branch()?.upstream);
    // Read live, so the items follow a fetch that ends, or counts that change, with the menu open.
    const blocked = () => syncing() !== null || !remote();
    const followed = () => !blocked() && Boolean(branch()?.name && branch()?.upstream);
    // A branch that doesn't follow one yet is published, which always has something to send.
    const canPush = () => !blocked() && Boolean(branch()?.name) && !nothingToPush() && (!branch()?.upstream || ahead() > 0 || tagChanges() > 0);
    openMenuBelow(event.currentTarget as HTMLElement, [
      { label: `Fetch ${remote() ?? ""}`, icon: RefreshCw, disabled: blocked, onSelect: () => void git.fetch(props.tabId) },
      { label: "Pull", icon: ArrowDown, disabled: () => !followed() || behind() === 0, onSelect: () => void git.pull(props.tabId) },
      { label: followsOne ? "Push" : "Publish branch", icon: ArrowUp, disabled: () => !canPush(), onSelect: () => void git.push(props.tabId) },
      // Only needed when both sides have commits the other lacks. With only your own, a plain push does it.
      { label: "Force push", icon: Upload, danger: true, disabled: () => !followed() || ahead() === 0 || behind() === 0, onSelect: () => void git.push(props.tabId, true) },
      ...requestItems(),
    ]);
  }

  // A pushed branch with no open change request can get one from here.
  function requestItems(): MenuItem[] {
    const info = requests.tab(props.tabId)?.info;
    if (!info || !branch()?.upstream || requests.forBranch(props.tabId) !== null) return [];
    const module = forgeModule(info.kind);
    return [{ separator: true }, { label: `New ${module.changeWord}`, icon: GitPullRequest, onSelect: () => requests.openCreate(props.tabId) }];
  }

  // Without a remote, the button publishes the repository itself.
  const publishable = createMemo(() => !remote() && Boolean(branch()?.name));
  const publishCaption = createMemo(() => {
    const progress = syncing()?.progress;
    if (progress) return `${progress.phase} ${progress.percent}%`;
    if (syncing()) return "Starting";

    return nothingToPush() ? NO_COMMITS : "No remote yet";
  });

  return (
    <Show
      when={remote()}
      fallback={
        <Show when={publishable()}>
          <div class={[styles.Picker, styles.SyncButton]}>
            <button type="button" class={[styles.SyncMain, { [styles.NothingToPush]: nothingToPush() }]} disabled={syncing() !== null || nothingToPush()} onClick={() => git.openPublish(props.tabId)}>
              <span class={styles.PickerIcon}>
                <Show when={syncing()} fallback={<Upload size={16} />}>
                  <Spinner size={16} />
                </Show>
              </span>
              <span class={styles.PickerText}>
                <span class={styles.PickerCaption}>{publishCaption()}</span>
                <span class={styles.PickerLabel}>{syncing()?.label ?? "Publish repository"}</span>
              </span>
            </button>
          </div>
        </Show>
      }
    >
      <div class={[styles.Picker, styles.SyncButton, { [styles.PickerOpen]: syncing() !== null && !syncing()?.background }]}>
        <button type="button" class={[styles.SyncMain, { [styles.NothingToPush]: nothingToPush() && !syncing() }]} disabled={nothingToPush()} onClick={runAction}>
          <span class={styles.PickerIcon}>
            <Show when={syncing()} fallback={<Dynamic component={ActionIcon()} size={16} />}>
              <Spinner size={16} />
            </Show>
          </span>
          <span class={styles.PickerText}>
            <span ref={fullTextTooltip(() => captionTip() ?? caption(), element => captionTip() !== null || cutsOff(element))} class={[styles.PickerCaption, { [styles.CaptionFailed]: captionTip() !== null }]}>{caption()}</span>
            <span ref={fullTextTooltip(label)} class={styles.PickerLabel}>{label()}</span>
          </span>
          <span class={styles.SyncCounts}>
            <Show when={!syncing() && behind() > 0}>
              <span class={styles.Count}>{behind()}<ArrowDown size={12} /></span>
            </Show>
            <Show when={!syncing() && ahead() > 0}>
              <span class={styles.Count}>{ahead()}<ArrowUp size={12} /></span>
            </Show>
            <Show when={!syncing() && tagChanges() > 0}>
              <span ref={tooltip(tagTip)} class={styles.Count}>{tagChanges()}<Tag size={12} /></span>
            </Show>
          </span>
        </button>
        <Show
          when={syncing()}
          fallback={
            <button type="button" class={styles.SyncMenu} aria-label="More" onClick={openMenu}>
              <ChevronDown size={14} />
            </button>
          }
        >
          <button type="button" class={styles.SyncMenu} aria-label="Stop" ref={tooltip(stopTip)} disabled={!stoppable()} onClick={() => git.cancelSync(props.tabId)}>
            <X size={14} />
          </button>
        </Show>
        <Show when={syncing()?.progress}>
          <span class={styles.SyncProgress} style={{ width: `${percent()}%` }} />
        </Show>
      </div>
    </Show>
  );
}

export default SyncButton;
