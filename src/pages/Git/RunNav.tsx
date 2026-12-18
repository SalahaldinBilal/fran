import styles from "./Runs.module.scss";
import { For, Show, createMemo } from "solid-js";
import { ArrowLeft, FileCode, House } from "@core/icons";
import useRunState from "@core/states/runState";
import useChangeRequestState from "@core/states/changeRequestState";
import { forgeModule } from "@core/forges";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import { CheckIcon } from "./requestParts";

// The picked run's own column in place of the list: its summary, every job and its workflow file.
function RunNav(props: { tabId: string }) {
  const runs = useRunState;
  const state = createMemo(() => runs.tab(props.tabId));
  const jobs = createMemo(() => state()?.detail?.jobs ?? []);

  function openFile() {
    const run = state()?.detail?.run;
    const info = useChangeRequestState.tab(props.tabId)?.info;
    if (run && info) void safeInvoke("open_link", { url: forgeModule(info.kind).fileUrl(info.host, info.owner, info.name, run.commit, run.path) });
  }

  return (
    <>
      <button type="button" class={styles.SideBack} onClick={() => void runs.pick(props.tabId, null)}>
        <ArrowLeft size={14} />
        All runs
      </button>
      <div class={styles.Nav}>
        <button type="button" class={[styles.NavItem, { [styles.On]: state()?.job === null }]} onClick={() => runs.showJob(props.tabId, null)}>
          <span class={styles.NavIcon}><House size={15} /></span>
          <span>Summary</span>
        </button>
        <Show when={jobs().length > 0}>
          <div class={styles.NavHeading}>Jobs</div>
        </Show>
        <For each={jobs()}>
          {job => (
            <button type="button" class={[styles.NavItem, { [styles.On]: state()?.job === job.id }]} onClick={() => runs.showJob(props.tabId, job.id)}>
              <CheckIcon status={job.status} />
              <span ref={fullTextTooltip(() => job.name)}>{job.name}</span>
            </button>
          )}
        </For>
        <div class={styles.NavRule} />
        <button type="button" class={styles.NavItem} disabled={!state()?.detail} onClick={openFile}>
          <span class={styles.NavIcon}><FileCode size={15} /></span>
          <span>Workflow file</span>
        </button>
      </div>
    </>
  );
}

export default RunNav;
