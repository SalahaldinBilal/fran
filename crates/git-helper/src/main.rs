//! Started by git. Passes its question to the Fran that ran git and prints the answer.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use git_helper::{
    Answer, Ask, CONNECT_ROLE, CREDENTIAL_ROLE, EDITOR_ROLE, ENDPOINT_ENV, MAX_LINE, Request, SIGN_FLAG, SSH_ROLE, TOKEN_ENV, WSL_ENV, credential_reply, from_line, local_path, parse_credential, parse_sign_args,
    to_line,
};
use zeroize::Zeroizing;

mod ssh;

/// What ssh exits with when it couldn't connect.
const SSH_FAILED: u8 = 255;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect();
    let result = match args.first().map(String::as_str) {
        Some(CREDENTIAL_ROLE) => credential(args.get(1).map(String::as_str)),
        Some(EDITOR_ROLE) => match args.get(1) {
            Some(file) => edit(&given_path(file)),
            None => Err(io::Error::other("no file to edit")),
        },
        Some(role @ (SSH_ROLE | CONNECT_ROLE)) => {
            let ran = if role == SSH_ROLE { ssh::run(&args[1..]) } else { ssh::connect_through(&args[1..]) };
            return match ran {
                Ok(code) => ExitCode::from(code),
                Err(error) => {
                    eprintln!("fran-git: {error}");
                    ExitCode::from(SSH_FAILED)
                }
            };
        }
        Some(SIGN_FLAG) => sign(&args),
        Some(prompt) => password(prompt),
        None => Err(io::Error::other("this program is started by git")),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("fran-git: {error}");
            ExitCode::FAILURE
        }
    }
}

fn credential(operation: Option<&str>) -> io::Result<bool> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    // Fran keeps its own tokens, so git's store and erase change nothing.
    if operation != Some("get") {
        return Ok(true);
    }
    if let Answer::Credential { username, password } = ask(Ask::Credential(parse_credential(&input)))?
        && let Some(reply) = credential_reply(&username, &password)
    {
        print(reply.as_bytes())?;
    }
    Ok(true)
}

fn password(prompt: &str) -> io::Result<bool> {
    let Answer::Password { value } = ask(Ask::Password { prompt: prompt.to_string() })? else {
        return Ok(false);
    };
    print(value.as_bytes())?;
    print(b"\n")?;
    Ok(true)
}

fn edit(file: &Path) -> io::Result<bool> {
    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let text = String::from_utf8_lossy(&std::fs::read(file)?).into_owned();
    let Answer::Edit { text } = ask(Ask::Edit { name, text })? else {
        return Ok(false);
    };
    std::fs::write(file, text)?;
    Ok(true)
}

fn sign(args: &[String]) -> io::Result<bool> {
    let (namespace, key, file) = parse_sign_args(args).ok_or_else(|| io::Error::other("Fran only signs, it doesn't check signatures"))?;
    let public_key = std::fs::read_to_string(given_path(&key))?.trim().to_string();
    let data = std::fs::read(given_path(&file))?;
    match ask(Ask::Sign { namespace, public_key, data })? {
        Answer::Signature { text } => {
            std::fs::write(given_path(&format!("{file}.sig")), text)?;
            Ok(true)
        }
        Answer::Failed { message } => Err(io::Error::other(message)),
        _ => Err(io::Error::other("Fran didn't sign")),
    }
}

/// A path git gave, which inside WSL is the distribution's own.
fn given_path(path: &str) -> std::path::PathBuf {
    local_path(path, std::env::var(WSL_ENV).ok().as_deref())
}

fn print(bytes: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes)?;
    stdout.flush()
}

fn ask(ask: Ask) -> io::Result<Answer> {
    let variable = |name: &str| std::env::var(name).map_err(|_| io::Error::other("this program is started by git, from Fran"));
    let request = Request { token: variable(TOKEN_ENV)?, ask };
    let mut stream = connect(&variable(ENDPOINT_ENV)?)?;
    stream.write_all(&to_line(&request)?)?;
    stream.flush()?;

    let mut line = Zeroizing::new(Vec::new());
    BufReader::new(stream.take(MAX_LINE as u64)).read_until(b'\n', &mut line)?;
    from_line(&line)
}

#[cfg(windows)]
fn connect(endpoint: &str) -> io::Result<std::fs::File> {
    use std::time::{Duration, Instant};

    const PIPE_BUSY: i32 = 231;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(endpoint) {
            Err(error) if error.raw_os_error() == Some(PIPE_BUSY) && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            result => return result,
        }
    }
}

#[cfg(unix)]
fn connect(endpoint: &str) -> io::Result<std::os::unix::net::UnixStream> {
    std::os::unix::net::UnixStream::connect(endpoint)
}
