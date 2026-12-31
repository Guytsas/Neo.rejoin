#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use neorejoin_core::error_catalog::{
    self, classify_log_line, compute_backoff_ms, is_join_progress_line, ErrorAction, ErrorKind,
    LEGACY_ALIASES, OFFICIAL_ENTRIES,
};
use neorejoin_core::log_reader::{
    discover_logs_in_roots, inspect_clone_logs, is_excluded_log_path, looks_binary,
    read_tail_lines, scan_lines_for_best_match, select_best_match,
};
use neorejoin_core::popup::{detect_popup_for_clone, scan_region, RgbaImage};
use neorejoin_core::state::{ClonePhase, CloneSession, PAUSE_COOLDOWN_MS};
use neorejoin_core::sys;
use neorejoin_core::task_parser::{is_covered, parse_all_tasks, parse_focused};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("neorejoin_test_{tag}_{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn all_114_official_entries_registered_and_unique() {
    assert_eq!(OFFICIAL_ENTRIES.len(), 114);
    assert_eq!(error_catalog::official_count(), 114);

    let mut codes = HashSet::new();
    let mut names = HashSet::new();

    for spec in OFFICIAL_ENTRIES {
        assert!(codes.insert(spec.code), "duplicate code {}", spec.code);
        assert!(
            names.insert(spec.enum_name.to_ascii_lowercase()),
            "duplicate name {}",
            spec.enum_name
        );

        let by_c = error_catalog::by_code(spec.code);
        assert_eq!(by_c.code, spec.code);
        assert_eq!(by_c.enum_name, spec.enum_name);
        assert_eq!(by_c.kind, spec.kind);
        assert_eq!(by_c.action, spec.action);

        let by_n = error_catalog::by_name(&spec.enum_name.to_ascii_uppercase())
            .expect("lookup by uppercase name must succeed");
        assert_eq!(by_n.code, spec.code);
        assert_eq!(by_n.enum_name, spec.enum_name);

        // Verify every non-ambiguous enum name classifies to its exact code
        if spec.code != 0 && spec.code != 1 {
            let line = format!("Roblox Error: Enum.ConnectionError.{} occurred", spec.enum_name);
            let cls = classify_log_line(&line);
            assert_eq!(
                cls.code, spec.code,
                "line `{line}` expected {}, got {} ({})",
                spec.code, cls.code, cls.enum_name
            );
        }
    }

    // 283 intentionally does not exist in official spec
    assert!(!codes.contains(&283));
    assert_eq!(error_catalog::by_code(2).enum_name, "ConnectErrors");
    assert_eq!(
        error_catalog::by_code(310).enum_name,
        "DisconnectCollaboratorNotAgeVerified"
    );
    assert_eq!(
        error_catalog::by_code(316).enum_name,
        "DisconnectCollaboratorTrustedConnectionsRequiredPC"
    );
    assert_eq!(
        error_catalog::by_code(317).enum_name,
        "DisconnectRemoteAttestationUnsupported"
    );
    assert_eq!(
        error_catalog::by_code(321).enum_name,
        "DisconnectRemoteAttestationBootValidationFailure"
    );
}

#[test]
fn legacy_and_removed_aliases_do_not_overwrite_numeric_codes() {
    assert_eq!(LEGACY_ALIASES.len(), 5);
    assert_eq!(error_catalog::by_name("DisconnectNoResponse").unwrap().code, 279);
    assert_eq!(error_catalog::by_name("DisconnectOutOfMemory").unwrap().code, 292);
    assert_eq!(
        error_catalog::by_name("DisconnectOutOfMemoryExitContinue")
            .unwrap()
            .code,
        292
    );
    assert_eq!(
        error_catalog::by_name("DisconnectOutOfMemoryKeepPlayingExit")
            .unwrap()
            .code,
        292
    );
    assert_eq!(error_catalog::by_name("PlacelauchError").unwrap().code, 516);

    // Reused numeric codes keep their official meanings
    assert_eq!(
        error_catalog::by_code(286).enum_name,
        "DisconnectPrivateServerKickout"
    );
    assert_eq!(error_catalog::by_code(288).enum_name, "ServerShutdown");
    assert_eq!(error_catalog::by_code(289).enum_name, "ServerOutOfMemory");
}

