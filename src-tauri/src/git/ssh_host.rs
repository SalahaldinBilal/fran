//! Repositories on a saved SSH host. Git runs there on an exec channel per run, files go over SFTP, and git's questions
//! come back to Fran's helper over a port the host forwards to a listener here.

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use git_engine::Host;
use git_engine::remote::{FileKind, Metadata, RemoteChild, RemoteHost};
use serde::Serialize;
use tauri::State;
use tauri::ipc::Channel;
use russh::ChannelMsg;
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags, StatusCode};
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio::net::TcpListener;
use tokio::sync::{Mutex as AsyncMutex, oneshot};
use zeroize::Zeroizing;

use super::SharedHelper;
use super::manager::GitManager;
use super::remote::{Asks, RemoteEvent, window_prompts};
use super::transport::{Prompts, Transport};
use crate::error::{AppError, AppResult};
use crate::ssh::SshConnection;
use crate::ssh_store::SshStore;

const PIPE_BYTES: usize = 256 * 1024;
const SFTP_TIMEOUT_SECS: u64 = 20;
const CHANNEL_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostReady {
    /// The home folder there, a starting point for picking a folder.
    home: String,
    git_version: String,
}

/// Logs in to the host with the window's questions, and checks it has git new enough.
#[tauri::command]
pub async fn git_connect_ssh_host(manager: State<'_, Arc<GitManager>>, asks: State<'_, Asks>, host_id: String, events: Channel<RemoteEvent>) -> AppResult<SshHostReady> {
    let git = manager.ssh_git(&host_id, window_prompts(&asks, Some(events)).as_ref()).await?;
    let Host::Ssh(remote) = git.host() else {
        return Err(AppError::general("That isn't an SSH host"));
    };
    let home = remote.0.canonicalize(".").await?;
    Ok(SshHostReady { home, git_version: git.version().to_string() })
}

/// After the window logged in only to look, like an add dialog that was closed.
#[tauri::command]
pub async fn git_release_ssh_host(manager: State<'_, Arc<GitManager>>, host_id: String) -> AppResult<()> {
    manager.release_host_if_unused(&host_id).await;
    Ok(())
}

/// Answers nothing, for connections nobody started by hand.
pub struct NoPrompts;

#[async_trait]
impl Prompts for NoPrompts {
    async fn ask(&self, _prompt: String) -> Option<Zeroizing<String>> {
        None
    }
}

/// The saved hosts repositories were opened on, and the listener their forwarded questions arrive at.
pub struct SshHosts {
    transport: Arc<Transport>,
    helper: Arc<SharedHelper>,
    ssh_store: Arc<SshStore>,
    hosts: Mutex<HashMap<String, Arc<SshRemote>>>,
    relay: AsyncMutex<Option<u16>>,
}

impl SshHosts {
    pub fn new(transport: Arc<Transport>, helper: Arc<SharedHelper>, ssh_store: Arc<SshStore>) -> Self {
        Self { transport, helper, ssh_store, hosts: Mutex::new(HashMap::new()), relay: AsyncMutex::new(None) }
    }

    /// The host, logged in to with `prompts` when it isn't yet.
    pub async fn host(self: &Arc<Self>, id: &str, prompts: &dyn Prompts) -> Result<Arc<SshRemote>, String> {
        let saved = self.ssh_store.snapshot().ok().and_then(|file| file.hosts.into_iter().find(|host| host.id == id));
        let Some(saved) = saved else {
            return Err("This repository's SSH host isn't in Fran's saved hosts anymore".to_string());
        };
        let label = if saved.label.trim().is_empty() { saved.host.clone() } else { saved.label.clone() };
        let label = label.as_str();
        let remote = {
            let mut hosts = self.hosts.lock().map_err(|_| "The SSH hosts are unavailable".to_string())?;
            hosts.entry(id.to_string()).or_insert_with(|| Arc::new(SshRemote { id: id.to_string(), label: label.to_string(), hosts: Arc::downgrade(self), live: AsyncMutex::new(None), private: Mutex::new(String::new()) })).clone()
        };
        remote.connect(prompts).await?;
        Ok(remote)
    }

    /// Lets the host's connection go, once nothing on it is open.
    pub fn forget(&self, id: &str) {
        let removed = self.hosts.lock().ok().and_then(|mut hosts| hosts.remove(id));
        if let Some(remote) = removed {
            tauri::async_runtime::spawn(async move {
                *remote.live.lock().await = None;
            });
        }
    }

