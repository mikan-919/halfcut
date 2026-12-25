#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::ptr;
use std::time::{Duration, Instant};

type BOOL = i32;
type DWORD = u32;
type HANDLE = *mut c_void;
type PVOID = *mut c_void;

const INVALID_HANDLE_VALUE: HANDLE = (-1isize) as HANDLE;

const GENERIC_READ: DWORD = 0x8000_0000;
const GENERIC_WRITE: DWORD = 0x4000_0000;
const OPEN_EXISTING: DWORD = 3;

const PIPE_ACCESS_DUPLEX: DWORD = 0x0000_0003;
const FILE_FLAG_FIRST_PIPE_INSTANCE: DWORD = 0x0008_0000;
const FILE_FLAG_OVERLAPPED: DWORD = 0x4000_0000;

const PIPE_TYPE_BYTE: DWORD = 0x0000_0000;
const PIPE_READMODE_BYTE: DWORD = 0x0000_0000;
const PIPE_WAIT: DWORD = 0x0000_0000;
const PIPE_REJECT_REMOTE_CLIENTS: DWORD = 0x0000_0008;
const PIPE_UNLIMITED_INSTANCES: DWORD = 255;
const PIPE_BUFFER_SIZE: DWORD = 65_536;

const SDDL_REVISION_1: DWORD = 1;

const ERROR_BROKEN_PIPE: DWORD = 109;
const ERROR_SEM_TIMEOUT: DWORD = 121;
const ERROR_PIPE_BUSY: DWORD = 231;
const ERROR_NO_DATA: DWORD = 232;
const ERROR_PIPE_NOT_CONNECTED: DWORD = 233;
const ERROR_PIPE_CONNECTED: DWORD = 535;
const ERROR_IO_PENDING: DWORD = 997;

const WAIT_OBJECT_0: DWORD = 0;
const WAIT_TIMEOUT: DWORD = 0x0000_0102;
const INFINITE: DWORD = 0xFFFF_FFFF;

/// Allows the owning user, AppContainer (UWP / Windows Search), and Restricted AppContainer
/// to connect while denying all other users. Sets Low mandatory label so Low-IL / AppContainer
/// clients can open the pipe.
const PIPE_SDDL: &str = "D:(A;;GA;;;OW)(A;;GRGW;;;AC)(A;;GRGW;;;S-1-15-2-2)S:(ML;;NW;;;LW)";

#[allow(non_camel_case_types)]
#[repr(C)]
struct SECURITY_ATTRIBUTES {
    n_length: DWORD,
    lp_security_descriptor: PVOID,
    b_inherit_handle: BOOL,
}

