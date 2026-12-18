import styles from "./App.module.scss";
import { For, Show, createMemo, onSettled } from "solid-js";
import { Dynamic } from "@solidjs/web";
import {
  Bot, Cloud as CloudIcon, CloudAlert, CloudCheck, CloudSync, Database, FolderOpen, GitBranch, House, KeyRound, Lock, LucideIcon, Settings, Shield,
  ShieldCheck, SquarePlus, SquareTerminal, X,
} from "@core/icons";
import useSyncState, { OverallSync } from "./states/syncState";
import AddCloudModal from "./components/CloudModals/AddCloudModal";
import RecoveryKeyModal from "./components/CloudModals/RecoveryKeyModal";
import { setVpnOnComputer, watchVpnPrompts } from "./helpers/vpnActions";
import { vpnBackendLabel } from "./helpers/vpn";
import { startTray } from "./helpers/tray";
import LockScreen from "./components/LockScreen/LockScreen";
import useLockState from "./states/lockState";
import TabStrip, { TabStripItem } from "./components/TabStrip/TabStrip";
import TitleBarMenu, { TitleBarPart } from "./components/TitleBarMenu/TitleBarMenu";
import { sessionTransactionFlag } from "./helpers/transactions";
import Button from "./components/Button/Button";
import Toasts from "./components/Toasts/Toasts";
import ContextMenuHost from "./components/ContextMenu/ContextMenuHost";
import TooltipHost from "./components/Tooltip/TooltipHost";
import Prompts from "./components/Prompts/Prompts";
import PortForwardModal from "./components/PortForwardModal/PortForwardModal";
import CloneModal from "./pages/Git/CloneModal";
import SshRepositoryModal from "./pages/Git/SshRepositoryModal";
import PublishModal from "./pages/Git/PublishModal";
import SignInModals from "./pages/Git/SignInModals";
import DiscardedModal from "./pages/Git/DiscardedModal";
import TagModal from "./pages/Git/TagModal";
import StashModal from "./pages/Git/StashModal";
import RebasePlanModal from "./pages/Git/RebasePlanModal";
import WorktreeModal from "./pages/Git/WorktreeModal";
import CreateRequestModal from "./pages/Git/CreateRequestModal";
import MergeModal from "./pages/Git/MergeModal";
import MergeRequestModal from "./pages/Git/MergeRequestModal";
import StartRunModal from "./pages/Git/StartRunModal";
import RepositorySettingsModal from "./pages/Git/RepositorySettingsModal";
import AddRepositoriesModal from "./pages/Git/AddRepositoriesModal";
import HostEditor from "./components/HostEditor/HostEditor";
import SshImportModal from "./components/SshImport/SshImportModal";
import Secrets from "./pages/Secrets/Secrets";
import TerminalPage from "./pages/Terminal/Terminal";
import SftpPage from "./pages/Sftp/Sftp";
import useSftpState from "./states/sftpState";
import GitPage from "./pages/Git/Git";
import { openMenuBelow } from "./pages/Git/RepoPicker";
import useGitState from "./states/gitState";
import SnippetEditor from "./components/SnippetEditor/SnippetEditor";
import ForwardRuleEditor from "./components/ForwardRuleEditor/ForwardRuleEditor";
import useSshState from "./states/sshState";
import useVpnState from "./states/vpnState";
import VpnEditor from "./components/VpnEditor/VpnEditor";
import useTerminalState from "./states/terminalState";
import useSnippetsState from "./states/snippetsState";
import useSecretsState from "./states/secretsState";
import SecretEditor from "./components/SecretEditor/SecretEditor";
import LinkSecretsModal from "./components/SecretEditor/LinkSecretsModal";
import AgentApprovalModal from "./components/AgentApprovalModal/AgentApprovalModal";
import VpnLogModal from "./components/VpnLogModal/VpnLogModal";
import useAgentState from "./states/agentState";
import Home from "./pages/Home/Home";
import Workspace from "./pages/Workspace/Workspace";
import Agents from "./pages/Agents/Agents";
import SettingsPage from "./pages/Settings/Settings";
import SyncPage from "./pages/Sync/Sync";
import Onboarding from "./pages/Onboarding/Onboarding";
import useOnboardingState from "./states/onboardingState";
import { featureOn } from "./helpers/features";
import useWorkspaceState, { AGENTS_TAB_ID, HOME_TAB_ID, SECRETS_TAB_ID, SETTINGS_TAB_ID, SYNC_TAB_ID } from "./states/workspaceState";
import useContextMenuState from "./states/contextMenuState";
import useConnectionsState from "./states/connectionsState";
import useVaultState from "./states/vaultState";
import useSavedQueriesState from "./states/savedQueriesState";
import useSettingsState from "./states/settingsState";
import useUpdaterState from "./states/updaterState";
import useModalState from "./states/modalState";
import WindowControls from "./components/WindowControls/WindowControls";
import UpdateBanner from "./components/UpdateBanner/UpdateBanner";
import { installGlobalContextMenu } from "./helpers/globalContextMenu";
import { IS_MAC, skipsConfirm } from "./helpers/platform";
import { safeInvoke } from "./helpers/safeInvoke";
import { keepOrder, plural } from "./helpers";

