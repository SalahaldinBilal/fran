import { PlannedStatement, RunOutcome, TransactionState } from "@core/types";
import { TabStripItem } from "@core/components/TabStrip/TabStrip";

export type TransactionEntry =
  | { kind: "change", sql: string, summary: string | null }
  | { kind: "savepoint", name: string };

// What the open transaction has changed once `outcome` ran. `before` is its state before that.
export function nextTransactionLog(
  log: TransactionEntry[],
  outcome: Pick<RunOutcome, "sql" | "transaction" | "transactionStep">,
  before: TransactionState,
  summary: string | null,
): TransactionEntry[] {
  if (outcome.transaction === "none") return [];
  const kept = before === "none" ? [] : log;
  const step = outcome.transactionStep;
  switch (step.kind) {
    case "none":
      return kept;
    case "change":
      return [...kept, { kind: "change", sql: outcome.sql, summary }];
    case "restart":
      return [];
    case "savepoint":
      return [...kept, { kind: "savepoint", name: step.name }];
    case "rollbackTo": {
      const index = kept.map(entry => (entry.kind === "savepoint" ? entry.name : null)).lastIndexOf(step.name);
      return index < 0 ? kept : kept.slice(0, index + 1);
    }
  }
}

export function transactionChanges(log: TransactionEntry[]): string[] {
  return log.flatMap(entry => {
    if (entry.kind === "savepoint") return [];
    return [entry.summary === null ? entry.sql : `-- ${entry.summary.replace(/\s+/g, " ")}\n${entry.sql}`];
  });
}

export type ImplicitCommit = { sql: string, changes: string[] };

// The statements of a run that would commit changes on their own, like CREATE TABLE on MySQL.
export function implicitCommits(plan: PlannedStatement[], log: TransactionEntry[], before: TransactionState): ImplicitCommit[] {
  const commits: ImplicitCommit[] = [];
  let pending = before === "none" ? [] : log;
  let state = before;
  for (const statement of plan) {
    const changes = statement.implicitCommit ? transactionChanges(pending) : [];
    if (changes.length > 0) commits.push({ sql: statement.sql, changes });
    pending = nextTransactionLog(pending, statement, state, null);
    state = statement.transaction;
  }
  return commits;
}

export function transactionFlag(state: TransactionState | undefined): TabStripItem["flag"] {
  if (state === "open") return { label: "TX", tone: "warning", hint: "Transaction open. Run COMMIT or ROLLBACK in this tab to end it." };
  if (state === "failed") return { label: "TX", tone: "danger", hint: "The transaction failed. Only ROLLBACK works in this tab until it's rolled back." };
  return null;
}

// For a connection's tab, which can hold several query tabs with their own transactions.
export function sessionTransactionFlag(transactions: Record<string, TransactionState>): TabStripItem["flag"] {
  const states = Object.values(transactions);
  if (states.length === 0) return null;
  const failed = states.includes("failed");
  const tabs = states.length === 1 ? "A query tab has" : `${states.length} query tabs have`;
  return {
    label: "TX",
    tone: failed ? "danger" : "warning",
    hint: `${tabs} a transaction open${failed ? ", and one failed" : ""}. Disconnecting rolls back what wasn't committed.`,
  };
}
