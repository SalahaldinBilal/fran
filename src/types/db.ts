import { DatabaseKind } from "./connection";
import { AppError } from "./errors";

export type ServerInfo = {
  product: string,
  version: string,
  atomicDdl: boolean,
  transactionalDdl: boolean,
};

export type PortForwardInfo = {
  connectionId: string,
  allNetworks: boolean,
  localPort: number,
  host: string,
  port: number,
};

export type SessionInfo = {
  id: string,
  connectionId: string,
  kind: DatabaseKind,
  server: ServerInfo,
  catalog: string | null,
  activity: ActivitySupport,
};

export type ActivitySupport = {
  history: boolean,
  running: boolean,
};

export type SetupStep = {
  label: string,
  code: string | null,
  language: "sql" | "config",
  restart: boolean,
};

export type ActivityNotice = {
  kind: "unavailable" | "limited",
  title: string,
  detail: string,
  steps: SetupStep[],
};

export type StatementStats = {
  id: string,
  text: string,
  sample: string | null,
  database: string | null,
  user: string | null,
  calls: number,
  totalMs: number,
  meanMs: number,
  maxMs: number | null,
  rows: number | null,
  rowsExamined: number | null,
  lastSeen: string | null,
};

export type HistoryOrder = "calls" | "totalMs" | "meanMs" | "maxMs" | "rows";

export type QueryHistory = {
  source: string,
  since: string | null,
  statements: StatementStats[],
  // The server had more statements than it sent, so another order may pick different ones.
  limited: boolean,
  notice: ActivityNotice | null,
};

export type RunningQuery = {
  id: string,
  user: string | null,
  database: string | null,
  client: string | null,
  state: string | null,
  runningMs: number | null,
  text: string | null,
};

export type RunningQueries = {
  queries: RunningQuery[],
  // The server only counts whole seconds.
  wholeSeconds: boolean,
  notice: ActivityNotice | null,
};

export type DatabaseInfo = {
  name: string,
  system: boolean,
};

export type DatabaseSize = {
  name: string,
  sizeBytes: number,
};

export type ObjectKind =
  | "table" | "view" | "materializedView" | "sequence" | "procedure" | "function" | "trigger" | "event";

export type ObjectInfo = {
  name: string,
  kind: ObjectKind,
  signature: string | null,
  detail: string | null,
  rowEstimate: number | null,
  sizeBytes: number | null,
  comment: string | null,
};

export type ValueCategory =
  | "integer" | "decimal" | "float" | "boolean" | "text" | "binary"
  | "temporal" | "json" | "bit" | "spatial" | "other";

export type ColumnMeta = {
  name: string,
  typeName: string,
  category: ValueCategory,
  nullable: boolean,
  primaryKey: boolean,
  database: string | null,
  table: string | null,
  sourceName: string | null,
  hasChoices: boolean,
};

export type ColumnChoices = {
  multiple: boolean,
  values: string[],
};

export type ResultSet = {
  columns: ColumnMeta[],
  rows: Array<Array<string | null>>,
  truncated: boolean,
};

export type StatementOutcome = {
  sql: string,
  resultSets: ResultSet[],
  affectedRows: number,
  lastInsertId: number | null,
  warnings: number,
  info: string | null,
  elapsedMs: number,
  executionMs: number,
  networkMs: number | null,
  fetchMs: number,
  error: AppError | null,
};

// Names are uppercased, so they're matched against the tree without case.
export type SchemaChange =
  | { kind: "databases" }
  | { kind: "objects", databases: string[], current: boolean };

// "failed" is Postgres after an error inside a transaction: only ROLLBACK works until then.
export type TransactionState = "none" | "open" | "failed";

// What a statement means for what its transaction would commit. "restart": another transaction began in its place.
export type TransactionStep =
  | { kind: "none" }
  | { kind: "change" }
  | { kind: "restart" }
  | { kind: "savepoint", name: string }
  | { kind: "rollbackTo", name: string };