#[test]
fn classifier_precedence_and_http_guards() {
    assert_eq!(classify_log_line("DisconnectErrors: 277").code, 277);
    assert_eq!(
        classify_log_line("ConnectionError.Unknown Error Code: 256").code,
        256
    );
    assert_eq!(
        classify_log_line("Lost connection due to an unknown error. Please reconnect. (Error Code: 256)").code,
        256
    );
    assert_eq!(
        classify_log_line("Joining game 123 failed, Error Code: 256").code,
        256
    );
    assert!(!is_join_progress_line("Joining game 123 failed, Error Code: 256"));
    assert!(is_join_progress_line("Joining game 123 place 456"));

    // Qualified OK / Unknown vs bare words
    assert_eq!(classify_log_line("everything is ok and unknown").action, ErrorAction::Ignore);
    assert_eq!(classify_log_line("ConnectionError.OK").code, 0);
    assert_eq!(classify_log_line("ConnectionError.Unknown").code, 1);

    // HTTP codes ignored except 529
    assert_eq!(
        classify_log_line("HTTP Error Code: 200").action,
        ErrorAction::Ignore
    );
    assert_eq!(
        classify_log_line("HTTP Error Code: 500").action,
        ErrorAction::Ignore
    );
    assert_eq!(
        classify_log_line("HTTP Error Code: 529").code,
        529
    );

    // Phrase fallbacks
    assert_eq!(classify_log_line("Server shutdown in progress").code, 288);
    assert_eq!(classify_log_line("Game ended unexpectedly").code, 288);
    assert_eq!(classify_log_line("Same account launched from different device").code, 264);
    assert_eq!(classify_log_line("The game is full").code, 518);
    assert_eq!(classify_log_line("Lost connection, please reconnect").code, -8);
    assert_eq!(classify_log_line("Unhandled error_code while loading").code, -9);

    // Backoff caps
    let normal = error_catalog::by_code(256);
    assert_eq!(compute_backoff_ms(&normal, 1), 15_000);
    assert_eq!(compute_backoff_ms(&normal, 2), 30_000);
    assert_eq!(compute_backoff_ms(&normal, 10), 240_000);
    let maint = error_catalog::by_code(275);
    assert_eq!(compute_backoff_ms(&maint, 1), 120_000);
    assert_eq!(compute_backoff_ms(&maint, 5), 600_000);
}

#[test]
fn task_parser_handles_task_id_eq_nested_bounds_and_visibility() {
    let fixture = include_str!("fixtures/dumpsys_activities.txt");
    let pkgs = vec!["nqs.bdfh.kln".to_string(), "quw.dfjk.ty0".to_string()];
    let tasks = parse_all_tasks(&pkgs, "", fixture);

    let t0 = tasks.get("nqs.bdfh.kln").expect("first clone parsed");
    assert_eq!(t0.task_id, "42");
    assert!(t0.has_bounds);
    // Must pick [0,24][640,384], NOT parent [0,0][1280,720] or tiny [0,0][40,40]
    assert_eq!((t0.left, t0.top, t0.right, t0.bottom), (0, 24, 640, 384));
    // Must remain visible=true even though nested lines had visible=false
    assert!(t0.visible);
    assert!(t0.saw_true_visible);
    assert!(t0.saw_false_visible);

    let t1 = tasks.get("quw.dfjk.ty0").expect("second clone parsed");
    assert_eq!(t1.task_id, "43");
    assert_eq!((t1.left, t1.top, t1.right, t1.bottom), (640, 24, 1280, 384));
    assert!(t1.visible);

    // Non-overlapping side-by-side windows should not be considered covered
    assert!(!is_covered("nqs.bdfh.kln", t0, &tasks));
    assert!(!is_covered("quw.dfjk.ty0", t1, &tasks));

    let focused = parse_focused("mCurrentFocus=Window{abc u0 nqs.bdfh.kln/com.roblox.client.ActivityNativeMain}");
    assert_eq!(focused, "nqs.bdfh.kln");
}

