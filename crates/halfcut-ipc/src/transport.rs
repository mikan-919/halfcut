#![forbid(unsafe_code)]

use std::io::{self, Read, Write};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;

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

    pub fn call(&mut self, req: &IpcRequest) -> Result<IpcResponse, String> {
        let payload = encode_request(req);
        write_frame(&mut self.stream, &payload)
            .map_err(|e| format!("failed to write IPC request frame: {e}"))?;
        let resp_payload = read_frame(&mut self.stream)
            .map_err(|e| format!("failed to read IPC response frame: {e}"))?;
        decode_response(&resp_payload)
    }
}
