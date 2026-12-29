pub mod attributes;
pub mod blame;
pub mod branches;
pub mod checkout;
pub mod commit;
pub mod config;
pub mod conflicts;
pub mod diff;
pub mod discarded;
pub mod error;
pub mod fs;
mod fuzzy;
pub mod helper;
pub mod history;
pub mod host;
pub mod ignored;
#[cfg(windows)]
pub mod in_use;
pub mod locks;
pub mod log;
pub mod merging;
pub mod message;
pub mod oid;
pub mod operation;
pub mod paths;
pub mod program;
pub mod reads;
pub mod rebase;
pub mod reflog;
pub mod remote;
pub mod remotes;
pub mod repository;
pub mod run;
mod same_content;
pub mod selection;
pub mod speed;
pub mod staging;
pub mod stash;
pub mod status;
pub mod submodules;
pub mod tags;
pub mod trust;
pub mod undo;
pub mod watch;
pub mod worktrees;

#[cfg(test)]
mod bench;
mod process;
#[cfg(test)]
mod testing;

pub use checkout::Checkout;
pub use error::{GitError, GitResult, Problem};
pub use host::Host;
pub use oid::Oid;
pub use program::Git;
