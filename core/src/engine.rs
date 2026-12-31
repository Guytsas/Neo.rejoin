use crate::error_catalog::{
    self, Classification, ErrorAction, ErrorKind, CRASH_DEFAULT, FREEZE_ANR, FREEZE_CPU,
    LAUNCH_ERROR, LOAD_TIMEOUT, PKG_MISSING, POPUP_GENERIC,
};
use crate::event_log::{CoreEvent, EventRing};
use crate::log_reader::{self, discover_logs_in_roots, inspect_clone_logs, read_tail_lines};
use crate::popup::{detect_popup_for_clone, RgbaImage};
use crate::state::{ClonePhase, CloneSession};
use crate::sys;
use crate::task_parser::{self, is_covered, parse_all_tasks, parse_focused, TaskInfo};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

const LOW_RAM_STREAK: u32 = 3;
const RESET_STORM_LIMIT: usize = 3;
const MIN_LAUNCH_INTERVAL_MS: u64 = 12_000;
const RAM_RESET_WINDOW_MS: u64 = 1_800_000;
const RING_CAP: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    pub place_id: String,
    pub pkgs: Vec<String>,
    #[serde(default)]
    pub grid: bool,
    #[serde(default = "default_load_max_min")]
    pub load_max_min: u32,
    #[serde(default = "default_true")]
    pub popup: bool,
    #[serde(default = "default_flip_sec")]
    pub flip_sec: u32,
    #[serde(default = "default_screen_w")]
    pub screen_w: i32,
    #[serde(default = "default_screen_h")]
    pub screen_h: i32,
    #[serde(default)]
    pub status_bar_h: i32,
    #[serde(default = "default_cache_dir")]
    pub cache_dir: String,
}

fn default_load_max_min() -> u32 {
    10
}
fn default_true() -> bool {
    true
}
fn default_flip_sec() -> u32 {
    60
}
fn default_screen_w() -> i32 {
    1280
}
fn default_screen_h() -> i32 {
    720
}
fn default_cache_dir() -> String {
    "/data/local/tmp/neorejoin-cache".to_string()
}

/// Commands accepted on stdin as single-line JSON objects.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum DaemonCommand {
    Start { config: DaemonConfig },
    Stop,
    RetryNow { pkg: String },
    ReloadConfig { config: DaemonConfig },
    Diagnose { pkg: String },
    NetworkState { online: bool },
    InstalledPkgs { pkgs: Vec<String> },
}

#[derive(Debug, Default)]
pub struct SystemSnapshot {
    pub epoch_sec: u64,
    pub focused: String,
    pub anr_text: String,
    pub pids: HashMap<String, String>,
    pub pids_valid: bool,
    pub cpu_ticks: HashMap<String, i64>,
    pub tasks: HashMap<String, TaskInfo>,
    pub free_ram_pct: u32,
}

pub struct Engine<F>
where
    F: FnMut(&CoreEvent),
{
    emit: F,
    start_instant: Instant,
    config: Option<DaemonConfig>,
    sessions: Vec<CloneSession>,
    running: bool,
    online: bool,
    was_offline: bool,
    installed_filter: Option<HashSet<String>>,
    prev_cpu: Option<(u64, u64)>,
    last_cpu_percent: i32,
    low_ram_count: u32,
    ram_reset_times_ms: VecDeque<u64>,
    ring: EventRing,
}

