import styles from "./DiscardedModal.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal } from "solid-js";
import { ArchiveRestore, CircleAlert } from "@core/icons";
import useGitState from "@core/states/gitState";
import { errorMessage } from "@core/helpers/errors";
import { formatAgo, formatBytes, plural } from "@core/helpers";
import { KeptWork } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import EmptyState from "@core/components/EmptyState/EmptyState";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";

const FILES_SHOWN = 3;

type Listing = { status: "loading" } | { status: "failed", message: string } | { status: "loaded", items: KeptWork[] };

function KeptRow(props: { work: KeptWork, restoring: boolean, onRestore: () => void }) {
  const shown = createMemo(() => props.work.files.slice(0, FILES_SHOWN));
  const more = createMemo(() => props.work.files.length - shown().length);
  const allPaths = createMemo(() => props.work.files.map(file => (file.copied ? file.path : `${file.path} (deleted then)`)).join("\n"));
  const made = createMemo(() => `${formatAgo(props.work.made)}, ${formatBytes(props.work.bytes)}`);

  return (
    <div class={styles.Row}>
      <div class={styles.Text}>
        <span class={styles.When}>{made()}</span>
        <span ref={fullTextTooltip(allPaths)} class={styles.Files}>
          <For each={shown()}>
            {file => <span class={[styles.File, { [styles.Deleted]: !file.copied }]}>{file.path}</span>}
          </For>
          <Show when={more() > 0}>
            <span class={styles.More}>and {plural(more(), "more file")}</span>
          </Show>
        </span>
      </div>
      <Button variant="subtle" size="sm" disabled={props.restoring} onClick={props.onRestore}>
        <ArchiveRestore size={13} />
        Restore
      </Button>
    </div>
  );
}

// Copies of discarded work in the last 30 days, newest first, each one restorable.
function DiscardedModal() {
  const git = useGitState;
  const [listing, setListing] = createSignal<Listing>({ status: "loading" });
  const [restoring, setRestoring] = createSignal(false);
  const tabId = createMemo(() => git.discardedFor());
  const failure = createMemo(() => {
    const current = listing();
    return current.status === "failed" ? current.message : null;
  });
  const items = createMemo(() => {
    const current = listing();
    return current.status === "loaded" ? current.items : null;
  });

  // The checkout of the tab it was opened for, read here so the effect below only uses what it was given.
  const checkout = createMemo(() => {
    const forTab = tabId();
    return forTab ? git.tab(forTab)?.checkout ?? null : null;
  });
  let loading: string | null = null;

  async function load(from: string) {
    loading = from;
    setListing({ status: "loading" });
    try {
      const found = await git.listDiscarded(from);
      if (loading === from) setListing({ status: "loaded", items: found });
    } catch (error) {
      if (loading === from) setListing({ status: "failed", message: errorMessage(error) });
    }
  }

  createEffect(checkout, from => {
    if (from) void load(from);
    else loading = null;
  });

  async function restore(work: KeptWork) {
    const forTab = tabId();
    if (!forTab || restoring()) return;
    setRestoring(true);
    try {
      if (await git.restoreDiscarded(forTab, work)) git.closeDiscarded();
    } finally {
      setRestoring(false);
    }
  }

  return (
    <Modal
      show={tabId() !== null}
      onHide={git.closeDiscarded}
      title="Discarded work"
      width={560}
      footer={<Button variant="subtle" onClick={git.closeDiscarded}>Close</Button>}
    >
      <div class={styles.Body}>
        <Switch>
          <Match when={listing().status === "loading"}>
            <div class={styles.Center}><Spinner size={18} /></div>
          </Match>
          <Match when={failure()}>
            {message => (
              <div class={styles.Center}>
                <EmptyState tone="danger" icon={CircleAlert} title="The discarded work couldn't be read" description={message()} />
              </div>
            )}
          </Match>
          <Match when={items()}>
            {loaded => (
              <Show
                when={loaded().length > 0}
                fallback={
                  <div class={styles.Center}>
                    <EmptyState icon={ArchiveRestore} title="Nothing discarded" description="Fran keeps a copy of what you discard here for 30 days." />
                  </div>
                }
              >
                <p class={styles.Note}>Fran keeps these for 30 days. Restoring puts the files back as they were when you discarded them.</p>
                <div class={styles.List}>
                  <For each={loaded()} keyed={work => work.name}>
                    {work => <KeptRow work={work()} restoring={restoring()} onRestore={() => void restore(work())} />}
                  </For>
                </div>
              </Show>
            )}
          </Match>
        </Switch>
      </div>
    </Modal>
  );
}

export default DiscardedModal;
