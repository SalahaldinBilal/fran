import { createRoot, createSignal, createStore } from "solid-js";
import { immediateWrite } from "@core/helpers/immediateWrite";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { withConnectPrompts } from "@core/helpers/connectFlow";
import { generateId, plural } from "@core/helpers";
import { databaseModule, withDatabaseModule } from "@core/databases";
import {
  CatalogColumn, ConnectionProfile, DatabaseInfo, DatabaseKind, ObjectInfo, ObjectKind, SavedQuery, SchemaChange, SessionInfo,
  TransactionState,
} from "@core/types";
import useToastState from "./toastState";
import usePromptState from "./promptState";
import useSettingsState, { RecentKind, isRowLimit, keepRecentPerKind } from "./settingsState";

export const HOME_TAB_ID = "home";
export const AGENTS_TAB_ID = "agents";
export const SETTINGS_TAB_ID = "settings";
export const SECRETS_TAB_ID = "secrets";
export const SYNC_TAB_ID = "sync";

export type GlobalTab =
  | { id: typeof HOME_TAB_ID, kind: "home" }
  | { id: typeof AGENTS_TAB_ID, kind: "agents" }
  | { id: typeof SETTINGS_TAB_ID, kind: "settings" }
  | { id: typeof SECRETS_TAB_ID, kind: "secrets" }
  | { id: typeof SYNC_TAB_ID, kind: "sync" }
  | { id: string, kind: "session", sessionId: string }
  | { id: string, kind: "terminal" }
  | { id: string, kind: "sftp" }
  | { id: string, kind: "git" };

// Tab kinds whose state lives in another module close through it, which keeps this file free of import cycles.
const tabClosers = new Map<GlobalTab["kind"], (id: string) => void>();
// Asked before a tab of that kind closes. False keeps it open.
const tabGuards = new Map<GlobalTab["kind"], (id: string) => Promise<boolean>>();

export function registerTabCloser(kind: GlobalTab["kind"], close: (id: string) => void, guard?: (id: string) => Promise<boolean>) {
  tabClosers.set(kind, close);
  if (guard) tabGuards.set(kind, guard);
}

export type QueryTabState = {
  id: string,
  kind: "query",
  title: string,
  initialSql: string,
  rowLimit: number,
  table?: string,
  runOnOpen?: boolean,
};

export type DatabaseTab =
  | QueryTabState
  | StructureTabState
  | { id: string, kind: "design", title: string, table: string | null }
  | { id: string, kind: "activity", title: string };

export type StructureTabState = {
  id: string,
  kind: "structure",
  title: string,
  objectName: string,
  objectKind: ObjectKind,
  objectSignature: string | null,
};

export type DatabaseScope = {
  tabs: DatabaseTab[],
  activeTabId: string | null,
  queryCount: number,
};

export type Loadable<T> = {
  status: "idle" | "loading" | "ready" | "error",
  items: T,
  error: unknown,
};

export type SessionState = {
  info: SessionInfo,
  profile: ConnectionProfile,
  selectedDatabase: string | null,
  scopes: Record<string, DatabaseScope>,
  databases: Loadable<DatabaseInfo[]>,
  databaseSizes: Record<string, number>,
  objects: Record<string, Loadable<ObjectInfo[]>>,
  columns: Record<string, Loadable<CatalogColumn[]>>,
  expanded: Record<string, boolean>,
  // The other databases a session can switch to, for kinds with a catalog picker.
  catalogs: string[],
  switchingCatalog: boolean,
  // Query tabs with a transaction open on their connection, by tab id.
  transactions: Record<string, Exclude<TransactionState, "none">>,
};

type WorkspaceStore = {
  globalTabs: GlobalTab[],
  activeGlobalTabId: string,
  sessions: Record<string, SessionState>,
  connecting: Record<string, boolean>,
};

function emptyScope(): DatabaseScope {
  return { tabs: [], activeTabId: null, queryCount: 0 };
}

const PERSIST_DELAY_MS = 400;
const PERSISTED_VERSION = 2;

type PersistedTab =
  | { kind: "query", title: string, sql: string, rowLimit?: number, table?: string }
  | { kind: "data", title: string, table: string }
  | { kind: "structure", title: string, objectName: string, objectKind: ObjectKind, objectSignature?: string | null }
  | { kind: "design", title: string, table: string | null }
  | { kind: "activity", title: string };

