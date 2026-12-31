use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_CMD_TIMEOUT_MS: u64 = 12_000;
const MAX_CMD_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

pub fn now_unix_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

pub fn is_valid_pkg(pkg: &str) -> bool {
    let mut parts = pkg.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || !first.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return false;
    }
    if !first.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    let mut count = 1usize;
    for part in parts {
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return false;
        }
        count += 1;
    }
    count >= 2
}

pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Parses total CPU ticks (utime + stime) from `/proc/<pid>/stat`.
pub fn parse_proc_stat_ticks(stat: &str) -> Option<i64> {
    let end = stat.rfind(')')?;
    let tail = stat.get(end + 1..)?.trim();
    let parts: Vec<&str> = tail.split_whitespace().collect();
    if parts.len() < 13 {
        return None;
    }
    let utime = parts[11].parse::<i64>().ok()?;
    let stime = parts[12].parse::<i64>().ok()?;
    Some(utime.saturating_add(stime))
}

/// Parses aggregate `(total, idle)` jiffies from the first line of `/proc/stat`.
pub fn parse_cpu_stat_line(line: &str) -> Option<(u64, u64)> {
    let trimmed = line.trim();
    if !trimmed.starts_with("cpu ") {
        return None;
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    let cols = parts.len().min(9);
    if cols < 5 {
        return None;
    }
    let mut total = 0u64;
    let mut idle = 0u64;
    for (i, p) in parts.iter().enumerate().take(cols).skip(1) {
        let v = p.parse::<u64>().ok()?;
        total = total.saturating_add(v);
        if i == 4 || i == 5 {
            idle = idle.saturating_add(v);
        }
    }
    Some((total, idle))
}

/// Parses free RAM percentage from `/proc/meminfo` (`MemAvailable / MemTotal`).
pub fn parse_meminfo_free_pct(meminfo: &str) -> Option<u32> {
    let mut total_kb: u64 = 0;
    let mut avail_kb: u64 = 0;
    let mut free_kb: u64 = 0;
    let mut buffers_kb: u64 = 0;
    let mut cached_kb: u64 = 0;

    for line in meminfo.lines() {
        let mut it = line.split_whitespace();
        let Some(key) = it.next() else { continue };
        let Some(val_str) = it.next() else { continue };
        let Ok(val) = val_str.parse::<u64>() else {
            continue;
        };
        match key {
            "MemTotal:" => total_kb = val,
            "MemAvailable:" => avail_kb = val,
            "MemFree:" => free_kb = val,
            "Buffers:" => buffers_kb = val,
            "Cached:" => cached_kb = val,
            _ => {}
        }
    }
    if total_kb == 0 {
        return None;
    }
    let effective_avail = if avail_kb > 0 {
        avail_kb
    } else {
        free_kb.saturating_add(buffers_kb).saturating_add(cached_kb)
    };
    Some(((effective_avail.saturating_mul(100)) / total_kb).min(100) as u32)
}

pub fn read_free_ram_pct() -> u32 {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| parse_meminfo_free_pct(&s))
        .unwrap_or(50)
}

pub fn read_proc_stat_ticks(pid: &str) -> Option<i64> {
    if !is_digits(pid) {
        return None;
    }
    let s = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_proc_stat_ticks(&s)
}

/// Runs a shell command with a strict wall-clock timeout and concurrent stdout
/// draining so large outputs (>64KB pipe buffer, e.g. `logcat`/`dumpsys`) never
/// deadlock and time out into empty output.
///
/// Returns `None` if the process failed to spawn or hit the timeout.
pub fn run_shell_timeout_checked(cmd: &str, timeout_ms: u64) -> Option<String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout = child.stdout.take();
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    if let Some(mut out) = stdout {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            while let Ok(n) = out.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if buf.len() < MAX_CMD_OUTPUT_BYTES {
                    let take = n.min(MAX_CMD_OUTPUT_BYTES - buf.len());
                    buf.extend_from_slice(&chunk[..take]);
                }
            }
            let _ = tx.send(buf);
        });
    } else {
        let _ = tx.send(Vec::new());
    }

    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(500));

    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let buf = rx
                    .recv_timeout(Duration::from_millis(500))
                    .unwrap_or_default();
                return Some(String::from_utf8_lossy(&buf).trim().to_string());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Runs a shell command with a strict wall-clock timeout, returning an empty string
/// if the command failed to spawn or timed out.
pub fn run_shell_timeout(cmd: &str, timeout_ms: u64) -> String {
    run_shell_timeout_checked(cmd, timeout_ms).unwrap_or_default()
}

