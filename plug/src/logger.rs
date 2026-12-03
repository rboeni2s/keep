//! Sets up logging with `fern`, enabled by the `logger` feature.
//!
//! The environment variables `PLUG_LOG` (level) and `PLUG_LOG_FILE` (file) override the
//! configuration.
//!
//! # Examples
//!
//! ```no_run
//! use plug::logger::{LevelFilter, Logger};
//!
//! Logger::new().level(LevelFilter::Info).without_file().init()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub use log::LevelFilter;
use std::{env::var, path::PathBuf};


/// The configuration of the logger.
pub struct Logger
{
    level: LevelFilter,
    stdout: Option<std::io::Stdout>,
    file: Option<PathBuf>,
}


impl Logger
{
    /// Creates a configuration that logs `Debug` and above to stdout and `<executable name>.log`.
    pub fn new() -> Self
    {
        let name = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.file_stem()?.to_string_lossy().into_owned()))
            .unwrap_or_else(|| String::from("plug"));

        Self {
            level: LevelFilter::Debug,
            stdout: Some(std::io::stdout()),
            file: Some(PathBuf::from(format!("{name}.log"))),
        }
    }

    /// Sets the maximum level that is logged.
    pub fn level(mut self, level: LevelFilter) -> Self
    {
        self.level = level;
        self
    }

    /// Stops logging to stdout.
    pub fn without_stdout(mut self) -> Self
    {
        self.stdout = None;
        self
    }

    /// Logs to `file` instead of `<executable name>.log`.
    pub fn file(mut self, file: impl Into<PathBuf>) -> Self
    {
        self.file = Some(file.into());
        self
    }

    /// Stops logging to a file.
    pub fn without_file(mut self) -> Self
    {
        self.file = None;
        self
    }

    /// Installs the logger.
    ///
    /// # Errors
    ///
    /// Returns an error if a logger is already installed or the log file can not be opened.
    pub fn init(self) -> Result<(), Box<dyn std::error::Error>>
    {
        let Self {
            level,
            stdout,
            file,
        } = self;

        let level = match var("PLUG_LOG").unwrap_or_default().to_lowercase().trim()
        {
            "trace" => LevelFilter::Trace,
            "debug" => LevelFilter::Debug,
            "info" => LevelFilter::Info,
            "warning" | "warn" => LevelFilter::Warn,
            "error" | "err" => LevelFilter::Error,
            "none" | "off" | "false" => LevelFilter::Off,
            _ => level,
        };

        let file = var("PLUG_LOG_FILE").ok().map(PathBuf::from).or(file);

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

        if let Some(stdout) = stdout
        {
            dispatch = dispatch.chain(stdout);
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


/// Installs a logger with the default configuration of [`Logger::new`].
///
/// # Errors
///
/// Returns an error if a logger is already installed or the log file can not be opened.
pub fn init() -> Result<(), Box<dyn std::error::Error>>
{
    Logger::new().init()
}
