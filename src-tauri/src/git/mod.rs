pub mod blame;
pub mod change_requests;
pub mod children;
pub mod commands;
pub mod editors;
pub mod files;
pub mod manager;
pub mod network;
pub mod operations;
pub mod remote;
pub mod settings;
pub mod ssh_host;
pub mod stashes;
pub mod terminals;
pub mod transport;
pub mod tree;
pub mod undo;

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use git_engine::helper::HelperServer;
use git_engine::{GitError, Problem};
use serde::Serialize;

use crate::error::{AppError, AppResult, ErrorDetail};

/// The one `fran-git` end, started the first time git needs it. Shared by remote work and signing.
#[derive(Default)]
pub struct SharedHelper {
    server: tokio::sync::Mutex<Option<Arc<HelperServer>>>,
    /// None for the one next to Fran.
    program: Option<PathBuf>,
}

impl SharedHelper {
    /// With `fran-git` somewhere else, like a test's build of it.
    pub fn at(program: PathBuf) -> Self {
        Self { server: Default::default(), program: Some(program) }
    }

    pub async fn get(&self) -> AppResult<Arc<HelperServer>> {
        let mut server = self.server.lock().await;
        if let Some(server) = server.as_ref() {
            return Ok(server.clone());
        }
        let program = match &self.program {
            Some(program) => program.clone(),
            None => helper_program()?,
        };
        let started = Arc::new(HelperServer::start(program)?);
        *server = Some(started.clone());
        Ok(started)
    }
}

/// What the window can offer a way out of. Anything else only has its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GitProblem {
    Other,
    NotInstalled,
    TooOld,
    NotARepository,
    UntrustedFolder,
    Locked,
    AuthFailed,
    Rejected,
    TooLarge,
    Cancelled,
}

impl From<GitError> for AppError {
    fn from(error: GitError) -> Self {
        let problem = match error.problem {
            Problem::General => GitProblem::Other,
            Problem::NotInstalled => GitProblem::NotInstalled,
            Problem::TooOld(_) => GitProblem::TooOld,
            Problem::NotARepository => GitProblem::NotARepository,
            Problem::UntrustedFolder => GitProblem::UntrustedFolder,
            Problem::Locked => GitProblem::Locked,
            Problem::AuthFailed => GitProblem::AuthFailed,
            Problem::Rejected => GitProblem::Rejected,
            Problem::TooLarge => GitProblem::TooLarge,
            Problem::Cancelled => GitProblem::Cancelled,
        };
        Self::new(error.message, ErrorDetail::Git { problem })
    }
}

/// `fran-git`, which git asks for passwords and edits.
pub fn helper_program() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let path = exe.parent().map(|dir| dir.join(format!("fran-git{}", std::env::consts::EXE_SUFFIX)));
    path.filter(|path| path.is_file()).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Fran's git helper (fran-git) is missing next to Fran. Reinstall Fran."))
}
