use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    General,
    NotInstalled,
    /// Holds the version found.
    TooOld(String),
    NotARepository,
    /// Git refuses a folder another user owns until it's trusted.
    UntrustedFolder,
    /// Another git process holds index.lock or a ref's lock.
    Locked,
    AuthFailed,
    /// The remote has commits this branch doesn't, so a push would replace them.
    Rejected,
    /// The output went over the caller's limit, so git was stopped.
    TooLarge,
    /// Stopped on purpose, through a `Cancel`.
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct GitError {
    pub problem: Problem,
    pub message: String,
}

pub type GitResult<T> = Result<T, GitError>;

impl GitError {
    pub fn new(problem: Problem, message: impl Into<String>) -> Self {
        Self { problem, message: message.into() }
    }

    pub fn general(message: impl Into<String>) -> Self {
        Self::new(Problem::General, message)
    }

    /// From what git printed on stderr.
    pub fn from_stderr(stderr: &str, code: Option<i32>) -> Self {
        let text = scrub(stderr.trim());
        let problem = classify(&text);
        let message = match (text.is_empty(), code) {
            (false, _) => text,
            (true, Some(code)) => format!("git stopped with exit code {code}"),
            (true, None) => "git was stopped".to_string(),
        };
        Self { problem, message }
    }
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GitError {}

impl From<std::io::Error> for GitError {
    fn from(error: std::io::Error) -> Self {
        Self::general(error.to_string())
    }
}

fn classify(text: &str) -> Problem {
    const SIGNS: [(&str, Problem); 12] = [
        ("(remote ref updated since checkout)", Problem::Rejected),
        ("(fetch first)", Problem::Rejected),
        ("(non-fast-forward)", Problem::Rejected),
        ("(stale info)", Problem::Rejected),
        ("detected dubious ownership", Problem::UntrustedFolder),
        ("not a git repository", Problem::NotARepository),
        (".lock': File exists", Problem::Locked),
        ("Unable to create", Problem::Locked),
        ("Authentication failed", Problem::AuthFailed),
        ("could not read Username", Problem::AuthFailed),
        ("could not read Password", Problem::AuthFailed),
        ("Permission denied (", Problem::AuthFailed),
    ];
    let found = SIGNS.iter().find(|(sign, problem)| text.contains(sign) && (*problem != Problem::Locked || text.contains(".lock'")));
    found.map(|(_, problem)| problem.clone()).unwrap_or(Problem::General)
}

/// Takes logins out of URLs, like `https://user:token@host/`.
pub fn scrub(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("://") {
        let (before, after) = rest.split_at(start + 3);
        out.push_str(before);
        let end = after.find(|character: char| character.is_whitespace() || matches!(character, '/' | '\'' | '"' | '?' | '#')).unwrap_or(after.len());
        rest = match after[..end].rfind('@') {
            Some(at) => &after[at + 1..],
            None => after,
        };
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logins_in_urls_never_show_in_errors() {
        let error = GitError::from_stderr("fatal: Authentication failed for 'https://me:ghp_abc@github.com/a/b.git/' via https://x@y@proxy:80/", Some(128));
        assert_eq!(error.message, "fatal: Authentication failed for 'https://github.com/a/b.git/' via https://proxy:80/");
        assert_eq!(error.problem, Problem::AuthFailed);
        assert_eq!(scrub("ssh://git@host/a and mail me@example.com"), "ssh://host/a and mail me@example.com");
    }

    #[test]
    fn a_held_lock_is_told_apart_from_other_failures_to_write() {
        let held = "fatal: Unable to create '/repo/.git/index.lock': File exists.\n\nAnother git process seems to be running";
        assert_eq!(GitError::from_stderr(held, Some(128)).problem, Problem::Locked);
        assert_eq!(GitError::from_stderr("error: Unable to create temporary file: No space left on device", Some(1)).problem, Problem::General);
    }
}
