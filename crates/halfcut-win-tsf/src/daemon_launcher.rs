//! Lazy background auto-launcher for `halfcutd.exe` on Windows.
//!
//! Supports both flat `<root>\bin\halfcut_win_tsf.dll` layouts and side-by-side lock-free
//! update slots `<root>\tsf\<version-hash>\halfcut_win_tsf.dll` (and `<arch>\halfcut_win_tsf.dll`)
//! -> `<root>\bin\halfcutd.exe`.
//! Never blocks an application's GUI / TSF STA thread, and never spawns `halfcutd.exe` /
//! `halfcut_ui_host.exe` at High Integrity Level (elevated Administrator) — when called from
//! an elevated process it duplicates Explorer's medium-IL token via `CreateProcessWithTokenW`
//! or skips launching if unavailable.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static LAST_SPAWN_ATTEMPT_MS: AtomicU64 = AtomicU64::new(0);
const SPAWN_COOLDOWN_MS: u64 = 3_000;

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Computes ordered candidate paths for `halfcutd.exe` given the TSF DLL's own path and
/// environment variables (`HALFCUTD_BIN`, `LOCALAPPDATA`, `ProgramFiles`).
pub fn candidate_daemon_paths(
    dll_path: Option<&Path>,
    env_halfcutd_bin: Option<&Path>,
    local_app_data: Option<&Path>,
    program_files: Option<&Path>,
) -> Vec<PathBuf> {
    let exe_name = if cfg!(windows) {
        "halfcutd.exe"
    } else {
        "halfcutd"
    };
    let mut out = Vec::new();

    if let Some(explicit) = env_halfcutd_bin
        && !explicit.as_os_str().is_empty()
    {
        out.push(explicit.to_path_buf());
    }

    if let Some(dll) = dll_path
        && let Some(dll_dir) = dll.parent()
    {
        // 1. Same directory as halfcut_win_tsf.dll (e.g., target/release/ or flat bin/)
        out.push(dll_dir.join(exe_name));
        // 2. Walk up to 3 parents so both `tsf/<slot>/dll` and `tsf/<slot>/<arch>/dll` find `<root>/bin/<exe>`.
        let mut cur = dll_dir;
        for _ in 0..3 {
            if let Some(parent) = cur.parent() {
                out.push(parent.join("bin").join(exe_name));
                cur = parent;
            } else {
                break;
            }
        }
    }

    if let Some(lad) = local_app_data
        && !lad.as_os_str().is_empty()
    {
        out.push(lad.join("halfcut").join("bin").join(exe_name));
    }

    if let Some(pf) = program_files
        && !pf.as_os_str().is_empty()
    {
        out.push(pf.join("halfcut").join("bin").join(exe_name));
    }

    out
}

/// Resolves the first existing `halfcutd(.exe)` binary on disk from `candidate_daemon_paths`.
pub fn resolve_existing_daemon_binary(dll_path: Option<&Path>) -> Option<PathBuf> {
    let env_bin = std::env::var_os("HALFCUTD_BIN").map(PathBuf::from);
    let local_app = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let prog_files = std::env::var_os("ProgramFiles").map(PathBuf::from);

    candidate_daemon_paths(
        dll_path,
        env_bin.as_deref(),
        local_app.as_deref(),
        prog_files.as_deref(),
    )
    .into_iter()
    .find(|p| p.is_file())
}

