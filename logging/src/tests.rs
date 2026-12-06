mod backup;
mod files;
mod golden;
mod golden_cbrs;
mod groups;
mod json;
mod lanes;
mod maintenance;
mod perm;
mod redact;
mod worst;
mod zone;

use std::cell::Cell;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use time::UtcOffset;

use super::{Builder, Config, Guard, LogLevel, Policy, Subscriber, lock};

pub const POLICY: Policy = Policy {
    privacy_keys: &["room", "room_name", "chat_id", "user_name", "thread_id"],
    dotted_groups: true,
};
pub const START: Duration = Duration::from_secs(1_700_000_000);

thread_local! {
    static NOW: Cell<Duration> = const { Cell::new(START) };
}

pub fn set_now(at: Duration) {
    NOW.with(|now| now.set(at));
}

pub fn clock() -> SystemTime {
    UNIX_EPOCH + NOW.with(Cell::get)
}

pub fn config(dir: &Path) -> Config {
    Config {
        level: LogLevel::Debug,
        dir: Some(dir.to_path_buf()),
        file: "bot.log".to_owned(),
        policy: POLICY,
        max_size_mb: 100,
        max_backups: 5,
        max_age_days: 30,
        compress: true,
    }
}

#[derive(Clone, Default)]
pub struct Sink(Arc<Mutex<Vec<u8>>>);

impl Sink {
    pub fn lines(&self) -> Vec<String> {
        String::from_utf8(lock(&self.0).clone())
            .expect("stdout is UTF-8")
            .split_inclusive('\n')
            .map(str::to_owned)
            .collect()
    }
}

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        lock(&self.0).extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn start(config: &Config, sink: &Sink) -> (Subscriber, Guard) {
    Builder::new(config)
        .stdout(sink.clone())
        .clock(clock)
        .offset(UtcOffset::UTC)
        .build()
        .expect("logger builds")
}

pub fn file_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .expect("log file is readable")
        .split_inclusive('\n')
        .map(str::to_owned)
        .collect()
}

pub fn without_source(line: &str) -> String {
    let Some(start) = line.find(",\"source\":\"") else {
        return line.to_owned();
    };
    let value = start + ",\"source\":\"".len();
    let end = value + line[value..].find('"').expect("source value ends");
    format!("{}{}", &line[..start], &line[end + 1..])
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            write!(hex, "{byte:02x}").expect("write to string");
            hex
        })
}
