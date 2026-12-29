//! Finds the programs using a folder. Windows won't delete a folder that's in use.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_SHARING_VIOLATION, HANDLE, NTSTATUS};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::PWSTR;

const LONGEST_LOOK: Duration = Duration::from_secs(5);

const DELETE: u32 = 0x0001_0000;
const FILE_WRITE_DATA: u32 = 0x0002;
const FILE_READ_ATTRIBUTES: u32 = 0x0080;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_PROCESS_IDS_USING_FILE_INFORMATION: i32 = 47;

#[repr(C)]
struct IoStatusBlock {
    status: usize,
    information: usize,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationFile(file: HANDLE, status: *mut IoStatusBlock, buffer: *mut c_void, length: u32, class: i32) -> NTSTATUS;
}

/// Returns names like `Code.exe`. Stops after 5 seconds, so it can miss some in a huge folder.
pub fn programs_using(folder: &Path) -> Vec<String> {
    let started = Instant::now();
    let mut processes = BTreeSet::new();
    let mut waiting = VecDeque::from([folder.to_path_buf()]);
    while let Some(path) = waiting.pop_front() {
        if started.elapsed() > LONGEST_LOOK {
            break;
        }
        // `processes_using` takes 10 ms, too slow to call for every file.
        if is_in_use(&path) {
            processes.extend(processes_using(&path));
        }
        waiting.extend(entries_of(&path));
    }

    let names: BTreeSet<String> = processes.into_iter().map(|process| program_name(process).unwrap_or_else(|| format!("process {process}"))).collect();
    names.into_iter().collect()
}

/// Skips links, they can point outside the folder.
fn entries_of(path: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(path) else { return Vec::new() };
    entries.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_symlink())).map(|entry| entry.path()).collect()
}

/// Delete access fails on open files and folders, write access fails on running programs.
fn is_in_use(path: &Path) -> bool {
    [DELETE, FILE_WRITE_DATA].into_iter().any(|access| {
        let opened = OpenOptions::new().access_mode(access).share_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path);
        opened.is_err_and(|error| error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32))
    })
}

fn processes_using(path: &Path) -> Vec<u32> {
    let Ok(file) = open_for_attributes(path) else { return Vec::new() };
    // The count comes first, then the process ids.
    let mut answer = [0usize; 256];
    let mut status = IoStatusBlock { status: 0, information: 0 };
    // SAFETY: the file and both buffers outlive the call.
    let result = unsafe {
        NtQueryInformationFile(HANDLE(file.as_raw_handle()), &mut status, answer.as_mut_ptr().cast(), size_of_val(&answer) as u32, FILE_PROCESS_IDS_USING_FILE_INFORMATION)
    };
    if result.is_err() {
        return Vec::new();
    }

    let count = answer[0] as u32 as usize;
    answer.iter().skip(1).take(count).map(|process| *process as u32).collect()
}

fn open_for_attributes(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)
}

fn program_name(process: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the handle is closed by its owner, and the buffer outlives the call.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let _owner = OwnedHandle::from_raw_handle(handle.0);
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length).ok()?;
    }

    let path = PathBuf::from(String::from_utf16_lossy(&path[..length as usize]));
    Some(path.file_name()?.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};

    use super::*;
    use crate::testing::TestRepo;

    fn start(program: &Path, folder: &Path) -> Child {
        Command::new(program).args(["-n", "60", "127.0.0.1"]).current_dir(folder).stdout(Stdio::null()).spawn().unwrap()
    }

    #[tokio::test]
    async fn finds_programs_using_a_repository() {
        let repo = TestRepo::new().await;
        repo.write("src/a.txt", "a\n");
        repo.commit_all("first").await;
        assert_eq!(programs_using(repo.dir()), Vec::<String>::new());

        let ping = Path::new(r"C:\Windows\System32\PING.EXE");
        let built = repo.dir().join("src/built.exe");
        std::fs::copy(ping, &built).unwrap();
        let mut sitting_inside = start(ping, &repo.dir().join("src"));
        let mut run_from_inside = start(&built, repo.folder());
        let found: BTreeSet<String> = programs_using(repo.dir()).iter().map(|name| name.to_lowercase()).collect();
        for child in [&mut sitting_inside, &mut run_from_inside] {
            child.kill().unwrap();
            child.wait().unwrap();
        }

        assert_eq!(found, BTreeSet::from(["built.exe".to_string(), "ping.exe".to_string()]));
    }
}
