import { createRoot, createSignal, createStore, reconcile } from "solid-js";
import { immediateWrite } from "@core/helpers/immediateWrite";
import { safeInvoke } from "@core/helpers/safeInvoke";
import useToastState from "./toastState";
import { TileNode, addPanel, panelsIn, readTree } from "@core/helpers/tiling";
import { defaultHomeLayout, isHomePanel, isOldDefaultLayout } from "@core/helpers/homeLayout";
import type { ChangesOrder, ChangesView, SystemBackend } from "@core/types";

export type CellEditMode = "viewer" | "inline";
// Where the row a foreign key points at is shown.
export type ReferenceView = "popover" | "dialog";

export type LetterCase = "upper" | "lower" | "preserve";
export type FormatIndent = "spaces2" | "spaces4" | "tabs";
export type OperatorPlacement = "before" | "after";

export type FormatSettings = {
  keywordCase: LetterCase,
  functionCase: LetterCase,
  dataTypeCase: LetterCase,
  indent: FormatIndent,
  logicalOperatorNewline: OperatorPlacement,
  expressionWidth: number,
  linesBetweenQueries: number,
};

export type Features = {
  database: boolean,
  ssh: boolean,
  vpn: boolean,
  git: boolean,
};

export type TerminalCursor = "block" | "bar" | "underline";

export type TerminalSettings = {
  // Empty means the app's monospace font.
  fontFamily: string,
  fontSize: number,
  cursorStyle: TerminalCursor,
  // Lines kept per pane, in memory only.
  scrollback: number,
  copyOnSelect: boolean,
  // What terminals print, encrypted on disk. Never what's typed.
  logOutput: boolean,
  logDays: number,
};

export const TERMINAL_FONTS: readonly string[] = ["", "Cascadia Code", "JetBrains Mono", "Fira Code", "Consolas", "Menlo", "SF Mono"];
export const TERMINAL_FONT_SIZES: readonly number[] = [11, 12, 13, 14, 15, 16, 18];
export const TERMINAL_CURSORS: readonly TerminalCursor[] = ["block", "bar", "underline"];
export const TERMINAL_SCROLLBACK: readonly number[] = [1000, 5000, 10000, 50000];
export const TERMINAL_LOG_DAYS: readonly number[] = [7, 30, 90, 365];

const DEFAULT_TERMINAL: TerminalSettings = {
  fontFamily: "",
  fontSize: 13,
  cursorStyle: "block",
  scrollback: 10000,
  copyOnSelect: false,
  logOutput: false,
  logDays: 30,
};

export type VpnSettings = {
  // Empty means the usual install folders and PATH.
  program: string,
  // How long an own tunnel stays open after the last connection using it closes.
  idleCloseSecs: number,
  connectTimeoutSecs: number,
  // How VPNs turn on for this computer. Fran's service is only used once it's set up.
  systemWith: SystemBackend,
};

export const VPN_IDLE_CLOSE: readonly number[] = [30, 120, 600];
export const VPN_CONNECT_TIMEOUTS: readonly number[] = [15, 30, 60];
const SYSTEM_BACKENDS: readonly SystemBackend[] = ["fran", "openvpn"];

const DEFAULT_VPN: VpnSettings = { program: "", idleCloseSecs: 30, connectTimeoutSecs: 30, systemWith: "fran" };

// Minutes between background fetches of open repositories. 0 is off.
export const AUTO_FETCH_MINUTES: readonly number[] = [0, 15, 30, 60];
export type HistoryOrder = "best" | "newest";
const HISTORY_ORDERS: readonly HistoryOrder[] = ["best", "newest"];
export const CHANGES_ORDERS: readonly ChangesOrder[] = ["path", "name", "change"];
const CHANGES_VIEWS: readonly ChangesView[] = ["list", "tree"];
// What switching branch does with changes: ask each time, take them along, or stash them on the branch left.
export type SwitchWithChanges = "ask" | "bring" | "stash";
export const SWITCH_WITH_CHANGES: readonly SwitchWithChanges[] = ["ask", "bring", "stash"];

export type GitSettings = {
  autoFetchMinutes: number,
  // How History's search results are ordered.
  historyOrder: HistoryOrder,
  historyGraph: boolean,
  changesOrder: ChangesOrder,
  changesView: ChangesView,
  // Long lines in diffs.
  wrapLines: boolean,
  // Where clones go. Empty is Fran in Documents. Never synced, folders differ per computer.
  cloneFolder: string,
  switchWithChanges: SwitchWithChanges,
  // A push also sends new tags and takes tags deleted here off the remote.
  pushTags: boolean,
  // rerere
  rememberResolutions: boolean,
  // Pictures of authors from GitHub, for repositories whose remote is there. Sends their emails to GitHub.
  authorPictures: boolean,
  // Which of the signed-in accounts' notifications the OS shows.
  notify: GitNotify,
};

