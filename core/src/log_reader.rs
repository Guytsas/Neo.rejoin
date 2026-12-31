use crate::error_catalog::{classify_log_line, is_joined_line, Classification, ErrorAction};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Directories that contain WebView/Chromium LevelDB WAL logs or non-game state.
/// These must never be selected as Roblox game logs.
pub const EXCLUDED_PATH_FRAGMENTS: &[&str] = &[
    "/app_webview/",
    "/leveldb/",
    "/Session Storage/",
    "/Local Storage/",
    "/IndexedDB/",
    "/Code Cache/",
    "/GPUCache/",
    "/shared_prefs/",
];

pub fn is_excluded_log_path(path: &str) -> bool {
    EXCLUDED_PATH_FRAGMENTS.iter().any(|frag| path.contains(frag))
}

/// Returns true if the byte slice looks like binary data (contains NUL byte
/// or high ratio of non-text control bytes) rather than a UTF-8/ASCII text log.
pub fn looks_binary(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let sample = &bytes[..bytes.len().min(512)];
    if sample.contains(&0u8) {
        return true;
    }
    let ctrl_count = sample
        .iter()
        .filter(|&&b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t'))
        .count();
    ctrl_count * 10 > sample.len()
}

pub fn is_ignored_grep_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed.starts_with("Binary file ")
}

#[derive(Debug, Clone)]
pub struct DiscoveredLogs {
    pub active_game_logs: Vec<PathBuf>,
    pub ignored_paths: Vec<PathBuf>,
}

fn collect_logs_recursive(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_logs_recursive(&path, depth + 1, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("log") {
            out.push(path);
        }
    }
}

fn mtime_sec(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Discovers Roblox game logs under explicit roots, prioritizing `files/appData/logs`
/// and recording any excluded WebView/LevelDB paths for diagnostics.
pub fn discover_logs_in_roots(app_data_roots: &[PathBuf], fallback_roots: &[PathBuf], limit: usize) -> DiscoveredLogs {
    let mut primary = Vec::new();
    let mut ignored = Vec::new();

    for root in app_data_roots {
        collect_logs_recursive(root, 0, &mut primary);
    }

    primary.sort_by_key(|p| std::cmp::Reverse(mtime_sec(p)));

    // Also inspect fallback roots so diagnostics can report ignored binary/WebView paths
    let mut fallback = Vec::new();
    for root in fallback_roots {
        collect_logs_recursive(root, 0, &mut fallback);
    }

    let mut clean_fallback = Vec::new();
    for p in fallback {
        let s = p.to_string_lossy();
        if is_excluded_log_path(&s) {
            ignored.push(p);
        } else {
            clean_fallback.push(p);
        }
    }
    clean_fallback.sort_by_key(|p| std::cmp::Reverse(mtime_sec(p)));
    ignored.sort_by_key(|p| std::cmp::Reverse(mtime_sec(p)));

    let active_game_logs = if !primary.is_empty() {
        primary.into_iter().take(limit).collect()
    } else {
        clean_fallback.into_iter().take(limit).collect()
    };

    DiscoveredLogs {
        active_game_logs,
        ignored_paths: ignored.into_iter().take(16).collect(),
    }
}

/// Reads up to `max_bytes` from the tail of a log file using lossy UTF-8 conversion.
/// Returns `Ok(None)` if the file appears to be binary (e.g., LevelDB WAL).
pub fn read_tail_lines(path: &Path, max_lines: usize, max_bytes: u64) -> io::Result<Option<Vec<String>>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
    }

    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    if looks_binary(&buf) {
        return Ok(None);
    }

    let reader = BufReader::new(buf.as_slice());
    let mut lines: Vec<String> = Vec::new();
    let mut skipped_partial = start == 0;
    for byte_line in reader.split(b'\n') {
        let Ok(raw) = byte_line else { continue };
        if !skipped_partial {
            skipped_partial = true;
            continue;
        }
        let s = String::from_utf8_lossy(&raw).trim_end_matches('\r').to_string();
        if !is_ignored_grep_line(&s) {
            lines.push(s);
        }
    }

    if lines.len() > max_lines {
        let drop_n = lines.len() - max_lines;
        lines.drain(0..drop_n);
    }
    Ok(Some(lines))
}

#[derive(Debug, Clone)]
pub struct LogMatch {
    pub source: String,
    pub raw: String,
    pub classification: Classification,
    pub is_joined: bool,
}

