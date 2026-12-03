//! A small logger setup based on `fern` (feature `logger`, not enabled by default).
//!
//! ```no_run
//! use plug::logger::{LevelFilter, Logger};
//!
//! // Either with the defaults: level `Debug`, stdout and `<executable name>.log`
//! plug::logger::init()?;
//!
//! // ... or configured
//! Logger::new()
//!     .level(LevelFilter::Info)
//!     .file(None::<&str>)
//!     .init()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The environment variables `PLUG_LOG` (level) and `PLUG_LOG_FILE` (file) override the configuration.

pub use log::LevelFilter;
use std::{env::var, path::PathBuf};


/// Logger configuration
pub struct Logger
{
    level: LevelFilter,
    stdout: bool,
    file: Option<PathBuf>,
}


impl Logger
{
    /// Level `Debug`, logs to stdout and to `<executable name>.log`
    pub fn new() -> Self
    {
        let name = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "plug".into());

        Self {
            level: LevelFilter::Debug,
            stdout: true,
            file: Some(PathBuf::from(format!("{name}.log"))),
        }
    }

    /// Sets the maximum level that is logged
    pub fn level(mut self, level: LevelFilter) -> Self
    {
        self.level = level;
        self
    }

    /// Enables or disables logging to stdout
    pub fn stdout(mut self, stdout: bool) -> Self
    {
        self.stdout = stdout;
        self
    }

    /// Sets the log file, `None` disables logging to a file
    pub fn file(mut self, file: Option<impl Into<PathBuf>>) -> Self
    {
        self.file = file.map(Into::into);
        self
    }

    /// Installs the logger. Fails if a logger was already installed or the file can not be opened.
    pub fn init(self) -> Result<(), Box<dyn std::error::Error>>
    {
        let level = var("PLUG_LOG")
            .ok()
            .and_then(|level| parse_level(&level))
            .unwrap_or(self.level);

        let file = var("PLUG_LOG_FILE").ok().map(PathBuf::from).or(self.file);

        let mut dispatch = fern::Dispatch::new()
            .format(|out, msg, record| {
                out.finish(format_args!(
                    "[{}::{}:{}] {}",
                    record.level(),
                    record.file().unwrap_or("<unknown>"),
                    record.line().map(|l| l.to_string()).unwrap_or("?".into()),
                    msg,
                ))
            })
            .level(level);

        if self.stdout
        {
            dispatch = dispatch.chain(std::io::stdout());
        }

        if let Some(file) = file
        {
            dispatch = dispatch.chain(fern::log_file(file)?);
        }

        dispatch.apply()?;
        Ok(())
    }
}


impl Default for Logger
{
    fn default() -> Self
    {
        Self::new()
    }
}


fn parse_level(level: &str) -> Option<LevelFilter>
{
    Some(match level.to_lowercase().trim()
    {
        "trace" => LevelFilter::Trace,
        "debug" => LevelFilter::Debug,
        "info" => LevelFilter::Info,
        "warning" | "warn" => LevelFilter::Warn,
        "error" | "err" => LevelFilter::Error,
        "none" | "off" | "false" => LevelFilter::Off,
        _ => return None,
    })
}


/// Installs a logger with the default configuration (see [`Logger::new`])
pub fn init() -> Result<(), Box<dyn std::error::Error>>
{
    Logger::new().init()
}