export type GitNotify = { reviewRequested: boolean, mention: boolean, comment: boolean, checksFailed: boolean };

const DEFAULT_NOTIFY: GitNotify = { reviewRequested: true, mention: true, comment: true, checksFailed: true };

function notifyFromStored(stored: unknown): GitNotify {
  const values = (stored && typeof stored === "object" ? stored : {}) as Partial<Record<keyof GitNotify, unknown>>;
  const flag = (key: keyof GitNotify) => (typeof values[key] === "boolean" ? values[key] as boolean : DEFAULT_NOTIFY[key]);
  return { reviewRequested: flag("reviewRequested"), mention: flag("mention"), comment: flag("comment"), checksFailed: flag("checksFailed") };
}

const DEFAULT_GIT: GitSettings = {
  autoFetchMinutes: 60,
  historyOrder: "best",
  historyGraph: false,
  changesOrder: "path",
  changesView: "list",
  wrapLines: true,
  cloneFolder: "",
  switchWithChanges: "ask",
  pushTags: true,
  rememberResolutions: false,
  authorPictures: true,
  notify: DEFAULT_NOTIFY,
};

// 0 locks only when Fran starts.
export const LOCK_AFTER_MINUTES: readonly number[] = [5, 15, 60, 0];

export type AppSettings = {
  cellEditMode: CellEditMode,
  referenceView: ReferenceView,
  runTableQueryOnOpen: boolean,
  defaultRowLimit: number,
  colorFill: boolean,
  format: FormatSettings,
  terminal: TerminalSettings,
  vpn: VpnSettings,
  git: GitSettings,
  features: Features,
  onboardingVersion: number,
  homeLayout: TileNode | null,
  // Set once the Repositories panel was put in a layout made before it existed, so removing it sticks.
  repositoriesPanelAdded: boolean,
  recentConnections: RecentConnection[],
  lockAfterMinutes: number,
  // SSH hosts on Home as one-line rows instead of cards.
  compactHosts: boolean,
  // VPNs on Home as one-line rows instead of cards.
  compactVpns: boolean,
  // Closing the window leaves Fran running in the tray, so VPNs, forwards and terminals keep going.
  keepInTray: boolean,
  // The one-time notice that Fran is still running after the window closed.
  trayNoticeShown: boolean,
  // The identity of the cloud new secrets start in. Empty is this computer.
  newSecretsStoredIn: string,
  // The title bar's buttons as one, which shows counts for what's going on and opens a grid of them all.
  compactTitleBar: boolean,
};

export type RecentKind = "database" | "ssh" | "git";
const RECENT_KINDS: readonly RecentKind[] = ["database", "ssh", "git"];

// Database connections, SSH hosts and repositories, newest first.
export type RecentConnection = { id: string, openedAt: number, kind: RecentKind };

export const RECENT_LIMIT = 8;

export const ONBOARDING_VERSION = 1;

const DEFAULT_FEATURES: Features = { database: true, ssh: false, vpn: false, git: true };

const CELL_EDIT_MODES: readonly CellEditMode[] = ["viewer", "inline"];
const REFERENCE_VIEWS: readonly ReferenceView[] = ["popover", "dialog"];
const LETTER_CASES: readonly LetterCase[] = ["upper", "lower", "preserve"];
const FORMAT_INDENTS: readonly FormatIndent[] = ["spaces2", "spaces4", "tabs"];
const OPERATOR_PLACEMENTS: readonly OperatorPlacement[] = ["before", "after"];
export const EXPRESSION_WIDTHS: readonly number[] = [40, 50, 60, 80, 100, 120];
export const LINES_BETWEEN_QUERIES: readonly number[] = [0, 1, 2];

const DEFAULT_FORMAT: FormatSettings = {
  keywordCase: "upper",
  functionCase: "preserve",
  dataTypeCase: "preserve",
  indent: "spaces2",
  logicalOperatorNewline: "after",
  expressionWidth: 50,
  linesBetweenQueries: 1,
};

export const ROW_LIMITS: readonly { value: number, label: string }[] = [
  { value: 100, label: "Limit 100" },
  { value: 500, label: "Limit 500" },
  { value: 1000, label: "Limit 1,000" },
  { value: 5000, label: "Limit 5,000" },
  { value: 10000, label: "Limit 10,000" },
  { value: 0, label: "No limit" },
];

