use super::splitter;
use super::sqlgen::Dialect;
use crate::db::classify::{
    self as shared, ClassifiedStatement, PlannedStatement, Rules, SchemaChange, Syntax, Token, TransactionRules, TransactionStep,
    classify_statement,
};
use crate::db::types::TransactionState;

const DENIED_FUNCTIONS: [&str; 12] = [
    "GET_LOCK",
    "RELEASE_LOCK",
    "RELEASE_ALL_LOCKS",
    "LOAD_FILE",
    "MASTER_POS_WAIT",
    "SOURCE_POS_WAIT",
    "WAIT_FOR_EXECUTED_GTID_SET",
    "WAIT_UNTIL_SQL_THREAD_AFTER_GTIDS",
    "NEXTVAL",
    "SETVAL",
    "SYS_EXEC",
    "SYS_EVAL",
];

fn rules(dialect: Dialect) -> Rules<'static> {
    Rules {
        syntax: Syntax {
            hash_comments: true,
            dash_comment_needs_space: true,
            executable_comments: true,
            backslash_escapes: !dialect.no_backslash_escapes,
            double_quote_strings: true,
            refuse_backslash_in_double_quotes: true,
            backtick_identifiers: true,
            ..Syntax::default()
        },
        queries: &["SELECT", "WITH", "VALUES", "TABLE"],
        explains: &["EXPLAIN", "DESCRIBE", "DESC"],
        shows: &["SHOW"],
        denied_functions: &DENIED_FUNCTIONS,
        inspect: None,
    }
}

pub fn schema_change(sql: &str, dialect: Dialect) -> Option<SchemaChange> {
    shared::schema_change(sql, rules(dialect).syntax)
}

pub fn transaction_step(sql: &str, dialect: Dialect) -> TransactionStep {
    // With autocommit off, a transaction can be open again right after one of these committed the last one.
    if matches!(effect(sql, dialect), Effect::Commits | Effect::LocksTables) {
        return TransactionStep::Restart;
    }
    let transactions = TransactionRules { begin_commits: true, select_into_creates: false };
    shared::transaction_step(sql, rules(dialect).syntax, transactions)
}

#[derive(Debug, Clone, Copy)]
pub struct PlanStart {
    pub open: bool,
    pub autocommit: bool,
    pub tables_locked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    None,
    Commits,
    Begins,
    Ends { chain: bool },
    Autocommit(bool),
    LocksTables,
    UnlocksTables,
}

/// `/*!40000 ALTER TABLE t DISABLE KEYS */` runs as the statement inside it.
fn without_executable_wrapper(sql: &str) -> &str {
    sql.trim()
        .strip_prefix("/*!")
        .and_then(|rest| rest.strip_suffix("*/"))
        .filter(|inside| !inside.contains("*/"))
        .map_or(sql, |inside| inside.trim_start_matches(|character: char| character.is_ascii_digit()))
}

/// `SET autocommit = ...` of this connection. The tokens don't keep values, so it's read from the text.
fn autocommit_value(sql: &str, tokens: &[Token]) -> Option<bool> {
    let word = |index: usize| tokens.get(index).and_then(Token::name);
    let at = (1..tokens.len()).find(|&index| {
        let scope = match tokens[index - 1] {
            Token::Symbol('.') => index.checked_sub(2).and_then(word),
            _ => word(index - 1),
        };
        let user_variable = tokens[index - 1] == Token::Symbol('@') && tokens.get(index.wrapping_sub(2)) != Some(&Token::Symbol('@'));
        word(index) == Some("AUTOCOMMIT") && !user_variable && !matches!(scope, Some("GLOBAL" | "PERSIST" | "PERSIST_ONLY"))
    })?;
    if !matches!(tokens.get(at + 1), Some(Token::Symbol('=' | ':'))) {
        return None;
    }

    let lower = sql.to_ascii_lowercase();
    let after = &lower[lower.find("autocommit")? + "autocommit".len()..];
    let value: String = after
        .trim_start_matches(|character: char| !character.is_ascii_alphanumeric())
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect();
    match value.as_str() {
        "1" | "on" | "true" => Some(true),
        "0" | "off" | "false" => Some(false),
        _ => None,
    }
}