    /// A port on this computer's 127.0.0.1 that hands each connection to the helper's relay.
    async fn relay_port(&self) -> io::Result<u16> {
        let mut port = self.relay.lock().await;
        if let Some(port) = *port {
            return Ok(port);
        }
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
        let bound = listener.local_addr()?.port();
        let helper = self.helper.clone();
        tauri::async_runtime::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let helper = helper.clone();
                tauri::async_runtime::spawn(async move {
                    if let Ok(server) = helper.get().await {
                        let _ = server.relay(stream).await;
                    }
                });
            }
        });
        *port = Some(bound);
        Ok(bound)
    }
}

#[derive(Clone)]
struct Live {
    connection: Arc<SshConnection>,
    sftp: Arc<SftpSession>,
    /// On the host, forwarded to the relay here.
    helper_port: Option<u16>,
}

pub struct SshRemote {
    id: String,
    label: String,
    hosts: std::sync::Weak<SshHosts>,
    live: AsyncMutex<Option<Live>>,
    private: Mutex<String>,
}

fn failed(what: &str, error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{what}: {error}"))
}

fn sftp_error(path: &str, error: SftpError) -> io::Error {
    let kind = match &error {
        SftpError::Status(status) if status.status_code == StatusCode::NoSuchFile => io::ErrorKind::NotFound,
        SftpError::Status(status) if status.status_code == StatusCode::PermissionDenied => io::ErrorKind::PermissionDenied,
        SftpError::Timeout => io::ErrorKind::TimedOut,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("{path}: {error}"))
}

fn random_hex(bytes: usize) -> io::Result<String> {
    let mut random = vec![0u8; bytes];
    getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(hex::encode(random))
}

fn metadata_of(attributes: &FileAttributes) -> Metadata {
    let kind = match attributes.file_type() {
        FileType::Symlink => FileKind::Link,
        FileType::Dir => FileKind::Dir,
        FileType::File => FileKind::File,
        FileType::Other => FileKind::Other,
    };
    let modified = attributes.mtime.map(|seconds| std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::from(seconds)));
    Metadata { kind, len: attributes.size.unwrap_or(0), modified, mode: attributes.permissions.map(|mode| mode & 0o7777) }
}

/// Closes the channel when the command's handle goes.
struct Closing(Option<russh::ChannelWriteHalf<russh::client::Msg>>);

impl Drop for Closing {
    fn drop(&mut self) {
        if let Some(write) = self.0.take() {
            tauri::async_runtime::spawn(async move {
                let _ = write.close().await;
            });
        }
    }
}

impl SshRemote {
    async fn connect(&self, prompts: &dyn Prompts) -> Result<Live, String> {
        let mut live = self.live.lock().await;
        if let Some(found) = live.as_ref().filter(|found| !found.connection.is_closed()) {
            return Ok(found.clone());
        }
        let hosts = self.hosts.upgrade().ok_or_else(|| "Fran is closing".to_string())?;
        let connection = hosts.transport.ssh_connection(&self.id, prompts).await?;
        let sftp = start_sftp(&connection).await.map_err(|error| error.to_string())?;
        self.make_private(&sftp).await.map_err(|error| format!("Fran couldn't make its folder on {}: {error}", self.label))?;
        let found = Live { connection, sftp: Arc::new(sftp), helper_port: None };
        *live = Some(found.clone());
        Ok(found)
    }

    /// A folder only this user can open, under `/tmp` or else the home folder, kept for as long as Fran runs.
    async fn make_private(&self, sftp: &SftpSession) -> io::Result<()> {
        let current = self.private.lock().map(|private| private.clone()).unwrap_or_default();
        let name = format!("fran-git-{}", random_hex(12)?);
        let candidates = if current.is_empty() {
            let home = sftp.canonicalize(".").await.map_err(|error| sftp_error(".", error))?;
            vec![format!("/tmp/{name}"), format!("{}/.{name}", home.trim_end_matches('/'))]
        } else {
            vec![current]
        };
        let mut last = io::Error::other("no folder to try");
        for folder in candidates {
            let made = match sftp.create_dir(folder.as_str()).await {
                Ok(()) => true,
                Err(error) => {
                    last = sftp_error(&folder, error);
                    false
                }
            };
            // A folder that's already there is only taken when it's this user's and no one else can open it.
            let found = sftp.symlink_metadata(folder.as_str()).await;
            let mut attributes = FileAttributes::empty();
            attributes.permissions = Some(0o700);
            let private = match found {
                Ok(found) if found.is_dir() && (made || found.permissions.is_some_and(|mode| mode & 0o077 == 0)) => sftp.set_metadata(folder.as_str(), attributes).await.is_ok(),
                _ => false,
            };
            if private {
                if let Ok(mut current) = self.private.lock() {
                    *current = folder;
                }
                return Ok(());
            }
        }
        Err(last)
    }

