//! What `fran-git` and Fran say to each other: one JSON line each way per connection.

use std::io;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const ENDPOINT_ENV: &str = "FRAN_GIT_ENDPOINT";
pub const TOKEN_ENV: &str = "FRAN_GIT_TOKEN";
/// On an SSH host: a file only this user can read, holding the token, since a variable shows in the process list.
pub const TOKEN_FILE_ENV: &str = "FRAN_GIT_TOKEN_FILE";
/// What the helper script on an SSH host starts each question with.
pub const RELAY_GREETING: &[u8] = b"fran-git 1\n";
/// The WSL distribution git runs in, when it does. Its paths are then turned into this computer's.
pub const WSL_ENV: &str = "FRAN_GIT_WSL";

/// A path git gave, as Windows opens it. Inside WSL, `/mnt/c/x` is `C:\x` and other absolute paths are on the
/// distribution's share. A relative path is relative to the folder git ran in, which Windows got as its current folder.
pub fn local_path(path: &str, distro: Option<&str>) -> std::path::PathBuf {
    let Some(distro) = distro.filter(|_| path.starts_with('/')) else {
        return std::path::PathBuf::from(path);
    };
    if let Some(rest) = path.strip_prefix("/mnt/") {
        let mut chars = rest.chars();
        if let Some(drive) = chars.next().filter(char::is_ascii_alphabetic)
            && matches!(chars.next(), None | Some('/'))
        {
            return std::path::PathBuf::from(format!("{}:\\{}", drive.to_ascii_uppercase(), rest.get(2..).unwrap_or("").replace('/', "\\")));
        }
    }
    std::path::PathBuf::from(format!(r"\\wsl.localhost\{distro}{}", path.replace('/', "\\")))
}

/// `fran-git credential <get|store|erase>`, how git calls a credential helper.
pub const CREDENTIAL_ROLE: &str = "credential";
/// `fran-git editor <file>`.
pub const EDITOR_ROLE: &str = "editor";
/// `fran-git ssh <ssh's arguments>`, as `GIT_SSH_COMMAND` with `GIT_SSH_VARIANT=ssh`.
pub const SSH_ROLE: &str = "ssh";
/// `fran-git connect <host> <port>`, as the system ssh's `ProxyCommand`, when Fran only carries the connection.
pub const CONNECT_ROLE: &str = "connect";
/// `fran-git -Y sign -n <namespace> -f <key> <file>`, as `gpg.ssh.program`. Anything else is an askpass prompt.
pub const SIGN_FLAG: &str = "-Y";

/// A rebase plan or commit message is the largest thing sent.
pub const MAX_LINE: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CredentialQuery {
    pub protocol: String,
    /// With the port when the URL names one.
    pub host: String,
    pub path: String,
    pub username: String,
}

/// What git asked ssh to run, and where.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshQuery {
    pub host: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    /// Like `git-upload-pack '/team/app.git'`.
    pub command: String,
    /// `GIT_PROTOCOL`, which git sends for protocol version 2.
    pub protocol: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Ask {
    Credential(CredentialQuery),
    Password { prompt: String },
    Edit { name: String, text: String },
    Ssh(SshQuery),
    /// A plain connection, for the system's ssh.
    Connect { host: String, port: u16 },
    /// The bytes git wants signed, with the public key it names.
    Sign { namespace: String, public_key: String, data: Vec<u8> },
}

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub token: String,
    pub ask: Ask,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Answer {
    Credential { username: String, password: Zeroizing<String> },
    Password { value: Zeroizing<String> },
    Edit { text: String },
    /// Frames follow, both ways.
    Ssh,
    /// Not a host Fran logs in to, so the system's ssh runs. With `through`, its connection goes through Fran.
    SshElsewhere { through: bool },
    /// Armored, ready for `<file>.sig`.
    Signature { text: String },
    Failed { message: String },
    Decline,
}

/// Frames after `Answer::Ssh`: a kind byte, a 4-byte big-endian length, then that many bytes. Empty input is the end of it.
pub const FRAME_INPUT: u8 = 0;
pub const FRAME_OUTPUT: u8 = 1;
pub const FRAME_ERRORS: u8 = 2;
/// The remote command's exit code, 4 bytes big-endian. A plain connection sends 0 when it closes.
pub const FRAME_EXIT: u8 = 3;
pub const MAX_FRAME: usize = 1024 * 1024;

pub fn frame(kind: u8, bytes: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(5 + bytes.len());
    framed.push(kind);
    framed.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    framed.extend_from_slice(bytes);
    framed
}

/// None at the end of the stream.
pub async fn read_frame<R: tokio::io::AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    use tokio::io::AsyncReadExt;

    let mut head = [0u8; 5];
    match reader.read_exact(&mut head).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if length > MAX_FRAME {
        return Err(io::Error::other("a frame longer than allowed"));
    }
    let mut bytes = vec![0u8; length];
    reader.read_exact(&mut bytes).await?;
    Ok(Some((head[0], bytes)))
}

