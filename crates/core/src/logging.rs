//! Logging to `~/LocalMinutes/logs/` with daily rotation (section 16).
//!
//! Rule: never log transcript text, summary text or prompts at INFO or higher.
//! Use `debug!`/`trace!` for content, and log only sizes and IDs at INFO.

use anyhow::{Context, Result};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer as _;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

use crate::paths::AppPaths;

/// Number of daily log files to keep.
pub const MAX_LOG_FILES: usize = 14;

/// Starts logging. Keep the returned guard alive until the process ends,
/// otherwise the last lines are lost.
///
/// `prefix` names the log file (`cli` or `app`). With `stderr = true`, log
/// lines also go to stderr. The filter comes from `RUST_LOG` (default `info`).
pub fn init(paths: &AppPaths, prefix: &str, stderr: bool) -> Result<WorkerGuard> {
    std::fs::create_dir_all(&paths.logs_dir).with_context(|| format!("cannot create {}", paths.logs_dir.display()))?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(prefix)
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(&paths.logs_dir)
        .context("cannot open the log file")?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let file_layer = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(writer).with_filter(filter());
    let stderr_layer =
        stderr.then(|| tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_target(false).with_filter(filter()));
    tracing_subscriber::registry().with(file_layer).with(stderr_layer).try_init().context("logging is already started")?;
    Ok(guard)
}
