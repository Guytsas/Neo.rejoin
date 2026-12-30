#![deny(warnings)]
#![deny(clippy::unwrap_used, clippy::expect_used)]

pub mod engine;
pub mod error_catalog;
pub mod event_log;
pub mod log_reader;
pub mod popup;
pub mod state;
pub mod sys;
pub mod task_parser;