export function isRowLimit(value: unknown): value is number {
  return ROW_LIMITS.some(limit => limit.value === value);
}

export const DEFAULT_SETTINGS: AppSettings = {
  cellEditMode: "viewer",
  referenceView: "popover",
  runTableQueryOnOpen: true,
  defaultRowLimit: 1000,
  colorFill: true,
  format: DEFAULT_FORMAT,
  terminal: DEFAULT_TERMINAL,
  vpn: DEFAULT_VPN,
  git: DEFAULT_GIT,
  features: DEFAULT_FEATURES,
  onboardingVersion: 0,
  homeLayout: defaultHomeLayout(),
  repositoriesPanelAdded: true,
  recentConnections: [],
  lockAfterMinutes: 15,
  compactHosts: false,
  compactVpns: false,
  keepInTray: true,
  trayNoticeShown: false,
  newSecretsStoredIn: "",
  compactTitleBar: true,
};

function oneOf<T>(value: unknown, allowed: readonly T[], fallback: T): T {
  return allowed.includes(value as T) ? value as T : fallback;
}

function formatFromStored(stored: unknown): FormatSettings {
  const values = (stored && typeof stored === "object" ? stored : {}) as Partial<Record<keyof FormatSettings, unknown>>;
  return {
    keywordCase: oneOf(values.keywordCase, LETTER_CASES, DEFAULT_FORMAT.keywordCase),
    functionCase: oneOf(values.functionCase, LETTER_CASES, DEFAULT_FORMAT.functionCase),
    dataTypeCase: oneOf(values.dataTypeCase, LETTER_CASES, DEFAULT_FORMAT.dataTypeCase),
    indent: oneOf(values.indent, FORMAT_INDENTS, DEFAULT_FORMAT.indent),
    logicalOperatorNewline: oneOf(values.logicalOperatorNewline, OPERATOR_PLACEMENTS, DEFAULT_FORMAT.logicalOperatorNewline),
    expressionWidth: oneOf(values.expressionWidth, EXPRESSION_WIDTHS, DEFAULT_FORMAT.expressionWidth),
    linesBetweenQueries: oneOf(values.linesBetweenQueries, LINES_BETWEEN_QUERIES, DEFAULT_FORMAT.linesBetweenQueries),
  };
}

function terminalFromStored(stored: unknown): TerminalSettings {
  const values = (stored && typeof stored === "object" ? stored : {}) as Partial<Record<keyof TerminalSettings, unknown>>;
  return {
    fontFamily: oneOf(values.fontFamily, TERMINAL_FONTS, DEFAULT_TERMINAL.fontFamily),
    fontSize: oneOf(values.fontSize, TERMINAL_FONT_SIZES, DEFAULT_TERMINAL.fontSize),
    cursorStyle: oneOf(values.cursorStyle, TERMINAL_CURSORS, DEFAULT_TERMINAL.cursorStyle),
    scrollback: oneOf(values.scrollback, TERMINAL_SCROLLBACK, DEFAULT_TERMINAL.scrollback),
    copyOnSelect: typeof values.copyOnSelect === "boolean" ? values.copyOnSelect : DEFAULT_TERMINAL.copyOnSelect,
    logOutput: typeof values.logOutput === "boolean" ? values.logOutput : DEFAULT_TERMINAL.logOutput,
    logDays: oneOf(values.logDays, TERMINAL_LOG_DAYS, DEFAULT_TERMINAL.logDays),
  };
}

function vpnFromStored(stored: unknown): VpnSettings {
  const values = (stored && typeof stored === "object" ? stored : {}) as Partial<Record<keyof VpnSettings, unknown>>;
  return {
    program: typeof values.program === "string" ? values.program : DEFAULT_VPN.program,
    idleCloseSecs: oneOf(values.idleCloseSecs, VPN_IDLE_CLOSE, DEFAULT_VPN.idleCloseSecs),
    connectTimeoutSecs: oneOf(values.connectTimeoutSecs, VPN_CONNECT_TIMEOUTS, DEFAULT_VPN.connectTimeoutSecs),
    systemWith: oneOf(values.systemWith, SYSTEM_BACKENDS, DEFAULT_VPN.systemWith),
  };
}