#[test]
fn log_reader_excludes_webview_binary_logs_and_checks_logcat() {
    let root = temp_dir("logs");
    let webview_log = root.join("app_webview/Default/Session Storage/000003.log");
    fs::create_dir_all(webview_log.parent().unwrap()).unwrap();
    fs::write(&webview_log, b"\x00\x01\x02version1\x00namespace").unwrap();

    let game_log = root.join("files/appData/logs/0.600.0_Player.log");
    fs::create_dir_all(game_log.parent().unwrap()).unwrap();
    fs::write(
        &game_log,
        b"Joining game 123\ngame_join_loadtime 1.0\nReplicator created\n",
    )
    .unwrap();

    assert!(is_excluded_log_path(&webview_log.to_string_lossy()));
    assert!(looks_binary(b"\x00\x01\x02version1"));
    assert!(read_tail_lines(&webview_log, 100, 4096).unwrap().is_none());

    let disc = discover_logs_in_roots(
        &[root.join("files/appData/logs")],
        std::slice::from_ref(&root),
        5,
    );
    assert_eq!(disc.active_game_logs, vec![game_log.clone()]);
    assert!(disc.ignored_paths.contains(&webview_log));

    let logcat_lines: Vec<String> = include_str!("fixtures/logcat_256.txt")
        .lines()
        .map(ToString::to_string)
        .collect();

    // Must NOT stop at game log join-progress line; must inspect logcat and find 256!
    let matched = inspect_clone_logs(&disc.active_game_logs, 0, &logcat_lines)
        .expect("should detect Error Code 256 from logcat");
    assert_eq!(matched.source, "logcat");
    assert_eq!(matched.classification.code, 256);
    assert_eq!(matched.classification.enum_name, "DisconnectErrors");

    // Also verify direct select_best_match precedence
    let join_only = scan_lines_for_best_match(
        "game.log",
        &["game_join_loadtime 1.0".to_string()],
    )
    .unwrap();
    let best = select_best_match(&[join_only], &logcat_lines).unwrap();
    assert_eq!(best.classification.code, 256);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn popup_detector_isolates_clone_tiles_on_fullscreen_fallback() {
    // Construct a 1280x720 synthetic frame mirroring the real device case:
    // - Top-left (0..640, 0..360): Roblox disconnect dialog (dark gray ~57,59,61 + white text band)
    // - Rest of screen: vibrant game scene (no dialog gray, no white text)
    let w = 1280u32;
    let h = 720u32;
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            let in_left_tile = x < 640 && y < 360;
            let (r, g, b) = if in_left_tile {
                if (160..400).contains(&x) && (170..202).contains(&y) {
                    (250, 250, 250) // white text/button inside dialog (~3.3% of top-left tile)
                } else if (70..570).contains(&x) && (50..310).contains(&y) {
                    (57, 59, 61) // dialog gray surface (~53% of top-left tile)
                } else {
                    (30, 80, 120)
                }
            } else {
                (20, 110, 40) // green gameplay background
            };
            pixels[idx] = r;
            pixels[idx + 1] = g;
            pixels[idx + 2] = b;
            pixels[idx + 3] = 255;
        }
    }
    let img = RgbaImage { width: w, height: h, pixels };

    // Fullscreen alone should NOT match (prevents false positive across clones)
    let full = scan_region(&img, "full", 0, 0, w as i32, h as i32);
    assert!(!full.matched, "fullscreen scan should be false, got {full:?}");

    // Clone 0 (left tile) detects dialog via fullscreen fallback
    let c0 = detect_popup_for_clone(&img, 0, 0, w as i32, h as i32, 0, 2);
    assert!(c0.matched, "clone 0 should match dialog: {c0:?}");

    // Clone 1 (right tile) must NOT trigger a false positive
    let c1 = detect_popup_for_clone(&img, 0, 0, w as i32, h as i32, 1, 2);
    assert!(!c1.matched, "clone 1 must not match dialog: {c1:?}");
}