/// Known Android subsystem logcat tags (audio/media/graphics/input) that never emit
/// Roblox ConnectionError codes and can otherwise trigger false-positive phrase matches.
const IGNORED_LOGCAT_TAG_PREFIXES: &[&str] = &[
    "audiostreamrecord",
    "audiostreamtrack",
    "audiotrack",
    "audiorecord",
    "audioflinger",
    "aaudio",
    "audiomanager",
    "audiosystem",
    "mediacodec",
    "ccodec",
    "soundpool",
    "opensles",
    "egl_emulation",
    "openglrenderer",
    "adreno",
    "gralloc",
    "bufferqueue",
    "surfacecontrol",
    "choreographer",
    "viewrootimpl",
    "inputtransport",
    "inputmethod",
    "insetscontroller",
    "imetracker",
    "windowonbackdispatcher",
    "chromium",
    "cr_",
];

pub fn is_non_game_logcat_line(line: &str) -> bool {
    // Standard Android threadtime format:
    // "MM-DD HH:MM:SS.mmm  PID  TID L TAG: message"
    let mut parts = line.split_whitespace();
    let Some(date) = parts.next() else {
        return false;
    };
    let Some(time) = parts.next() else {
        return false;
    };
    if date.len() != 5 || !date.contains('-') || !time.contains(':') {
        return false;
    }
    let Some(_pid) = parts.next() else {
        return false;
    };
    let Some(_tid) = parts.next() else {
        return false;
    };
    let Some(level) = parts.next() else {
        return false;
    };
    if level.len() != 1 || !matches!(level, "V" | "D" | "I" | "W" | "E" | "F") {
        return false;
    }
    let Some(raw_tag) = parts.next() else {
        return false;
    };
    let tag = raw_tag.trim_end_matches(':').to_ascii_lowercase();
    if tag.is_empty() {
        return false;
    }
    IGNORED_LOGCAT_TAG_PREFIXES
        .iter()
        .any(|prefix| tag == *prefix || tag.starts_with(prefix))
}

/// Scans candidate log lines from newest to oldest, returning:
/// - The newest actionable error (`action != Ignore`) immediately if present.
/// - Otherwise the newest join-progress line (`game_join_loadtime` / `Replicator created`).
pub fn scan_lines_for_best_match(source: &str, lines: &[String]) -> Option<LogMatch> {
    let is_logcat = source == "logcat";
    let mut best_join: Option<LogMatch> = None;
    for line in lines.iter().rev() {
        if is_ignored_grep_line(line) {
            continue;
        }
        if is_logcat && is_non_game_logcat_line(line) {
            continue;
        }
        let c = classify_log_line(line);
        if c.action != ErrorAction::Ignore {
            return Some(LogMatch {
                source: source.to_string(),
                raw: line.clone(),
                classification: c,
                is_joined: is_joined_line(line),
            });
        }
        if best_join.is_none() && is_joined_line(line) {
            best_join = Some(LogMatch {
                source: source.to_string(),
                raw: line.clone(),
                classification: c,
                is_joined: true,
            });
        }
    }
    best_join
}

/// Evaluates game log matches and logcat lines WITHOUT short-circuiting logcat
/// on join-progress lines (the exact bug that hid Error Code 256 in v11).
pub fn select_best_match(
    game_log_matches: &[LogMatch],
    logcat_lines: &[String],
) -> Option<LogMatch> {
    let mut best_join: Option<LogMatch> = None;

    for m in game_log_matches {
        if m.classification.action != ErrorAction::Ignore {
            return Some(m.clone());
        }
        if best_join.is_none() && m.is_joined {
            best_join = Some(m.clone());
        }
    }

    if let Some(lc_match) = scan_lines_for_best_match("logcat", logcat_lines) {
        if lc_match.classification.action != ErrorAction::Ignore {
            return Some(lc_match);
        }
        if best_join.is_none() && lc_match.is_joined {
            best_join = Some(lc_match);
        }
    }

    best_join
}

/// Scans game log files (filtered by `mtime >= min_epoch_sec`) and always checks logcat
/// unless an actionable error (`action != Ignore`) was already found in a game log.
pub fn inspect_clone_logs(
    log_paths: &[PathBuf],
    min_epoch_sec: u64,
    logcat_lines: &[String],
) -> Option<LogMatch> {
    let mut file_matches = Vec::new();
    for path in log_paths {
        let p_str = path.to_string_lossy();
        if is_excluded_log_path(&p_str) {
            continue;
        }
        if min_epoch_sec > 0 && mtime_sec(path) < min_epoch_sec {
            continue;
        }
        if let Ok(Some(lines)) = read_tail_lines(path, 1_500, 512 * 1024) {
            if let Some(m) = scan_lines_for_best_match(&p_str, &lines) {
                if m.classification.action != ErrorAction::Ignore {
                    return Some(m);
                }
                file_matches.push(m);
            }
        }
    }
    select_best_match(&file_matches, logcat_lines)
}
