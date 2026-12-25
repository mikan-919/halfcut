#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(windows, deny(unsafe_code))]

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub const AUTH_TOKEN_LEN: usize = 32;

/// Returns the user-scoped path to `ipc.token`.
///
/// Precedence:
/// 1. `HALFCUT_TOKEN_PATH`
/// 2. Windows: `%LOCALAPPDATA%\halfcut\ipc.token`
/// 3. Unix: `$XDG_RUNTIME_DIR/halfcut/ipc.token`, then `$HOME/.local/share/halfcut/ipc.token`,
///    then `/tmp/halfcut-<uid>/ipc.token`.
pub fn token_path() -> io::Result<PathBuf> {
    if let Ok(val) = std::env::var("HALFCUT_TOKEN_PATH") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }

    #[cfg(windows)]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let trimmed = local_app_data.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed).join("halfcut").join("ipc.token"));
            }
        }
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "neither HALFCUT_TOKEN_PATH nor LOCALAPPDATA is set",
        ));
    }

    #[cfg(unix)]
    {
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed).join("halfcut").join("ipc.token"));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed)
                    .join(".local")
                    .join("share")
                    .join("halfcut")
                    .join("ipc.token"));
            }
        }
        let uid = unix_uid_string();
        Ok(PathBuf::from("/tmp")
            .join(format!("halfcut-{uid}"))
            .join("ipc.token"))
    }

    #[cfg(not(any(windows, unix)))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "auth token path is not supported on this platform",
        ))
    }
}

/// Constant-time comparison of two 32-byte authentication tokens.
pub fn verify_auth_token(expected: &[u8; AUTH_TOKEN_LEN], provided: &[u8; AUTH_TOKEN_LEN]) -> bool {
    let mut diff = 0u8;
    for i in 0..AUTH_TOKEN_LEN {
        diff |= expected[i] ^ provided[i];
    }
    diff == 0
}

/// Loads the existing 32-byte IPC authentication token from `token_path()`.
pub fn load_auth_token() -> io::Result<[u8; AUTH_TOKEN_LEN]> {
    let path = token_path()?;
    load_auth_token_at(&path)
}

/// Loads the existing 32-byte IPC authentication token, or generates and persists a new
/// cryptographically random token atomically with owner-only permissions.
pub fn load_or_create_auth_token() -> io::Result<[u8; AUTH_TOKEN_LEN]> {
    let path = token_path()?;
    load_or_create_auth_token_at(&path)
}

fn load_auth_token_at(path: &Path) -> io::Result<[u8; AUTH_TOKEN_LEN]> {
    let mut file = fs::File::open(path)?;
    let mut buf = [0u8; AUTH_TOKEN_LEN];
    file.read_exact(&mut buf)?;
    let mut extra = [0u8; 1];
    if file.read(&mut extra)? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("auth token file {} is larger than {AUTH_TOKEN_LEN} bytes", path.display()),
        ));
    }
    Ok(buf)
}

fn load_or_create_auth_token_at(path: &Path) -> io::Result<[u8; AUTH_TOKEN_LEN]> {
    match load_auth_token_at(path) {
        Ok(token) => {
            #[cfg(unix)]
            ensure_unix_file_mode(path, 0o600)?;
            return Ok(token);
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }

    let token = generate_random_token()?;

    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ipc.token"),
        std::process::id()
    );
    let tmp_path = match path.parent() {
        Some(parent) => parent.join(tmp_name),
        None => PathBuf::from(tmp_name),
    };

    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        #[cfg(unix)]
        ensure_unix_file_mode(&tmp_path, 0o600)?;
        f.write_all(&token)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, path)?;
        #[cfg(unix)]
        ensure_unix_file_mode(path, 0o600)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        // Handle benign race where another process created the token first.
        if let Ok(existing) = load_auth_token_at(path) {
            return Ok(existing);
        }
        return Err(err);
    }

    Ok(token)
}

fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    if !dir.as_os_str().is_empty() {
        fs::create_dir_all(dir)?;
    }
    #[cfg(unix)]
    {
        let meta = fs::symlink_metadata(dir)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("refusing to use symlink token directory {}", dir.display()),
            ));
        }
        if let Some(current_uid) = current_unix_uid() {
            use std::os::unix::fs::MetadataExt;
            if meta.uid() != current_uid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "token directory {} is owned by uid {}, expected {current_uid}",
                        dir.display(),
                        meta.uid()
                    ),
                ));
            }
        }
        ensure_unix_file_mode(dir, 0o700)?;
    }
    Ok(())
}

#[cfg(unix)]
fn ensure_unix_file_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let perms = fs::Permissions::from_mode(mode);
    fs::set_permissions(path, perms)
}

#[cfg(unix)]
fn current_unix_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    if let Ok(meta) = fs::metadata("/proc/self") {
        return Some(meta.uid());
    }
    if let Ok(uid_str) = std::env::var("UID")
        && let Ok(uid) = uid_str.trim().parse::<u32>()
    {
        return Some(uid);
    }
    None
}

#[cfg(unix)]
fn unix_uid_string() -> String {
    if let Some(uid) = current_unix_uid() {
        return uid.to_string();
    }
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "unknown".to_string());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in user.to_ascii_lowercase().bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(unix)]
fn generate_random_token() -> io::Result<[u8; AUTH_TOKEN_LEN]> {
    let mut file = fs::File::open("/dev/urandom")?;
    let mut buf = [0u8; AUTH_TOKEN_LEN];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn generate_random_token() -> io::Result<[u8; AUTH_TOKEN_LEN]> {
    use std::ffi::c_void;

    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;

    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }

    let mut buf = [0u8; AUTH_TOKEN_LEN];
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("BCryptGenRandom failed with NTSTATUS {status:#x}"),
        ));
    }
    Ok(buf)
}

#[cfg(not(any(unix, windows)))]
fn generate_random_token() -> io::Result<[u8; AUTH_TOKEN_LEN]> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "random token generation is not supported on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_test_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "halfcut-ipc-auth-{name}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn creates_loads_and_reuses_token() {
        let dir = unique_test_dir("reuse");
        let path = dir.join("ipc.token");

        let t1 = load_or_create_auth_token_at(&path).expect("create token");
        let t2 = load_auth_token_at(&path).expect("load token");
        let t3 = load_or_create_auth_token_at(&path).expect("reuse token");

        assert_eq!(t1, t2);
        assert_eq!(t1, t3);
        assert!(verify_auth_token(&t1, &t2));
        let mut wrong = t1;
        wrong[0] ^= 0x01;
        assert!(!verify_auth_token(&t1, &wrong));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_invalid_token_file_length() {
        let dir = unique_test_dir("badlen");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ipc.token");

        fs::write(&path, [1u8; 16]).unwrap();
        assert!(load_auth_token_at(&path).is_err());

        fs::write(&path, [1u8; 33]).unwrap();
        assert!(load_auth_token_at(&path).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn generated_tokens_are_distinct() {
        let a = generate_random_token().expect("rng a");
        let b = generate_random_token().expect("rng b");
        assert_ne!(a, b);
    }
}
