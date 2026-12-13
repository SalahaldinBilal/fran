import styles from "./Settings.module.scss";
import { createSignal, onSettled } from "solid-js";
import { open } from "@tauri-apps/plugin-dialog";
import { FolderOpen } from "@core/icons";
import useSettingsState, { AUTO_FETCH_MINUTES, HistoryOrder, SwitchWithChanges } from "@core/states/settingsState";
import useGitState from "@core/states/gitState";
import useToastState from "@core/states/toastState";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { everyLabel } from "@core/helpers/git/autoFetch";
import { ChangesOrder, ChangesView } from "@core/types";
import Select, { SelectItem } from "@core/components/Select/Select";
import Input from "@core/components/Input/Input";
import Button from "@core/components/Button/Button";
import Toggle from "@core/components/Switch/Switch";
import { SettingGroup, SettingRow, SettingsPage } from "./SettingsLayout";
import GitAccounts from "./GitAccounts";
import GitEditors from "./GitEditors";
import GitTerminals from "./GitTerminals";

const FETCH_ITEMS: SelectItem<number>[] = AUTO_FETCH_MINUTES.map(minutes => ({ value: minutes, label: everyLabel(minutes) }));
const ORDER_ITEMS: SelectItem<HistoryOrder>[] = [
  { value: "best", label: "Best match first" },
  { value: "newest", label: "Newest first" },
];
const CHANGES_ORDER_ITEMS: SelectItem<ChangesOrder>[] = [
  { value: "path", label: "Path" },
  { value: "name", label: "File name" },
  { value: "change", label: "Kind of change" },
];
const SWITCH_ITEMS: SelectItem<SwitchWithChanges>[] = [
  { value: "ask", label: "Ask each time" },
  { value: "bring", label: "Bring them along" },
  { value: "stash", label: "Stash them on the branch left" },
];
const CHANGES_VIEW_ITEMS: SelectItem<ChangesView>[] = [
  { value: "list", label: "In a list" },
  { value: "tree", label: "In folders" },
];