#[test]
fn state_machine_backoff_cooldown_and_manual_review() {
    let mut s = CloneSession::new("nqs.bdfh.kln", 0);
    assert_eq!(s.phase, ClonePhase::Queued);

    s.mark_opening(1_000, 100);
    assert_eq!(s.phase, ClonePhase::Launching);
    s.mark_loading();
    assert_eq!(s.phase, ClonePhase::Loading);
    assert!(s.mark_running(5_000));
    assert_eq!(s.phase, ClonePhase::Running);

    let err256 = error_catalog::by_code(256); // max_retries = 4
    let mut now = 10_000;
    for attempt in 1..=4 {
        let out = s.record_error(&err256, now);
        assert!(!out.paused, "attempt {attempt} should backoff");
        assert_eq!(s.phase, ClonePhase::Backoff);
        now = s.next_retry_at_ms;
        assert!(s.tick_timers(now).is_some());
        assert_eq!(s.phase, ClonePhase::Queued);
    }

    // 5th failure enters 10-minute cooldown PAUSED
    let out5 = s.record_error(&err256, now);
    assert!(out5.paused);
    assert!(!out5.manual_review_only);
    assert_eq!(s.phase, ClonePhase::Paused);
    assert!(s.tick_timers(now + PAUSE_COOLDOWN_MS - 1).is_none());
    assert!(s.tick_timers(now + PAUSE_COOLDOWN_MS).is_some());
    assert_eq!(s.phase, ClonePhase::Queued);

    // Fatal error enters manual-review-only PAUSED
    let ban = error_catalog::by_code(5);
    assert_eq!(ban.kind, ErrorKind::FatalStop);
    let out_ban = s.record_error(&ban, now + PAUSE_COOLDOWN_MS + 1000);
    assert!(out_ban.paused);
    assert!(out_ban.manual_review_only);
    assert!(s.tick_timers(now + PAUSE_COOLDOWN_MS * 10).is_none());

    s.request_manual_retry(now + PAUSE_COOLDOWN_MS * 10);
    assert_eq!(s.phase, ClonePhase::Queued);
    assert_eq!(s.consecutive_fails, 0);
}

#[test]
fn sys_parsers_handle_proc_and_quoting() {
    let ticks = sys::parse_proc_stat_ticks("1234 (roblox.client) S 1 2 3 0 -1 0 0 0 0 0 150 45 0 0");
    assert_eq!(ticks, Some(195));

    let cpu = sys::parse_cpu_stat_line("cpu  100 20 30 400 50 0 0 0 0 0");
    assert_eq!(cpu, Some((600, 450)));

    let mem = sys::parse_meminfo_free_pct(
        "MemTotal:        4000000 kB\nMemFree:          500000 kB\nMemAvailable:    1000000 kB\n",
    );
    assert_eq!(mem, Some(25));

    assert!(sys::is_valid_pkg("nqs.bdfh.kln"));
    assert!(sys::is_valid_pkg("quw.dfjk.ty0"));
    assert!(!sys::is_valid_pkg("bad;rm -rf /"));
    assert!(!sys::is_valid_pkg("singleword"));
    assert_eq!(sys::sh_quote("a'b"), "'a'\"'\"'b'");
}

#[test]
fn shell_timeout_drains_large_stdout_without_deadlocking() {
    // Generate >200KB of stdout (well above the 64KB Linux/Android pipe buffer).
    // Before the fix, run_shell_timeout deadlocked waiting for exit before reading stdout
    // and returned "" after hitting the timeout.
    let out = sys::run_shell_timeout_checked(
        "i=0; while [ $i -lt 3000 ]; do echo '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789'; i=$((i+1)); done",
        3_000,
    )
    .expect("large stdout command must finish without deadlocking or timing out");
    assert!(out.len() > 200_000, "expected >200KB output, got {}", out.len());
    assert_eq!(out.lines().count(), 3000);

    // Timeout path must return None (distinct from successful empty output Some("")).
    assert_eq!(sys::run_shell_timeout_checked("sleep 5", 500), None);
    assert_eq!(sys::run_shell_timeout_checked("true", 1_000), Some(String::new()));
}