    async fn live(&self) -> io::Result<Live> {
        self.connect(&NoPrompts).await.map_err(io::Error::other)
    }

    /// A connection to a server that went away can look open for a long while, and what's opened on it waits. It's
    /// closed instead, so what runs on it ends and the next call logs in again. Only the connection the call used,
    /// since a call still waiting on an old one can end after a new login.
    async fn drop_connection(&self, used: &Arc<SshConnection>) {
        let gone = {
            let mut live = self.live.lock().await;
            if live.as_ref().is_some_and(|current| Arc::ptr_eq(&current.connection, used)) { live.take() } else { None }
        };
        if gone.is_some() {
            let target = used.target();
            let _ = tokio::time::timeout(Duration::from_secs(2), target.disconnect(russh::Disconnect::ByApplication, "", "en")).await;
        }
    }

    /// SFTP work on the current connection. A call that ran out of time takes that connection with it.
    async fn on_sftp<T>(&self, work: impl AsyncFnOnce(&SftpSession) -> io::Result<T>) -> io::Result<T> {
        let live = self.live().await?;
        let result = work(&live.sftp).await;
        if result.as_ref().is_err_and(|error| error.kind() == io::ErrorKind::TimedOut) {
            self.drop_connection(&live.connection).await;
        }
        result
    }

    async fn in_time<T, E: std::fmt::Display>(&self, used: &Arc<SshConnection>, what: &str, work: impl std::future::Future<Output = Result<T, E>>) -> io::Result<T> {
        match tokio::time::timeout(CHANNEL_TIMEOUT, work).await {
            Ok(Ok(done)) => Ok(done),
            Ok(Err(error)) => Err(failed(what, error)),
            Err(_) => {
                self.drop_connection(used).await;
                Err(io::Error::new(io::ErrorKind::TimedOut, format!("{what}: {} stopped answering", self.label)))
            }
        }
    }
}

async fn start_sftp(connection: &SshConnection) -> io::Result<SftpSession> {
    let channel = connection.target().channel_open_session().await.map_err(|error| failed("Couldn't open an SFTP channel", error))?;
    channel.request_subsystem(true, "sftp").await.map_err(|error| failed("The server refused SFTP", error))?;
    let session = SftpSession::new(channel.into_stream()).await.map_err(|error| failed("The server didn't start SFTP", error))?;
    session.set_timeout(SFTP_TIMEOUT_SECS);
    Ok(session)
}

async fn send(pipe: &mut Option<DuplexStream>, bytes: &[u8]) {
    if let Some(writer) = pipe
        && writer.write_all(bytes).await.is_err()
    {
        // Nobody reads it anymore, the rest is dropped.
        *pipe = None;
    }
}

#[async_trait]
impl RemoteHost for SshRemote {
    fn id(&self) -> &str {
        &self.id
    }

    fn label(&self) -> &str {
        &self.label
    }

    async fn exec(&self, command: Vec<u8>) -> io::Result<RemoteChild> {
        let live = self.live().await?;
        let target = live.connection.target();
        let channel = self.in_time(&live.connection, &format!("Couldn't open a channel on {}", self.label), target.channel_open_session()).await?;
        self.in_time(&live.connection, &format!("Couldn't run git on {}", self.label), channel.exec(true, command)).await?;
        let (mut read, write) = channel.split();
        let stdin = Box::new(write.make_writer());
        let (out_here, out_there) = tokio::io::duplex(PIPE_BYTES);
        let (errors_here, errors_there) = tokio::io::duplex(PIPE_BYTES);
        let (exited, exit) = oneshot::channel();
        tauri::async_runtime::spawn(async move {
            let _connection = live.connection;
            let (mut out, mut errors) = (Some(out_here), Some(errors_here));
            let mut code = None;
            while let Some(message) = read.wait().await {
                match message {
                    ChannelMsg::Data { data } => send(&mut out, &data).await,
                    ChannelMsg::ExtendedData { data, ext: 1 } => send(&mut errors, &data).await,
                    ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            drop((out, errors));
            let _ = exited.send(code);
        });
        Ok(RemoteChild { stdin, stdout: Box::new(out_there), stderr: Box::new(errors_there), exit, keep: Box::new(Closing(Some(write))) })
    }

    async fn read(&self, path: &str, limit: u64) -> io::Result<Vec<u8>> {
        self.on_sftp(async |sftp| {
            if limit != u64::MAX {
                let found = sftp.metadata(path).await.map_err(|error| sftp_error(path, error))?;
                if found.size.unwrap_or(0) > limit {
                    return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("{path} is too large")));
                }
            }
            sftp.read(path).await.map_err(|error| sftp_error(path, error))
        })
        .await
    }