function GitSettings() {
  const { settings, updateGit } = useSettingsState;
  // Typed paths are saved when the field is left, not on every key.
  const [draft, setDraft] = createSignal(() => settings.git.cloneFolder);
  const [defaultFolder, setDefaultFolder] = createSignal("");

  onSettled(() => {
    void safeInvoke("git_clone_start", { url: "" }).then(start => setDefaultFolder(start.defaultFolder ?? "")).catch(() => undefined);
  });

  function commit() {
    const folder = draft().trim();
    if (folder !== settings.git.cloneFolder) void updateGit({ cloneFolder: folder });
  }

  async function browse() {
    try {
      const picked = await open({ directory: true, multiple: false, title: "Folder for clones", defaultPath: settings.git.cloneFolder || defaultFolder() || undefined });
      if (typeof picked === "string") void updateGit({ cloneFolder: picked });
    } catch (error) {
      useToastState.pushError(error);
    }
  }

  return (
    <SettingsPage title="Git" description="Accounts, repositories, fetching, changes, editors, terminals and history.">
      <GitAccounts />

      <SettingGroup title="Repositories">
        <SettingRow name="Clone into" hint="New clones go in a folder of their own here. Leave empty for Fran in Documents. Kept on this computer only.">
          <div class={styles.PathField}>
            <Input
              value={draft()}
              onValue={setDraft}
              onBlur={commit}
              onKeyDown={event => {
                if (event.key === "Enter") commit();
              }}
              placeholder={defaultFolder()}
              mono
              after={
                <Button icon size="sm" tooltip="Browse" onClick={() => void browse()}>
                  <FolderOpen size={14} />
                </Button>
              }
            />
          </div>
        </SettingRow>
      </SettingGroup>

      <SettingGroup title="Fetching and pushing">
        <SettingRow
          name="Auto fetch"
          hint="Fetches open repositories in the background. Never asks for a password and waits on a metered connection. A repository can choose its own in its settings."
        >
          <Select value={settings.git.autoFetchMinutes} items={FETCH_ITEMS} onChange={autoFetchMinutes => updateGit({ autoFetchMinutes })} />
        </SettingRow>
        <SettingRow
          name="Push tag changes with the branch"
          hint="New tags go with a push, and tags you delete are deleted on the remote too. A tag can stay on this computer from its menu in the branch picker."
        >
          <Toggle checked={settings.git.pushTags} onChange={pushTags => void updateGit({ pushTags })} />
        </SettingRow>
      </SettingGroup>

      <SettingGroup title="Conflicts">
        <SettingRow
          name="Remember how conflicts were resolved"
          hint="When the same conflict comes up again, in a rebase or a merge done over, git resolves it the way you did before. Check the result before going on."
        >
          <Toggle checked={settings.git.rememberResolutions} onChange={rememberResolutions => void updateGit({ rememberResolutions })} />
        </SettingRow>
      </SettingGroup>

      <SettingGroup title="Changes">
        <SettingRow name="Show files" hint="The button next to the filter switches this too.">
          <Select value={settings.git.changesView} items={CHANGES_VIEW_ITEMS} onChange={view => void useGitState.setChangesView(view)} />
        </SettingRow>
        <SettingRow name="Sort files by" hint="The button next to the filter switches this too.">
          <Select value={settings.git.changesOrder} items={CHANGES_ORDER_ITEMS} onChange={order => void updateGit({ changesOrder: order })} />
        </SettingRow>
        <SettingRow name="Wrap long lines" hint="In every diff. The button above a diff switches this too.">
          <Toggle checked={settings.git.wrapLines} onChange={wrapLines => void updateGit({ wrapLines })} />
        </SettingRow>
        <SettingRow name="Switching branch with changes" hint="Stashed changes are offered back when you return to the branch.">
          <Select value={settings.git.switchWithChanges} items={SWITCH_ITEMS} onChange={switchWithChanges => void updateGit({ switchWithChanges })} />
        </SettingRow>
      </SettingGroup>

      <GitEditors />

      <GitTerminals />

      <SettingGroup title="History">
        <SettingRow name="Search results" hint="The button next to the search switches this too.">
          <Select value={settings.git.historyOrder} items={ORDER_ITEMS} onChange={order => void useGitState.setHistoryOrder(order)} />
        </SettingRow>
        <SettingRow name="Show the graph" hint="Lines between commits and their branches. Hidden while searching or with filters that cut the list. The button next to the search switches this too.">
          <Toggle checked={settings.git.historyGraph} onChange={shown => void useGitState.setHistoryGraph(shown)} />
        </SettingRow>
        <SettingRow name="Author pictures" hint="From GitHub, for repositories whose remote is there. Sends authors' emails to GitHub. Initials show otherwise.">
          <Toggle checked={settings.git.authorPictures} onChange={authorPictures => void updateGit({ authorPictures })} />
        </SettingRow>
      </SettingGroup>
      <SettingGroup title="Notifications">
        <SettingRow name="A review is asked of you" hint="From the accounts you're signed in to, while Fran runs. The system shows them when Fran isn't the window in front.">
          <Toggle checked={settings.git.notify.reviewRequested} onChange={reviewRequested => void updateGit({ notify: { ...settings.git.notify, reviewRequested } })} />
        </SettingRow>
        <SettingRow name="You're mentioned">
          <Toggle checked={settings.git.notify.mention} onChange={mention => void updateGit({ notify: { ...settings.git.notify, mention } })} />
        </SettingRow>
        <SettingRow name="New comments" hint="On what you opened or take part in.">
          <Toggle checked={settings.git.notify.comment} onChange={comment => void updateGit({ notify: { ...settings.git.notify, comment } })} />
        </SettingRow>
        <SettingRow name="Checks failed">
          <Toggle checked={settings.git.notify.checksFailed} onChange={checksFailed => void updateGit({ notify: { ...settings.git.notify, checksFailed } })} />
        </SettingRow>
      </SettingGroup>
    </SettingsPage>
  );
}

export default GitSettings;