#[allow(non_camel_case_types)]
#[repr(C)]
struct OVERLAPPED {
    internal: usize,
    internal_high: usize,
    offset: DWORD,
    offset_high: DWORD,
    h_event: HANDLE,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        lp_file_name: *const u16,
        dw_desired_access: DWORD,
        dw_share_mode: DWORD,
        lp_security_attributes: *const SECURITY_ATTRIBUTES,
        dw_creation_disposition: DWORD,
        dw_flags_and_attributes: DWORD,
        h_template_file: HANDLE,
    ) -> HANDLE;
    fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: DWORD) -> BOOL;
    fn CreateNamedPipeW(
        lp_name: *const u16,
        dw_open_mode: DWORD,
        dw_pipe_mode: DWORD,
        n_max_instances: DWORD,
        n_out_buffer_size: DWORD,
        n_in_buffer_size: DWORD,
        n_default_time_out: DWORD,
        lp_security_attributes: *const SECURITY_ATTRIBUTES,
    ) -> HANDLE;
    fn ConnectNamedPipe(h_named_pipe: HANDLE, lp_overlapped: *mut OVERLAPPED) -> BOOL;
    fn ReadFile(
        h_file: HANDLE,
        lp_buffer: *mut u8,
        n_number_of_bytes_to_read: DWORD,
        lp_number_of_bytes_read: *mut DWORD,
        lp_overlapped: *mut OVERLAPPED,
    ) -> BOOL;
    fn WriteFile(
        h_file: HANDLE,
        lp_buffer: *const u8,
        n_number_of_bytes_to_write: DWORD,
        lp_number_of_bytes_written: *mut DWORD,
        lp_overlapped: *mut OVERLAPPED,
    ) -> BOOL;
    fn CreateEventW(
        lp_event_attributes: *const SECURITY_ATTRIBUTES,
        b_manual_reset: BOOL,
        b_initial_state: BOOL,
        lp_name: *const u16,
    ) -> HANDLE;
    fn WaitForSingleObject(h_handle: HANDLE, dw_milliseconds: DWORD) -> DWORD;
    fn GetOverlappedResult(
        h_file: HANDLE,
        lp_overlapped: *const OVERLAPPED,
        lp_number_of_bytes_transferred: *mut DWORD,
        b_wait: BOOL,
    ) -> BOOL;
    fn CancelIoEx(h_file: HANDLE, lp_overlapped: *const OVERLAPPED) -> BOOL;
    fn GetLastError() -> DWORD;
    fn CloseHandle(h_object: HANDLE) -> BOOL;
    fn LocalFree(h_mem: PVOID) -> PVOID;
    fn GetNamedPipeClientProcessId(pipe: HANDLE, client_process_id: *mut DWORD) -> BOOL;
    fn OpenProcess(dw_desired_access: DWORD, b_inherit_handle: BOOL, dw_process_id: DWORD)
    -> HANDLE;
    fn GetCurrentThread() -> HANDLE;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string_security_descriptor: *const u16,
        string_sd_revision: DWORD,
        security_descriptor: *mut PVOID,
        security_descriptor_size: *mut DWORD,
    ) -> BOOL;
    fn OpenProcessToken(
        process_handle: HANDLE,
        desired_access: DWORD,
        token_handle: *mut HANDLE,
    ) -> BOOL;
    fn OpenThreadToken(
        thread_handle: HANDLE,
        desired_access: DWORD,
        open_as_self: BOOL,
        token_handle: *mut HANDLE,
    ) -> BOOL;
    fn GetTokenInformation(
        token_handle: HANDLE,
        token_information_class: DWORD,
        token_information: PVOID,
        token_information_length: DWORD,
        return_length: *mut DWORD,
    ) -> BOOL;
    fn ImpersonateNamedPipeClient(h_named_pipe: HANDLE) -> BOOL;
    fn RevertToSelf() -> BOOL;
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn normalize_pipe_name(endpoint: &str) -> Option<String> {
    if let Some(rest) = endpoint.strip_prefix("pipe://") {
        if rest.starts_with(r"\\.\pipe\") {
            Some(rest.to_string())
        } else {
            Some(format!(r"\\.\pipe\{}", rest.trim_start_matches('\\')))
        }
    } else if endpoint.starts_with(r"\\.\pipe\") {
        Some(endpoint.to_string())
    } else {
        None
    }
}

fn duration_to_wait_ms(timeout: Option<Duration>) -> DWORD {
    match timeout {
        None => INFINITE,
        Some(d) => d.as_millis().min((INFINITE - 1) as u128) as DWORD,
    }
}

struct EventHandle(HANDLE);

impl EventHandle {
    fn new_manual_reset() -> io::Result<Self> {
        let h = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(h))
    }
}

impl Drop for EventHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct SecurityDescriptor(PVOID);

// Win32 security descriptors allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW
// are immutable self-relative buffers safe to share across threads.
unsafe impl Send for SecurityDescriptor {}

