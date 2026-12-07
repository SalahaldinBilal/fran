import styles from "./AddRepositoriesModal.module.scss";
import { For, Match, Show, Switch, createEffect, createMemo, createSignal } from "solid-js";
import { FolderGit, Globe, Lock } from "@core/icons";
import useGitState from "@core/states/gitState";
import useForgeState from "@core/states/forgeState";
import { createClosedSections, repositorySections } from "@core/helpers/git/repositorySections";
import SectionToggle, { SectionBody } from "@core/components/SectionToggle/SectionToggle";
import { plural } from "@core/helpers";
import { Included } from "@core/types";
import Modal from "@core/components/Modal/Modal";
import Button from "@core/components/Button/Button";
import Spinner from "@core/components/Spinner/Spinner";
import { fullTextTooltip, tooltip } from "@core/components/Tooltip/Tooltip";
import CheckBox from "./CheckBox";

// The repositories found under a folder that isn't one, each with a box. Ones already added can't be picked again.
function AddRepositoriesModal() {
  const git = useGitState;
  const shown = createMemo(() => git.addMany());
  const found = createMemo(() => shown()?.found ?? null);
  const [picked, setPicked] = createSignal<Set<string>>(new Set());
  const [adding, setAdding] = createSignal(false);
  const closed = createClosedSections();
  const open = createMemo(() => found()?.repositories.filter(repository => !repository.added) ?? []);
  // By owner like the clone dialog, from each one's remote.
  const sections = createMemo(() => {
    const listable = (found()?.repositories ?? []).map(repository => ({ ...repository, remotes: repository.remote ? [{ name: "origin", url: repository.remote }] : [] }));
    return repositorySections(listable, [], useForgeState.accounts(), useForgeState.orgsOf);
  });
  const allState = createMemo<Included>(() => {
    const count = picked().size;
    if (count === 0) return "none";
    return count === open().length ? "all" : "some";
  });

  // Every new one starts picked.
  createEffect(() => found(), list => {
    setPicked(new Set(list?.repositories.filter(repository => !repository.added).map(repository => repository.path) ?? []));
  });

  // Where it is under the picked folder, like "clients/acme".
  function relative(path: string): string {
    const folder = shown()?.folder ?? "";
    const rest = path.startsWith(folder) ? path.slice(folder.length).replace(/^[\\/]+/, "") : path;
    return rest.replaceAll("\\", "/") || ".";
  }

  function toggle(path: string) {
    const next = new Set(picked());
    if (next.has(path)) next.delete(path);
    else next.add(path);
    setPicked(next);
  }

  function toggleAll() {
    setPicked(allState() === "all" ? new Set<string>() : new Set(open().map(repository => repository.path)));
  }

  async function add() {
    if (picked().size === 0 || adding()) return;
    setAdding(true);
    await git.addRepositories([...picked()]);
    setAdding(false);
  }

  return (
    <Modal
      show={shown() !== null}
      onHide={git.closeAddMany}
      dismissible={!adding()}
      title="Add repositories"
      subtitle={shown()?.folder}
      width={560}
      footer={
        <>
          <Button variant="subtle" onClick={git.closeAddMany} disabled={adding()}>Cancel</Button>
          <Button variant="primary" onClick={() => void add()} disabled={picked().size === 0 || adding()}>
            <Show when={adding()}>
              <Spinner size={13} />
            </Show>
            {picked().size > 0 ? `Add ${plural(picked().size, "repository", "repositories")}` : "Add"}
          </Button>
        </>
      }
    >
      <Show
        when={found()}
        fallback={
          <div class={styles.Looking}>
            <Spinner size={16} />
            Looking for repositories
          </div>
        }
      >
        {list => (
          <div class={styles.Body}>
            <div class={styles.All}>
              <CheckBox state={allState()} label={allState() === "all" ? "Pick none" : "Pick all"} disabled={open().length === 0} onToggle={toggleAll} />
              <span>{plural(list().repositories.length, "repository", "repositories")} found</span>
            </div>
            <div class={styles.List}>
              <For each={sections()} keyed={section => section.key}>
                {section => (
                  <>
                    <SectionToggle
                      class={styles.Section}
                      title={section().title}
                      kind={section().kind}
                      open={closed.isOpen(section().key)}
                      count={section().repositories.length}
                      onToggle={() => closed.toggle(section().key)}
                    />
                    <SectionBody open={closed.isOpen(section().key)}>
                      <For each={section().repositories} keyed={repository => repository.path}>
                        {repository => {
                          const checked = createMemo<Included>(() => (repository().added || picked().has(repository().path) ? "all" : "none"));
                          // Like the clone dialog: a lock for private, a globe for public, a folder when no account lists it.
                          const hidden = createMemo(() => useForgeState.privacyOf(repository()));
                          return (
                            <div
                              class={[styles.Row, { [styles.Added]: repository().added }]}
                              onClick={() => {
                                if (!repository().added) toggle(repository().path);
                              }}
                            >
                              <CheckBox state={checked()} label={repository().added ? "Already in Fran" : repository().name} disabled={repository().added} onToggle={() => toggle(repository().path)} />
                              <span class={[styles.Icon, { [styles.Private]: hidden() === true }]} ref={tooltip(() => (hidden() === null ? undefined : hidden() ? "Private" : "Public"))}>
                                <Switch fallback={<FolderGit size={15} />}>
                                  <Match when={hidden() === true}><Lock size={15} /></Match>
                                  <Match when={hidden() === false}><Globe size={15} /></Match>
                                </Switch>
                              </span>
                              <span class={styles.Name}>{repository().name}</span>
                              <span class={styles.Where} ref={fullTextTooltip(() => repository().path)}>{relative(repository().path)}</span>
                              <Show when={repository().added}>
                                <span class={styles.Badge}>Added</span>
                              </Show>
                            </div>
                          );
                        }}
                      </For>
                    </SectionBody>
                  </>
                )}
              </For>
            </div>
            <Show when={list().cutShort}>
              <span class={styles.Note}>Fran stopped looking after 50,000 folders, so some may be missing. Pick a folder further down to see them.</span>
            </Show>
          </div>
        )}
      </Show>
    </Modal>
  );
}

export default AddRepositoriesModal;
