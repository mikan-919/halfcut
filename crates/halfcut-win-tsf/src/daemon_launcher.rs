//! Lazy background auto-launcher for `halfcutd.exe` on Windows.
//!
//! Supports both flat `<root>\bin\halfcut_win_tsf.dll` layouts and side-by-side lock-free
//! update slots `<root>\tsf\<version-hash>\halfcut_win_tsf.dll` -> `<root>\bin\halfcutd.exe`.
//! Never blocks an application's GUI / TSF STA thread: `ensure_daemon_running_async` performs
//! both the 50ms socket probe and `CreateProcessW` on a rate-limited detached worker thread.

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
        // 2. Parent/bin (e.g., <root>/tsf/halfcut_win_tsf.dll -> <root>/bin/halfcutd.exe)
        if let Some(p1) = dll_dir.parent() {
            out.push(p1.join("bin").join(exe_name));
            // 3. Grandparent/bin (lock-free update slot: <root>/tsf/<slot>/halfcut_win_tsf.dll -> <root>/bin/halfcutd.exe)
            if let Some(p2) = p1.parent() {
                out.push(p2.join("bin").join(exe_name));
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
fn spawn_daemon_if_unreachable(dll_path: Option<&Path>) {
    use std::ffi::c_void;
    use std::ptr;
    use std::time::Duration;

    use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, default_endpoint};

    type BOOL = i32;
    type DWORD = u32;
    type WORD = u16;
    type HANDLE = *mut c_void;

    // Note: Win32 `CreateProcessW` rejects combining `CREATE_NO_WINDOW` with `DETACHED_PROCESS`
    // (`ERROR_INVALID_PARAMETER`). `CREATE_NO_WINDOW` alone works for both GUI and console targets.
    const CREATE_NO_WINDOW: DWORD = 0x0800_0000;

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

    let cmd_str = format!("\"{}\" --default-user-delta", daemon_exe.display());
    let mut cmd_wide: Vec<u16> = cmd_str.encode_utf16().chain(std::iter::once(0)).collect();
    let work_dir_wide: Option<Vec<u16>> =
        daemon_exe.parent().and_then(|p| p.parent()).map(|root| {
            root.as_os_str()
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect()
        });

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

    let cwd_ptr = work_dir_wide.as_ref().map_or(ptr::null(), |v| v.as_ptr());
    let ok = unsafe {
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
        )
    };
    if ok != 0 {
        unsafe {
            if !pi.h_thread.is_null() {
                CloseHandle(pi.h_thread);
            }
            if !pi.h_process.is_null() {
                CloseHandle(pi.h_process);
            }
        }
    }
}
