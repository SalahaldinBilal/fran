//! `fran-git ssh` and `fran-git connect`: git's ssh, or the system ssh's connection, through Fran. The question goes as
//! a line, then the streams as frames.

use std::io;
use std::process::Command;

use git_helper::{
    Answer, Ask, CONNECT_ROLE, ENDPOINT_ENV, FRAME_ERRORS, FRAME_EXIT, FRAME_INPUT, FRAME_OUTPUT, MAX_FRAME, MAX_LINE, Request, TOKEN_ENV, WSL_ENV, frame, from_line, parse_ssh_args, read_frame, to_line,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

const SSH_FAILED: u8 = 255;

/// What to do when Fran doesn't log in itself.
enum Outcome {
    Exited(u8),
    Elsewhere { through: bool },
}

pub fn run(args: &[String]) -> io::Result<u8> {
    let mut query = parse_ssh_args(args).ok_or_else(|| io::Error::other("git passed arguments Fran doesn't know"))?;
    query.protocol = std::env::var("GIT_PROTOCOL").ok();
    match ask(Ask::Ssh(query))? {
        Outcome::Exited(code) => Ok(code),
        Outcome::Elsewhere { through } => elsewhere(args, through),
    }
}

/// `host port`, from the system ssh's `ProxyCommand`.
pub fn connect_through(args: &[String]) -> io::Result<u8> {
    let (Some(host), Some(port)) = (args.first(), args.get(1).and_then(|port| port.parse().ok())) else {
        return Err(io::Error::other("connect needs a host and a port"));
    };
    match ask(Ask::Connect { host: host.clone(), port })? {
        Outcome::Exited(code) => Ok(code),
        Outcome::Elsewhere { .. } => Ok(SSH_FAILED),
    }
}

fn ask(ask: Ask) -> io::Result<Outcome> {
    let variable = |name: &str| std::env::var(name).map_err(|_| io::Error::other("this program is started by git, from Fran"));
    let request = Request { token: variable(TOKEN_ENV)?, ask };
    let endpoint = variable(ENDPOINT_ENV)?;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let result = runtime.block_on(async move { talk(open(&endpoint).await?, request).await });
    // A stdin read still waiting would hold up a normal shutdown until git closes stdin, which it does only after this exits.
    runtime.shutdown_background();
    result
}

async fn talk<S: AsyncRead + AsyncWrite + Send + 'static>(stream: S, request: Request) -> io::Result<Outcome> {
    let (reader, mut writer) = tokio::io::split(stream);
    writer.write_all(&to_line(&request)?).await?;
    writer.flush().await?;
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    (&mut reader).take(MAX_LINE as u64).read_until(b'\n', &mut line).await?;
    match from_line::<Answer>(&line)? {
        Answer::Ssh => {}
        Answer::SshElsewhere { through } => return Ok(Outcome::Elsewhere { through }),
        Answer::Failed { message } => {
            eprintln!("fran-git: {message}");
            return Ok(Outcome::Exited(SSH_FAILED));
        }
        _ => {
            eprintln!("fran-git: Fran turned down the connection");
            return Ok(Outcome::Exited(SSH_FAILED));
        }
    }

    tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        let mut buffer = vec![0u8; MAX_FRAME.min(64 * 1024)];
        loop {
            let read = stdin.read(&mut buffer).await.unwrap_or(0);
            if writer.write_all(&frame(FRAME_INPUT, &buffer[..read])).await.is_err() || writer.flush().await.is_err() || read == 0 {
                break;
            }
        }
    });

    let mut stdout = tokio::io::stdout();
    let mut stderr = tokio::io::stderr();
    while let Some((kind, bytes)) = read_frame(&mut reader).await? {
        match kind {
            FRAME_OUTPUT => {
                stdout.write_all(&bytes).await?;
                stdout.flush().await?;
            }
            FRAME_ERRORS => {
                stderr.write_all(&bytes).await?;
                stderr.flush().await?;
            }
            FRAME_EXIT => {
                let code = bytes.get(..4).map(|code| u32::from_be_bytes([code[0], code[1], code[2], code[3]])).unwrap_or(u32::from(SSH_FAILED));
                return Ok(Outcome::Exited(u8::try_from(code).unwrap_or(SSH_FAILED)));
            }
            _ => {}
        }
    }
    eprintln!("fran-git: the connection through Fran ended early");
    Ok(Outcome::Exited(SSH_FAILED))
}

/// The system's ssh, with what git passed. With `through`, its connection is made by Fran, through the repository's
/// saved SSH host or VPN.
fn elsewhere(args: &[String], through: bool) -> io::Result<u8> {
    // Git runs inside WSL for this repository, and so does the ssh it would have run, with the keys kept there.
    let distro = std::env::var(WSL_ENV).ok();
    let mut command = match &distro {
        Some(distro) => {
            let mut command = Command::new("wsl.exe");
            command.args(["-d", distro, "--exec", "ssh"]);
            command
        }
        None => Command::new("ssh"),
    };
    if through {
        let program = std::env::current_exe()?.to_string_lossy().into_owned();
        let program = match &distro {
            Some(_) => inside_wsl(&program),
            None => program,
        };
        if program.contains('"') {
            return Err(io::Error::other("Fran's folder has a quote in its name, which ssh can't be given"));
        }
        command.arg("-o").arg(format!("ProxyCommand=\"{program}\" {CONNECT_ROLE} %h %p"));
    }
    let status = command.args(args).status()?;
    Ok(status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(SSH_FAILED))
}

/// `C:\x\fran-git.exe` as `/mnt/c/x/fran-git.exe`, for an ssh running inside WSL.
fn inside_wsl(program: &str) -> String {
    let mut chars = program.chars();
    match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) if drive.is_ascii_alphabetic() => format!("/mnt/{}{}", drive.to_ascii_lowercase(), program[2..].replace('\\', "/")),
        _ => program.replace('\\', "/"),
    }
}

#[cfg(windows)]
async fn open(endpoint: &str) -> io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use std::time::Duration;
    use tokio::net::windows::named_pipe::ClientOptions;

    const PIPE_BUSY: i32 = 231;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match ClientOptions::new().open(endpoint) {
            Err(error) if error.raw_os_error() == Some(PIPE_BUSY) && tokio::time::Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(20)).await,
            result => return result,
        }
    }
}

#[cfg(unix)]
async fn open(endpoint: &str) -> io::Result<tokio::net::UnixStream> {
    tokio::net::UnixStream::connect(endpoint).await
}
