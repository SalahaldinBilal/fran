import { ColumnMeta, ForeignKeyDefinition, ReferenceValue } from "@core/types";
import { safeInvoke } from "./safeInvoke";

// `columns` are the result's columns that hold the key, in the key's own order.
export type ForeignLink = { key: ForeignKeyDefinition, columns: number[] };

export type ForeignLinks = ReadonlyMap<number, ForeignLink[]>;

// The row one foreign key value points at.
export type Reference = { database: string, table: string, key: ReferenceValue[], from: string };

function sameName(a: string | null, b: string): boolean {
  return a !== null && a.toLowerCase() === b.toLowerCase();
}

// Null when the result leaves out part of the key, or selects a part twice, so the right one can't be told.
function keyColumns(columns: ColumnMeta[], key: ForeignKeyDefinition, table: ColumnMeta, at: number): number[] | null {
  const found: number[] = [];
  for (const name of key.columns) {
    if (sameName(table.sourceName, name)) {
      found.push(at);
      continue;
    }
    const matches = columns.flatMap((column, index) =>
      (column.database === table.database && column.table === table.table && sameName(column.sourceName, name) ? [index] : []));
    if (matches.length !== 1) return null;
    found.push(matches[0]);
  }
  return found;
}

export async function findForeignLinks(sessionId: string, columns: ColumnMeta[]): Promise<ForeignLinks> {
  const tables = new Map<string, Promise<ForeignKeyDefinition[]>>();
  for (const { database, table, sourceName } of columns) {
    if (!database || !table || !sourceName) continue;
    const id = JSON.stringify([database, table]);
    // A table whose keys can't be read just gets no links.
    if (!tables.has(id)) tables.set(id, safeInvoke("get_foreign_keys", { sessionId, database, table }).catch(() => []));
  }

  const links = new Map<number, ForeignLink[]>();
  for (const [index, column] of columns.entries()) {
    const keys = await tables.get(JSON.stringify([column.database, column.table])) ?? [];
    const own = keys
      .filter(key => key.referencedColumns.length === key.columns.length && key.columns.some(name => sameName(column.sourceName, name)))
      .flatMap(key => {
        const held = keyColumns(columns, key, column, index);
        return held ? [{ key, columns: held }] : [];
      });
    if (own.length > 0) links.set(index, own);
  }
  return links;
}

// Null while any part of the key is NULL, since it then points at nothing.
export function referenceOf(link: ForeignLink, columns: ColumnMeta[], row: Array<string | null> | undefined): Reference | null {
  const key: ReferenceValue[] = [];
  for (const [part, index] of link.columns.entries()) {
    const value = row?.[index] ?? null;
    if (value === null) return null;
    key.push({ column: link.key.referencedColumns[part], value, category: columns[index].category });
  }
  return {
    database: link.key.referencedDatabase,
    table: link.key.referencedTable,
    key,
    from: link.columns.map(index => `${columns[index].table}.${columns[index].sourceName}`).join(", "),
  };
}