function gitFromStored(stored: unknown): GitSettings {
  const values = (stored && typeof stored === "object" ? stored : {}) as Partial<Record<keyof GitSettings, unknown>>;
  return {
    autoFetchMinutes: oneOf(values.autoFetchMinutes, AUTO_FETCH_MINUTES, DEFAULT_GIT.autoFetchMinutes),
    historyOrder: oneOf(values.historyOrder, HISTORY_ORDERS, DEFAULT_GIT.historyOrder),
    historyGraph: typeof values.historyGraph === "boolean" ? values.historyGraph : DEFAULT_GIT.historyGraph,
    changesOrder: oneOf(values.changesOrder, CHANGES_ORDERS, DEFAULT_GIT.changesOrder),
    changesView: oneOf(values.changesView, CHANGES_VIEWS, DEFAULT_GIT.changesView),
    wrapLines: typeof values.wrapLines === "boolean" ? values.wrapLines : DEFAULT_GIT.wrapLines,
    cloneFolder: typeof values.cloneFolder === "string" ? values.cloneFolder : DEFAULT_GIT.cloneFolder,
    switchWithChanges: oneOf(values.switchWithChanges, SWITCH_WITH_CHANGES, DEFAULT_GIT.switchWithChanges),
    pushTags: typeof values.pushTags === "boolean" ? values.pushTags : DEFAULT_GIT.pushTags,
    rememberResolutions: typeof values.rememberResolutions === "boolean" ? values.rememberResolutions : DEFAULT_GIT.rememberResolutions,
    authorPictures: typeof values.authorPictures === "boolean" ? values.authorPictures : DEFAULT_GIT.authorPictures,
    notify: notifyFromStored(values.notify),
  };
}

function featuresFromStored(stored: unknown): Features {
  const values = (stored && typeof stored === "object" ? stored : {}) as Partial<Record<keyof Features, unknown>>;
  const features = {
    database: typeof values.database === "boolean" ? values.database : DEFAULT_FEATURES.database,
    ssh: typeof values.ssh === "boolean" ? values.ssh : DEFAULT_FEATURES.ssh,
    vpn: typeof values.vpn === "boolean" ? values.vpn : DEFAULT_FEATURES.vpn,
    // Saved before the git client existed, which turns it on for existing installs too.
    git: typeof values.git === "boolean" ? values.git : DEFAULT_FEATURES.git,
  };
  return features.database || features.ssh || features.vpn || features.git ? features : { ...DEFAULT_FEATURES };
}

// Up to `RECENT_LIMIT` of each kind, newest first, so opening connections never pushes the repositories out.
export function keepRecentPerKind(list: RecentConnection[]): RecentConnection[] {
  const seen = new Map<RecentKind, number>();
  return list.filter(item => {
    const count = (seen.get(item.kind) ?? 0) + 1;
    seen.set(item.kind, count);
    return count <= RECENT_LIMIT;
  });
}

function recentFromStored(stored: unknown): RecentConnection[] {
  if (!Array.isArray(stored)) return [];
  return keepRecentPerKind(stored
    .filter((item): item is RecentConnection => typeof item?.id === "string" && typeof item?.openedAt === "number")
    .map(item => ({ id: item.id, openedAt: item.openedAt, kind: oneOf(item.kind, RECENT_KINDS, "database") })));
}

function homeLayoutFromStored(stored: unknown): TileNode | null {
  if (stored === null) return null;
  const tree = readTree(stored, isHomePanel);
  return tree && !isOldDefaultLayout(tree) ? tree : defaultHomeLayout();
}

// A layout arranged before the Repositories panel existed gets it once.
function withRepositoriesPanel(layout: TileNode | null, added: unknown): TileNode | null {
  if (added === true || !layout || panelsIn(layout).includes("repositories")) return layout;
  return addPanel(layout, "repositories");
}