/// Returns `true` when the current process is running elevated (High IL / Administrator).
pub fn is_current_process_elevated() -> bool {
    #[cfg(target_os = "windows")]
    {
        win32_spawn::is_process_elevated()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Rate-limited, zero-blocking background daemon probe & launcher safe to call from any UI thread.
pub fn ensure_daemon_running_async(dll_path: Option<PathBuf>) {
    let now_ms = now_epoch_ms();
    let prev_ms = LAST_SPAWN_ATTEMPT_MS.load(Ordering::Relaxed);
    if prev_ms != 0 && now_ms.saturating_sub(prev_ms) < SPAWN_COOLDOWN_MS {
        return;
    }
    if LAST_SPAWN_ATTEMPT_MS
        .compare_exchange(prev_ms, now_ms, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        let _ = std::thread::Builder::new()
            .name("halfcut-daemon-watch".to_owned())
            .spawn(move || {
                spawn_daemon_if_unreachable(dll_path.as_deref());
            });
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = dll_path;
    }
}

#[cfg(target_os = "windows")]
pub(crate) mod win32_spawn {
    use std::ffi::c_void;
    use std::path::Path;
    use std::ptr;

    type BOOL = i32;
    type DWORD = u32;
    type WORD = u16;
    type HANDLE = *mut c_void;
    type HWND = *mut c_void;

    const CREATE_NO_WINDOW: DWORD = 0x0800_0000;
    const TOKEN_ASSIGN_PRIMARY: DWORD = 0x0001;
    const TOKEN_DUPLICATE: DWORD = 0x0002;
    const TOKEN_QUERY: DWORD = 0x0008;
    const TOKEN_ADJUST_DEFAULT: DWORD = 0x0080;
    const TOKEN_ADJUST_SESSIONID: DWORD = 0x0100;
    const PROCESS_QUERY_LIMITED_INFORMATION: DWORD = 0x1000;
    const TOKEN_ELEVATION_CLASS: u32 = 20;
    const SECURITY_IMPERSONATION: u32 = 2;
    const TOKEN_PRIMARY: u32 = 1;

    #[repr(C)]
    struct TOKEN_ELEVATION {
        token_is_elevated: DWORD,
    }

    #[repr(C)]
    struct STARTUPINFOW {
        cb: DWORD,
        lp_reserved: *mut u16,
        lp_desktop: *mut u16,
        lp_title: *mut u16,
        dw_x: DWORD,
        dw_y: DWORD,
        dw_x_size: DWORD,
        dw_y_size: DWORD,
        dw_x_count_chars: DWORD,
        dw_y_count_chars: DWORD,
        dw_fill_attribute: DWORD,
        dw_flags: DWORD,
        w_show_window: WORD,
        cb_reserved2: WORD,
        lp_reserved2: *mut u8,
        h_std_input: HANDLE,
        h_std_output: HANDLE,
        h_std_error: HANDLE,
    }

    #[repr(C)]
    struct PROCESS_INFORMATION {
        h_process: HANDLE,
        h_thread: HANDLE,
        dw_process_id: DWORD,
        dw_thread_id: DWORD,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> HANDLE;
        fn OpenProcess(
            dw_desired_access: DWORD,
            b_inherit_handle: BOOL,
            dw_process_id: DWORD,
        ) -> HANDLE;
        fn CreateProcessW(
            lp_application_name: *const u16,
            lp_command_line: *mut u16,
            lp_process_attributes: *const c_void,
            lp_thread_attributes: *const c_void,
            b_inherit_handles: BOOL,
            dw_creation_flags: DWORD,
            lp_environment: *const c_void,
            lp_current_directory: *const u16,
            lp_startup_info: *const STARTUPINFOW,
            lp_process_information: *mut PROCESS_INFORMATION,
        ) -> BOOL;
        fn CloseHandle(h_object: HANDLE) -> BOOL;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process_handle: HANDLE,
            desired_access: DWORD,
            token_handle: *mut HANDLE,
        ) -> BOOL;
        fn GetTokenInformation(
            token_handle: HANDLE,
            token_information_class: u32,
            token_information: *mut c_void,
            token_information_length: DWORD,
            return_length: *mut DWORD,
        ) -> BOOL;
        fn DuplicateTokenEx(
            h_existing_token: HANDLE,
            dw_desired_access: DWORD,
            lp_token_attributes: *const c_void,
            impersonation_level: u32,
            token_type: u32,
            ph_new_token: *mut HANDLE,
        ) -> BOOL;
        fn CreateProcessWithTokenW(
            h_token: HANDLE,
            dw_logon_flags: DWORD,
            lp_application_name: *const u16,
            lp_command_line: *mut u16,
            dw_creation_flags: DWORD,
            lp_environment: *const c_void,
            lp_current_directory: *const u16,
            lp_startup_info: *const STARTUPINFOW,
            lp_process_information: *mut PROCESS_INFORMATION,
        ) -> BOOL;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetShellWindow() -> HWND;
        fn GetWindowThreadProcessId(h_wnd: HWND, lpdw_process_id: *mut DWORD) -> DWORD;
    }

    pub fn is_process_elevated() -> bool {
        let mut token: HANDLE = ptr::null_mut();
        let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if ok == 0 || token.is_null() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION {
            token_is_elevated: 0,
        };
        let mut ret_len: DWORD = 0;
        let q_ok = unsafe {
            GetTokenInformation(
                token,
                TOKEN_ELEVATION_CLASS,
                (&mut elevation as *mut TOKEN_ELEVATION) as *mut c_void,
                std::mem::size_of::<TOKEN_ELEVATION>() as DWORD,
                &mut ret_len,
            )
        };
        unsafe {
            let _ = CloseHandle(token);
        }
        q_ok != 0 && elevation.token_is_elevated != 0
    }

    fn spawn_via_shell_token(
        cmd_wide: &mut [u16],
        cwd_ptr: *const u16,
        si: &STARTUPINFOW,
        pi: &mut PROCESS_INFORMATION,
    ) -> bool {
        let shell_hwnd = unsafe { GetShellWindow() };
        if shell_hwnd.is_null() {
            return false;
        }
        let mut shell_pid: DWORD = 0;
        unsafe {
            let _ = GetWindowThreadProcessId(shell_hwnd, &mut shell_pid);
        }
        if shell_pid == 0 {
            return false;
        }
        let h_shell = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, shell_pid) };
        if h_shell.is_null() {
            return false;
        }
        let mut shell_tok: HANDLE = ptr::null_mut();
        let ok_tok = unsafe { OpenProcessToken(h_shell, TOKEN_DUPLICATE, &mut shell_tok) };
        unsafe {
            let _ = CloseHandle(h_shell);
        }
        if ok_tok == 0 || shell_tok.is_null() {
            return false;
        }

        let mut primary_tok: HANDLE = ptr::null_mut();
        let desired = TOKEN_QUERY
            | TOKEN_DUPLICATE
            | TOKEN_ASSIGN_PRIMARY
            | TOKEN_ADJUST_DEFAULT
            | TOKEN_ADJUST_SESSIONID;
        let ok_dup = unsafe {
            DuplicateTokenEx(
                shell_tok,
                desired,
                ptr::null(),
                SECURITY_IMPERSONATION,
                TOKEN_PRIMARY,
                &mut primary_tok,
            )
        };
        unsafe {
            let _ = CloseHandle(shell_tok);
        }
        if ok_dup == 0 || primary_tok.is_null() {
            return false;
        }

        let ok_spawn = unsafe {
            CreateProcessWithTokenW(
                primary_tok,
                0,
                ptr::null(),
                cmd_wide.as_mut_ptr(),
                CREATE_NO_WINDOW,
                ptr::null(),
                cwd_ptr,
                si,
                pi,
            )
        };
        unsafe {
            let _ = CloseHandle(primary_tok);
        }
        ok_spawn != 0
    }

    /// Launches a background helper process without escalating to High IL.
    ///
    /// - If the caller is non-elevated, calls `CreateProcessW(CREATE_NO_WINDOW)` directly.
    /// - If the caller is elevated (High IL), duplicates Explorer's medium-IL token via
    ///   `CreateProcessWithTokenW`; if that fails, returns `false` without spawning at High IL.
    pub fn spawn_background_process_safely(
        exe_path: &Path,
        args: &str,
        work_dir: Option<&Path>,
    ) -> bool {
        let cmd_str = if args.is_empty() {
            format!("\"{}\"", exe_path.display())
        } else {
            format!("\"{}\" {}", exe_path.display(), args)
        };
        let mut cmd_wide: Vec<u16> = cmd_str.encode_utf16().chain(std::iter::once(0)).collect();
        let work_dir_wide: Option<Vec<u16>> = work_dir.map(|dir| {
            dir.as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect()
        });
        let cwd_ptr = work_dir_wide.as_ref().map_or(ptr::null(), |v| v.as_ptr());

        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as DWORD,
            lp_reserved: ptr::null_mut(),
            lp_desktop: ptr::null_mut(),
            lp_title: ptr::null_mut(),
            dw_x: 0,
            dw_y: 0,
            dw_x_size: 0,
            dw_y_size: 0,
            dw_x_count_chars: 0,
            dw_y_count_chars: 0,
            dw_fill_attribute: 0,
            dw_flags: 0,
            w_show_window: 0,
            cb_reserved2: 0,
            lp_reserved2: ptr::null_mut(),
            h_std_input: ptr::null_mut(),
            h_std_output: ptr::null_mut(),
            h_std_error: ptr::null_mut(),
        };
        let mut pi = PROCESS_INFORMATION {
            h_process: ptr::null_mut(),
            h_thread: ptr::null_mut(),
            dw_process_id: 0,
            dw_thread_id: 0,
        };

        let ok = if is_process_elevated() {
            spawn_via_shell_token(&mut cmd_wide, cwd_ptr, &si, &mut pi)
        } else {
            unsafe {
                CreateProcessW(
                    ptr::null(),
                    cmd_wide.as_mut_ptr(),
                    ptr::null(),
                    ptr::null(),
                    0,
                    CREATE_NO_WINDOW,
                    ptr::null(),
                    cwd_ptr,
                    &si,
                    &mut pi,
                ) != 0
            }
        };

        if ok {
            unsafe {
                if !pi.h_thread.is_null() {
                    let _ = CloseHandle(pi.h_thread);
                }
                if !pi.h_process.is_null() {
                    let _ = CloseHandle(pi.h_process);
                }
            }
        }
        ok
    }
}

#[cfg(target_os = "windows")]
fn spawn_daemon_if_unreachable(dll_path: Option<&Path>) {
    use std::time::Duration;

    use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, default_endpoint};

    let endpoint = default_endpoint();
    if let Ok(mut client) = IpcClient::connect_with_timeout(
        &endpoint,
        Duration::from_millis(50),
        Some(Duration::from_millis(150)),
    ) && matches!(client.call(&IpcRequest::Ping), Ok(IpcResponse::Pong))
    {
        return;
    }

    let Some(daemon_exe) = resolve_existing_daemon_binary(dll_path) else {
        return;
    };
    let work_dir = daemon_exe.parent().and_then(|p| p.parent());
    let _ = win32_spawn::spawn_background_process_safely(
        &daemon_exe,
        "--default-user-delta",
        work_dir,
    );
}
