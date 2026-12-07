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
        Self { level: AtomicU8::new(level as u8) }
    }
    pub fn set_level(&self, level: LogLevel) {
        self.level.store(level as u8, Ordering::Relaxed);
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

/// Redact credentials from a serialized string (headers and HTTP basic passwords).
pub fn redact_secrets(input: &str) -> String {
    let re1 = regex::Regex::new(r"(?i)(Api-Key|User-Api-Key|Authorization):\s*([^\s]+)").unwrap();
    let re2 = regex::Regex::new(r#"(?i)"http_basic_pass"\s*:\s*"[^"]*""#).unwrap();
    let s = re1.replace_all(input, "$1: <redacted>");
    re2.replace_all(&s, r#""http_basic_pass": "<redacted>""#).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn redacts() {
        assert_eq!(redact_secrets("Api-Key: abc def"), "Api-Key: <redacted> def");
        assert_eq!(redact_secrets(r#"{"http_basic_pass":"pw"}"#), r#"{"http_basic_pass": "<redacted>"}"#);
    }
}
