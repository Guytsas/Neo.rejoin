use crate::error_catalog::{compute_backoff_ms, Classification, ErrorAction, ErrorKind};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const FAIL_WINDOW_MS: u64 = 900_000; // 15 minutes
pub const PAUSE_COOLDOWN_MS: u64 = 600_000; // 10 minutes

/// Per-clone lifecycle state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ClonePhase {
    Queued,
    Launching,
    Loading,
    Running,
    Backoff,
    Paused,
}

/// Outcome returned when recording a confirmed failure on a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureOutcome {
    pub paused: bool,
    pub manual_review_only: bool,
    pub retry_in_sec: u64,
    pub status_text: String,
    pub log_message: String,
}

/// Independent state, counters, retry timers, and error window for a single Roblox clone.
#[derive(Debug, Clone)]
pub struct CloneSession {
    pub pkg: String,
    pub index: usize,

    pub phase: ClonePhase,
    pub status_text: String,
    pub last_error_kind: ErrorKind,
    pub last_error_code: i32,
    pub last_error_label: String,

    pub rejoins: u32,
    pub total_fails: u32,
    pub consecutive_fails: u32,
    pub next_retry_at_ms: u64,
    pub paused_until_ms: u64,
    pub manual_review_only: bool,

    pub opened_at_ms: u64,
    pub joined_at_ms: u64,
    pub last_launch_attempt_at_ms: u64,
    pub epoch_sec: u64,
    pub pid: String,
    pub pid_miss_count: u32,

    pub cpu_ticks: i64,
    pub still_count: u32,
    pub anr_count: u32,
    pub lost_at_ms: u64,
    pub lost_code: i32,
    pub popup_at_ms: u64,
    pub flip_at_ms: u64,
    pub log_at_ms: u64,
    pub cached_log_paths: Vec<String>,
    pub popup_shot: Option<String>,

    fail_times_ms: VecDeque<u64>,
}

impl CloneSession {
    pub fn new(pkg: impl Into<String>, index: usize) -> Self {
        Self {
            pkg: pkg.into(),
            index,
            phase: ClonePhase::Queued,
            status_text: "Đang chờ tới lượt".to_string(),
            last_error_kind: ErrorKind::None,
            last_error_code: 0,
            last_error_label: String::new(),
            rejoins: 0,
            total_fails: 0,
            consecutive_fails: 0,
            next_retry_at_ms: 0,
            paused_until_ms: 0,
            manual_review_only: false,
            opened_at_ms: 0,
            joined_at_ms: 0,
            last_launch_attempt_at_ms: 0,
            epoch_sec: 0,
            pid: String::new(),
            pid_miss_count: 0,
            cpu_ticks: -1,
            still_count: 0,
            anr_count: 0,
            lost_at_ms: 0,
            lost_code: 0,
            popup_at_ms: 0,
            flip_at_ms: 0,
            log_at_ms: 0,
            cached_log_paths: Vec::new(),
            popup_shot: None,
            fail_times_ms: VecDeque::new(),
        }
    }

    pub fn mark_opening(&mut self, now_ms: u64, epoch_sec: u64) {
        self.phase = ClonePhase::Launching;
        self.opened_at_ms = now_ms;
        self.joined_at_ms = 0;
        self.last_launch_attempt_at_ms = now_ms;
        self.epoch_sec = epoch_sec;
        self.pid_miss_count = 0;
        self.cpu_ticks = -1;
        self.still_count = 0;
        self.anr_count = 0;
        self.lost_at_ms = 0;
        self.lost_code = 0;
        self.popup_at_ms = 0;
        self.log_at_ms = 0;
        self.cached_log_paths.clear();
        self.status_text = "Đang mở game...".to_string();
    }

    pub fn mark_loading(&mut self) {
        self.phase = ClonePhase::Loading;
        self.status_text = "Đang tải game".to_string();
    }

    /// Transitions to RUNNING and resets transient error counters.
    /// Returns true if the phase actually transitioned into RUNNING.
    pub fn mark_running(&mut self, now_ms: u64) -> bool {
        if self.phase == ClonePhase::Running {
            return false;
        }
        self.phase = ClonePhase::Running;
        self.joined_at_ms = now_ms;
        self.consecutive_fails = 0;
        self.pid_miss_count = 0;
        self.last_error_kind = ErrorKind::None;
        self.last_error_code = 0;
        self.last_error_label.clear();
        self.status_text = "Đang chạy".to_string();
        true
    }

    pub fn request_manual_retry(&mut self, now_ms: u64) {
        self.manual_review_only = false;
        self.paused_until_ms = 0;
        self.next_retry_at_ms = now_ms;
        self.consecutive_fails = 0;
        self.pid_miss_count = 0;
        self.fail_times_ms.clear();
        self.lost_at_ms = 0;
        self.lost_code = 0;
        self.popup_at_ms = 0;
        self.phase = ClonePhase::Queued;
        self.status_text = "Đang chờ thử lại".to_string();
    }