/// What git passes to ssh with `GIT_SSH_VARIANT=ssh`: options, `[user@]host`, then the command.
pub fn parse_ssh_args(args: &[String]) -> Option<SshQuery> {
    let mut query = SshQuery::default();
    let mut rest = args.iter();
    let destination = loop {
        let arg = rest.next()?;
        match arg.as_str() {
            "-p" => query.port = Some(rest.next()?.parse().ok()?),
            "-o" => {
                rest.next()?;
            }
            "-4" | "-6" => {}
            option if option.starts_with('-') => return None,
            destination => break destination,
        }
    };
    let (user, host) = match destination.rsplit_once('@') {
        Some((user, host)) => (Some(user.to_string()), host),
        None => (None, destination),
    };
    query.user = user;
    query.host = host.trim_start_matches('[').trim_end_matches(']').to_string();
    query.command = rest.map(String::as_str).collect::<Vec<_>>().join(" ");
    (!query.host.is_empty() && !query.command.is_empty()).then_some(query)
}

/// The data file and namespace from `-Y sign -n <namespace> -f <key> [-U] <file>`.
pub fn parse_sign_args(args: &[String]) -> Option<(String, String, String)> {
    let mut rest = args.iter();
    if rest.next().map(String::as_str) != Some(SIGN_FLAG) || rest.next().map(String::as_str) != Some("sign") {
        return None;
    }
    let (mut namespace, mut key, mut file) = (None, None, None);
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "-n" => namespace = Some(rest.next()?.clone()),
            "-f" => key = Some(rest.next()?.clone()),
            "-U" => {}
            option if option.starts_with('-') => return None,
            path => file = Some(path.to_string()),
        }
    }
    Some((namespace?, key?, file?))
}

pub fn to_line<T: Serialize>(value: &T) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut line = Zeroizing::new(serde_json::to_vec(value)?);
    line.push(b'\n');
    Ok(line)
}

pub fn from_line<'a, T: Deserialize<'a>>(line: &'a [u8]) -> io::Result<T> {
    Ok(serde_json::from_slice(line)?)
}

/// What git writes to a credential helper: `key=value` lines up to an empty one.
pub fn parse_credential(input: &str) -> CredentialQuery {
    let mut query = CredentialQuery::default();
    for line in input.lines().take_while(|line| !line.is_empty()) {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let field = match key {
            "protocol" => &mut query.protocol,
            "host" => &mut query.host,
            "path" => &mut query.path,
            "username" => &mut query.username,
            _ => continue,
        };
        *field = value.to_string();
    }
    query
}

/// Git reads one `key=value` per line, so a value with a line break would become another field.
pub fn credential_reply(username: &str, password: &str) -> Option<Zeroizing<String>> {
    let unsafe_text = |text: &str| text.contains(['\n', '\r', '\0']);
    if unsafe_text(username) || unsafe_text(password) {
        return None;
    }
    Some(Zeroizing::new(format!("username={username}\npassword={password}\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_request_from_git_is_read_up_to_its_end() {
        let query = parse_credential("capability[]=authtype\nprotocol=https\nhost=git.example.com:8443\npath=team/app.git\nwwwauth[]=Basic realm=\"x\"\n\nhost=evil.example.com\n");
        assert_eq!(query, CredentialQuery { protocol: "https".into(), host: "git.example.com:8443".into(), path: "team/app.git".into(), username: String::new() });
    }

    #[test]
    fn ssh_arguments_as_git_passes_them() {
        let args = |text: &[&str]| text.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let query = parse_ssh_args(&args(&["-o", "SendEnv=GIT_PROTOCOL", "-p", "2222", "me@git.example.com", "git-upload-pack '/team/app.git'"])).unwrap();
        assert_eq!(query, SshQuery { host: "git.example.com".into(), port: Some(2222), user: Some("me".into()), command: "git-upload-pack '/team/app.git'".into(), protocol: None });
        let plain = parse_ssh_args(&args(&["[::1]", "git-receive-pack 'app.git'"])).unwrap();
        assert_eq!((plain.host.as_str(), plain.user, plain.port), ("::1", None, None));
        assert_eq!(parse_ssh_args(&args(&["-G", "host"])), None);
        assert_eq!(parse_ssh_args(&args(&["host"])), None);
    }

    #[test]
    fn signing_arguments_as_git_passes_them() {
        let args = |text: &[&str]| text.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let parsed = parse_sign_args(&args(&["-Y", "sign", "-n", "git", "-f", "/tmp/.git_signing_key_tmpX", "-U", "/tmp/.git_signing_buffer_tmpY"]));
        assert_eq!(parsed, Some(("git".into(), "/tmp/.git_signing_key_tmpX".into(), "/tmp/.git_signing_buffer_tmpY".into())));
        assert_eq!(parse_sign_args(&args(&["-Y", "verify", "-n", "git"])), None);
    }

    #[test]
    fn a_password_with_a_line_break_cant_add_fields_to_the_reply() {
        assert_eq!(credential_reply("me", "x\nhost=evil.example.com").as_deref(), None);
        assert_eq!(credential_reply("me", "p=ss w").as_deref().map(String::as_str), Some("username=me\npassword=p=ss w\n"));
    }
}