type PersistedScope = { tabs: PersistedTab[], activeIndex: number, queryCount: number };

type PersistedSession = {
  selectedDatabase: string | null,
  expanded: string[],
  scopes: Record<string, PersistedScope>,
};

// One entry per database for servers whose sessions switch between databases, keyed "" otherwise.
type PersistedConnection = {
  version: number,
  catalogs: Record<string, PersistedSession>,
};

function isPersistedSession(value: unknown): value is PersistedSession {
  if (typeof value !== "object" || value === null) return false;
  const candidate = value as Partial<PersistedSession>;
  return typeof candidate.scopes === "object"
    && candidate.scopes !== null
    && Array.isArray(candidate.expanded);
}

function readPersisted(value: unknown): PersistedConnection {
  const empty: PersistedConnection = { version: PERSISTED_VERSION, catalogs: {} };
  if (typeof value !== "object" || value === null) return empty;
  const candidate = value as { version?: unknown, catalogs?: unknown };

  // Version 1 stored a single session, from before servers had more than one database per connection.
  if (candidate.version === 1) {
    return isPersistedSession(value) ? { version: PERSISTED_VERSION, catalogs: { "": value } } : empty;
  }
  if (candidate.version !== PERSISTED_VERSION || typeof candidate.catalogs !== "object" || candidate.catalogs === null) {
    return empty;
  }

  const catalogs: Record<string, PersistedSession> = {};
  for (const [catalog, session] of Object.entries(candidate.catalogs)) {
    if (isPersistedSession(session)) catalogs[catalog] = session;
  }
  return { version: PERSISTED_VERSION, catalogs };
}

function catalogKey(info: SessionInfo): string {
  return info.catalog ?? "";
}

function sameSql(a: string, b: string): boolean {
  return a.trim().replace(/\s+/g, " ") === b.trim().replace(/\s+/g, " ");
}

function restoreTab(saved: PersistedTab, selectRowsSql: (table: string, limit: number) => string): DatabaseTab | null {
  const id = generateId();
  const defaultLimit = useSettingsState.settings.defaultRowLimit;
  switch (saved.kind) {
    case "query":
      return {
        id,
        kind: "query",
        title: saved.title,
        initialSql: saved.sql,
        rowLimit: isRowLimit(saved.rowLimit) ? saved.rowLimit : defaultLimit,
        table: typeof saved.table === "string" ? saved.table : undefined,
      };
    case "data":
      return {
        id,
        kind: "query",
        title: saved.title,
        initialSql: selectRowsSql(saved.table, defaultLimit),
        rowLimit: defaultLimit,
        table: saved.table,
      };
    case "structure":
      return {
        id,
        kind: "structure",
        title: saved.title,
        objectName: saved.objectName,
        objectKind: saved.objectKind,
        objectSignature: saved.objectSignature ?? null,
      };
    case "design":
      return { id, kind: "design", title: saved.title, table: saved.table };
    case "activity":
      return { id, kind: "activity", title: saved.title };
    default:
      return null;
  }
}

function moveItem<T extends { id: string }>(items: T[], id: string, toIndex: number) {
  const from = items.findIndex(item => item.id === id);
  if (from < 0 || from === toIndex) return;
  const [item] = items.splice(from, 1);
  items.splice(toIndex, 0, item);
}

function markLoading<T>(entries: Record<string, Loadable<T[]>>, key: string) {
  const current = entries[key];
  if (current) {
    current.status = "loading";
    current.error = null;
  } else {
    entries[key] = { status: "loading", items: [], error: null };
  }
}

function markReady<T>(entries: Record<string, Loadable<T[]>>, key: string, items: T[]) {
  const current = entries[key];
  if (current) {
    current.status = "ready";
    current.items = items;
    current.error = null;
  } else {
    entries[key] = { status: "ready", items, error: null };
  }
}