fn effect(sql: &str, dialect: Dialect) -> Effect {
    let sql = without_executable_wrapper(sql);
    let syntax = Syntax { refuse_backslash_in_double_quotes: false, ..rules(dialect).syntax };
    let Ok(tokens) = shared::tokenize(sql, syntax) else {
        return Effect::None;
    };
    let word = |index: usize| tokens.get(index).and_then(Token::name).unwrap_or_default();
    let has = |wanted: &str| tokens.iter().any(|token| token.name() == Some(wanted));

    match word(0) {
        "ALTER" | "RENAME" | "TRUNCATE" | "GRANT" | "REVOKE" | "INSTALL" | "UNINSTALL" | "FLUSH" | "OPTIMIZE" | "REPAIR"
        | "CHECK" | "IMPORT" | "CHANGE" | "CACHE" => Effect::Commits,
        "CREATE" if word(1) == "TEMPORARY" || (word(1) == "OR" && word(3) == "TEMPORARY") => Effect::None,
        "DROP" if matches!(word(1), "TEMPORARY" | "PREPARE") => Effect::None,
        "CREATE" | "DROP" => Effect::Commits,
        "ANALYZE" if word(1) == "TABLE" || word(2) == "TABLE" => Effect::Commits,
        "RESET" if word(1) != "PERSIST" => Effect::Commits,
        "LOAD" if word(1) == "INDEX" => Effect::Commits,
        "START" | "STOP" if matches!(word(1), "SLAVE" | "REPLICA") => Effect::Commits,
        "START" if word(1) == "TRANSACTION" => Effect::Begins,
        "BEGIN" => Effect::Begins,
        "ROLLBACK" if has("TO") => Effect::None,
        "COMMIT" | "ROLLBACK" => {
            let chain = tokens.windows(2).any(|pair| pair[0].name() == Some("AND") && pair[1].name() == Some("CHAIN"));
            Effect::Ends { chain }
        }
        "LOCK" if matches!(word(1), "TABLE" | "TABLES") => Effect::LocksTables,
        "UNLOCK" if matches!(word(1), "TABLE" | "TABLES") => Effect::UnlocksTables,
        "SET" if word(1) == "PASSWORD" || (word(1) == "DEFAULT" && word(2) == "ROLE") => Effect::Commits,
        "SET" => autocommit_value(sql, &tokens).map_or(Effect::None, Effect::Autocommit),
        _ => Effect::None,
    }
}

/// Whether the connection holds LOCK TABLES locks after `sql`. Releasing them commits.
pub fn tables_locked_after(sql: &str, dialect: Dialect, locked: bool) -> bool {
    match effect(sql, dialect) {
        Effect::LocksTables => true,
        Effect::UnlocksTables | Effect::Begins => false,
        _ => locked,
    }
}

pub fn plan(sql: &str, dialect: Dialect, start: PlanStart) -> Vec<PlannedStatement> {
    let PlanStart { mut open, mut autocommit, mut tables_locked } = start;

    splitter::split(sql)
        .into_iter()
        .map(|statement| {
            let transaction_step = transaction_step(&statement.text, dialect);
            let was_open = open;
            let mut commits = false;
            match effect(&statement.text, dialect) {
                Effect::None => open |= !autocommit && transaction_step == TransactionStep::Change,
                Effect::Commits => {
                    commits = true;
                    open = false;
                }
                Effect::LocksTables => {
                    commits = true;
                    open = !autocommit;
                }
                Effect::UnlocksTables => {
                    commits = tables_locked;
                    open &= !tables_locked;
                }
                Effect::Begins => {
                    commits = true;
                    open = true;
                }
                Effect::Ends { chain } => open = chain && was_open,
                Effect::Autocommit(on) => {
                    commits = on && !autocommit;
                    open &= !commits;
                    autocommit = on;
                }
            }
            tables_locked = tables_locked_after(&statement.text, dialect, tables_locked);

            PlannedStatement {
                sql: statement.text,
                transaction_step,
                transaction: if open { TransactionState::Open } else { TransactionState::None },
                implicit_commit: was_open && commits,
            }
        })
        .collect()
}