// `transaction` is the tab's state right after this statement.
export type RunOutcome = StatementOutcome & {
  schemaChange: SchemaChange | null,
  transaction: TransactionState,
  transactionStep: TransactionStep,
};

// `transaction` is the state expected after the statement. `implicitCommit`: it commits the open one without a COMMIT.
export type PlannedStatement = {
  sql: string,
  transactionStep: TransactionStep,
  transaction: TransactionState,
  implicitCommit: boolean,
};

export type StatementRange = {
  start: number,
  end: number,
  text: string,
};

export type ColumnDefinition = {
  name: string,
  dataType: string,
  nullable: boolean,
  defaultValue: string | null,
  primaryKey: boolean,
  extra: string | null,
  comment: string | null,
  collation: string | null,
};

export type IndexDefinition = {
  name: string,
  primary: boolean,
  unique: boolean,
  columns: string[],
  indexType: string | null,
};

export type ForeignKeyDefinition = {
  name: string,
  columns: string[],
  referencedDatabase: string,
  referencedTable: string,
  referencedColumns: string[],
  onUpdate: string | null,
  onDelete: string | null,
};

export type ObjectStructure = {
  columns: ColumnDefinition[],
  indexes: IndexDefinition[],
  foreignKeys: ForeignKeyDefinition[],
  ddl: string | null,
};

// One column of a foreign key's target, with the value the referencing row holds.
export type ReferenceValue = { column: string, value: string, category: ValueCategory };

export type CatalogColumn = {
  table: string,
  name: string,
  dataType: string,
};

export type SqlTemplate = "create" | "drop" | "select" | "insert" | "update" | "delete";

export type CellEdit = {
  column: number,
  value: string | null,
};

export type RowChange =
  | { kind: "insert", values: CellEdit[] }
  | { kind: "update", key: Array<string | null>, values: CellEdit[] }
  | { kind: "delete", key: Array<string | null> };

export type BatchOutcome = {
  executed: number,
  failedIndex: number | null,
  error: AppError | null,
  rolledBack: boolean,
};

export type IndexKind = "primary" | "unique" | "index" | "fulltext" | "spatial";

export type IndexColumnDesign = {
  name: string,
  length: number | null,
};

export type ColumnDesign = {
  originalName: string | null,
  name: string,
  dataType: string,
  nullable: boolean,
  defaultValue: string | null,
  autoIncrement: boolean,
  onUpdate: string | null,
  comment: string,
  collation: string | null,
  generatedExpression: string | null,
  generatedStored: boolean,
};

export type IndexDesign = {
  originalName: string | null,
  name: string,
  kind: IndexKind,
  columns: IndexColumnDesign[],
  method: string | null,
  constraint: boolean,
};

export type ForeignKeyDesign = {
  originalName: string | null,
  name: string,
  columns: string[],
  referencedDatabase: string,
  referencedTable: string,
  referencedColumns: string[],
  onUpdate: string,
  onDelete: string,
};

export type TableDesign = {
  name: string,
  comment: string,
  engine: string | null,
  charset: string | null,
  collation: string | null,
  columns: ColumnDesign[],
  indexes: IndexDesign[],
  foreignKeys: ForeignKeyDesign[],
};

export type DesignCapabilities = {
  engines: boolean,
  charsets: boolean,
  columnCollations: boolean,
  onUpdate: boolean,
  indexLengths: boolean,
  reorderColumns: boolean,
  virtualColumns: boolean,
  unsigned: boolean,
  zerofill: boolean,
};

export type DesignOptions = {
  engines: string[],
  defaultEngine: string | null,
  charsets: { name: string, defaultCollation: string }[],
  collations: { name: string, charset: string }[],
  indexMethods: string[],
  capabilities: DesignCapabilities,
};

export type SavedQuery = {
  id: string,
  name: string,
  sql: string,
  connectionId: string | null,
  database: string | null,
  updatedAt: number,
};
