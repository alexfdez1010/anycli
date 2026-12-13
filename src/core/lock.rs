use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::ensure_dir_secure;

#[derive(Debug, Clone)]
pub struct LockOptions {
    pub timeout_ms: u64,
    pub stale_ms: u64,
    pub retry_delay_ms: u64,
}

impl Default for LockOptions {
    fn default() -> Self {
        Self {
            timeout_ms: 15_000,
            stale_ms: 60_000,
            retry_delay_ms: 40,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct LockPayload {
    pid: u32,
    #[serde(rename = "createdAt")]
    created_at: String,
}

fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        // `kill -0 <pid>` via std::process::Command avoids raw libc FFI while staying portable
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(true)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

fn try_break_stale_lock(lock_file: &Path, stale_ms: u64) -> bool {
    let Ok(meta) = fs::metadata(lock_file) else {
        return false;
    };
    let age_ms = meta
        .modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let owner_dead = fs::read_to_string(lock_file)
        .ok()
        .and_then(|raw| serde_json::from_str::<LockPayload>(&raw).ok())
        .map(|p| !is_pid_alive(p.pid))
        .unwrap_or(false);

    if owner_dead || age_ms > stale_ms {
        return fs::remove_file(lock_file).is_ok();
    }
    false
}

struct LockGuard<'a> {
    path: &'a Path,
}

impl Drop for LockGuard<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path);
    }
}

pub async fn with_file_lock<T, F, Fut>(
    lock_file: &Path,
    options: LockOptions,
    f: F,
) -> AnycliResult<T>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = AnycliResult<T>>,
{
    if let Some(parent) = lock_file.parent() {
        ensure_dir_secure(parent)?;
    }

    let deadline = Instant::now() + Duration::from_millis(options.timeout_ms);
    let mut attempt: u32 = 0;

    loop {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_file)
        {
            Ok(mut file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(lock_file, fs::Permissions::from_mode(0o600));
                }
                let payload = LockPayload {
                    pid: std::process::id(),
                    created_at: chrono::Utc::now().to_rfc3339(),
                };
                if let Ok(json) = serde_json::to_string(&payload) {
                    let _ = file.write_all(json.as_bytes());
                }
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                if try_break_stale_lock(lock_file, options.stale_ms) {
                    continue;
                }
                if Instant::now() >= deadline {
                    let name = lock_file
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| lock_file.display().to_string());
                    return Err(AnycliError::conflict(format!(
                        "Timed out waiting for lock {name}"
                    ))
                    .with_hint(
                        "Another anycli process may be refreshing credentials. Retry in a few seconds.",
                    ));
                }
                let exp = 1.5_f64.powi(attempt.min(10) as i32);
                let delay = ((options.retry_delay_ms as f64) * exp).min(500.0) as u64;
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            Err(err) => {
                return Err(AnycliError::io(format!(
                    "Failed to acquire lock {}: {err}",
                    lock_file.display()
                )));
            }
        }
    }

    let _guard = LockGuard { path: lock_file };
    f().await
}
