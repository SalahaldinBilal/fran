import styles from "./Requests.module.scss";
import gitStyles from "./Git.module.scss";
import { For, Match, Show, Switch, createMemo, createSignal } from "solid-js";
import { ArrowLeft, CircleAlert, ExternalLink, RefreshCw, RotateCw, ScrollText } from "@core/icons";
import useChangeRequestState from "@core/states/changeRequestState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { plural } from "@core/helpers";
import { Check, CheckStatus } from "@core/types";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip } from "@core/components/Tooltip/Tooltip";
import { CheckIcon } from "./requestParts";

// Lines of a log shown at first, from its end, since the end is where a job fails.
const LOG_TAIL = 4000;

const STATUS_TEXT: Record<CheckStatus, string> = {
  queued: "Queued",
  running: "Running",
  passed: "Passed",
  failed: "Failed",
  cancelled: "Cancelled",
  skipped: "Skipped",
  neutral: "Neutral",
  waiting: "Waiting",
};

function took(check: Check): string {
  if (!check.startedAt || !check.finishedAt) return "";
  const seconds = Math.max(0, Math.round((check.finishedAt - check.startedAt) / 1000));
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

type Group = { name: string, checks: Check[], failedRun: number | null };

function groupsOf(checks: Check[]): Group[] {
  const groups = new Map<string, Group>();
  for (const check of checks) {
    const name = check.group ?? "Statuses";
    const group = groups.get(name) ?? { name, checks: [], failedRun: null };
    group.checks.push(check);
    if (check.status === "failed" && check.run !== null) group.failedRun = check.run;
    groups.set(name, group);
  }
  // Failing groups first, so what needs a look is on top.
  return [...groups.values()].sort((a, b) => Number(b.failedRun !== null) - Number(a.failedRun !== null) || a.name.localeCompare(b.name));
}

function CheckLog(props: { tabId: string }) {
  const requests = useChangeRequestState;
  const log = createMemo(() => requests.tab(props.tabId)?.log ?? null);
  const [whole, setWhole] = createSignal(false);
  const lines = createMemo(() => log()?.text?.split("\n") ?? []);
  const shown = createMemo(() => (whole() || lines().length <= LOG_TAIL ? log()?.text ?? "" : lines().slice(-LOG_TAIL).join("\n")));

  return (
    <div class={styles.Log}>
      <div class={styles.LogHeader}>
        <Button icon size="sm" tooltip="Back to the checks" onClick={() => requests.closeLog(props.tabId)}>
          <ArrowLeft size={14} />
        </Button>
        <span class={styles.LogTitle}>{log()?.name}</span>
        <Show when={!whole() && lines().length > LOG_TAIL}>
          <Button size="sm" variant="subtle" onClick={() => setWhole(true)}>Show all {lines().length.toLocaleString()} lines</Button>
        </Show>
      </div>
      <Switch>
        <Match when={log()?.error}>
          {message => (
            <div class={gitStyles.Center}>
              <span class={styles.ListProblem}>
                <CircleAlert size={15} />
                {message()}
              </span>
            </div>
          )}
        </Match>
        <Match when={log()?.text === null}>
          <div class={gitStyles.Center}><Spinner size={16} /></div>
        </Match>
        <Match when={true}>
          <pre class={styles.LogText} ref={element => queueMicrotask(() => element.scrollTo({ top: element.scrollHeight }))}>{shown()}</pre>
        </Match>
      </Switch>
    </div>
  );
}

// The head commit's checks, grouped by workflow, with logs and runs again.
function RequestChecks(props: { tabId: string }) {
  const requests = useChangeRequestState;
  const state = createMemo(() => requests.tab(props.tabId));
  const checks = createMemo(() => state()?.checks ?? null);
  const groups = createMemo(() => groupsOf(checks() ?? []));
  const summary = createMemo(() => {
    const list = checks() ?? [];
    const failed = list.filter(check => check.status === "failed").length;
    const running = list.filter(check => check.status === "running" || check.status === "queued" || check.status === "waiting").length;
    const parts = [plural(list.length, "check")];
    if (failed > 0) parts.push(`${failed} failed`);
    if (running > 0) parts.push(`${running} still running`);
    return parts.join(", ");
  });

  return (
    <Switch>
      <Match when={state()?.log}>
        <CheckLog tabId={props.tabId} />
      </Match>
      <Match when={checks() === null && state()?.checksError}>
        {message => (
          <div class={gitStyles.Center}>
            <span class={styles.ListProblem}>
              <CircleAlert size={15} />
              {message()}
              <Button size="sm" variant="subtle" onClick={() => void requests.loadChecks(props.tabId)}>Try again</Button>
            </span>
          </div>
        )}
      </Match>
      <Match when={checks() === null}>
        <div class={gitStyles.Center}><Spinner size={16} /></div>
      </Match>
      <Match when={checks()?.length === 0}>
        <div class={gitStyles.Center}><span class={gitStyles.Hint}>No checks ran on the last commit</span></div>
      </Match>
      <Match when={true}>
        <div class={styles.Checks}>
          <div class={styles.ChecksHeader}>
            <span>{summary()}</span>
            <Button icon size="sm" tooltip="Look again" disabled={state()?.checksLoading} onClick={() => void requests.loadChecks(props.tabId)}>
              <span class={[gitStyles.RefreshIcon, { [gitStyles.Spinning]: state()?.checksLoading ?? false }]}>
                <RefreshCw size={13} />
              </span>
            </Button>
          </div>
          <div class={styles.ChecksList}>
            <For each={groups()}>
              {group => (
                <div class={styles.CheckGroup}>
                  <div class={styles.CheckGroupHeader}>
                    <span>{group.name}</span>
                    <Show when={group.failedRun}>
                      {run => (
                        <Button size="sm" variant="subtle" disabled={state()?.busy !== null} onClick={() => requests.rerun(props.tabId, { kind: "failedJobs", id: run() })}>
                          <RotateCw size={13} />
                          Run failed jobs again
                        </Button>
                      )}
                    </Show>
                  </div>
                  <For each={group.checks}>
                    {check => (
                      <div class={styles.CheckRow}>
                        <CheckIcon status={check.status} />
                        <span class={styles.CheckText}>
                          <span ref={fullTextTooltip(() => check.name)} class={styles.CheckName}>{check.name}</span>
                          <span class={styles.CheckMeta}>{[STATUS_TEXT[check.status], took(check), check.description].filter(Boolean).join(" · ")}</span>
                        </span>
                        <Show when={check.job}>
                          {job => (
                            <>
                              <Button icon size="sm" tooltip="Log" onClick={() => void requests.openLog(props.tabId, check)}>
                                <ScrollText size={14} />
                              </Button>
                              <Show when={check.status !== "running" && check.status !== "queued"}>
                                <Button icon size="sm" tooltip="Run again" disabled={state()?.busy !== null} onClick={() => requests.rerun(props.tabId, { kind: "job", id: job() })}>
                                  <RotateCw size={14} />
                                </Button>
                              </Show>
                            </>
                          )}
                        </Show>
                        <Show when={check.webUrl}>
                          {url => (
                            <Button icon size="sm" tooltip="Open in the browser" onClick={() => void safeInvoke("open_link", { url: url() })}>
                              <ExternalLink size={14} />
                            </Button>
                          )}
                        </Show>
                      </div>
                    )}
                  </For>
                </div>
              )}
            </For>
          </div>
        </div>
      </Match>
    </Switch>
  );
}

export default RequestChecks;