    pub fn record_error(&mut self, c: &Classification, now_ms: u64) -> FailureOutcome {
        self.last_error_kind = c.kind;
        self.last_error_code = c.code;
        self.last_error_label = c.label_vi.clone();
        self.total_fails = self.total_fails.saturating_add(1);
        self.consecutive_fails = self.consecutive_fails.saturating_add(1);
        self.pid_miss_count = 0;
        self.lost_at_ms = 0;
        self.lost_code = 0;
        self.popup_at_ms = 0;

        while let Some(&front) = self.fail_times_ms.front() {
            if now_ms.saturating_sub(front) > FAIL_WINDOW_MS {
                self.fail_times_ms.pop_front();
            } else {
                break;
            }
        }
        self.fail_times_ms.push_back(now_ms);

        let tag = c.display_tag();

        if c.action == ErrorAction::PauseWarn {
            self.phase = ClonePhase::Paused;
            self.manual_review_only = true;
            self.paused_until_ms = 0;
            self.status_text = format!("Cần kiểm tra: {tag}");
            return FailureOutcome {
                paused: true,
                manual_review_only: true,
                retry_in_sec: 0,
                status_text: self.status_text.clone(),
                log_message: format!("DỪNG RIÊNG [{}] {}", c.enum_name, c.label_vi),
            };
        }

        let limit = c.max_retries.max(1);
        if (self.fail_times_ms.len() as u32) > limit || self.consecutive_fails > limit {
            self.phase = ClonePhase::Paused;
            self.manual_review_only = false;
            self.paused_until_ms = now_ms.saturating_add(PAUSE_COOLDOWN_MS);
            self.next_retry_at_ms = self.paused_until_ms;
            self.status_text = format!("Tạm nghỉ 10p: {tag}");
            return FailureOutcome {
                paused: true,
                manual_review_only: false,
                retry_in_sec: PAUSE_COOLDOWN_MS / 1_000,
                status_text: self.status_text.clone(),
                log_message: format!(
                    "TẠM NGHỈ 10p ({}/{}) [{}] {}",
                    self.consecutive_fails, limit, c.enum_name, c.label_vi
                ),
            };
        }

        let delay_ms = compute_backoff_ms(c, self.consecutive_fails);
        self.phase = ClonePhase::Backoff;
        self.rejoins = self.rejoins.saturating_add(1);
        self.next_retry_at_ms = now_ms.saturating_add(delay_ms);
        let sec = delay_ms.div_ceil(1_000).max(1);
        self.status_text = format!("Vào lại sau {sec}s: {tag}");
        FailureOutcome {
            paused: false,
            manual_review_only: false,
            retry_in_sec: sec,
            status_text: self.status_text.clone(),
            log_message: format!(
                "LỖI [{}] {} -> thử lại sau {}s (lần {}/{})",
                c.enum_name, c.label_vi, sec, self.consecutive_fails, limit
            ),
        }
    }

    /// Advances PAUSED cooldown and BACKOFF timers.
    /// Returns an optional log message if the phase transitioned to QUEUED.
    pub fn tick_timers(&mut self, now_ms: u64) -> Option<&'static str> {
        if self.phase == ClonePhase::Paused
            && !self.manual_review_only
            && self.paused_until_ms > 0
            && now_ms >= self.paused_until_ms
        {
            self.phase = ClonePhase::Queued;
            self.consecutive_fails = 0;
            self.fail_times_ms.clear();
            self.paused_until_ms = 0;
            self.next_retry_at_ms = now_ms;
            self.status_text = "Đang chờ vào lại".to_string();
            return Some("Hết thời gian tạm nghỉ, xếp hàng vào lại");
        }
        if self.phase == ClonePhase::Backoff {
            if now_ms >= self.next_retry_at_ms {
                self.phase = ClonePhase::Queued;
                self.status_text = "Đang chờ tới lượt".to_string();
                return Some("Hết thời gian chờ backoff, xếp hàng vào lại");
            }
            let rem = self.next_retry_at_ms.saturating_sub(now_ms).div_ceil(1_000).max(1);
            let tag = if self.last_error_code > 0 {
                format!("{} ({})", self.last_error_kind.label_vi(), self.last_error_code)
            } else {
                self.last_error_kind.label_vi().to_string()
            };
            self.status_text = format!("Vào lại sau {rem}s: {tag}");
        }
        None
    }

    pub fn display_status(&self) -> String {
        if self.phase == ClonePhase::Running && self.rejoins > 0 {
            format!("{}  •  vào lại {}", self.status_text, self.rejoins)
        } else {
            self.status_text.clone()
        }
    }
}