pub fn classify(sql: &str, dialect: Dialect) -> Vec<ClassifiedStatement> {
    let rules = rules(dialect);
    splitter::split(sql)
        .into_iter()
        .map(|statement| ClassifiedStatement {
            access: classify_statement(&statement.text, &rules),
            text: statement.text,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reads(sql: &str) -> Vec<bool> {
        classify(sql, Dialect::default()).iter().map(|statement| statement.access.is_read()).collect()
    }

    #[test]
    fn tells_reads_from_changes() {
        assert_eq!(
            reads("select 1; show create table t; describe t; insert into t values (1); select * from t lock in share mode"),
            vec![true, true, true, false, false]
        );
        assert_eq!(reads("select get_lock('a', 1)"), vec![false]);
        assert_eq!(reads("select * from t into outfile '/tmp/x'"), vec![false]);
        assert_eq!(reads("select next value for s"), vec![false]);
        assert_eq!(reads("desc analyze select 1"), vec![false]);
        assert_eq!(reads("do sleep(1)"), vec![false]);
    }

    const IDLE: PlanStart = PlanStart { open: false, autocommit: true, tables_locked: false };
    const OPEN: PlanStart = PlanStart { open: true, ..IDLE };
    const AUTOCOMMIT_OFF: PlanStart = PlanStart { autocommit: false, ..IDLE };

    fn commits(sql: &str, start: PlanStart) -> Vec<String> {
        plan(sql, Dialect::default(), start)
            .into_iter()
            .filter(|statement| statement.implicit_commit)
            .map(|statement| statement.sql)
            .collect()
    }

    #[test]
    fn finds_statements_that_commit_on_their_own() {
        for sql in [
            "create /* new */ table t (id int)",
            "create or replace view v as select 1",
            "truncate t",
            "drop table t",
            "lock tables t write",
            "begin",
            "analyze local table t",
            "set password = 'x'",
            "/*!40000 ALTER TABLE `t` DISABLE KEYS */",
        ] {
            assert_eq!(commits(sql, OPEN), [sql], "{sql}");
            assert!(commits(sql, IDLE).is_empty(), "{sql} with nothing open");
        }
    }

    #[test]
    fn leaves_statements_that_keep_the_transaction_alone() {
        for sql in [
            "create temporary table t (id int)",
            "create or replace temporary table t (id int)",
            "drop temporary table t",
            "rollback to savepoint a",
            "unlock tables",
            "set autocommit = 1",
            "commit",
            "insert into log values ('create table t')",
        ] {
            assert!(commits(sql, OPEN).is_empty(), "{sql}");
        }
    }

    #[test]
    fn follows_the_transaction_through_a_run() {
        assert_eq!(commits("start transaction; update t set a = 1; alter table t add b int; drop table u", IDLE), [
            "alter table t add b int"
        ]);
        assert!(commits("begin; update t set a = 1; rollback; drop table t", IDLE).is_empty());
        assert_eq!(commits("commit and chain; update t set a = 1; truncate t", OPEN), ["truncate t"]);
        assert_eq!(commits("update t set a = 1; drop table u; drop table v", AUTOCOMMIT_OFF), ["drop table u"]);
        assert_eq!(commits("update t set a = 1; set @@session.autocommit := ON", AUTOCOMMIT_OFF), [
            "set @@session.autocommit := ON"
        ]);
        assert!(commits("update t set a = 1; set global autocommit = 1", AUTOCOMMIT_OFF).is_empty());
        assert!(commits("update t set a = 1; set @autocommit = 1", AUTOCOMMIT_OFF).is_empty());
        assert_eq!(commits("set autocommit = 0; lock tables t write; update t set a = 1; unlock tables", IDLE), [
            "unlock tables"
        ]);
    }

    #[test]
    fn refuses_executable_comments() {
        assert_eq!(reads("select 1 /*!50000 , (delete from t) */"), vec![false]);
        assert_eq!(reads("select /*+ MAX_EXECUTION_TIME(10) */ 1"), vec![true]);
    }

    #[test]
    fn follows_the_backslash_mode() {
        let sql = r"select 'a\'; delete from t; -- '";
        assert_eq!(reads(sql), vec![true]);
        let strict = classify(sql, Dialect { no_backslash_escapes: true });
        assert!(strict.iter().any(|statement| !statement.access.is_read()));
        assert_eq!(reads(r#"select "a\"b""#), vec![false]);
    }
}
