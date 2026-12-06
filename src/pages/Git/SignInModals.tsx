import styles from "./SignInModals.module.scss";
import { Show, createEffect, createMemo, createSignal } from "solid-js";
import { Copy } from "@core/icons";
import useForgeState, { GITHUB_HOST } from "@core/states/forgeState";
import { copyText } from "@core/helpers/clipboard";
import { errorMessage } from "@core/helpers/errors";
import { safeInvoke } from "@core/helpers/safeInvoke";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Field from "@core/components/Field/Field";
import Input from "@core/components/Input/Input";
import Spinner from "@core/components/Spinner/Spinner";

// The code to enter on GitHub, while Fran waits for it.
function DeviceModal() {
  const forge = useForgeState;
  const device = createMemo(() => forge.device());

  return (
    <Modal show={device() !== null} onHide={forge.cancelSignIn} dismissible={false} title="Sign in to GitHub" width={440} footer={<Button variant="subtle" onClick={forge.cancelSignIn}>Cancel</Button>}>
      <div class={styles.Device}>
        <p>Enter this code on the page that opened in your browser.</p>
        <div class={styles.CodeRow}>
          <span class={styles.Code}>{device()?.userCode}</span>
          <Button icon size="sm" tooltip="Copy the code" onClick={() => void copyText(device()?.userCode ?? "", "Code")}>
            <Copy size={14} />
          </Button>
        </div>
        <Button variant="subtle" onClick={() => void safeInvoke("open_link", { url: device()?.verificationUri ?? "" })}>Open the page again</Button>
        <span class={styles.Waiting}>
          <Spinner size={14} />
          Waiting for GitHub
        </span>
      </div>
    </Modal>
  );
}

// A personal access token, for GitHub, or for GitHub Enterprise Server by its host name.
function TokenModal() {
  const forge = useForgeState;
  const host = createMemo(() => forge.tokenFor());
  const [typedHost, setTypedHost] = createSignal("");
  const [token, setToken] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [problem, setProblem] = createSignal<string | null>(null);
  const enterprise = createMemo(() => host() !== null && host() !== GITHUB_HOST);
  const tokenPage = createMemo(() => `https://${enterprise() ? typedHost().trim() || "github.example.com" : GITHUB_HOST}/settings/tokens`);
  const ready = createMemo(() => token().trim() !== "" && (!enterprise() || typedHost().trim() !== "") && !busy());

  createEffect(() => host(), current => {
    if (current === null) return;
    setTypedHost(current === GITHUB_HOST ? "" : current);
    setToken("");
    setProblem(null);
  });

  async function save() {
    if (!ready()) return;
    setBusy(true);
    setProblem(null);
    try {
      await forge.addToken(enterprise() ? typedHost() : GITHUB_HOST, token());
    } catch (error) {
      setProblem(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Modal
      show={host() !== null}
      onHide={forge.closeTokenSignIn}
      dismissible={false}
      title={enterprise() ? "Sign in to GitHub Enterprise" : "Sign in to GitHub with a token"}
      width={480}
      footer={
        <>
          <Button variant="subtle" onClick={forge.closeTokenSignIn} disabled={busy()}>Cancel</Button>
          <Button variant="primary" onClick={() => void save()} disabled={!ready()}>{busy() ? "Checking" : "Sign in"}</Button>
        </>
      }
    >
      <form
        class={styles.Form}
        onSubmit={event => {
          event.preventDefault();
          void save();
        }}
      >
        <Show when={enterprise()}>
          <Field label="Server" hint="Its host name, like github.example.com">
            <Input value={typedHost()} onValue={setTypedHost} placeholder="github.example.com" mono autofocus disabled={busy()} />
          </Field>
        </Show>
        <Field
          label="Token"
          hint={
            <>
              A personal access token with the repo, workflow, read:org and user:email scopes. Add write:ssh_signing_key to add signing keys from Fran.{" "}
              <a href="#" onClick={event => {
                event.preventDefault();
                void safeInvoke("open_link", { url: tokenPage() });
              }}>Make one</a>
            </>
          }
        >
          <Input value={token()} onValue={setToken} type="password" mono autofocus={!enterprise()} disabled={busy()} />
        </Field>
        <Show when={problem()}>
          <span class={styles.Problem}>{problem()}</span>
        </Show>
        <button type="submit" hidden />
      </form>
    </Modal>
  );
}

function SignInModals() {
  return (
    <>
      <DeviceModal />
      <TokenModal />
    </>
  );
}

export default SignInModals;