/// Outcome of checking whether a package currently has a live PID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PidCheck {
    Alive(String),
    Absent,
    Unknown,
}

/// Checks `pidof <pkg>` while distinguishing command failure/timeout (`PidCheck::Unknown`)
/// from a genuinely absent process (`PidCheck::Absent`).
pub fn pidof_checked(pkg: &str) -> PidCheck {
    if !is_valid_pkg(pkg) {
        return PidCheck::Absent;
    }
    let Some(out) = run_shell_timeout_checked(&format!("pidof {pkg} 2>/dev/null"), 4_000) else {
        return PidCheck::Unknown;
    };
    match out.split_whitespace().next().filter(|p| is_digits(p)) {
        Some(pid) => PidCheck::Alive(pid.to_string()),
        None => PidCheck::Absent,
    }
}

pub fn pidof(pkg: &str) -> Option<String> {
    match pidof_checked(pkg) {
        PidCheck::Alive(pid) => Some(pid),
        PidCheck::Absent | PidCheck::Unknown => None,
    }
}

pub fn read_logcat_lines(pid: &str) -> Vec<String> {
    if !is_digits(pid) {
        return Vec::new();
    }
    let out = run_shell_timeout(&format!("logcat -d --pid={pid} 2>/dev/null | tail -n 1000"), 6_000);
    out.lines().map(ToString::to_string).collect()
}

pub fn screencap_png(dest: &Path) -> bool {
    let _ = fs::remove_file(dest);
    let q = sh_quote(&dest.to_string_lossy());
    run_shell_timeout(&format!("screencap -p {q} && chmod 644 {q}"), 8_000);
    fs::metadata(dest).map(|m| m.len() > 100).unwrap_or(false)
}

pub fn am_start_place(pkg: &str, place_id: &str, grid: bool) -> String {
    if !is_valid_pkg(pkg) || !is_digits(place_id) {
        return "Error: invalid pkg or place_id".to_string();
    }
    let uri = sh_quote(&format!("roblox://placeId={place_id}"));
    let mode = if grid { "--windowingMode 5 " } else { "" };
    run_shell_timeout(
        &format!("am start {mode}-a android.intent.action.VIEW -f 0x14000000 -d {uri} -p {pkg} 2>&1"),
        10_000,
    )
}

pub fn am_force_stop(pkg: &str) {
    if !is_valid_pkg(pkg) {
        return;
    }
    run_shell_timeout(&format!("am force-stop {pkg} >/dev/null 2>&1"), 8_000);
}

pub fn am_task_resize(task_id: &str, left: i32, top: i32, right: i32, bottom: i32) {
    if !is_digits(task_id) {
        return;
    }
    let coords = format!("{task_id} {left} {top} {right} {bottom}");
    let res = run_shell_timeout(&format!("am task resize {coords} 2>&1"), 6_000);
    if res.contains("Error") || res.contains("Unknown") {
        run_shell_timeout(&format!("cmd activity task resize {coords} 2>&1"), 6_000);
    }
}

pub fn bring_to_front(pkg: &str) -> bool {
    if !is_valid_pkg(pkg) {
        return false;
    }
    let comp = run_shell_timeout(
        &format!(
            "cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER {pkg} 2>/dev/null | tail -n 1"
        ),
        6_000,
    );
    let prefix = format!("{pkg}/");
    if !comp.starts_with(&prefix) {
        return false;
    }
    let q = sh_quote(&comp);
    run_shell_timeout(
        &format!("am start -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -f 0x10020000 -n {q} >/dev/null 2>&1"),
        8_000,
    );
    true
}

pub fn clear_caches_and_drop(pkgs: &[String]) {
    let mut parts = Vec::new();
    for pkg in pkgs {
        if !is_valid_pkg(pkg) {
            continue;
        }
        parts.push(format!("am force-stop {pkg}"));
        let cache = sh_quote(&format!("/data/data/{pkg}/cache"));
        parts.push(format!("rm -rf {cache}/*"));
    }
    parts.push("sync".to_string());
    parts.push("echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || true".to_string());
    run_shell_timeout(&parts.join("; "), DEFAULT_CMD_TIMEOUT_MS);
}

pub fn detect_display_size() -> (i32, i32) {
    let out = run_shell_timeout("wm size 2>/dev/null | tail -n 1", 4_000);
    if let Some((_, rhs)) = out.split_once(':') {
        if let Some((ws, hs)) = rhs.trim().split_once('x') {
            if let (Ok(w), Ok(h)) = (ws.trim().parse::<i32>(), hs.trim().parse::<i32>()) {
                if w > 0 && h > 0 {
                    return (w, h);
                }
            }
        }
    }
    (1280, 720)
}
