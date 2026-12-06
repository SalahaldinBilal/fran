import { Channel } from "@tauri-apps/api/core";
import usePromptState from "@core/states/promptState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { RemoteEvent, RemoteProgress } from "@core/types";

type Asked = Extract<RemoteEvent, { kind: "ask" }>;

// SSH ends a host key question with the line asking for yes, which the buttons already ask.
function hostKeyText(prompt: string): string {
  return prompt.split("\n").filter(line => !line.startsWith("Are you sure")).join("\n").trim();
}

function answer(asked: Asked, signal: AbortSignal): Promise<string | null> {
  const prompts = usePromptState;
  if (asked.ask === "yesNo") {
    return prompts.confirm({ title: "Unknown host key", message: hostKeyText(asked.prompt), confirmLabel: "Trust and go on" }, signal).then(trusted => (trusted ? "yes" : null));
  }
  const passphrase = /passphrase/i.test(asked.prompt);
  return prompts.askForText({
    title: asked.ask === "text" ? "User name" : passphrase ? "Key passphrase" : "Password",
    label: asked.prompt.trim().replace(/:$/, ""),
    initial: "",
    confirmLabel: "Go on",
    secret: asked.ask === "secret",
  }, signal);
}

// A channel for one fetch, pull, push or clone. `finish` takes its questions away when git is done, also the ones
// still waiting behind another prompt. `cancelled` says whether a question was turned down.
export function remoteChannel(onProgress: (progress: RemoteProgress) => void): { events: Channel<RemoteEvent>, finish: () => void, cancelled: () => boolean } {
  const events = new Channel<RemoteEvent>();
  const done = new AbortController();
  let cancelled = false;

  events.onmessage = event => {
    if (event.kind === "progress") {
      onProgress(event.progress);
      return;
    }
    void answer(event, done.signal).then(value => {
      if (value === null && !done.signal.aborted) cancelled = true;
      if (!done.signal.aborted) void safeInvoke("git_answer", { id: event.id, value }).catch(() => undefined);
    });
  };

  return { events, finish: () => done.abort(), cancelled: () => cancelled };
}