    async fn write(&self, path: &str, bytes: Vec<u8>) -> io::Result<()> {
        self.on_sftp(async |sftp| {
            let mut file = sftp.open_with_flags(path, OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE).await.map_err(|error| sftp_error(path, error))?;
            file.write_all(&bytes).await?;
            file.close().await
        })
        .await
    }

    async fn metadata(&self, path: &str, follow_links: bool) -> io::Result<Metadata> {
        self.on_sftp(async |sftp| {
            let found = if follow_links { sftp.metadata(path).await } else { sftp.symlink_metadata(path).await };
            found.map(|found| metadata_of(&found)).map_err(|error| sftp_error(path, error))
        })
        .await
    }

    async fn read_link(&self, path: &str) -> io::Result<String> {
        self.on_sftp(async |sftp| sftp.read_link(path).await.map_err(|error| sftp_error(path, error))).await
    }

    async fn read_dir(&self, path: &str) -> io::Result<Vec<(String, FileKind)>> {
        let listing = self.on_sftp(async |sftp| sftp.read_dir(path).await.map_err(|error| sftp_error(path, error))).await?;
        Ok(listing.filter(|entry| entry.file_name() != "." && entry.file_name() != "..").map(|entry| (entry.file_name(), metadata_of(&entry.metadata()).kind)).collect())
    }

    async fn create_dir(&self, path: &str) -> io::Result<()> {
        self.on_sftp(async |sftp| sftp.create_dir(path).await.map_err(|error| sftp_error(path, error))).await
    }

    async fn remove_file(&self, path: &str) -> io::Result<()> {
        self.on_sftp(async |sftp| sftp.remove_file(path).await.map_err(|error| sftp_error(path, error))).await
    }

    async fn remove_dir(&self, path: &str) -> io::Result<()> {
        self.on_sftp(async |sftp| sftp.remove_dir(path).await.map_err(|error| sftp_error(path, error))).await
    }

    async fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        self.on_sftp(async |sftp| sftp.rename(from, to).await.map_err(|error| sftp_error(from, error))).await
    }

    /// Through `ln`, since OpenSSH's SFTP server takes the two paths of a link the other way round from the protocol.
    async fn symlink(&self, points_to: &str, link: &str) -> io::Result<()> {
        let mut line = b"ln -s -- ".to_vec();
        line.extend(git_engine::remote::quoted(points_to.as_bytes()));
        line.push(b' ');
        line.extend(git_engine::remote::quoted(link.as_bytes()));
        let child = self.exec(line).await?;
        match child.exit.await {
            Ok(Some(0)) => Ok(()),
            _ => Err(io::Error::other(format!("{link} couldn't be made a link"))),
        }
    }

    async fn set_mode(&self, path: &str, mode: u32) -> io::Result<()> {
        let mut attributes = FileAttributes::empty();
        attributes.permissions = Some(mode);
        self.on_sftp(async |sftp| sftp.set_metadata(path, attributes).await.map_err(|error| sftp_error(path, error))).await
    }

    async fn canonicalize(&self, path: &str) -> io::Result<String> {
        self.on_sftp(async |sftp| sftp.canonicalize(path).await.map_err(|error| sftp_error(path, error))).await
    }

    fn private_dir(&self) -> String {
        self.private.lock().map(|private| private.clone()).unwrap_or_default()
    }

    async fn helper_port(&self) -> io::Result<u16> {
        let hosts = self.hosts.upgrade().ok_or_else(|| io::Error::other("Fran is closing"))?;
        self.live().await?;
        let mut live = self.live.lock().await;
        let live = live.as_mut().ok_or_else(|| io::Error::other(format!("Fran isn't connected to {}", self.label)))?;
        if let Some(port) = live.helper_port {
            return Ok(port);
        }
        let relay = hosts.relay_port().await?;
        let forwarded = tokio::time::timeout(CHANNEL_TIMEOUT, live.connection.target().tcpip_forward("127.0.0.1", 0)).await;
        let forwarded = forwarded.map_err(|_| io::Error::new(io::ErrorKind::TimedOut, format!("{} stopped answering", self.label)))?;
        let port = forwarded.map_err(|error| {
            failed(&format!("{} doesn't let Fran forward a port back (AllowTcpForwarding in its sshd_config). Git's password questions, the editor and signing need it there", self.label), error)
        })?;
        live.connection.policy().add_remote_target(port, "127.0.0.1".to_string(), relay);
        let port = u16::try_from(port).map_err(|_| io::Error::other("the host forwarded a port that doesn't exist"))?;
        live.helper_port = Some(port);
        Ok(port)
    }
}
