import shared from "./Panels.module.scss";
import { For, Match, Switch, createMemo, onSettled } from "solid-js";
import { Download, ExternalLink, FolderGit, FolderPlus, Globe, Lock, Plus, Server } from "@core/icons";
import useGitState from "@core/states/gitState";
import useForgeState from "@core/states/forgeState";
import { repositorySections } from "@core/helpers/git/repositorySections";
import { tooltip } from "@core/components/Tooltip/Tooltip";
import { shownFolder } from "@core/helpers/git/sshFolder";
import useContextMenuState from "@core/states/contextMenuState";
import { plural } from "@core/helpers";
import { Repository } from "@core/types";
import Button from "@core/components/Button/Button";
import EmptyState from "@core/components/EmptyState/EmptyState";
import SectionToggle, { SectionBody } from "@core/components/SectionToggle/SectionToggle";
import Spinner from "@core/components/Spinner/Spinner";
import { ItemIcon } from "@core/components/ItemParts/ItemParts";
import PanelFrame from "./PanelFrame";
import { repositoryMenuItems } from "@core/pages/Git/repositoryMenu";
import { PanelProps } from "./types";

// What a Git tab that has it open knows: its branch and how many files changed.
function openState(id: string): string | null {
  const open = Object.values(useGitState.store.tabs).find(tab => tab.repositoryId === id && tab.status);
  const status = open?.status;
  if (!status) return null;
  const branch = status.branch.name ?? "Detached";
  return status.all > 0 ? `${branch}, ${plural(status.all, "change")}` : branch;
}

function RepositoryRow(props: { repository: Repository }) {
  const git = useGitState;
  const sub = createMemo(() => (props.repository.path ? shownFolder(props.repository.path) : "Not on this computer"));
  const state = createMemo(() => openState(props.repository.id));
  // Like the clone dialog: a lock for private, a globe for public, a folder when no signed-in account lists it.
  const hidden = createMemo(() => useForgeState.privacyOf(props.repository));

  function openMenu(event: MouseEvent) {
    useContextMenuState.openContextMenu(event, [
      { label: "Open", icon: ExternalLink, onSelect: () => void git.openGit(props.repository.id) },
      { separator: true },
      ...repositoryMenuItems(props.repository.id, null),
    ]);
  }

  return (
    <button
      type="button"
      class={shared.Row}
      style={{ "--row-color": props.repository.color ?? "var(--accent)" }}
      onClick={() => void git.openGit(props.repository.id)}
      onContextMenu={openMenu}
    >
      <ItemIcon>
        <span class={shared.Visibility} ref={tooltip(() => (hidden() === null ? undefined : hidden() ? "Private" : "Public"))}>
          <Switch fallback={<FolderGit size={15} />}>
            <Match when={hidden() === true}><Lock size={15} /></Match>
            <Match when={hidden() === false}><Globe size={15} /></Match>
          </Switch>
        </span>
      </ItemIcon>
      <span class={shared.RowText}>
        <span class={shared.RowName}>{props.repository.name}</span>
        <span class={shared.RowSub}>{sub()}</span>
      </span>
      <span class={shared.RowEnd}>{state()}</span>
    </button>
  );
}

function RepositoriesPanel(props: PanelProps) {
  const git = useGitState;

  onSettled(() => git.ensureLoaded());

  const all = createMemo(() => git.repositories());
  const searching = createMemo(() => props.search.trim() !== "");
  const filtered = createMemo(() => {
    const needle = props.search.trim().toLowerCase();
    if (!needle) return all();
    return all().filter(repository => [repository.name, repository.path ?? ""].some(text => text.toLowerCase().includes(needle)));
  });
  // The last opened ones, then Fran's groups, then by owner like the clone dialog, then the ones on no forge.
  const sections = createMemo(() => {
    const shown = new Set(filtered());
    const recent = git.recentRepositories().filter(repository => shown.has(repository));
    return [
      ...(recent.length > 0 ? [{ key: "recent", title: "Recent", kind: null, repositories: recent }] : []),
      ...repositorySections(filtered(), git.repositoryGroups(), useForgeState.accounts(), useForgeState.orgsOf),
    ];
  });
  const count = createMemo(() => (all().length > 0 ? all().length : null));

  return (
    <PanelFrame
      title="Repositories"
      icon={FolderGit}
      count={count()}
      controls={props.controls}
      actions={
        <>
          <Button icon size="sm" tooltip="Clone a repository" onClick={() => git.openClone(null)}>
            <Download size={14} />
          </Button>
          <Button icon size="sm" tooltip="Add a folder" onClick={() => void git.addRepository(null)}>
            <FolderPlus size={14} />
          </Button>
          <Button icon size="sm" tooltip="New repository" onClick={() => void git.createRepository(null)}>
            <Plus size={14} />
          </Button>
          <Button icon size="sm" tooltip="Open on an SSH host" onClick={() => git.openOnHost(null)}>
            <Server size={14} />
          </Button>
        </>
      }
    >
      <Switch>
        <Match when={!git.loaded()}>
          <div class={shared.Center}><Spinner size={18} /></div>
        </Match>
        <Match when={all().length === 0}>
          <div class={shared.Center}>
            <EmptyState
              icon={FolderGit}
              title="No repositories yet"
              description="Add a repository's folder or a folder that holds several, clone one, or make a new one."
              actions={
                <>
                  <Button variant="subtle" onClick={() => git.openClone(null)}>
                    <Download size={14} />
                    Clone
                  </Button>
                  <Button variant="primary" onClick={() => void git.addRepository(null)}>
                    <FolderPlus size={14} />
                    Add a folder
                  </Button>
                </>
              }
            />
          </div>
        </Match>
        <Match when={filtered().length === 0}>
          <div class={shared.Center}>
            <EmptyState title="Nothing matches" description={`No repository matches "${props.search.trim()}".`} />
          </div>
        </Match>
        <Match when={true}>
          <div class={shared.Rows}>
            <For each={sections()} keyed={section => section.key}>
              {section => {
                const open = createMemo(() => searching() || git.closedSections.isOpen(section().key));
                return (
                  <>
                    <SectionToggle
                      class={shared.SectionTitle}
                      title={section().title}
                      kind={section().kind}
                      open={open()}
                      count={section().repositories.length}
                      onToggle={() => git.closedSections.toggle(section().key)}
                    />
                    <SectionBody open={open()}>
                      <For each={section().repositories} keyed={repository => repository.id}>
                        {repository => <RepositoryRow repository={repository()} />}
                      </For>
                    </SectionBody>
                  </>
                );
              }}
            </For>
          </div>
        </Match>
      </Switch>
    </PanelFrame>
  );
}

export default RepositoriesPanel;