// Keys missing from an older file, or holding values this version doesn't know, take the default.
function fromStored(stored: unknown): AppSettings {
  const values = (stored && typeof stored === "object" ? stored : {}) as Partial<Record<keyof AppSettings, unknown>>;
  return {
    cellEditMode: CELL_EDIT_MODES.includes(values.cellEditMode as CellEditMode)
      ? values.cellEditMode as CellEditMode
      : DEFAULT_SETTINGS.cellEditMode,
    referenceView: REFERENCE_VIEWS.includes(values.referenceView as ReferenceView)
      ? values.referenceView as ReferenceView
      : DEFAULT_SETTINGS.referenceView,
    runTableQueryOnOpen: typeof values.runTableQueryOnOpen === "boolean"
      ? values.runTableQueryOnOpen
      : DEFAULT_SETTINGS.runTableQueryOnOpen,
    defaultRowLimit: isRowLimit(values.defaultRowLimit) ? values.defaultRowLimit : DEFAULT_SETTINGS.defaultRowLimit,
    colorFill: typeof values.colorFill === "boolean" ? values.colorFill : DEFAULT_SETTINGS.colorFill,
    format: formatFromStored(values.format),
    terminal: terminalFromStored(values.terminal),
    vpn: vpnFromStored(values.vpn),
    git: gitFromStored(values.git),
    features: featuresFromStored(values.features),
    onboardingVersion: Number.isInteger(values.onboardingVersion) && (values.onboardingVersion as number) >= 0
      ? values.onboardingVersion as number
      : 0,
    homeLayout: withRepositoriesPanel(homeLayoutFromStored(values.homeLayout), values.repositoriesPanelAdded),
    repositoriesPanelAdded: true,
    recentConnections: recentFromStored(values.recentConnections),
    lockAfterMinutes: oneOf(values.lockAfterMinutes, LOCK_AFTER_MINUTES, DEFAULT_SETTINGS.lockAfterMinutes),
    compactHosts: typeof values.compactHosts === "boolean" ? values.compactHosts : DEFAULT_SETTINGS.compactHosts,
    compactVpns: typeof values.compactVpns === "boolean" ? values.compactVpns : DEFAULT_SETTINGS.compactVpns,
    keepInTray: typeof values.keepInTray === "boolean" ? values.keepInTray : DEFAULT_SETTINGS.keepInTray,
    trayNoticeShown: typeof values.trayNoticeShown === "boolean" ? values.trayNoticeShown : DEFAULT_SETTINGS.trayNoticeShown,
    newSecretsStoredIn: typeof values.newSecretsStoredIn === "string" ? values.newSecretsStoredIn : DEFAULT_SETTINGS.newSecretsStoredIn,
    compactTitleBar: typeof values.compactTitleBar === "boolean" ? values.compactTitleBar : DEFAULT_SETTINGS.compactTitleBar,
  };
}

function useSettingsStateInner() {
  const { pushError } = useToastState;
  const [settings, writeSettings] = createStore<AppSettings>({ ...DEFAULT_SETTINGS });
  const setSettings = immediateWrite(writeSettings);
  const [loadError, setLoadError] = createSignal<unknown>(null);
  const [loaded, setLoaded] = createSignal(false);

  async function load() {
    try {
      setSettings(reconcile(fromStored(await safeInvoke("get_settings"))));
      setLoadError(null);
      void applyVpnOptions().catch(() => undefined);
      void applyTrayOptions().catch(() => undefined);
    } catch (error) {
      setLoadError(error);
    } finally {
      setLoaded(true);
    }
  }

  async function update(patch: Partial<AppSettings>) {
    const previous: AppSettings = {
      ...settings,
      format: { ...settings.format },
      terminal: { ...settings.terminal },
      vpn: { ...settings.vpn },
      git: { ...settings.git },
      features: { ...settings.features },
    };
    const next = { ...previous, ...patch };
    setSettings(reconcile(next));
    try {
      await safeInvoke("set_settings", { settings: next });
    } catch (error) {
      setSettings(reconcile(previous));
      pushError(error);
      return;
    }
    if (patch.vpn) void applyVpnOptions().catch(pushError);
    if (patch.keepInTray !== undefined || patch.trayNoticeShown !== undefined) void applyTrayOptions().catch(pushError);
  }

  async function applyTrayOptions() {
    await safeInvoke("set_tray_options", { keepInTray: settings.keepInTray, noticeShown: settings.trayNoticeShown });
  }

  // Rust keeps no settings of its own, so the VPN timeouts are handed over after load and on change.
  async function applyVpnOptions() {
    await safeInvoke("set_vpn_options", { idleCloseSecs: settings.vpn.idleCloseSecs, connectTimeoutSecs: settings.vpn.connectTimeoutSecs });
  }

  function updateVpn(patch: Partial<VpnSettings>) {
    return update({ vpn: { ...settings.vpn, ...patch } });
  }

  function updateGit(patch: Partial<GitSettings>) {
    return update({ git: { ...settings.git, ...patch } });
  }

  function updateFormat(patch: Partial<FormatSettings>) {
    return update({ format: { ...settings.format, ...patch } });
  }

  function updateTerminal(patch: Partial<TerminalSettings>) {
    return update({ terminal: { ...settings.terminal, ...patch } });
  }

  return { settings, loaded, loadError, load, update, updateFormat, updateTerminal, updateVpn, updateGit };
}

const useSettingsState = createRoot(useSettingsStateInner);
export default useSettingsState;
