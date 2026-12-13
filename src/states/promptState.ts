import { createRoot, createSignal } from "solid-js";
import { ErrorDetail, SecretSlot } from "@core/types";

export type UnknownHostKey = Extract<ErrorDetail, { kind: "unknownHostKey" }>;
export type ChangedHostKey = Extract<ErrorDetail, { kind: "hostKeyChanged" }>;

export type SecretsAnswer = { values: Record<string, string>, save: boolean };

type SecretsRequest = {
  connectionName: string,
  slots: SecretSlot[],
  canSave: boolean,
  title: string,
  submitLabel: string,
  resolve: (answer: SecretsAnswer | null) => void,
};

export type SecretsPromptText = { title?: string, submitLabel?: string };

type HostKeyRequest = {
  detail: UnknownHostKey,
  resolve: (trusted: boolean) => void,
};

// Resolves with the host name the user typed, or null.
type ChangedKeyRequest = {
  detail: ChangedHostKey,
  resolve: (typedHost: string | null) => void,
};

export type ConfirmOptions = {
  title: string,
  message: string,
  confirmLabel: string,
  danger?: boolean,
};

// `option` is the label of a switch in the confirm, off until the user turns it on. `otherLabel` is a second button,
// next to the one that confirms.
type ConfirmRequest = ConfirmOptions & { option?: string, otherLabel?: string, resolve: (answer: ConfirmAnswer, option: boolean) => void };

type ConfirmAnswer = "confirm" | "other" | null;

export type TextPromptOptions = {
  title: string,
  label: string,
  initial: string,
  confirmLabel: string,
  // A password field, and the value is kept as typed.
  secret?: boolean,
  // A box for several lines, kept as typed. Ctrl+Enter confirms.
  multiline?: boolean,
  // Run on every key. A problem shows under the field and keeps the prompt open.
  check?: (typed: string) => TextCheck,
};

// `value` is what the prompt answers with, and `note` says how it differs from what was typed.
export type TextCheck = { value: string, note: string | null, problem: string | null };

type TextRequest = TextPromptOptions & { resolve: (value: string | null) => void };

// `database` is null when the whole connection is being switched.
export type UnattendedWritesTarget = { connectionName: string, database: string | null };

type UnattendedWritesRequest = UnattendedWritesTarget & { resolve: (allowed: boolean) => void };

// One request of a kind shows at a time, the others wait their turn in the order they came. A request is answered
// once, and a `signal` that aborts answers it as cancelled, also while it's still waiting.
function promptQueue<R>(cancelled: (request: R) => void) {
  const [current, setCurrent] = createSignal<R | null>(null);
  // Kept apart from the signal, whose writes only apply later.
  let shown: R | null = null;
  const waiting: R[] = [];

  function finish(request: R) {
    if (shown === request) {
      shown = waiting.shift() ?? null;
      setCurrent(() => shown);
      return;
    }
    const at = waiting.indexOf(request);
    if (at >= 0) waiting.splice(at, 1);
  }

  function ask<T>(make: (answer: (value: T) => void) => R, signal: AbortSignal | undefined, resolve: (value: T) => void) {
    let answered = false;
    const request = make(value => {
      if (answered) return;
      answered = true;
      signal?.removeEventListener("abort", abort);
      finish(request);
      resolve(value);
    });
    function abort() {
      cancelled(request);
    }
    if (signal?.aborted) {
      cancelled(request);
      return;
    }
    signal?.addEventListener("abort", abort);
    if (shown === null) {
      shown = request;
      setCurrent(() => request);
    } else {
      waiting.push(request);
    }
  }

  return { current, ask };
}

function usePromptStateInner() {
  const secrets = promptQueue<SecretsRequest>(request => request.resolve(null));
  const hostKey = promptQueue<HostKeyRequest>(request => request.resolve(false));
  const changedKey = promptQueue<ChangedKeyRequest>(request => request.resolve(null));
  const confirms = promptQueue<ConfirmRequest>(request => request.resolve(null, false));
  const texts = promptQueue<TextRequest>(request => request.resolve(null));
  const unattendedWrites = promptQueue<UnattendedWritesRequest>(request => request.resolve(false));

  function askToAllowUnattendedWrites(target: UnattendedWritesTarget): Promise<boolean> {
    return new Promise(resolve => unattendedWrites.ask<boolean>(answer => ({ ...target, resolve: answer }), undefined, resolve));
  }

  function askForText(options: TextPromptOptions, signal?: AbortSignal): Promise<string | null> {
    return new Promise(resolve => texts.ask<string | null>(answer => ({ ...options, resolve: answer }), signal, resolve));
  }

  function confirm(options: ConfirmOptions, signal?: AbortSignal): Promise<boolean> {
    return new Promise(resolve => confirms.ask<boolean>(answer => ({ ...options, resolve: chosen => answer(chosen === "confirm") }), signal, resolve));
  }

  // Null when cancelled, else whether the switch was on.
  function confirmWithOption(options: ConfirmOptions & { option: string }): Promise<{ option: boolean } | null> {
    return new Promise(resolve => confirms.ask<{ option: boolean } | null>(
      answer => ({ ...options, resolve: (chosen, option) => answer(chosen === "confirm" ? { option } : null) }),
      undefined,
      resolve,
    ));
  }

  // Two ways to go on and Cancel. Null when cancelled, else which button and whether the switch was on.
  function choose(options: ConfirmOptions & { otherLabel?: string, option?: string }): Promise<{ choice: "confirm" | "other", option: boolean } | null> {
    return new Promise(resolve => confirms.ask<{ choice: "confirm" | "other", option: boolean } | null>(
      answer => ({ ...options, resolve: (chosen, option) => answer(chosen ? { choice: chosen, option } : null) }),
      undefined,
      resolve,
    ));
  }

  function askForSecrets(connectionName: string, slots: SecretSlot[], canSave: boolean, text: SecretsPromptText = {}): Promise<SecretsAnswer | null> {
    return new Promise(resolve => secrets.ask<SecretsAnswer | null>(answer => ({
      connectionName,
      slots,
      canSave,
      title: text.title ?? "Credentials needed",
      submitLabel: text.submitLabel ?? "Connect",
      resolve: answer,
    }), undefined, resolve));
  }

  function askToTrustHostKey(detail: UnknownHostKey): Promise<boolean> {
    return new Promise(resolve => hostKey.ask<boolean>(answer => ({ detail, resolve: answer }), undefined, resolve));
  }

  function askToReplaceHostKey(detail: ChangedHostKey): Promise<string | null> {
    return new Promise(resolve => changedKey.ask<string | null>(answer => ({ detail, resolve: answer }), undefined, resolve));
  }

  return {
    secretsRequest: secrets.current,
    hostKeyRequest: hostKey.current,
    changedKeyRequest: changedKey.current,
    confirmRequest: confirms.current,
    textRequest: texts.current,
    unattendedWritesRequest: unattendedWrites.current,
    askToAllowUnattendedWrites,
    askForSecrets,
    askToTrustHostKey,
    askToReplaceHostKey,
    confirm,
    confirmWithOption,
    choose,
    askForText,
  };
}

const usePromptState = createRoot(usePromptStateInner);
export default usePromptState;