impl<F> Engine<F>
where
    F: FnMut(&CoreEvent),
{
    pub fn new(emit: F) -> Self {
        Self {
            emit,
            start_instant: Instant::now(),
            config: None,
            sessions: Vec::new(),
            running: false,
            online: true,
            was_offline: false,
            installed_filter: None,
            prev_cpu: None,
            last_cpu_percent: -1,
            low_ram_count: 0,
            ram_reset_times_ms: VecDeque::new(),
            ring: EventRing::new(RING_CAP),
        }
    }

    fn now_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }

    fn emit_event(&mut self, ev: CoreEvent) {
        (self.emit)(&ev);
        self.ring.push(ev);
    }

    fn emit_log(&mut self, msg: impl Into<String>) {
        self.emit_event(CoreEvent::simple(sys::now_unix_sec(), "log", msg));
    }

    fn emit_clone_log(&mut self, pkg: &str, phase: ClonePhase, msg: impl Into<String>) {
        self.emit_event(CoreEvent::clone_log(sys::now_unix_sec(), pkg, phase, msg));
    }

    fn emit_status(&mut self, s: &CloneSession, free_ram_pct: u32) {
        let mut ev = CoreEvent::simple(sys::now_unix_sec(), "status_update", "");
        ev.pkg = Some(s.pkg.clone());
        ev.phase = Some(s.phase);
        ev.status = Some(s.display_status());
        ev.rejoins = Some(s.rejoins);
        ev.total_fails = Some(s.total_fails);
        ev.consecutive_fails = Some(s.consecutive_fails);
        ev.kind = Some(s.last_error_kind);
        ev.code = Some(s.last_error_code);
        ev.next_retry_at_ms = Some(s.next_retry_at_ms);
        ev.cpu_percent = Some(self.last_cpu_percent);
        ev.free_ram_pct = Some(free_ram_pct);
        ev.detail = None;
        self.emit_event(ev);
    }

    fn is_pkg_installed(&self, pkg: &str) -> bool {
        match &self.installed_filter {
            Some(set) => set.contains(pkg),
            None => true,
        }
    }

    fn handle_command(&mut self, cmd: DaemonCommand) -> bool {
        match cmd {
            DaemonCommand::Start { config } => {
                self.start_session(config);
                true
            }
            DaemonCommand::Stop => {
                self.stop_all();
                false
            }
            DaemonCommand::RetryNow { pkg } => {
                let now_ms = self.now_ms();
                if let Some(pos) = self.sessions.iter().position(|s| s.pkg == pkg) {
                    self.sessions[pos].request_manual_retry(now_ms);
                    let snap_phase = self.sessions[pos].phase;
                    let clone_snapshot = self.sessions[pos].clone();
                    self.emit_clone_log(&pkg, snap_phase, "Yêu cầu thử lại thủ công");
                    let ram = sys::read_free_ram_pct();
                    self.emit_status(&clone_snapshot, ram);
                }
                true
            }
            DaemonCommand::ReloadConfig { config } => {
                self.config = Some(config);
                self.emit_log("Đã cập nhật cấu hình daemon");
                true
            }
            DaemonCommand::Diagnose { pkg } => {
                let idx = self
                    .sessions
                    .iter()
                    .position(|s| s.pkg == pkg)
                    .unwrap_or(0);
                let total = self.sessions.len().max(1);
                let cache_dir = self
                    .config
                    .as_ref()
                    .map(|c| c.cache_dir.clone())
                    .unwrap_or_else(default_cache_dir);
                let diag = build_diagnostic(&pkg, idx, total, Path::new(&cache_dir));
                let mut ev = CoreEvent::simple(sys::now_unix_sec(), "diag_result", "");
                ev.pkg = Some(pkg);
                ev.detail = None;
                ev.payload = Some(diag);
                self.emit_event(ev);
                true
            }
            DaemonCommand::NetworkState { online } => {
                self.online = online;
                true
            }
            DaemonCommand::InstalledPkgs { pkgs } => {
                self.installed_filter = Some(pkgs.into_iter().collect());
                true
            }
        }
    }

    fn start_session(&mut self, cfg: DaemonConfig) {
        if !sys::is_digits(&cfg.place_id) {
            self.emit_event(CoreEvent::simple(
                sys::now_unix_sec(),
                "error",
                "Thiếu hoặc sai place_id",
            ));
            return;
        }
        let mut seen_pkgs = HashSet::new();
        let valid_pkgs: Vec<String> = cfg
            .pkgs
            .iter()
            .filter(|p| sys::is_valid_pkg(p) && seen_pkgs.insert((*p).clone()))
            .cloned()
            .collect();
        if valid_pkgs.is_empty() {
            self.emit_event(CoreEvent::simple(
                sys::now_unix_sec(),
                "error",
                "Danh sách clone rỗng hoặc không hợp lệ",
            ));
            return;
        }

        let _ = fs::create_dir_all(&cfg.cache_dir);
        let now_ms = self.now_ms();
        let pkg_missing = Classification::from_static(&PKG_MISSING);

        self.sessions.clear();
        self.low_ram_count = 0;
        self.was_offline = false;
        self.running = true;

        let mut to_stop = Vec::new();
        for (i, pkg) in valid_pkgs.iter().enumerate() {
            let mut s = CloneSession::new(pkg.clone(), i);
            if !self.is_pkg_installed(pkg) {
                let outcome = s.record_error(&pkg_missing, now_ms);
                self.emit_clone_log(pkg, s.phase, outcome.log_message);
            } else {
                to_stop.push(pkg.clone());
                self.emit_clone_log(
                    pkg,
                    s.phase,
                    format!("Bắt đầu phiên giám sát Rust core (placeId={})", cfg.place_id),
                );
            }
            self.sessions.push(s);
        }

        for pkg in &to_stop {
            sys::am_force_stop(pkg);
        }

        let ram = sys::read_free_ram_pct();
        let clones = self.sessions.clone();
        for s in &clones {
            self.emit_status(s, ram);
        }

        self.config = Some(DaemonConfig {
            pkgs: valid_pkgs,
            ..cfg
        });
        let mut started = CoreEvent::simple(
            sys::now_unix_sec(),
            "daemon_started",
            format!(
                "neorejoin-core đang chạy ({} enum ConnectionError)",
                error_catalog::official_count()
            ),
        );
        started.payload = Some(serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "official_enum_count": error_catalog::official_count(),
            "pkg_count": self.sessions.len(),
        }));
        self.emit_event(started);
    }

    fn stop_all(&mut self) {
        self.running = false;
        if let Some(cfg) = &self.config {
            for pkg in &cfg.pkgs {
                sys::am_force_stop(pkg);
            }
        }
        self.sessions.clear();
        self.emit_event(CoreEvent::simple(
            sys::now_unix_sec(),
            "daemon_stopped",
            "Đã dừng giám sát và tắt Roblox",
        ));
    }

    fn update_cpu(&mut self, cpu_line: &str) {
        if let Some((total, idle)) = sys::parse_cpu_stat_line(cpu_line) {
            if let Some((prev_t, prev_i)) = self.prev_cpu {
                if total > prev_t {
                    let dt = total - prev_t;
                    let di = idle.saturating_sub(prev_i);
                    let pct = ((dt.saturating_sub(di)).saturating_mul(100)) / dt;
                    self.last_cpu_percent = pct.min(100) as i32;
                }
            }
            self.prev_cpu = Some((total, idle));
        }
    }

    fn capture_snapshot(&mut self, pkgs: &[String], include_tasks: bool) -> SystemSnapshot {
        let mut snap = SystemSnapshot {
            epoch_sec: sys::now_unix_sec(),
            free_ram_pct: sys::read_free_ram_pct(),
            ..SystemSnapshot::default()
        };

        // 1. Fast CPU + PID snapshot (never shares timeout with slow dumpsys calls)
        let mut fast_cmd = String::from(
            "echo __CPU__; head -n 1 /proc/stat 2>/dev/null; echo __PIDS__",
        );
        for p in pkgs {
            if sys::is_valid_pkg(p) {
                fast_cmd.push_str(&format!("; echo \"P:{p}:$(pidof {p} 2>/dev/null)\""));
            }
        }
        if let Some(out) = sys::run_shell_timeout_checked(&fast_cmd, 5_000) {
            let mut section = "";
            let mut saw_pids_marker = false;
            for line in out.lines() {
                match line {
                    "__CPU__" | "__PIDS__" => {
                        section = line;
                        if line == "__PIDS__" {
                            saw_pids_marker = true;
                        }
                        continue;
                    }
                    _ => {}
                }
                match section {
                    "__CPU__" => self.update_cpu(line),
                    "__PIDS__" => {
                        if let Some(rest) = line.strip_prefix("P:") {
                            if let Some((pkg, raw_pid)) = rest.split_once(':') {
                                if let Some(first_pid) = raw_pid.split_whitespace().next() {
                                    if sys::is_digits(first_pid) {
                                        snap.pids.insert(pkg.to_string(), first_pid.to_string());
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            snap.pids_valid = saw_pids_marker;
        }

        // 2. Window focus, ANR, and optional task bounds (isolated timeout)
        let mut wm_cmd = String::from(
            "echo __WIN__; dumpsys window 2>/dev/null | grep -E 'mCurrentFocus|mFocusedApp|Application Not Responding: '",
        );
        if include_tasks {
            wm_cmd.push_str("; echo __STK__; am stack list 2>/dev/null");
            wm_cmd.push_str("; echo __DMP__; dumpsys activity activities 2>/dev/null | grep -E 'Task\\{|bounds=|mBounds=|topActivity=|realActivity=|mVisible=|visible='");
        }
        if let Some(wm_out) = sys::run_shell_timeout_checked(&wm_cmd, sys::DEFAULT_CMD_TIMEOUT_MS) {
            let mut section = "";
            let mut win_buf = String::new();
            let mut stk_buf = String::new();
            let mut dmp_buf = String::new();

            for line in wm_out.lines() {
                match line {
                    "__WIN__" | "__STK__" | "__DMP__" => {
                        section = line;
                        continue;
                    }
                    _ => {}
                }
                match section {
                    "__WIN__" => {
                        win_buf.push_str(line);
                        win_buf.push('\n');
                    }
                    "__STK__" => {
                        stk_buf.push_str(line);
                        stk_buf.push('\n');
                    }
                    "__DMP__" => {
                        dmp_buf.push_str(line);
                        dmp_buf.push('\n');
                    }
                    _ => {}
                }
            }

            snap.focused = parse_focused(&win_buf);
            snap.anr_text = win_buf;

            if include_tasks {
                snap.tasks = parse_all_tasks(pkgs, &stk_buf, &dmp_buf);
            }
        }

        for (pkg, pid) in &snap.pids {
            if let Some(ticks) = sys::read_proc_stat_ticks(pid) {
                snap.cpu_ticks.insert(pkg.clone(), ticks);
            }
        }

        snap
    }

    fn handle_failure(
        &mut self,
        idx: usize,
        c: &Classification,
        source: &str,
        raw: &str,
        now_ms: u64,
    ) {
        let pkg = self.sessions[idx].pkg.clone();
        let pre_shot = self.sessions[idx].popup_shot.take();

        if c.kind != ErrorKind::Crash && c.code != PKG_MISSING.code {
            sys::am_force_stop(&pkg);
        }

        let outcome = self.sessions[idx].record_error(c, now_ms);
        let s = self.sessions[idx].clone();
        let tag = c.display_tag();
        let discord_text = if outcome.paused {
            format!("{pkg} tạm dừng ({tag}: {}). Kiểm tra tài khoản/thiết bị.", c.label_vi)
        } else {
            format!("{pkg} {tag} ({}), đang vào lại", c.label_vi)
        };

        let mut ev = CoreEvent::simple(sys::now_unix_sec(), "error_detected", outcome.log_message);
        ev.pkg = Some(pkg);
        ev.phase = Some(s.phase);
        ev.source = Some(source.to_string());
        ev.code = Some(c.code);
        ev.enum_name = Some(c.enum_name.clone());
        ev.kind = Some(c.kind);
        ev.action = Some(c.action);
        ev.retry_in_sec = Some(outcome.retry_in_sec);
        ev.status = Some(s.display_status());
        ev.raw = if raw.is_empty() {
            None
        } else {
            Some(raw.to_string())
        };
        ev.rejoins = Some(s.rejoins);
        ev.total_fails = Some(s.total_fails);
        ev.consecutive_fails = Some(s.consecutive_fails);
        ev.next_retry_at_ms = Some(s.next_retry_at_ms);
        ev.cpu_percent = Some(self.last_cpu_percent);
        ev.notify_discord = Some(true);
        ev.discord_text = Some(discord_text);
        ev.screenshot = pre_shot;
        self.emit_event(ev);
    }

    fn check_popup(
        &mut self,
        idx: usize,
        snap: &SystemSnapshot,
        cfg: &DaemonConfig,
        now_ms: u64,
    ) -> Option<bool> {
        if !cfg.popup {
            return Some(false);
        }
        let s = &self.sessions[idx];
        if s.phase == ClonePhase::Loading && now_ms.saturating_sub(s.opened_at_ms) < 25_000 {
            return None;
        }
        let ti = snap.tasks.get(&s.pkg)?;
        if !ti.has_bounds {
            return None;
        }
        let total = self.sessions.len();
        let clone_index = s.index;
        let pkg = s.pkg.clone();
        let shot_path = Path::new(&cfg.cache_dir).join("s.png");

        let scan_now = |task: &TaskInfo| -> Option<bool> {
            if !sys::screencap_png(&shot_path) {
                return None;
            }
            let img = RgbaImage::decode_png_file(&shot_path).ok()?;
            let res = detect_popup_for_clone(
                &img,
                task.left,
                task.top,
                task.right,
                task.bottom,
                clone_index,
                total,
            );
            if res.matched {
                let keep = Path::new(&cfg.cache_dir).join(format!("p_{pkg}.png"));
                let _ = fs::remove_file(&keep);
                if fs::rename(&shot_path, &keep).is_ok() {
                    return Some(true);
                }
            } else {
                let _ = fs::remove_file(&shot_path);
            }
            Some(res.matched)
        };

        let screen_area = (cfg.screen_w.max(1) as i64) * (cfg.screen_h.max(1) as i64);
        let ti_is_partial = ti.area() * 10 < screen_area * 9;
        let can_scan_directly = snap.focused == pkg
            || ((cfg.grid || ti_is_partial) && !is_covered(&pkg, ti, &snap.tasks));
        let result = if can_scan_directly {
            scan_now(ti)
        } else if cfg.flip_sec > 0
            && !snap.focused.is_empty()
            && now_ms.saturating_sub(self.sessions[idx].flip_at_ms)
                >= if self.sessions[idx].popup_at_ms != 0 {
                    8_000
                } else {
                    (cfg.flip_sec as u64) * 1_000
                }
        {
            self.sessions[idx].flip_at_ms = now_ms;
            let top_pkg = snap.focused.clone();
            if sys::bring_to_front(&pkg) {
                thread::sleep(Duration::from_millis(1_200));
                let after = find_single_task(&pkg);
                let out = after.as_ref().filter(|t| t.has_bounds).and_then(scan_now);
                sys::bring_to_front(&top_pkg);
                out
            } else {
                None
            }
        } else {
            None
        };

        if result == Some(true) {
            let keep = Path::new(&cfg.cache_dir).join(format!("p_{pkg}.png"));
            if keep.exists() {
                self.sessions[idx].popup_shot = Some(keep.to_string_lossy().to_string());
            }
        }
        result
    }

    fn check_session(
        &mut self,
        idx: usize,
        snap: &SystemSnapshot,
        cfg: &DaemonConfig,
        load_max_ms: u64,
        now_ms: u64,
    ) {
        let elapsed = now_ms.saturating_sub(self.sessions[idx].opened_at_ms);
        if elapsed < 15_000 {
            return;
        }

        let pkg = self.sessions[idx].pkg.clone();
        if !snap.pids_valid {
            return;
        }
        let Some(pid) = snap.pids.get(&pkg).cloned() else {
            match sys::pidof_checked(&pkg) {
                sys::PidCheck::Alive(live_pid) => {
                    self.sessions[idx].pid_miss_count = 0;
                    self.sessions[idx].pid = live_pid;
                    return;
                }
                sys::PidCheck::Unknown => {
                    return;
                }
                sys::PidCheck::Absent => {
                    self.sessions[idx].pid_miss_count =
                        self.sessions[idx].pid_miss_count.saturating_add(1);
                    if self.sessions[idx].pid_miss_count < 3 {
                        return;
                    }
                }
            }
            let crash = Classification::from_static(&CRASH_DEFAULT);
            self.handle_failure(idx, &crash, "proc", "PID disappeared (confirmed)", now_ms);
            return;
        };
        self.sessions[idx].pid_miss_count = 0;
        self.sessions[idx].pid = pid.clone();

        // 1. Visual disconnect popup check
        match self.check_popup(idx, snap, cfg, now_ms) {
            Some(true) => {
                if self.sessions[idx].popup_at_ms == 0 {
                    self.sessions[idx].popup_at_ms = now_ms;
                    let phase = self.sessions[idx].phase;
                    self.emit_clone_log(&pkg, phase, "Thấy bảng lỗi trên màn hình, chờ xác nhận 8s");
                } else if now_ms.saturating_sub(self.sessions[idx].popup_at_ms) >= 8_000 {
                    let pop = Classification::from_static(&POPUP_GENERIC);
                    self.handle_failure(idx, &pop, "popup", "Disconnect dialog detected", now_ms);
                    return;
                }
            }
            Some(false) => {
                self.sessions[idx].popup_at_ms = 0;
            }
            None => {}
        }

        // 2. Game logs + logcat check (never short-circuits logcat on join-progress lines)
        let refresh_interval = if self.sessions[idx].phase == ClonePhase::Loading {
            15_000
        } else {
            45_000
        };
        if self.sessions[idx].log_at_ms == 0
            || now_ms.saturating_sub(self.sessions[idx].log_at_ms) > refresh_interval
        {
            self.sessions[idx].log_at_ms = now_ms;
            let disc = discover_pkg_logs(&pkg, 5);
            self.sessions[idx].cached_log_paths = disc
                .active_game_logs
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect();
        }
        let log_paths: Vec<PathBuf> = self.sessions[idx]
            .cached_log_paths
            .iter()
            .map(PathBuf::from)
            .collect();
        let min_epoch = self.sessions[idx].epoch_sec;
        let logcat_lines = sys::read_logcat_lines(&pid);
        let best_match = inspect_clone_logs(&log_paths, min_epoch, &logcat_lines);

        let joined = best_match.as_ref().is_some_and(|m| m.is_joined);
        match best_match {
            Some(m) if m.classification.action != ErrorAction::Ignore => {
                let c = m.classification;
                let grace_ms = if c.action == ErrorAction::PauseWarn {
                    0
                } else if c.kind == ErrorKind::ServerClosed || c.code == 276 || c.code == 278 {
                    3_000
                } else if c.kind == ErrorKind::LoadError {
                    5_000
                } else {
                    10_000
                };
                if self.sessions[idx].lost_at_ms == 0 || self.sessions[idx].lost_code != c.code {
                    self.sessions[idx].lost_at_ms = now_ms;
                    self.sessions[idx].lost_code = c.code;
                    let phase = self.sessions[idx].phase;
                    let src = short_source(&m.source);
                    let snip = short_snippet(&m.raw, 120);
                    let msg = if snip.is_empty() {
                        format!("Phát hiện {} [{}] ({src})", c.display_tag(), c.enum_name)
                    } else {
                        format!("Phát hiện {} [{}] ({src}): {snip}", c.display_tag(), c.enum_name)
                    };
                    self.emit_clone_log(&pkg, phase, msg);
                }
                if now_ms.saturating_sub(self.sessions[idx].lost_at_ms) >= grace_ms {
                    self.handle_failure(idx, &c, &m.source, &m.raw, now_ms);
                }
                return;
            }
            _ => {
                self.sessions[idx].lost_at_ms = 0;
                self.sessions[idx].lost_code = 0;
            }
        }

        // 3. LOADING -> RUNNING transition / load timeout
        if matches!(
            self.sessions[idx].phase,
            ClonePhase::Loading | ClonePhase::Launching
        ) {
            if joined && elapsed > 30_000 {
                if self.sessions[idx].mark_running(now_ms) {
                    self.emit_clone_log(&pkg, ClonePhase::Running, "Đã vào game ổn định");
                }
                return;
            }
            if elapsed >= load_max_ms {
                let lt = Classification::from_static(&LOAD_TIMEOUT);
                self.handle_failure(idx, &lt, "timer", "Load timeout exceeded", now_ms);
                return;
            }
            if elapsed >= load_max_ms.min(240_000) && self.sessions[idx].mark_running(now_ms) {
                self.emit_clone_log(&pkg, ClonePhase::Running, "Đã vào game ổn định");
            }
            return;
        }

        // 4. ANR & CPU stall checks once stabilized
        if elapsed < load_max_ms {
            return;
        }
        let anr_marker = format!("Application Not Responding: {pkg}");
        if snap.anr_text.contains(&anr_marker) {
            self.sessions[idx].anr_count = self.sessions[idx].anr_count.saturating_add(1);
        } else {
            self.sessions[idx].anr_count = 0;
        }
        if self.sessions[idx].anr_count >= 12 {
            let anr = Classification::from_static(&FREEZE_ANR);
            self.handle_failure(idx, &anr, "anr", &anr_marker, now_ms);
            return;
        }

        if let Some(&ticks) = snap.cpu_ticks.get(&pkg) {
            let prev = self.sessions[idx].cpu_ticks;
            if prev >= 0 && ticks.saturating_sub(prev) < 5 {
                self.sessions[idx].still_count = self.sessions[idx].still_count.saturating_add(1);
            } else {
                self.sessions[idx].still_count = 0;
            }
            self.sessions[idx].cpu_ticks = ticks;
            if self.sessions[idx].still_count >= 24 {
                let freeze = Classification::from_static(&FREEZE_CPU);
                self.handle_failure(idx, &freeze, "proc_stat", "CPU ticks stalled", now_ms);
            }
        }
    }

    fn open_session(
        &mut self,
        idx: usize,
        cfg: &DaemonConfig,
        total: usize,
        snap: &SystemSnapshot,
    ) {
        let now_ms = self.now_ms();
        let pkg = self.sessions[idx].pkg.clone();
        let clone_index = self.sessions[idx].index;

        if let Some(old_shot) = self.sessions[idx].popup_shot.take() {
            let _ = fs::remove_file(old_shot);
        }

        let top = snap.focused.clone();
        let is_self_or_clone = top == "vn.neorejoin" || cfg.pkgs.iter().any(|p| p == &top);
        let playing = if !cfg.grid && !top.is_empty() && !is_self_or_clone {
            snap.tasks.get(&top).is_some_and(|ti| {
                if !ti.has_bounds {
                    return false;
                }
                let area = ti.area();
                let screen = (cfg.screen_w.max(1) as i64) * (cfg.screen_h.max(1) as i64);
                area * 10 >= screen * 7
            })
        } else {
            false
        };

        let epoch = if snap.epoch_sec > 0 {
            snap.epoch_sec
        } else {
            sys::now_unix_sec()
        };
        self.sessions[idx].mark_opening(now_ms, epoch);
        self.emit_status(&self.sessions[idx].clone(), snap.free_ram_pct);

        // Guard against spawning a second conflicting Roblox tab/activity on an already-live clone.
        if matches!(sys::pidof_checked(&pkg), sys::PidCheck::Alive(_)) {
            sys::am_force_stop(&pkg);
            thread::sleep(Duration::from_millis(500));
        }

        let out = sys::am_start_place(&pkg, &cfg.place_id, cfg.grid);
        if out.contains("Error:") || out.contains("Exception") || out.contains("does not exist") {
            let launch_err = Classification::from_static(&LAUNCH_ERROR);
            self.emit_clone_log(
                &pkg,
                ClonePhase::Launching,
                format!("Lỗi mở game: {}", out.replace('\n', " ")),
            );
            self.handle_failure(idx, &launch_err, "am_start", &out, self.now_ms());
            return;
        }

        self.sessions[idx].mark_loading();
        let ram = sys::read_free_ram_pct();
        self.emit_clone_log(&pkg, ClonePhase::Loading, format!("Mở game (RAM trống {ram}%)"));

        if cfg.grid {
            let mut found = None;
            for attempt in 0..3 {
                thread::sleep(Duration::from_millis(if attempt == 0 { 2_500 } else { 1_500 }));
                if let Some(ti) = find_single_task(&pkg) {
                    if sys::is_digits(&ti.task_id) {
                        found = Some(ti);
                        break;
                    }
                }
            }
            if let Some(ti) = found {
                let top_offset = cfg.status_bar_h.max(0);
                let usable_h = (cfg.screen_h - top_offset).max(200);
                let cols = ((total as f64).sqrt().ceil() as usize).max(1);
                let rows = total.div_ceil(cols).max(1);
                let cell_w = cfg.screen_w.max(200) / (cols as i32);
                let cell_h = usable_h / (rows as i32);
                let left = ((clone_index % cols) as i32) * cell_w;
                let top_y = top_offset + ((clone_index / cols) as i32) * cell_h;
                sys::am_task_resize(&ti.task_id, left, top_y, left + cell_w, top_y + cell_h);
            }
        } else if playing {
            thread::sleep(Duration::from_millis(1_500));
        }

        if playing {
            sys::bring_to_front(&top);
        }
    }

    fn tick(&mut self) {
        if !self.running {
            return;
        }
        let Some(cfg) = self.config.clone() else {
            return;
        };

        let mut hb = CoreEvent::simple(sys::now_unix_sec(), "heartbeat", "");
        hb.detail = None;
        hb.cpu_percent = Some(self.last_cpu_percent);
        self.emit_event(hb);

        if !self.online {
            if !self.was_offline {
                self.was_offline = true;
                self.emit_log("Mất kết nối mạng máy — tạm chờ, không tắt clone");
                let ram = sys::read_free_ram_pct();
                let mut updates = Vec::new();
                for s in &mut self.sessions {
                    if s.phase != ClonePhase::Paused {
                        s.status_text = "Đang chờ mạng".to_string();
                        updates.push(s.clone());
                    }
                }
                for s in updates {
                    self.emit_clone_log(&s.pkg, s.phase, "Mất mạng thiết bị, tạm dừng đếm lỗi");
                    self.emit_status(&s, ram);
                }
            }
            return;
        } else if self.was_offline {
            self.was_offline = false;
            self.emit_log("Đã có mạng trở lại, tiếp tục giám sát");
        }

        let now_ms = self.now_ms();
        let free_ram = sys::read_free_ram_pct();
        if free_ram < 8 {
            self.low_ram_count = self.low_ram_count.saturating_add(1);
        } else {
            self.low_ram_count = 0;
        }

        if self.low_ram_count >= LOW_RAM_STREAK {
            while let Some(&front) = self.ram_reset_times_ms.front() {
                if now_ms.saturating_sub(front) > RAM_RESET_WINDOW_MS {
                    self.ram_reset_times_ms.pop_front();
                } else {
                    break;
                }
            }
            self.ram_reset_times_ms.push_back(now_ms);
            let why = format!("tràn RAM hệ thống (còn {free_ram}%)");
            if self.ram_reset_times_ms.len() >= RESET_STORM_LIMIT {
                let mut rb = CoreEvent::simple(sys::now_unix_sec(), "reboot_request", &why);
                rb.notify_discord = Some(true);
                rb.discord_text = Some(format!("Yêu cầu khởi động lại máy: {why}"));
                self.emit_event(rb);
                self.low_ram_count = 0;
                return;
            }
            let mut ev = CoreEvent::simple(
                sys::now_unix_sec(),
                "ram_reset",
                format!("Giải phóng RAM: {why}"),
            );
            ev.free_ram_pct = Some(free_ram);
            ev.notify_discord = Some(true);
            ev.discord_text = Some(format!("Giải phóng RAM toàn máy: {why}"));
            self.emit_event(ev);

            sys::clear_caches_and_drop(&cfg.pkgs);
            for s in &mut self.sessions {
                if let Some(shot) = s.popup_shot.take() {
                    let _ = fs::remove_file(shot);
                }
                if s.phase != ClonePhase::Paused {
                    s.phase = ClonePhase::Queued;
                    s.next_retry_at_ms = now_ms;
                    s.status_text = "Đang chờ vào lại (RAM thấp)".to_string();
                }
            }
            self.low_ram_count = 0;
            return;
        }

        let need_tasks = cfg.popup || cfg.grid;
        let snap = self.capture_snapshot(&cfg.pkgs, need_tasks);
        let load_max_ms = (cfg.load_max_min.max(2) as u64) * 60_000;

        for idx in 0..self.sessions.len() {
            let pkg = self.sessions[idx].pkg.clone();
            if let Some(msg) = self.sessions[idx].tick_timers(now_ms) {
                let phase = self.sessions[idx].phase;
                self.emit_clone_log(&pkg, phase, msg);
            }
            let phase = self.sessions[idx].phase;
            if matches!(
                phase,
                ClonePhase::Launching | ClonePhase::Loading | ClonePhase::Running
            ) {
                self.check_session(idx, &snap, &cfg, load_max_ms, now_ms);
            }
            let cloned = self.sessions[idx].clone();
            self.emit_status(&cloned, snap.free_ram_pct);
        }

        let total = self.sessions.len();
        for idx in 0..total {
            if self.sessions[idx].phase != ClonePhase::Queued {
                continue;
            }
            let since_last = self
                .now_ms()
                .saturating_sub(self.sessions[idx].last_launch_attempt_at_ms);
            if self.sessions[idx].last_launch_attempt_at_ms > 0
                && since_last < MIN_LAUNCH_INTERVAL_MS
            {
                continue;
            }
            let ram_now = sys::read_free_ram_pct();
            if ram_now < 8 && self.sessions[idx].index != 0 {
                self.sessions[idx].status_text = format!("Chờ đủ RAM ({ram_now}%)");
                let cloned = self.sessions[idx].clone();
                self.emit_status(&cloned, ram_now);
                continue;
            }
            let pkg = self.sessions[idx].pkg.clone();
            if !self.is_pkg_installed(&pkg) {
                let missing = Classification::from_static(&PKG_MISSING);
                self.handle_failure(idx, &missing, "pm", "Package uninstalled", self.now_ms());
                continue;
            }
            self.open_session(idx, &cfg, total, &snap);
            let cloned = self.sessions[idx].clone();
            self.emit_status(&cloned, ram_now);
            thread::sleep(Duration::from_millis(1_000));
        }
    }

    pub fn run_loop(&mut self, rx: Receiver<DaemonCommand>) {
        let mut next_tick = Instant::now();
        loop {
            while let Ok(cmd) = rx.try_recv() {
                if !self.handle_command(cmd) {
                    return;
                }
                next_tick = Instant::now();
            }

            if self.running && Instant::now() >= next_tick {
                self.tick();
                next_tick = Instant::now() + Duration::from_secs(5);
            }

            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(cmd) => {
                    if !self.handle_command(cmd) {
                        return;
                    }
                    next_tick = Instant::now();
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    if self.running {
                        self.stop_all();
                    }
                    return;
                }
            }
        }
    }
}

fn short_source(source: &str) -> &str {
    source.rsplit('/').next().unwrap_or(source)
}

fn short_snippet(raw: &str, max_chars: usize) -> String {
    let normalized = raw.replace(['\r', '\n'], " ");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut chars = trimmed.chars();
    for _ in 0..max_chars {
        match chars.next() {
            Some(ch) => out.push(ch),
            None => return out,
        }
    }
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

pub fn discover_pkg_logs(pkg: &str, limit: usize) -> log_reader::DiscoveredLogs {
    let primary = vec![
        PathBuf::from(format!("/data/data/{pkg}/files/appData/logs")),
        PathBuf::from(format!("/sdcard/Android/data/{pkg}/files/appData/logs")),
    ];
    let fallback = vec![
        PathBuf::from(format!("/data/data/{pkg}")),
        PathBuf::from(format!("/sdcard/Android/data/{pkg}")),
    ];
    discover_logs_in_roots(&primary, &fallback, limit)
}

pub fn find_single_task(pkg: &str) -> Option<TaskInfo> {
    let one = vec![pkg.to_string()];
    let stack = sys::run_shell_timeout("am stack list 2>/dev/null", 5_000);
    let mut map = parse_all_tasks(&one, &stack, "");
    if let Some(ti) = map.remove(pkg) {
        return Some(ti);
    }
    let dump = sys::run_shell_timeout(
        "dumpsys activity activities 2>/dev/null | grep -E 'Task\\{|bounds=|mBounds=|topActivity=|realActivity=|mVisible=|visible='",
        6_000,
    );
    task_parser::parse_all_tasks(&one, "", &dump).remove(pkg)
}

/// Runs full structured diagnostics for a single package (`neorejoin-core diag <pkg>`).
pub fn build_diagnostic(
    pkg: &str,
    clone_index: usize,
    total_clones: usize,
    cache_dir: &Path,
) -> serde_json::Value {
    let pid = sys::pidof(pkg);
    let task = find_single_task(pkg);
    let disc = discover_pkg_logs(pkg, 5);

    let active_paths: Vec<String> = disc
        .active_game_logs
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    let ignored_paths: Vec<String> = disc
        .ignored_paths
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();

    let mut last_log_tail: Vec<String> = Vec::new();
    let mut matches: Vec<serde_json::Value> = Vec::new();

    if let Some(first) = disc.active_game_logs.first() {
        if let Ok(Some(lines)) = read_tail_lines(first, 15, 256 * 1024) {
            last_log_tail = lines.clone();
            if let Some(m) =
                log_reader::scan_lines_for_best_match(&first.to_string_lossy(), &lines)
            {
                matches.push(serde_json::json!({
                    "source": m.source,
                    "raw": m.raw,
                    "code": m.classification.code,
                    "enum_name": m.classification.enum_name,
                    "kind": m.classification.kind,
                    "action": m.classification.action,
                }));
            }
        }
    }

    if let Some(ref p) = pid {
        let lc_lines = sys::read_logcat_lines(p);
        if let Some(m) = log_reader::scan_lines_for_best_match("logcat", &lc_lines) {
            matches.push(serde_json::json!({
                "source": m.source,
                "raw": m.raw,
                "code": m.classification.code,
                "enum_name": m.classification.enum_name,
                "kind": m.classification.kind,
                "action": m.classification.action,
            }));
        }
    }

    let _ = fs::create_dir_all(cache_dir);
    let shot_path = cache_dir.join("diag.png");
    let popup_scan = if sys::screencap_png(&shot_path) {
        let res = RgbaImage::decode_png_file(&shot_path).ok().map(|img| {
            let (l, t, r, b) = match &task {
                Some(ti) if ti.has_bounds => (ti.left, ti.top, ti.right, ti.bottom),
                _ => (0, 0, img.width as i32, img.height as i32),
            };
            detect_popup_for_clone(&img, l, t, r, b, clone_index, total_clones)
        });
        let _ = fs::remove_file(&shot_path);
        res
    } else {
        None
    };

    serde_json::json!({
        "pkg": pkg,
        "pid": pid,
        "task": task,
        "active_game_logs": active_paths,
        "ignored_binary_logs": ignored_paths,
        "last_log_tail": last_log_tail,
        "log_matches": matches,
        "popup_scan": popup_scan,
    })
}
