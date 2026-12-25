#![forbid(unsafe_code)]

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::time::Duration;

#[cfg(windows)]
use crate::win_pipe::WinNamedPipeStream;
#[cfg(not(any(windows, unix)))]
use crate::DEFAULT_TCP_ADDR;
use crate::{
    IpcRequest, IpcResponse, auth, decode_response, encode_request, read_frame, write_frame,
};

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn current_user_hash() -> String {
    #[cfg(windows)]
    let user = std::env::var("USERNAME");
    #[cfg(not(windows))]
    let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME"));

    let lower = user
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".to_string());
    format!("{:016x}", fnv1a64(lower.as_bytes()))
}

#[cfg(unix)]
fn unix_runtime_dir() -> String {
    std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/tmp".to_string())
}

pub fn default_endpoint() -> String {
    if let Ok(val) = std::env::var("HALFCUT_ENDPOINT") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    #[cfg(windows)]
    {
        format!(r"pipe://\\.\pipe\halfcutd-{}", current_user_hash())
    }

    #[cfg(unix)]
    {
        format!("unix://{}/halfcutd-{}.sock", unix_runtime_dir(), current_user_hash())
    }

    #[cfg(not(any(windows, unix)))]
    {
        DEFAULT_TCP_ADDR.to_string()
    }
}

pub fn default_ui_host_endpoint() -> String {
    #[cfg(windows)]
    {
        format!(r"pipe://\\.\pipe\halfcut-ui-{}", current_user_hash())
    }

    #[cfg(unix)]
    {
        format!("unix://{}/halfcut-ui-{}.sock", unix_runtime_dir(), current_user_hash())
    }

    #[cfg(not(any(windows, unix)))]
    {
        DEFAULT_TCP_ADDR.to_string()
    }
}

enum ClientStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
    #[cfg(windows)]
    Pipe(WinNamedPipeStream),
}

impl Read for ClientStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            ClientStream::Tcp(s) => s.read(buf),
            #[cfg(unix)]
            ClientStream::Unix(s) => s.read(buf),
            #[cfg(windows)]
            ClientStream::Pipe(s) => s.read(buf),
        }
    }
}

impl Write for ClientStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            ClientStream::Tcp(s) => s.write(buf),
            #[cfg(unix)]
            ClientStream::Unix(s) => s.write(buf),
            #[cfg(windows)]
            ClientStream::Pipe(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            ClientStream::Tcp(s) => s.flush(),
            #[cfg(unix)]
            ClientStream::Unix(s) => s.flush(),
            #[cfg(windows)]
            ClientStream::Pipe(s) => s.flush(),
        }
    }
}

pub struct IpcClient {
    stream: ClientStream,
}

impl IpcClient {
    pub fn default_endpoint() -> String {
        default_endpoint()
    }

