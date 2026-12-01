use serde::Deserialize;

use super::session::{ContextAccess, DatabaseSession};
use super::types::{FilterOp, FilterValue, ReadQuery, ResultSet, RowFilter, ValueCategory};
use crate::error::{AppError, AppResult};

/// One column of a foreign key's target, with the value the referencing row holds.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceValue {
    pub column: String,
    pub value: String,
    pub category: ValueCategory,
}

/// The row a foreign key points at, with no rows when there's none. Read on a connection of its own, so it can't
/// wait on a running query or end up in a tab's transaction.
pub async fn referenced_row(
    session: &dyn DatabaseSession,
    database: &str,
    table: &str,
    key: Vec<ReferenceValue>,
) -> AppResult<ResultSet> {
    if key.is_empty() {
        return Err(AppError::general("The foreign key names no columns"));
    }
    let filters = key
        .into_iter()
        .map(|part| RowFilter {
            column: part.column,
            op: FilterOp::Eq,
            values: vec![FilterValue::Shown(part.value, part.category)],
        })
        .collect();
    let query = ReadQuery::Rows {
        table: table.to_string(),
        columns: Vec::new(),
        filters,
        order: Vec::new(),
        limit: 1,
        offset: 0,
    };
    let sql = session.read_sql(database, &query)?;

    let context = session.open_context(Some(database.to_string()), ContextAccess::ReadOnly).await?;
    let outcomes = session.execute(context, &sql, 1).await;
    session.close_context(context).await;

    let outcome = outcomes?.into_iter().next().ok_or_else(|| AppError::general("The server sent no result"))?;
    if let Some(error) = outcome.error {
        return Err(error);
    }
    outcome.result_sets.into_iter().next().ok_or_else(|| AppError::general("The server sent no result"))
}