#[test]
fn classifier_ignores_negative_zero_and_benign_error_code_fields() {
    // Negative and explicit zero/empty/null/none error_code telemetry fields must be ignored.
    for benign in [
        r#"{"error_code": -1, "status": "ok"}"#,
        r#"{"error_code": 0, "status": "ok"}"#,
        r#"{"error_code": null}"#,
        r#"{"error_code": ""}"#,
        r#"{"error_code": "none"}"#,
        "error_code=0",
        "error_code=false",
        "no error code returned",
        "Error code: 0",
        "ErrorCode: -1",
    ] {
        let cls = classify_log_line(benign);
        assert_eq!(
            cls.action,
            ErrorAction::Ignore,
            "benign line `{benign}` should be ignored, got {cls:?}"
        );
    }

    // Zero earlier on the line must NOT hide a real disconnect code later on the line.
    assert_eq!(
        classify_log_line(r#"{"error_code": 0, "disconnect_reason": 277}"#).code,
        277
    );

    // Genuine unknown error_code lines still classify as -9.
    assert_eq!(
        classify_log_line("Unhandled error_code while loading").code,
        -9
    );
}

#[test]
fn task_parser_merges_missing_bounds_from_dumpsys() {
    let pkgs = vec!["nqs.bdfh.kln".to_string()];
    // am stack list provides taskId without bounds
    let stack_out = "taskId=99: nqs.bdfh.kln/com.roblox.client.ActivityNativeMain userId=0 visible=true\n";
    let dump_out = "Task{abc #99 type=standard A=nqs.bdfh.kln}\n  bounds=[0,24][640,384]\n  mVisible=true\n";
    let tasks = parse_all_tasks(&pkgs, stack_out, dump_out);
    let ti = tasks.get("nqs.bdfh.kln").expect("task parsed");
    assert_eq!(ti.task_id, "99");
    assert!(ti.has_bounds);
    assert_eq!((ti.left, ti.top, ti.right, ti.bottom), (0, 24, 640, 384));
    assert!(ti.visible);
}

#[test]
fn classifier_and_logcat_ignore_audio_and_creator_warning_false_positives() {
    let audio_line = "12-31 08:01:14.931 57310 57489 D AudioStreamRecord: open() used a different device format but no FAST path, reopen";
    assert_eq!(
        classify_log_line(audio_line).action,
        ErrorAction::Ignore,
        "AudioStreamRecord line must NOT trigger DisconnectDuplicatePlayer (264)"
    );
    assert!(neorejoin_core::log_reader::is_non_game_logcat_line(audio_line));

    let audio_with_error_code =
        "12-31 08:01:14.931 57310 57489 D AudioStreamRecord: unexpected error_code during reopen";
    assert_eq!(
        classify_log_line(audio_with_error_code).action,
        ErrorAction::Ignore
    );

    let creator_warning = "2026-12-30T23:58:30.060Z,7.060337,a7fa6d50,6,Warning [FLog::CreatorWarning] Warning: [Roblox][CorePackages.LuauForgeChunk] unhandled error_code label";
    assert_eq!(
        classify_log_line(creator_warning).action,
        ErrorAction::Ignore,
        "FLog::CreatorWarning must NOT trigger UnknownErrorCode (-9)"
    );

    // Genuine duplicate-account messages must still classify as 264.
    for dup in [
        "Same account launched from different device",
        "This experience was launched from a different device. Reconnect if you prefer to use this device.",
        "You have been logged in from another device",
        "Already logged in on another device",
    ] {
        assert_eq!(
            classify_log_line(dup).code,
            264,
            "duplicate-account phrase `{dup}` must still classify as 264"
        );
    }

    // Newer harmless AudioStreamRecord lines must not hide a real Roblox Error Code 256.
    let mixed_logcat = vec![
        "12-30 20:38:31.500 11631 11650 E Roblox  : Lost connection due to an unknown error. Please reconnect. (Error Code: 256)".to_string(),
        audio_line.to_string(),
    ];
    let best = scan_lines_for_best_match("logcat", &mixed_logcat)
        .expect("real Roblox 256 must still be detected");
    assert_eq!(best.classification.code, 256);

    // Only AudioStreamRecord in logcat should return None.
    assert!(scan_lines_for_best_match("logcat", &[audio_line.to_string()]).is_none());
}


