use std::{
    future::Future,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
};

use tauri::async_runtime::JoinHandle;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpListener,
    task::JoinSet,
};

/// A local port that relays every accepted connection to a remote stream,
/// for transports a driver can't reach directly (SSH channels, Windows named pipes).
pub struct LocalForward {
    pub port: u16,
    task: JoinHandle<()>,
}

impl Drop for LocalForward {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl LocalForward {
    pub async fn start<Open, Opening, Remote>(port: u16, open_remote: Open) -> io::Result<Self>
    where
        Open: Fn(SocketAddr) -> Opening + Send + Sync + 'static,
        Opening: Future<Output = io::Result<Remote>> + Send + 'static,
        Remote: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self::start_on(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), open_remote).await
    }

    pub async fn start_on<Open, Opening, Remote>(listen: SocketAddr, open_remote: Open) -> io::Result<Self>
    where
        Open: Fn(SocketAddr) -> Opening + Send + Sync + 'static,
        Opening: Future<Output = io::Result<Remote>> + Send + 'static,
        Remote: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let listener = TcpListener::bind(listen).await.map_err(|error| {
            io::Error::new(error.kind(), format!("Couldn't listen on {listen}: {error}"))
        })?;
        let port = listener.local_addr()?.port();
        let open_remote = Arc::new(open_remote);

        let task = tauri::async_runtime::spawn(async move {
            // Dropped with this task, which ends the relays still open and frees what `open_remote` holds.
            let mut relays = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, peer)) = accepted else { break };
                        let open_remote = open_remote.clone();
                        relays.spawn(async move {
                            if let Ok(mut remote) = open_remote(peer).await {
                                let _ = tokio::io::copy_bidirectional(&mut socket, &mut remote).await;
                            }
                        });
                    }
                    Some(_) = relays.join_next() => {}
                }
            }
        });

        Ok(Self { port, task })
    }
}

#[cfg(windows)]
pub async fn open_named_pipe(
    path: &str,
) -> io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use std::time::Duration;
    use tokio::net::windows::named_pipe::ClientOptions;

    const ERROR_PIPE_BUSY: i32 = 231;
    const MAX_BUSY_RETRIES: u32 = 40;

    let mut retries = 0;
    loop {
        match ClientOptions::new().open(path) {
            Ok(client) => return Ok(client),
            Err(error)
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY) && retries < MAX_BUSY_RETRIES =>
            {
                retries += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Mutex, time::Duration};

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };

    use super::*;

    #[tokio::test]
    async fn closing_a_forward_ends_its_open_relays() {
        let user = Arc::new(());
        let (near, mut far) = tokio::io::duplex(64);
        let near = Mutex::new(Some(near));
        let held = user.clone();
        let forward = LocalForward::start(0, move |_| {
            let _ = &held;
            let remote = near.lock().unwrap().take();
            async move { remote.ok_or_else(|| io::Error::other("used")) }
        })
        .await
        .unwrap();

        let mut client = TcpStream::connect(("127.0.0.1", forward.port)).await.unwrap();
        client.write_all(b"ping").await.unwrap();
        let mut buffer = [0u8; 4];
        far.read_exact(&mut buffer).await.unwrap();

        drop(forward);
        let ended = tokio::time::timeout(Duration::from_secs(5), far.read(&mut buffer)).await;
        assert_eq!(ended.expect("the relay kept running").unwrap(), 0);
        tokio::time::timeout(Duration::from_secs(5), async {
            while Arc::strong_count(&user) > 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the relay kept its VPN user");
    }
}
