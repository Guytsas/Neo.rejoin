#![deny(warnings)]
#![deny(clippy::unwrap_used, clippy::expect_used)]

use neorejoin_core::engine::{build_diagnostic, DaemonCommand, Engine};
use neorejoin_core::error_catalog;
use neorejoin_core::event_log::CoreEvent;
use neorejoin_core::sys;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::mpsc;
use std::thread;

fn emit_stdout(ev: &CoreEvent) {
    if let Ok(line) = ev.to_jsonl() {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

fn run_daemon() {
    let (tx, rx) = mpsc::channel::<DaemonCommand>();

    let reader_handle = thread::spawn(move || {
        let stdin = io::stdin();
        for line_res in stdin.lock().lines() {
            let Ok(line) = line_res else { break };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<DaemonCommand>(trimmed) {
                Ok(cmd) => {
                    let is_stop = matches!(cmd, DaemonCommand::Stop);
                    if tx.send(cmd).is_err() || is_stop {
                        break;
                    }
                }
                Err(e) => {
                    let ev = CoreEvent::simple(
                        sys::now_unix_sec(),
                        "error",
                        format!("Lệnh JSON không hợp lệ: {e}"),
                    );
                    emit_stdout(&ev);
                }
            }
        }
    });

    let mut ready = CoreEvent::simple(
        sys::now_unix_sec(),
        "ready",
        format!(
            "neorejoin-core v{} ready ({} enum entries)",
            env!("CARGO_PKG_VERSION"),
            error_catalog::official_count()
        ),
    );
    ready.payload = Some(serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "official_enum_count": error_catalog::official_count(),
    }));
    emit_stdout(&ready);

    let mut engine = Engine::new(emit_stdout);
    engine.run_loop(rx);

    drop(reader_handle);
}

fn run_diag(args: &[String]) {
    let Some(pkg) = args.first() else {
        eprintln!("Usage: neorejoin-core diag <pkg> [--index N] [--total M] [--cache-dir PATH]");
        std::process::exit(2);
    };
    let mut index = 0usize;
    let mut total = 1usize;
    let mut cache_dir = "/data/local/tmp/neorejoin-cache".to_string();

    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--index" if i + 1 < args.len() => {
                index = args[i + 1].parse::<usize>().unwrap_or(0);
                i += 2;
            }
            "--total" if i + 1 < args.len() => {
                total = args[i + 1].parse::<usize>().unwrap_or(1).max(1);
                i += 2;
            }
            "--cache-dir" if i + 1 < args.len() => {
                cache_dir = args[i + 1].clone();
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }

    let report = build_diagnostic(pkg, index, total, Path::new(&cache_dir));
    if let Ok(json) = serde_json::to_string_pretty(&report) {
        println!("{json}");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("daemon");

    match mode {
        "daemon" => run_daemon(),
        "diag" => run_diag(if args.len() > 1 { &args[1..] } else { &[] }),
        "classify" => {
            let line = if args.len() > 1 {
                args[1..].join(" ")
            } else {
                String::new()
            };
            let c = error_catalog::classify_log_line(&line);
            if let Ok(json) = serde_json::to_string_pretty(&c) {
                println!("{json}");
            }
        }
        "version" | "--version" | "-V" => {
            println!(
                "neorejoin-core {} (official_enum_count={})",
                env!("CARGO_PKG_VERSION"),
                error_catalog::official_count()
            );
        }
        other => {
            eprintln!("Unknown subcommand: {other}");
            eprintln!("Usage: neorejoin-core [daemon | diag <pkg> | classify <line> | version]");
            std::process::exit(2);
        }
    }
}