impl SecurityDescriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide = to_wide_null(sddl);
        let mut sd: PVOID = ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        };
        if ok == 0 || sd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(sd))
    }

    fn as_ptr(&self) -> PVOID {
        self.0
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

pub struct WinNamedPipeStream {
    handle: HANDLE,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
}

// Named pipe handles are safe to move between threads in Win32.
unsafe impl Send for WinNamedPipeStream {}

impl WinNamedPipeStream {
    fn from_raw(handle: HANDLE) -> Self {
        Self {
            handle,
            read_timeout: None,
            write_timeout: None,
        }
    }

    pub fn connect(endpoint: &str) -> io::Result<Self> {
        Self::connect_with_timeout(endpoint, Duration::from_secs(5), None)
    }

    pub fn connect_with_timeout(
        endpoint: &str,
        connect_timeout: Duration,
        io_timeout: Option<Duration>,
    ) -> io::Result<Self> {
        let pipe_name = normalize_pipe_name(endpoint).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid Windows named pipe endpoint: {endpoint}"),
            )
        })?;
        let wide = to_wide_null(&pipe_name);
        let deadline = Instant::now() + connect_timeout;

        loop {
            let handle = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                return Ok(Self {
                    handle,
                    read_timeout: io_timeout,
                    write_timeout: io_timeout,
                });
            }

            let err = unsafe { GetLastError() };
            if err != ERROR_PIPE_BUSY {
                return Err(io::Error::from_raw_os_error(err as i32));
            }

            let now = Instant::now();
            if now >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("timed out waiting for named pipe {pipe_name}"),
                ));
            }
            let remaining = deadline.saturating_duration_since(now);
            let wait_ms = remaining
                .as_millis()
                .clamp(1, (INFINITE - 1) as u128) as DWORD;
            let waited = unsafe { WaitNamedPipeW(wide.as_ptr(), wait_ms) };
            if waited == 0 {
                let wait_err = unsafe { GetLastError() };
                if wait_err == ERROR_SEM_TIMEOUT {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("timed out waiting for named pipe {pipe_name}"),
                    ));
                }
                if wait_err != ERROR_PIPE_BUSY {
                    return Err(io::Error::from_raw_os_error(wait_err as i32));
                }
            }
        }
    }

    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.read_timeout = timeout;
        Ok(())
    }

    pub fn set_write_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.write_timeout = timeout;
        Ok(())
    }

    /// Returns `true` when the connected client process is running inside a Windows AppContainer
    /// (e.g., UWP, Windows Search, Start Menu) where `%LOCALAPPDATA%\halfcut\ipc.token` is
    /// inaccessible due to AppContainer filesystem isolation.
    pub fn is_client_app_container(&self) -> bool {
        const PROCESS_QUERY_LIMITED_INFORMATION: DWORD = 0x1000;
        const TOKEN_QUERY: DWORD = 0x0008;
        const TOKEN_IS_APP_CONTAINER: DWORD = 29;

        unsafe fn query_token_is_app_container(token: HANDLE) -> bool {
            let mut is_ac: DWORD = 0;
            let mut ret_len: DWORD = 0;
            let ok = unsafe {
                GetTokenInformation(
                    token,
                    TOKEN_IS_APP_CONTAINER,
                    (&mut is_ac as *mut DWORD).cast(),
                    std::mem::size_of::<DWORD>() as DWORD,
                    &mut ret_len,
                )
            };
            ok != 0 && is_ac != 0
        }

        let mut pid: DWORD = 0;
        if unsafe { GetNamedPipeClientProcessId(self.handle, &mut pid) } != 0 && pid != 0 {
            let proc_h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if !proc_h.is_null() {
                let mut token: HANDLE = ptr::null_mut();
                let ok = unsafe { OpenProcessToken(proc_h, TOKEN_QUERY, &mut token) };
                let result = if ok != 0 && !token.is_null() {
                    let v = unsafe { query_token_is_app_container(token) };
                    unsafe { CloseHandle(token) };
                    v
                } else {
                    false
                };
                unsafe { CloseHandle(proc_h) };
                if ok != 0 {
                    return result;
                }
            }
        }

        if unsafe { ImpersonateNamedPipeClient(self.handle) } != 0 {
            let mut token: HANDLE = ptr::null_mut();
            let ok = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) };
            let result = if ok != 0 && !token.is_null() {
                let v = unsafe { query_token_is_app_container(token) };
                unsafe { CloseHandle(token) };
                v
            } else {
                false
            };
            unsafe {
                RevertToSelf();
            }
            return result;
        }
        false
    }

    fn finish_overlapped(
        &self,
        op_name: &str,
        ok: BOOL,
        overlapped: &mut OVERLAPPED,
        event: &EventHandle,
        timeout: Option<Duration>,
        is_read: bool,
    ) -> io::Result<usize> {
        if ok != 0 {
            let mut transferred: DWORD = 0;
            let res = unsafe { GetOverlappedResult(self.handle, overlapped, &mut transferred, 0) };
            if res == 0 {
                let err = unsafe { GetLastError() };
                if is_read
                    && (err == ERROR_BROKEN_PIPE
                        || err == ERROR_PIPE_NOT_CONNECTED
                        || err == ERROR_NO_DATA)
                {
                    return Ok(0);
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            return Ok(transferred as usize);
        }

        let err = unsafe { GetLastError() };
        if err != ERROR_IO_PENDING {
            if is_read
                && (err == ERROR_BROKEN_PIPE
                    || err == ERROR_PIPE_NOT_CONNECTED
                    || err == ERROR_NO_DATA)
            {
                return Ok(0);
            }
            return Err(io::Error::from_raw_os_error(err as i32));
        }

        let wait_ms = duration_to_wait_ms(timeout);
        let wait_res = unsafe { WaitForSingleObject(event.0, wait_ms) };
        if wait_res == WAIT_OBJECT_0 {
            let mut transferred: DWORD = 0;
            let res = unsafe { GetOverlappedResult(self.handle, overlapped, &mut transferred, 0) };
            if res == 0 {
                let res_err = unsafe { GetLastError() };
                if is_read
                    && (res_err == ERROR_BROKEN_PIPE
                        || res_err == ERROR_PIPE_NOT_CONNECTED
                        || res_err == ERROR_NO_DATA)
                {
                    return Ok(0);
                }
                return Err(io::Error::from_raw_os_error(res_err as i32));
            }
            return Ok(transferred as usize);
        }

        // Cancel pending I/O and wait synchronously before returning so the kernel never writes
        // into our stack OVERLAPPED or caller's buffer after this function returns.
        unsafe {
            CancelIoEx(self.handle, overlapped);
        }
        let mut transferred: DWORD = 0;
        let _ = unsafe { GetOverlappedResult(self.handle, overlapped, &mut transferred, 1) };

        if wait_res == WAIT_TIMEOUT {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("named pipe {op_name} timed out"),
            ))
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

impl Read for WinNamedPipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let event = EventHandle::new_manual_reset()?;
        let mut overlapped = OVERLAPPED {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: event.0,
        };
        let to_read = buf.len().min(DWORD::MAX as usize) as DWORD;
        let mut bytes_read: DWORD = 0;
        let ok = unsafe {
            ReadFile(
                self.handle,
                buf.as_mut_ptr(),
                to_read,
                &mut bytes_read,
                &mut overlapped,
            )
        };
        self.finish_overlapped("read", ok, &mut overlapped, &event, self.read_timeout, true)
    }
}

