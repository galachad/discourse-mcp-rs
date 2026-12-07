//! stderr logger with the original's levels: silent, error, info, debug.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Silent = 0,
    Error = 1,
    Info = 2,
    Debug = 3,
}

impl LogLevel {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "silent" => Some(Self::Silent),
            "error" => Some(Self::Error),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Silent => "silent",
            Self::Error => "error",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }
}

#[derive(Debug)]
pub struct Logger {
    level: AtomicU8,
}

impl Logger {
    pub fn new(level: LogLevel) -> Self {
        Self {
            level: AtomicU8::new(level as u8),
        }
    }
    fn enabled(&self, l: LogLevel) -> bool {
        self.level.load(Ordering::Relaxed) >= l as u8
    }
    pub fn error(&self, msg: &str) {
        if self.enabled(LogLevel::Error) {
            write("ERROR", msg);
        }
    }
    pub fn info(&self, msg: &str) {
        if self.enabled(LogLevel::Info) {
            write("INFO", msg);
        }
    }
    pub fn debug(&self, msg: &str) {
        if self.enabled(LogLevel::Debug) {
            write("DEBUG", msg);
        }
    }
}

fn write(level: &str, msg: &str) {
    let ts = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ");
    eprintln!("[{ts}] {level} {msg}");
}