const SYNC_ICONS: Record<OverallSync, LucideIcon> = { off: CloudIcon, waiting: CloudIcon, syncing: CloudSync, upToDate: CloudCheck, error: CloudAlert };

const SYNC_TOOLTIPS: Record<OverallSync, string> = {
  off: "Sync, not set up",
  waiting: "Sync, starting",
  syncing: "Syncing",
  upToDate: "Sync, up to date",
  error: "Sync failed",
};

const SYNC_NOTES: Record<OverallSync, string> = { off: "Not set up", waiting: "Starting", syncing: "Syncing", upToDate: "Up to date", error: "Failed" };

function App() {
  const workspace = useWorkspaceState;
  const agent = useAgentState;
  const { openContextMenu } = useContextMenuState;

  const agentsOpen = createMemo(() => workspace.store.globalTabs.some(tab => tab.kind === "agents"));
  const databaseOn = createMemo(() => featureOn("database"));
  const settingsOpen = createMemo(() => workspace.store.globalTabs.some(tab => tab.kind === "settings"));
  const secretsOpen = createMemo(() => workspace.store.globalTabs.some(tab => tab.kind === "secrets"));
  const pendingChanges = createMemo(() => agent.approvals.length);
  const agentsTooltip = createMemo(() => (pendingChanges() > 0 ? `Agents, ${plural(pendingChanges(), "change")} waiting` : "Agents"));
  const vpnOn = createMemo(() => featureOn("vpn"));
  const vpnsOnComputer = createMemo(() => useVpnState.onComputerCount());
  const vpnButtonClass = createMemo(() => (vpnsOnComputer() > 0 ? `${styles.AgentsButton} ${styles.VpnOn}` : styles.AgentsButton));
  const vpnTooltip = createMemo(() => (vpnsOnComputer() > 0 ? `VPN, ${plural(vpnsOnComputer(), "VPN")} on for this computer` : "VPN"));
  const syncOpen = createMemo(() => workspace.store.globalTabs.some(tab => tab.kind === "sync"));
  const syncIcon = createMemo(() => SYNC_ICONS[useSyncState.overall()]);
  const syncTooltip = createMemo(() => SYNC_TOOLTIPS[useSyncState.overall()]);
  const syncButtonClass = createMemo(() => (useSyncState.overall() === "error" ? `${styles.AgentsButton} ${styles.SyncFailed}` : styles.AgentsButton));

  // Centered under the button or tile that was clicked, not at the mouse, and below the compact title bar's panel.
  function openVpnMenu(event: MouseEvent) {
    const profiles = useVpnState.file.profiles;
    const clicked = event.currentTarget as HTMLElement;
    openMenuBelow(clicked, profiles.length === 0
      ? [{ label: "No VPNs yet", disabled: true }]
      : profiles.map(profile => {
        const on = useVpnState.onComputer(profile.id);
        const turning = useVpnState.turningOn(profile.id);
        const backend = vpnBackendLabel(useVpnState.status(profile.id));
        return {
          label: profile.label,
          icon: on ? ShieldCheck : Shield,
          hint: turning ? "Turning on, click to stop" : on ? (backend ? `On ${backend}` : "On for this computer") : "Off",
          onSelect: event => void setVpnOnComputer(profile, !on, skipsConfirm(event)),
        };
      }), true, clicked.closest<HTMLElement>("[data-title-bar-panel]"));
  }

  const tabItems = createMemo<TabStripItem[]>(() =>
    workspace.store.globalTabs.map(tab => {
      if (tab.kind === "home") {
        return { id: tab.id, label: "Home", icon: House };
      }
      if (tab.kind === "agents") {
        return { id: tab.id, label: "Agents", icon: Bot, closable: true, movable: true };
      }
      if (tab.kind === "settings") {
        return { id: tab.id, label: "Settings", icon: Settings, closable: true, movable: true };
      }
      if (tab.kind === "secrets") {
        return { id: tab.id, label: "Secrets", icon: KeyRound, closable: true, movable: true };
      }
      if (tab.kind === "sync") {
        return { id: tab.id, label: "Sync", icon: CloudSync, closable: true, movable: true };
      }
      if (tab.kind === "sftp") {
        const current = useSftpState.tab(tab.id);
        const host = useSshState.host(current?.hostId ?? "");
        return {
          id: tab.id,
          label: host ? `${host.label} files` : "Files",
          icon: FolderOpen,
          iconColor: host?.color,
          tint: useSettingsState.settings.colorFill ? host?.color : null,
          busy: current?.status === "connecting" || (current?.transfers.some(item => item.status === "running") ?? false),
          closable: true,
          movable: true,
        };
      }
      if (tab.kind === "git") {
        const current = useGitState.tab(tab.id);
        const status = current?.status;
        return {
          id: tab.id,
          label: useGitState.repository(current?.repositoryId ?? null)?.name ?? "Git",
          icon: GitBranch,
          busy: Boolean(current?.opening || current?.busy),
          modified: Boolean(status && status.all > 0),
          closable: true,
          movable: true,
        };
      }
      if (tab.kind === "terminal") {
        const host = useSshState.host(useTerminalState.tab(tab.id)?.hostId ?? "");
        const connecting = Object.values(useTerminalState.tab(tab.id)?.panes ?? {}).some(pane => pane.status === "connecting");
        return {
          id: tab.id,
          label: host?.label ?? "Terminal",
          icon: SquareTerminal,
          iconColor: host?.color,
          tint: useSettingsState.settings.colorFill ? host?.color : null,
          busy: connecting,
          closable: true,
          movable: true,
        };
      }

      const session = workspace.store.sessions[tab.sessionId];
      return {
        id: tab.id,
        label: session?.profile.name ?? "Connection",
        icon: Database,
        iconColor: session?.profile.color,
        tint: useSettingsState.settings.colorFill ? session?.profile.color : null,
        closable: true,
        movable: true,
        flag: sessionTransactionFlag(session?.transactions ?? {}),
      };
    }),
  );

  const titleBarLeading = createMemo(() => (IS_MAC ? <div class={styles.TrafficLights} data-tauri-drag-region /> : undefined));

  // Pages keep their DOM order when tabs move, since moving a node resets its scroll.
  const sessionIds = createMemo<string[]>((previous = []) => keepOrder(
    previous,
    workspace.store.globalTabs.flatMap(tab => (tab.kind === "session" ? [tab.sessionId] : [])),
  ));
  const terminalIds = createMemo<string[]>((previous = []) => keepOrder(
    previous,
    workspace.store.globalTabs.flatMap(tab => (tab.kind === "terminal" ? [tab.id] : [])),
  ));
  const sftpIds = createMemo<string[]>((previous = []) => keepOrder(
    previous,
    workspace.store.globalTabs.flatMap(tab => (tab.kind === "sftp" ? [tab.id] : [])),
  ));
  const gitIds = createMemo<string[]>((previous = []) => keepOrder(
    previous,
    workspace.store.globalTabs.flatMap(tab => (tab.kind === "git" ? [tab.id] : [])),
  ));
  const gitOn = createMemo(() => featureOn("git"));
  const gitActive = createMemo(() => workspace.store.globalTabs.some(tab => tab.kind === "git" && tab.id === workspace.store.activeGlobalTabId));
  const gitTooltip = createMemo(() => (gitActive() ? "New Git tab" : "Git"));

  installGlobalContextMenu();

  // A middle click or the menu opens another Git tab from anywhere.
  function watchGitButton(button: HTMLButtonElement) {
    button.addEventListener("auxclick", event => {
      if (event.button === 1) void useGitState.openNewGitTab();
    });
    button.addEventListener("contextmenu", event => {
      useContextMenuState.openContextMenu(event, [{ label: "New Git tab", icon: SquarePlus, onSelect: () => void useGitState.openNewGitTab() }]);
    });
  }

  function openAgents() {
    agent.setView("activity");
    workspace.openAgents();
  }

  // Every button on its own, when the compact title bar is off.
  function FullActions() {
    return (
      <>
        <Show when={useLockState.enabled()}>
          <Button icon size="sm" tooltip="Lock Fran" onClick={() => void useLockState.lock()}>
            <Lock size={15} />
          </Button>
        </Show>
        <Button
          icon
          size="sm"
          class={syncButtonClass()}
          active={workspace.store.activeGlobalTabId === SYNC_TAB_ID}
          tooltip={syncTooltip()}
          onClick={workspace.openSync}
        >
          <Dynamic component={syncIcon()} size={16} />
        </Button>
        <Button
          icon
          size="sm"
          active={workspace.store.activeGlobalTabId === SECRETS_TAB_ID}
          tooltip="Secrets"
          onClick={workspace.openSecrets}
        >
          <KeyRound size={16} />
        </Button>
        <Show when={gitOn()}>
          <Button icon size="sm" tooltip={gitTooltip()} onClick={() => void (gitActive() ? useGitState.openNewGitTab() : useGitState.openGit())} ref={watchGitButton}>
            <GitBranch size={16} />
          </Button>
        </Show>
        <Show when={vpnOn()}>
          <Button
            icon
            size="sm"
            class={vpnButtonClass()}
            tooltip={vpnTooltip()}
            onClick={openVpnMenu}
          >
            <Shield size={16} />
            <Show when={vpnsOnComputer() > 0}>
              <span class={styles.VpnCount}>{vpnsOnComputer()}</span>
            </Show>
          </Button>
        </Show>
        <Show when={databaseOn()}>
          <Button
            icon
            size="sm"
            class={styles.AgentsButton}
            active={workspace.store.activeGlobalTabId === AGENTS_TAB_ID}
            tooltip={agentsTooltip()}
            onClick={openAgents}
          >
            <Bot size={16} />
            <Show when={agent.status().running}>
              <span class={styles.Live} />
            </Show>
            <Show when={pendingChanges() > 0}>
              <span class={styles.Pending}>{pendingChanges()}</span>
            </Show>
          </Button>
        </Show>
        <Button
          icon
          size="sm"
          active={workspace.store.activeGlobalTabId === SETTINGS_TAB_ID}
          tooltip="Settings"
          onClick={() => workspace.openSettings()}
        >
          <Settings size={16} />
        </Button>
      </>
    );
  }

  const titleBarParts = createMemo<TitleBarPart[]>(() => {
    const active = workspace.store.activeGlobalTabId;
    const sync = useSyncState.overall();
    const vpns = vpnsOnComputer();
    const waiting = pendingChanges();
    const parts: TitleBarPart[] = [
      {
        id: "sync",
        label: "Sync",
        icon: syncIcon(),
        note: SYNC_NOTES[sync],
        badge: sync === "error" ? { text: "!", tone: "bad" } : null,
        active: active === SYNC_TAB_ID,
        onSelect: () => workspace.openSync(),
      },
      { id: "secrets", label: "Secrets", icon: KeyRound, active: active === SECRETS_TAB_ID, onSelect: () => workspace.openSecrets() },
    ];
    if (gitOn()) {
      parts.push({ id: "git", label: "Git", icon: GitBranch, onSelect: () => void (gitActive() ? useGitState.openNewGitTab() : useGitState.openGit()) });
    }
    if (vpnOn()) {
      parts.push({
        id: "vpn",
        label: "VPN",
        icon: Shield,
        note: vpns > 0 ? `${vpns} on` : "Off",
        badge: vpns > 0 ? { text: String(vpns), tone: "good" } : null,
        opensMenu: true,
        onSelect: openVpnMenu,
      });
    }
    if (databaseOn()) {
      const connected = new Set(agent.sessions.map(session => session.agent)).size;
      const server = agent.status();
      parts.push({
        id: "agents",
        label: "Agents",
        icon: Bot,
        note: waiting > 0 ? `${waiting} waiting` : connected > 0 ? `${connected} connected` : server.running ? "Server running" : server.error ? "Server couldn't start" : "Server off",
        badge: waiting > 0 ? { text: String(waiting), tone: "warn" } : connected > 0 ? { text: String(connected), tone: "good" } : null,
        dot: server.running ? "good" : server.error ? "bad" : null,
        active: active === AGENTS_TAB_ID,
        onSelect: openAgents,
      });
    }
    if (useLockState.enabled()) parts.push({ id: "lock", label: "Lock", icon: Lock, onSelect: () => void useLockState.lock() });
    parts.push({ id: "settings", label: "Settings", icon: Settings, active: active === SETTINGS_TAB_ID, onSelect: () => workspace.openSettings() });
    return parts;
  });

  function startApp() {
    // Two frames so the first paint is done before the window swaps in, otherwise it shows blank.
    requestAnimationFrame(() => requestAnimationFrame(() => safeInvoke("show_main_window")));
    void useSettingsState.load().then(() => {
      void safeInvoke("prune_terminal_logs", { keepDays: useSettingsState.settings.terminal.logDays }).catch(() => undefined);
    });
    useLockState.start();
    void useUpdaterState.checkForUpdate();
    useConnectionsState.load();
    useSshState.load();
    useVpnState.load();
    watchVpnPrompts();
    startTray();
    useSnippetsState.load();
    useSecretsState.load();
    useSavedQueriesState.load();
    useVaultState.refresh();
    useAgentState.load();
    useSyncState.start();
  }

  // Deferred because state writes flush, and flush() throws inside onSettled.
  onSettled(() => queueMicrotask(startApp));

  return (
    <div class={styles.App}>
      <TabStrip
        variant="global"
        items={tabItems()}
        activeId={workspace.store.activeGlobalTabId}
        onSelect={workspace.activateGlobalTab}
        onClose={workspace.closeGlobalTab}
        onReorder={workspace.moveGlobalTab}
        onContextMenu={(event, id) => {
          if (id === HOME_TAB_ID) return;
          const kind = workspace.store.globalTabs.find(tab => tab.id === id)?.kind;
          openContextMenu(event, [
            {
              label: kind === "session" || kind === "terminal" || kind === "sftp" ? "Disconnect" : "Close",
              icon: X,
              onSelect: event => void workspace.closeGlobalTab(id, skipsConfirm(event)),
            },
          ]);
        }}
        dragRegion
        locked={useModalState.anyOpen()}
        leading={titleBarLeading()}
        trailing={
          <>
            <div class={[styles.Actions, { [styles.Locked]: useModalState.anyOpen() }]}>
              <Show when={useSettingsState.settings.compactTitleBar} fallback={<FullActions />}>
                <TitleBarMenu parts={titleBarParts()} />
              </Show>
            </div>
            <Show when={!IS_MAC}>
              <WindowControls />
            </Show>
          </>
        }
      />
      <UpdateBanner />
      <main class={styles.Content}>
        <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== HOME_TAB_ID }]}>
          <Home />
        </div>
        <For each={sessionIds()}>
          {sessionId => (
            <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== sessionId }]}>
              <Workspace sessionId={sessionId} />
            </div>
          )}
        </For>
        <For each={terminalIds()}>
          {tabId => (
            <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== tabId }]}>
              <TerminalPage tabId={tabId} />
            </div>
          )}
        </For>
        <For each={sftpIds()}>
          {tabId => (
            <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== tabId }]}>
              <SftpPage tabId={tabId} />
            </div>
          )}
        </For>
        <For each={gitIds()}>
          {tabId => (
            <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== tabId }]}>
              <GitPage tabId={tabId} />
            </div>
          )}
        </For>
        <Show when={agentsOpen()}>
          <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== AGENTS_TAB_ID }]}>
            <Agents />
          </div>
        </Show>
        <Show when={settingsOpen()}>
          <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== SETTINGS_TAB_ID }]}>
            <SettingsPage onOpenAgents={openAgents} />
          </div>
        </Show>
        <Show when={secretsOpen()}>
          <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== SECRETS_TAB_ID }]}>
            <Secrets />
          </div>
        </Show>
        <Show when={syncOpen()}>
          <div class={[styles.Page, { [styles.Hidden]: workspace.store.activeGlobalTabId !== SYNC_TAB_ID }]}>
            <SyncPage />
          </div>
        </Show>
        <Show when={useOnboardingState.shown()}>
          <Onboarding />
        </Show>
      </main>
      <Show when={useLockState.locked()}>
        <LockScreen />
      </Show>
      <AgentApprovalModal />
      <VpnLogModal />
      <Prompts />
      <PortForwardModal />
      <CloneModal />
      <SshRepositoryModal />
      <PublishModal />
      <SignInModals />
      <DiscardedModal />
      <TagModal />
      <StashModal />
      <RebasePlanModal />
      <WorktreeModal />
      <CreateRequestModal />
      <MergeModal />
      <MergeRequestModal />
      <StartRunModal />
      <RepositorySettingsModal />
      <AddRepositoriesModal />
      <HostEditor />
      <VpnEditor />
      <SnippetEditor />
      <SecretEditor />
      <LinkSecretsModal />
      <AddCloudModal />
      <RecoveryKeyModal />
      <ForwardRuleEditor />
      <SshImportModal />
      <ContextMenuHost />
      <TooltipHost />
      <Toasts />
    </div>
  );
}

export default App;