impl Write for WinNamedPipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let event = EventHandle::new_manual_reset()?;
        let mut overlapped = OVERLAPPED {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: event.0,
        };
        let to_write = buf.len().min(DWORD::MAX as usize) as DWORD;
        let mut bytes_written: DWORD = 0;
        let ok = unsafe {
            WriteFile(
                self.handle,
                buf.as_ptr(),
                to_write,
                &mut bytes_written,
                &mut overlapped,
            )
        };
        let n =
            self.finish_overlapped("write", ok, &mut overlapped, &event, self.write_timeout, false)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "named pipe write returned 0 bytes",
            ));
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        // Do NOT call FlushFileBuffers on a named pipe: it blocks until the peer drains all
        // buffered bytes, which can deadlock request/response IPC protocols.
        Ok(())
    }
}

impl Drop for WinNamedPipeStream {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

pub struct WinNamedPipeListener {
    pipe_name: String,
    pipe_name_w: Vec<u16>,
    security_descriptor: Option<SecurityDescriptor>,
    pending_pipe: Option<HANDLE>,
}

// The listening handle and immutable security descriptor are safe to move between threads.
unsafe impl Send for WinNamedPipeListener {}

impl WinNamedPipeListener {
    pub fn bind(endpoint: &str) -> io::Result<Self> {
        let pipe_name = normalize_pipe_name(endpoint).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid Windows named pipe endpoint: {endpoint}"),
            )
        })?;
        let pipe_name_w = to_wide_null(&pipe_name);
        let security_descriptor = match SecurityDescriptor::from_sddl(PIPE_SDDL) {
            Ok(sd) => Some(sd),
            Err(e) => {
                eprintln!(
                    "halfcut-ipc: warning: failed to parse pipe SDDL '{PIPE_SDDL}': {e}; using default pipe ACL"
                );
                None
            }
        };

        let first = create_pipe_instance(&pipe_name_w, security_descriptor.as_ref(), true)?;
        Ok(Self {
            pipe_name,
            pipe_name_w,
            security_descriptor,
            pending_pipe: Some(first),
        })
    }

    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    pub fn accept(&mut self) -> io::Result<WinNamedPipeStream> {
        loop {
            if let Some(stream) = self.accept_inner(None)? {
                return Ok(stream);
            }
        }
    }

    pub fn accept_timeout(&mut self, timeout: Duration) -> io::Result<Option<WinNamedPipeStream>> {
        self.accept_inner(Some(timeout))
    }

    fn accept_inner(&mut self, timeout: Option<Duration>) -> io::Result<Option<WinNamedPipeStream>> {
        let pipe = match self.pending_pipe {
            Some(h) => h,
            None => {
                let h = create_pipe_instance(
                    &self.pipe_name_w,
                    self.security_descriptor.as_ref(),
                    false,
                )?;
                self.pending_pipe = Some(h);
                h
            }
        };

        let event = EventHandle::new_manual_reset()?;
        let mut overlapped = OVERLAPPED {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: event.0,
        };

        let ok = unsafe { ConnectNamedPipe(pipe, &mut overlapped) };
        let connected = if ok != 0 {
            true
        } else {
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_CONNECTED {
                true
            } else if err == ERROR_IO_PENDING {
                let wait_ms = duration_to_wait_ms(timeout);
                let wait_res = unsafe { WaitForSingleObject(event.0, wait_ms) };
                if wait_res == WAIT_OBJECT_0 {
                    let mut transferred: DWORD = 0;
                    let res =
                        unsafe { GetOverlappedResult(pipe, &mut overlapped, &mut transferred, 0) };
                    if res == 0 {
                        let res_err = unsafe { GetLastError() };
                        if res_err == ERROR_PIPE_CONNECTED {
                            true
                        } else {
                            self.discard_pending();
                            return Err(io::Error::from_raw_os_error(res_err as i32));
                        }
                    } else {
                        true
                    }
                } else {
                    unsafe {
                        CancelIoEx(pipe, &mut overlapped);
                    }
                    let mut transferred: DWORD = 0;
                    let completed =
                        unsafe { GetOverlappedResult(pipe, &mut overlapped, &mut transferred, 1) };
                    if completed != 0 {
                        true
                    } else if wait_res == WAIT_TIMEOUT {
                        return Ok(None);
                    } else {
                        let wait_err = unsafe { GetLastError() };
                        self.discard_pending();
                        return Err(io::Error::from_raw_os_error(wait_err as i32));
                    }
                }
            } else {
                self.discard_pending();
                return Err(io::Error::from_raw_os_error(err as i32));
            }
        };

        if !connected {
            return Ok(None);
        }

        self.pending_pipe = None;
        // Pre-create the next instance immediately so concurrent clients do not observe a brief
        // ERROR_FILE_NOT_FOUND window between accepts.
        if let Ok(next) =
            create_pipe_instance(&self.pipe_name_w, self.security_descriptor.as_ref(), false)
        {
            self.pending_pipe = Some(next);
        }

        Ok(Some(WinNamedPipeStream::from_raw(pipe)))
    }

    fn discard_pending(&mut self) {
        if let Some(h) = self.pending_pipe.take() {
            if h != INVALID_HANDLE_VALUE && !h.is_null() {
                unsafe {
                    CloseHandle(h);
                }
            }
        }
    }
}

impl Drop for WinNamedPipeListener {
    fn drop(&mut self) {
        self.discard_pending();
    }
}

fn create_pipe_instance(
    pipe_name_w: &[u16],
    sd: Option<&SecurityDescriptor>,
    first_instance: bool,
) -> io::Result<HANDLE> {
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first_instance {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;

    let sa = sd.map(|desc| SECURITY_ATTRIBUTES {
        n_length: std::mem::size_of::<SECURITY_ATTRIBUTES>() as DWORD,
        lp_security_descriptor: desc.as_ptr(),
        b_inherit_handle: 0,
    });
    let sa_ptr = sa.as_ref().map_or(ptr::null(), |s| s as *const _);

    let handle = unsafe {
        CreateNamedPipeW(
            pipe_name_w.as_ptr(),
            open_mode,
            pipe_mode,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER_SIZE,
            PIPE_BUFFER_SIZE,
            0,
            sa_ptr,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(handle)
}