    /// Connects without sending an `Authenticate` handshake (for testing or unauthenticated links).
    pub fn connect_raw(endpoint: &str) -> io::Result<Self> {
        if endpoint.starts_with("pipe://") || endpoint.starts_with(r"\\.\pipe\") {
            #[cfg(windows)]
            {
                let pipe = WinNamedPipeStream::connect(endpoint)?;
                return Ok(Self {
                    stream: ClientStream::Pipe(pipe),
                });
            }
            #[cfg(not(windows))]
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("Windows named pipe endpoint is not supported on this platform: {endpoint}"),
                ));
            }
        }

        if let Some(addr) = endpoint.strip_prefix("tcp://") {
            let tcp = TcpStream::connect(addr)?;
            tcp.set_nodelay(true)?;
            return Ok(Self {
                stream: ClientStream::Tcp(tcp),
            });
        }

        #[cfg(unix)]
        {
            if let Some(path) = endpoint.strip_prefix("unix://") {
                let unix = UnixStream::connect(path)?;
                return Ok(Self {
                    stream: ClientStream::Unix(unix),
                });
            }
            if endpoint.starts_with('/') {
                let unix = UnixStream::connect(endpoint)?;
                return Ok(Self {
                    stream: ClientStream::Unix(unix),
                });
            }
        }

        let tcp = TcpStream::connect(endpoint)?;
        tcp.set_nodelay(true)?;
        Ok(Self {
            stream: ClientStream::Tcp(tcp),
        })
    }

    /// Connects with bounded connect and read/write timeouts without sending an `Authenticate`
    /// handshake.
    pub fn connect_raw_with_timeout(
        endpoint: &str,
        connect_timeout: Duration,
        io_timeout: Option<Duration>,
    ) -> io::Result<Self> {
        if endpoint.starts_with("pipe://") || endpoint.starts_with(r"\\.\pipe\") {
            #[cfg(windows)]
            {
                let pipe =
                    WinNamedPipeStream::connect_with_timeout(endpoint, connect_timeout, io_timeout)?;
                return Ok(Self {
                    stream: ClientStream::Pipe(pipe),
                });
            }
            #[cfg(not(windows))]
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("Windows named pipe endpoint is not supported on this platform: {endpoint}"),
                ));
            }
        }

        #[cfg(unix)]
        {
            let unix_target = endpoint
                .strip_prefix("unix://")
                .or_else(|| endpoint.starts_with('/').then_some(endpoint));
            if let Some(path) = unix_target {
                let unix = UnixStream::connect(path)?;
                unix.set_read_timeout(io_timeout)?;
                unix.set_write_timeout(io_timeout)?;
                return Ok(Self {
                    stream: ClientStream::Unix(unix),
                });
            }
        }

        let addr_str = endpoint.strip_prefix("tcp://").unwrap_or(endpoint);
        let mut last_err: Option<io::Error> = None;
        for sock_addr in addr_str.to_socket_addrs()? {
            match TcpStream::connect_timeout(&sock_addr, connect_timeout) {
                Ok(tcp) => {
                    tcp.set_nodelay(true)?;
                    tcp.set_read_timeout(io_timeout)?;
                    tcp.set_write_timeout(io_timeout)?;
                    return Ok(Self {
                        stream: ClientStream::Tcp(tcp),
                    });
                }
                Err(e) => last_err = Some(e),
            }
        }

        Err(last_err.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                format!("no socket addresses resolved for {addr_str}"),
            )
        }))
    }

    /// Connects and automatically authenticates if a user token file exists.
    pub fn connect(endpoint: &str) -> io::Result<Self> {
        let mut client = Self::connect_raw(endpoint)?;
        client.maybe_authenticate()?;
        Ok(client)
    }

    /// Connects with bounded connect and read/write socket timeouts so interactive GUI / TSF
    /// clients never stall an application message thread if the daemon is unreachable or sandboxed.
    /// Automatically authenticates if a user token file exists.
    pub fn connect_with_timeout(
        endpoint: &str,
        connect_timeout: Duration,
        io_timeout: Option<Duration>,
    ) -> io::Result<Self> {
        let mut client = Self::connect_raw_with_timeout(endpoint, connect_timeout, io_timeout)?;
        client.maybe_authenticate()?;
        Ok(client)
    }

    /// Connects and authenticates immediately with the supplied 32-byte token.
    pub fn connect_authenticated(endpoint: &str, token: [u8; 32]) -> io::Result<Self> {
        let mut client = Self::connect_raw(endpoint)?;
        client.authenticate(token)?;
        Ok(client)
    }

    /// Connects with bounded timeouts and authenticates immediately with the supplied 32-byte token.
    pub fn connect_with_timeout_authenticated(
        endpoint: &str,
        connect_timeout: Duration,
        io_timeout: Option<Duration>,
        token: [u8; 32],
    ) -> io::Result<Self> {
        let mut client = Self::connect_raw_with_timeout(endpoint, connect_timeout, io_timeout)?;
        client.authenticate(token)?;
        Ok(client)
    }

    fn maybe_authenticate(&mut self) -> io::Result<()> {
        match auth::load_auth_token() {
            Ok(token) => self.authenticate(token),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn authenticate(&mut self, token: [u8; 32]) -> io::Result<()> {
        match self.call(&IpcRequest::Authenticate { token }) {
            Ok(IpcResponse::Ack) => Ok(()),
            Ok(IpcResponse::Error(msg)) => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("IPC authentication failed: {msg}"),
            )),
            Ok(other) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected IPC authentication response: {other:?}"),
            )),
            Err(e) => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("IPC authentication error: {e}"),
            )),
        }
    }

    pub fn call(&mut self, req: &IpcRequest) -> Result<IpcResponse, String> {
        let payload = encode_request(req);
        write_frame(&mut self.stream, &payload)
            .map_err(|e| format!("failed to write IPC request frame: {e}"))?;
        let resp_payload = read_frame(&mut self.stream)
            .map_err(|e| format!("failed to read IPC response frame: {e}"))?;
        decode_response(&resp_payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a64_is_stable() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"halfcut"), fnv1a64(b"halfcut"));
        assert_ne!(fnv1a64(b"alice"), fnv1a64(b"bob"));
    }

    #[test]
    fn default_endpoints_are_user_scoped() {
        let ep = default_endpoint();
        let ui = default_ui_host_endpoint();
        assert!(!ep.is_empty());
        assert!(!ui.is_empty());
        assert_ne!(ep, ui);
        #[cfg(unix)]
        {
            if std::env::var("HALFCUT_ENDPOINT")
                .map(|v| v.trim().is_empty())
                .unwrap_or(true)
            {
                assert!(ep.starts_with("unix://"));
                assert!(ep.ends_with(".sock"));
            }
            assert!(ui.starts_with("unix://"));
            assert!(ui.contains("halfcut-ui-"));
            assert!(ui.ends_with(".sock"));
        }
        #[cfg(windows)]
        {
            if std::env::var("HALFCUT_ENDPOINT")
                .map(|v| v.trim().is_empty())
                .unwrap_or(true)
            {
                assert!(ep.starts_with(r"pipe://\\.\pipe\halfcutd-"));
            }
            assert!(ui.starts_with(r"pipe://\\.\pipe\halfcut-ui-"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_authenticated_and_raw_roundtrip() {
        use std::os::unix::net::UnixListener;
        use std::thread;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let sock_path = std::path::PathBuf::from(format!(
            "/tmp/hc-{}-{}.sock",
            std::process::id(),
            nanos % 1_000_000_000
        ));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
        let expected_token = [0x42u8; 32];

        let server = thread::spawn(move || {
            // 1. Authenticated connection
            let (mut stream, _) = listener.accept().expect("accept auth");
            let req1 = crate::decode_request(&read_frame(&mut stream).unwrap()).unwrap();
            assert_eq!(req1, IpcRequest::Authenticate { token: expected_token });
            write_frame(&mut stream, &crate::encode_response(&IpcResponse::Ack)).unwrap();

            let req2 = crate::decode_request(&read_frame(&mut stream).unwrap()).unwrap();
            assert_eq!(req2, IpcRequest::Ping);
            write_frame(&mut stream, &crate::encode_response(&IpcResponse::Pong)).unwrap();

            // 2. Rejected authentication
            let (mut stream, _) = listener.accept().expect("accept reject");
            let req3 = crate::decode_request(&read_frame(&mut stream).unwrap()).unwrap();
            assert!(matches!(req3, IpcRequest::Authenticate { .. }));
            write_frame(
                &mut stream,
                &crate::encode_response(&IpcResponse::Error("unauthorized".to_string())),
            )
            .unwrap();

            // 3. Raw unauthenticated connection
            let (mut stream, _) = listener.accept().expect("accept raw");
            let req4 = crate::decode_request(&read_frame(&mut stream).unwrap()).unwrap();
            assert_eq!(req4, IpcRequest::Ping);
            write_frame(&mut stream, &crate::encode_response(&IpcResponse::Pong)).unwrap();
        });

        let endpoint = format!("unix://{}", sock_path.display());
        let mut client = IpcClient::connect_with_timeout_authenticated(
            &endpoint,
            Duration::from_secs(2),
            Some(Duration::from_secs(2)),
            expected_token,
        )
        .expect("connect authenticated");
        assert_eq!(client.call(&IpcRequest::Ping).unwrap(), IpcResponse::Pong);
        drop(client);

        let err = IpcClient::connect_authenticated(&endpoint, [0x99u8; 32])
            .err()
            .expect("wrong token must fail");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        let mut raw = IpcClient::connect_raw_with_timeout(
            &endpoint,
            Duration::from_secs(2),
            Some(Duration::from_secs(2)),
        )
        .expect("connect raw");
        assert_eq!(raw.call(&IpcRequest::Ping).unwrap(), IpcResponse::Pong);

        server.join().unwrap();
        let _ = std::fs::remove_file(&sock_path);
    }

    #[cfg(not(windows))]
    #[test]
    fn rejects_pipe_endpoint_on_non_windows() {
        let err = IpcClient::connect_raw(r"pipe://\\.\pipe\halfcutd-test").err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    }
}