function useWorkspaceStateInner() {
  const [settingsPage, setSettingsPage] = createSignal<string | null>(null, { equals: false });
  const { pushError, pushToast } = useToastState;
  const [store, writeStore] = createStore<WorkspaceStore>({
    globalTabs: [{ id: HOME_TAB_ID, kind: "home" }],
    activeGlobalTabId: HOME_TAB_ID,
    sessions: {},
    connecting: {},
  });
  const setStore = immediateWrite(writeStore);

  function setSession(sessionId: string, change: (session: SessionState) => void) {
    setStore(state => {
      const session = state.sessions[sessionId];
      if (session) change(session);
    });
  }

  function setScope(sessionId: string, database: string, change: (scope: DatabaseScope) => void) {
    setSession(sessionId, session => change(session.scopes[database] ??= emptyScope()));
  }

  function setTab(sessionId: string, database: string, tabId: string, change: (tab: DatabaseTab) => void) {
    setScope(sessionId, database, scope => {
      const tab = scope.tabs.find(candidate => candidate.id === tabId);
      if (tab) change(tab);
    });
  }

  // Live editor text per query tab. Kept out of the store so typing doesn't re-render the tab bar.
  const queryTexts = new Map<string, string>();
  const persistTimers = new Map<string, ReturnType<typeof setTimeout>>();
  const persistedConnections = new Map<string, PersistedConnection>();

  function queryText(tab: QueryTabState): string {
    return queryTexts.get(tab.id) ?? tab.initialSql;
  }

  function snapshot(session: SessionState): PersistedSession {
    const scopes: Record<string, PersistedScope> = {};
    for (const [database, scope] of Object.entries(session.scopes)) {
      const tabs: PersistedTab[] = scope.tabs.map(tab => {
        switch (tab.kind) {
          case "query":
            return { kind: "query", title: tab.title, sql: queryText(tab), rowLimit: tab.rowLimit, table: tab.table };
          case "structure":
            return {
              kind: "structure",
              title: tab.title,
              objectName: tab.objectName,
              objectKind: tab.objectKind,
              objectSignature: tab.objectSignature,
            };
          case "design":
            return { kind: "design", title: tab.title, table: tab.table };
          case "activity":
            return { kind: "activity", title: tab.title };
        }
      });
      scopes[database] = {
        tabs,
        activeIndex: scope.tabs.findIndex(tab => tab.id === scope.activeTabId),
        queryCount: scope.queryCount,
      };
    }

    return {
      selectedDatabase: session.selectedDatabase,
      expanded: Object.entries(session.expanded).filter(([, open]) => open).map(([database]) => database),
      scopes,
    };
  }

  async function loadPersisted(connectionId: string): Promise<PersistedConnection> {
    const cached = persistedConnections.get(connectionId);
    if (cached) return cached;

    const saved = await safeInvoke("get_tab_state", { connectionId }).catch(() => null);
    const persisted = readPersisted(saved);
    persistedConnections.set(connectionId, persisted);
    return persisted;
  }

  function persistNow(sessionId: string) {
    clearTimeout(persistTimers.get(sessionId));
    persistTimers.delete(sessionId);
    const session = store.sessions[sessionId];
    if (!session) return;

    const persisted = persistedConnections.get(session.profile.id) ?? { version: PERSISTED_VERSION, catalogs: {} };
    persisted.catalogs[catalogKey(session.info)] = snapshot(session);
    persistedConnections.set(session.profile.id, persisted);
    safeInvoke("set_tab_state", { connectionId: session.profile.id, state: persisted })
      .catch(error => pushError(error));
  }

  function schedulePersist(sessionId: string) {
    clearTimeout(persistTimers.get(sessionId));
    persistTimers.set(sessionId, setTimeout(() => persistNow(sessionId), PERSIST_DELAY_MS));
  }

  function setQueryText(sessionId: string, tabId: string, text: string) {
    queryTexts.set(tabId, text);
    schedulePersist(sessionId);
  }

  function restoredScopes(saved: PersistedSession, kind: DatabaseKind): Record<string, DatabaseScope> {
    const { selectRowsSql } = databaseModule(kind);
    const scopes: Record<string, DatabaseScope> = {};
    for (const [database, scope] of Object.entries(saved.scopes)) {
      const tabs = (Array.isArray(scope.tabs) ? scope.tabs : [])
        .map(tab => restoreTab(tab, selectRowsSql))
        .filter((tab): tab is DatabaseTab => tab !== null);
      for (const tab of tabs) {
        if (tab.kind === "query") queryTexts.set(tab.id, tab.initialSql);
      }
      scopes[database] = {
        tabs,
        activeTabId: tabs[scope.activeIndex]?.id ?? tabs[0]?.id ?? null,
        queryCount: scope.queryCount ?? 0,
      };
    }
    return scopes;
  }

  function activateGlobalTab(id: string) {
    setStore(state => {
      state.activeGlobalTabId = id;
    });
  }

  function sessionState(info: SessionInfo, profile: ConnectionProfile, saved: PersistedSession | undefined): SessionState {
    const defaultDatabase = withDatabaseModule(profile, (module, options) => module.defaultDatabase(options));
    const selectedDatabase = saved ? saved.selectedDatabase : defaultDatabase;
    const expanded: Record<string, boolean> = saved
      ? Object.fromEntries(saved.expanded.map(database => [database, true]))
      : defaultDatabase ? { [defaultDatabase]: true } : {};
    const scopes = saved ? restoredScopes(saved, info.kind) : {};
    if (selectedDatabase) scopes[selectedDatabase] ??= emptyScope();

    return {
      info,
      profile,
      selectedDatabase,
      scopes,
      databases: { status: "idle", items: [], error: null },
      databaseSizes: {},
      objects: {},
      columns: {},
      expanded,
      catalogs: [],
      switchingCatalog: false,
      transactions: {},
    };
  }

  async function loadTree(sessionId: string) {
    void loadCatalogs(sessionId);
    await loadDatabases(sessionId);
    const session = store.sessions[sessionId];
    if (!session) return;
    for (const [database, open] of Object.entries(session.expanded)) {
      if (open) loadObjects(sessionId, database);
    }
  }

  function rememberRecent(id: string, kind: RecentKind = "database") {
    const { settings, update } = useSettingsState;
    const rest = settings.recentConnections.filter(item => item.id !== id).map(item => ({ ...item }));
    void update({ recentConnections: keepRecentPerKind([{ id, openedAt: Date.now(), kind }, ...rest]) });
  }

  function addGlobalTab(tab: GlobalTab) {
    setStore(state => {
      if (!state.globalTabs.some(existing => existing.id === tab.id)) state.globalTabs.push(tab);
      state.activeGlobalTabId = tab.id;
    });
  }

  async function openConnection(profile: ConnectionProfile) {
    if (store.connecting[profile.id]) return;
    setStore(state => {
      state.connecting[profile.id] = true;
    });

    try {
      const info = await withConnectPrompts(
        { connectionId: profile.id, connectionName: profile.name },
        secrets => safeInvoke("open_session", { connectionId: profile.id, secrets }),
      );
      if (!info) return;

      const persisted = await loadPersisted(profile.id);
      const state = sessionState(info, profile, persisted.catalogs[catalogKey(info)]);

      setStore(workspace => {
        workspace.sessions[info.id] = state;
        workspace.globalTabs.push({ id: info.id, kind: "session", sessionId: info.id });
        workspace.activeGlobalTabId = info.id;
      });

      rememberRecent(profile.id);
      await loadTree(info.id);
    } catch (error) {
      pushError(error);
    } finally {
      setStore(state => {
        state.connecting[profile.id] = false;
      });
    }
  }

  // Tabs are saved per database, so leaving one keeps its tabs for when the user comes back.
  async function switchCatalog(sessionId: string, catalog: string) {
    const session = store.sessions[sessionId];
    if (!session || session.switchingCatalog || session.info.catalog === catalog) return;
    if (!(await confirmRollback(sessionId, null, "Switching databases", "Switch and roll back"))) return;

    persistNow(sessionId);
    setSession(sessionId, state => {
      state.switchingCatalog = true;
    });

    try {
      const info = await safeInvoke("switch_catalog", { sessionId, catalog });
      const current = store.sessions[sessionId];
      if (!current) return;

      for (const scope of Object.values(current.scopes)) {
        for (const tab of scope.tabs) queryTexts.delete(tab.id);
      }
      const persisted = await loadPersisted(current.profile.id);
      const next = { ...sessionState(info, current.profile, persisted.catalogs[catalogKey(info)]), catalogs: [...current.catalogs] };
      setStore(workspace => {
        workspace.sessions[sessionId] = next;
      });

      await loadTree(sessionId);
    } catch (error) {
      setSession(sessionId, state => {
        state.switchingCatalog = false;
      });
      pushError(error);
    }
  }

  function openAgents() {
    setStore(state => {
      if (!state.globalTabs.some(tab => tab.kind === "agents")) state.globalTabs.push({ id: AGENTS_TAB_ID, kind: "agents" });
      state.activeGlobalTabId = AGENTS_TAB_ID;
    });
  }

  // `page` is a section id, like "updates". Not equal-checked, so asking for the same page again still switches to it.
  function openSettings(page?: string) {
    if (page) setSettingsPage(page);
    setStore(state => {
      if (!state.globalTabs.some(tab => tab.kind === "settings")) state.globalTabs.push({ id: SETTINGS_TAB_ID, kind: "settings" });
      state.activeGlobalTabId = SETTINGS_TAB_ID;
    });
  }

  function openSecrets() {
    setStore(state => {
      if (!state.globalTabs.some(tab => tab.kind === "secrets")) state.globalTabs.push({ id: SECRETS_TAB_ID, kind: "secrets" });
      state.activeGlobalTabId = SECRETS_TAB_ID;
    });
  }

  function openSync() {
    setStore(state => {
      if (!state.globalTabs.some(tab => tab.kind === "sync")) state.globalTabs.push({ id: SYNC_TAB_ID, kind: "sync" });
      state.activeGlobalTabId = SYNC_TAB_ID;
    });
  }

  function removeGlobalTab(id: string) {
    setStore(state => {
      const index = state.globalTabs.findIndex(tab => tab.id === id);
      if (index < 0) return;

      state.globalTabs.splice(index, 1);
      if (state.activeGlobalTabId === id) {
        state.activeGlobalTabId = state.globalTabs[Math.max(0, index - 1)]?.id ?? HOME_TAB_ID;
      }
    });
  }

  // `force` skips the tab's own question, for callers that already asked.
  async function closeGlobalTab(id: string, force = false) {
    const tab = store.globalTabs.find(candidate => candidate.id === id);
    if (!tab || tab.kind === "home") return;
    const guard = tabGuards.get(tab.kind);
    if (!force && guard && !(await guard(id))) return;
    const closer = tabClosers.get(tab.kind);
    if (closer) {
      removeGlobalTab(id);
      closer(id);
    } else if (tab.kind === "session") {
      if (!force && !(await confirmRollback(tab.sessionId, null, "Disconnecting", "Disconnect and roll back"))) return;
      closeSession(id);
    } else {
      removeGlobalTab(id);
    }
  }

  async function closeSession(sessionId: string) {
    removeGlobalTab(sessionId);
    setStore(state => {
      delete state.sessions[sessionId];
    });

    try {
      await safeInvoke("close_session", { sessionId });
    } catch (error) {
      pushError(error);
    }
  }

  async function loadDatabases(sessionId: string) {
    if (!store.sessions[sessionId]) return;
    setSession(sessionId, session => {
      session.databases.status = "loading";
      session.databases.error = null;
    });

    try {
      const items = await safeInvoke("list_databases", { sessionId });
      if (!store.sessions[sessionId]) return;
      setSession(sessionId, session => {
        session.databases = { status: "ready", items, error: null };
      });
      loadDatabaseSizes(sessionId);
    } catch (error) {
      setSession(sessionId, session => {
        session.databases.status = "error";
        session.databases.error = error;
      });
    }
  }

  async function loadCatalogs(sessionId: string) {
    const session = store.sessions[sessionId];
    if (!session || !databaseModule(session.info.kind).catalogLabel) return;
    try {
      const catalogs = await safeInvoke("list_catalogs", { sessionId });
      setSession(sessionId, session => {
        session.catalogs = catalogs;
      });
    } catch (error) {
      if (store.sessions[sessionId]) pushError(error);
    }
  }

  // After CREATE or DROP DATABASE and the like, so the tree and the catalog picker show the change.
  async function refreshDatabaseList(sessionId: string) {
    await Promise.all([loadDatabases(sessionId), loadCatalogs(sessionId)]);
  }

  // What the statements of one run changed, as Rust read them. The database they ran in is always refreshed, other
  // named ones only once their objects are loaded, since the rest load fresh when expanded.
  async function applySchemaChanges(sessionId: string, current: string, changes: SchemaChange[]) {
    const session = store.sessions[sessionId];
    if (!session || changes.length === 0) return;

    const refreshes: Promise<void>[] = [];
    if (changes.some(change => change.kind === "databases")) refreshes.push(refreshDatabaseList(sessionId));

    const targets = new Set<string>();
    for (const change of changes) {
      if (change.kind !== "objects") continue;
      if (change.current) targets.add(current);
      for (const named of change.databases) {
        for (const database of session.databases.items) {
          if (database.name.toUpperCase() === named && session.objects[database.name]) targets.add(database.name);
        }
      }
    }
    for (const database of targets) refreshes.push(refreshCatalog(sessionId, database));
    await Promise.all(refreshes);
  }

  async function loadDatabaseSizes(sessionId: string) {
    try {
      const sizes = await safeInvoke("get_database_sizes", { sessionId });
      setSession(sessionId, session => {
        session.databaseSizes = Object.fromEntries(sizes.map(size => [size.name, size.sizeBytes]));
      });
    } catch (error) {
      if (store.sessions[sessionId]) pushError(error);
    }
  }

  async function loadObjects(sessionId: string, database: string) {
    if (!store.sessions[sessionId]) return;
    setSession(sessionId, session => markLoading(session.objects, database));

    try {
      const items = await safeInvoke("list_objects", { sessionId, database });
      setSession(sessionId, session => {
        markReady(session.objects, database, items);
      });
    } catch (error) {
      setSession(sessionId, session => {
        session.objects[database].status = "error";
        session.objects[database].error = error;
      });
    }
  }

  async function loadColumns(sessionId: string, database: string) {
    if (!store.sessions[sessionId]) return;
    setSession(sessionId, session => markLoading(session.columns, database));

    try {
      const items = await safeInvoke("list_columns", { sessionId, database });
      setSession(sessionId, session => {
        markReady(session.columns, database, items);
      });
    } catch (error) {
      setSession(sessionId, session => {
        session.columns[database].status = "error";
        session.columns[database].error = error;
      });
    }
  }

  function ensureCatalog(sessionId: string, database: string) {
    const session = store.sessions[sessionId];
    if (!session) return;
    if (!session.objects[database]) loadObjects(sessionId, database);
    if (!session.columns[database]) loadColumns(sessionId, database);
  }

  // After DDL the object list and column catalog are stale.
  async function refreshCatalog(sessionId: string, database: string) {
    await Promise.all([loadObjects(sessionId, database), loadColumns(sessionId, database), loadDatabaseSizes(sessionId)]);
  }

  function toggleExpanded(sessionId: string, database: string) {
    const session = store.sessions[sessionId];
    if (!session) return;

    const expand = !session.expanded[database];
    setSession(sessionId, state => {
      state.expanded[database] = expand;
    });
    if (expand && !session.objects[database]) loadObjects(sessionId, database);
    schedulePersist(sessionId);
  }

  function selectDatabase(sessionId: string, database: string) {
    setSession(sessionId, session => {
      session.selectedDatabase = database;
      session.scopes[database] ??= emptyScope();
    });
    schedulePersist(sessionId);
  }

  function openTab(sessionId: string, database: string, tab: DatabaseTab) {
    setSession(sessionId, session => {
      session.selectedDatabase = database;
      const scope = (session.scopes[database] ??= emptyScope());
      scope.tabs.push(tab);
      scope.activeTabId = tab.id;
    });
    schedulePersist(sessionId);
  }

  function nextQueryTitle(sessionId: string, database: string): string {
    const count = (store.sessions[sessionId]?.scopes[database]?.queryCount ?? 0) + 1;
    setScope(sessionId, database, scope => {
      scope.queryCount = count;
    });
    return `Query ${count}`;
  }

  function newQueryTab(sessionId: string, database: string, initialSql = "") {
    if (!store.sessions[sessionId]) return;
    const title = nextQueryTitle(sessionId, database);
    const rowLimit = useSettingsState.settings.defaultRowLimit;
    openTab(sessionId, database, { id: generateId(), kind: "query", title, initialSql, rowLimit });
  }

  function focusExisting(sessionId: string, database: string, matches: (tab: DatabaseTab) => boolean): boolean {
    const existing = store.sessions[sessionId]?.scopes[database]?.tabs.find(matches);
    if (!existing) return false;

    selectDatabase(sessionId, database);
    const existingId = existing.id;
    setScope(sessionId, database, scope => {
      scope.activeTabId = existingId;
    });
    schedulePersist(sessionId);
    return true;
  }

  function openSavedQuery(sessionId: string, query: SavedQuery) {
    const session = store.sessions[sessionId];
    if (!session) return;

    const known = session.databases.items.some(database => database.name === query.database);
    const database = known && query.database ? query.database : session.selectedDatabase;
    if (!database) {
      const namespace = databaseModule(session.info.kind).namespace.singular;
      pushToast(`Pick a ${namespace} first, the query will open there`, "info");
      return;
    }

    openTab(sessionId, database, {
      id: generateId(),
      kind: "query",
      title: query.name,
      initialSql: query.sql,
      rowLimit: useSettingsState.settings.defaultRowLimit,
    });
  }

  function isTableSelect(kind: DatabaseKind, tab: QueryTabState, text: string): boolean {
    return tab.table !== undefined && sameSql(text, databaseModule(kind).selectRowsSql(tab.table, tab.rowLimit));
  }

  // A tab whose text is still the generated SELECT is reused, and runs again like a new one would. Edited ones are left
  // alone.
  function queryTable(sessionId: string, database: string, table: string) {
    const session = store.sessions[sessionId];
    if (!session) return;

    const kind = session.info.kind;
    const matches = (tab: DatabaseTab) => tab.kind === "query" && tab.table === table && isTableSelect(kind, tab, queryText(tab));
    if (focusExisting(sessionId, database, matches)) {
      const tabId = store.sessions[sessionId]?.scopes[database]?.activeTabId;
      if (tabId && useSettingsState.settings.runTableQueryOnOpen) {
        setTab(sessionId, database, tabId, tab => {
          if (tab.kind === "query") tab.runOnOpen = true;
        });
      }
      return;
    }

    const rowLimit = useSettingsState.settings.defaultRowLimit;
    openTab(sessionId, database, {
      id: generateId(),
      kind: "query",
      title: table,
      initialSql: databaseModule(kind).selectRowsSql(table, rowLimit),
      rowLimit,
      table,
      runOnOpen: useSettingsState.settings.runTableQueryOnOpen,
    });
  }

  // Returns the table SELECT rewritten for the new limit, or null when the text was edited by hand.
  function setRowLimit(sessionId: string, database: string, tabId: string, rowLimit: number): string | null {
    const session = store.sessions[sessionId];
    const tab = session?.scopes[database]?.tabs.find(candidate => candidate.id === tabId);
    if (!session || tab?.kind !== "query") return null;

    const regenerate = isTableSelect(session.info.kind, tab, queryText(tab));
    updateTab(sessionId, database, tabId, current => {
      if (current.kind === "query") current.rowLimit = rowLimit;
    });
    if (!regenerate || tab.table === undefined) return null;
    return databaseModule(session.info.kind).selectRowsSql(tab.table, rowLimit);
  }

  function clearRunOnOpen(sessionId: string, database: string, tabId: string) {
    setTab(sessionId, database, tabId, tab => {
      if (tab.kind === "query") delete tab.runOnOpen;
    });
  }

  function openStructure(sessionId: string, database: string, object: ObjectInfo) {
    const matches = (tab: DatabaseTab) => tab.kind === "structure"
      && tab.objectName === object.name
      && tab.objectKind === object.kind
      && tab.objectSignature === object.signature;
    if (focusExisting(sessionId, database, matches)) return;
    openTab(sessionId, database, {
      id: generateId(),
      kind: "structure",
      title: object.name,
      objectName: object.name,
      objectKind: object.kind,
      objectSignature: object.signature,
    });
  }

  function openDesigner(sessionId: string, database: string, table: string | null) {
    if (table && focusExisting(sessionId, database, tab => tab.kind === "design" && tab.table === table)) return;
    openTab(sessionId, database, { id: generateId(), kind: "design", title: table ?? "New table", table });
  }

  // The view covers the whole server, so one tab per session is enough, wherever it was opened.
  function openActivity(sessionId: string) {
    const session = store.sessions[sessionId];
    if (!session) return;

    for (const database of Object.keys(session.scopes)) {
      if (focusExisting(sessionId, database, tab => tab.kind === "activity")) return;
    }

    const database = session.selectedDatabase;
    if (!database) {
      const namespace = databaseModule(session.info.kind).namespace.singular;
      pushToast(`Pick a ${namespace} first, slow queries will open there`, "info");
      return;
    }
    openTab(sessionId, database, { id: generateId(), kind: "activity", title: "Slow queries" });
  }

  function updateTab(sessionId: string, database: string, tabId: string, change: (tab: DatabaseTab) => void) {
    setTab(sessionId, database, tabId, change);
    schedulePersist(sessionId);
  }

  function activateTab(sessionId: string, database: string, tabId: string) {
    setScope(sessionId, database, scope => {
      scope.activeTabId = tabId;
    });
    schedulePersist(sessionId);
  }

  function setTabTransaction(sessionId: string, tabId: string, state: TransactionState) {
    setSession(sessionId, session => {
      if (state === "none") delete session.transactions[tabId];
      else session.transactions[tabId] = state;
    });
  }

  // Closing a tab's connection makes the server roll back whatever it didn't commit, so that's asked first.
  async function confirmRollback(sessionId: string, tabIds: string[] | null, action: string, confirmLabel: string): Promise<boolean> {
    const transactions = store.sessions[sessionId]?.transactions ?? {};
    const count = Object.keys(transactions).filter(id => tabIds === null || tabIds.includes(id)).length;
    if (count === 0) return true;
    const tabs = count === 1 ? "A query tab has a transaction open" : `${plural(count, "query tab")} have a transaction open`;
    return usePromptState.confirm({
      title: "Roll back open transactions?",
      message: `${tabs}. ${action} closes the connection, and the server rolls back everything that wasn't committed.`,
      confirmLabel,
      danger: true,
    });
  }

  function closeTab(sessionId: string, database: string, tabId: string) {
    setTabTransaction(sessionId, tabId, "none");
    setScope(sessionId, database, scope => {
      const index = scope.tabs.findIndex(tab => tab.id === tabId);
      if (index < 0) return;

      scope.tabs.splice(index, 1);
      if (scope.activeTabId === tabId) {
        scope.activeTabId = scope.tabs[Math.min(index, scope.tabs.length - 1)]?.id ?? null;
      }
    });
    queryTexts.delete(tabId);
    schedulePersist(sessionId);
  }

  function closeTableTabs(sessionId: string, database: string, table: string) {
    const closing = store.sessions[sessionId]?.scopes[database]?.tabs.filter(tab => (tab.kind === "design" && tab.table === table)
      || (tab.kind === "structure" && tab.objectKind === "table" && tab.objectName === table)) ?? [];
    for (const tab of closing) closeTab(sessionId, database, tab.id);
  }

  function closeOtherTabs(sessionId: string, database: string, keepId: string) {
    const closing = store.sessions[sessionId]?.scopes[database]?.tabs.filter(tab => tab.id !== keepId) ?? [];
    for (const tab of closing) setTabTransaction(sessionId, tab.id, "none");
    setScope(sessionId, database, scope => {
      scope.tabs = scope.tabs.filter(tab => tab.id === keepId);
      scope.activeTabId = keepId;
    });
    for (const tab of closing) queryTexts.delete(tab.id);
    schedulePersist(sessionId);
  }

  function moveTab(sessionId: string, database: string, tabId: string, toIndex: number) {
    setScope(sessionId, database, scope => moveItem(scope.tabs, tabId, toIndex));
    schedulePersist(sessionId);
  }

  function moveGlobalTab(id: string, toIndex: number) {
    setStore(state => moveItem(state.globalTabs, id, toIndex));
  }

  return {
    store,
    queryText,
    setQueryText,
    activateGlobalTab,
    openAgents,
    openSettings,
    settingsPage,
    openSecrets,
    openSync,
    addGlobalTab,
    closeGlobalTab,
    rememberRecent,
    openConnection,
    switchCatalog,
    closeSession,
    loadDatabases,
    loadObjects,
    loadColumns,
    ensureCatalog,
    refreshCatalog,
    refreshDatabaseList,
    applySchemaChanges,
    setTabTransaction,
    confirmRollback,
    toggleExpanded,
    selectDatabase,
    newQueryTab,
    openSavedQuery,
    queryTable,
    setRowLimit,
    clearRunOnOpen,
    openStructure,
    openDesigner,
    openActivity,
    updateTab,
    activateTab,
    closeTab,
    closeOtherTabs,
    closeTableTabs,
    moveGlobalTab,
    moveTab,
  };
}

const useWorkspaceState = createRoot(useWorkspaceStateInner);
export default useWorkspaceState;
