#![forbid(unsafe_code)]

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::time::Duration;

use crate::{
    DEFAULT_TCP_ADDR, IpcRequest, IpcResponse, decode_response, encode_request, read_frame,
    write_frame,
};

pub fn default_endpoint() -> String {
    match std::env::var("HALFCUT_ENDPOINT") {
        Ok(val) if !val.trim().is_empty() => val,
        _ => DEFAULT_TCP_ADDR.to_string(),
    }
}

enum ClientStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

impl Read for ClientStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            ClientStream::Tcp(s) => s.read(buf),
            #[cfg(unix)]
            ClientStream::Unix(s) => s.read(buf),
        }
    }
}

impl Write for ClientStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            ClientStream::Tcp(s) => s.write(buf),
            #[cfg(unix)]
            ClientStream::Unix(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            ClientStream::Tcp(s) => s.flush(),
            #[cfg(unix)]
            ClientStream::Unix(s) => s.flush(),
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

    pub fn connect(endpoint: &str) -> io::Result<Self> {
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

    /// Connects with bounded connect and read/write socket timeouts so interactive GUI / TSF
    /// clients never stall an application message thread if the daemon is unreachable or sandboxed.
    pub fn connect_with_timeout(
        endpoint: &str,
        connect_timeout: Duration,
        io_timeout: Option<Duration>,
    ) -> io::Result<Self> {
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

    pub fn call(&mut self, req: &IpcRequest) -> Result<IpcResponse, String> {
        let payload = encode_request(req);
        write_frame(&mut self.stream, &payload)
            .map_err(|e| format!("failed to write IPC request frame: {e}"))?;
        let resp_payload = read_frame(&mut self.stream)
            .map_err(|e| format!("failed to read IPC response frame: {e}"))?;
        decode_response(&resp_payload)
    }
}
