use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_entries: usize,
    pub max_bytes: Option<usize>,
    pub max_entry_bytes: Option<usize>,
    pub ttl: Option<Duration>,
}

impl Limits {
    pub const fn entries(max_entries: usize) -> Self {
        Self {
            max_entries,
            max_bytes: None,
            max_entry_bytes: None,
            ttl: None,
        }
    }

    pub const fn with_bytes(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries,
            max_bytes: Some(max_bytes),
            max_entry_bytes: None,
            ttl: None,
        }
    }

    pub const fn with_ttl(max_entries: usize, ttl: Duration) -> Self {
        Self {
            max_entries,
            max_bytes: None,
            max_entry_bytes: None,
            ttl: Some(ttl),
        }
    }

    #[must_use]
    pub const fn with_max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = Some(max_bytes);
        self
    }

    #[must_use]
    pub const fn with_max_entry_bytes(mut self, max_entry_bytes: usize) -> Self {
        self.max_entry_bytes = Some(max_entry_bytes);
        self
    }

    #[must_use]
    pub const fn with_opt_ttl(mut self, ttl: Option<Duration>) -> Self {
        self.ttl = ttl;
        self
    }

    pub(super) const fn tracks_bytes(self) -> bool {
        self.max_bytes.is_some() || self.max_entry_bytes.is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Admit {
    #[default]
    Evict,
    OnlyIfRoom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InsertOptions {
    pub weight: usize,
    pub admit: Admit,
    pub now: Option<Instant>,
}

impl InsertOptions {
    pub const fn weighted(weight: usize) -> Self {
        Self {
            weight,
            admit: Admit::Evict,
            now: None,
        }
    }

    pub const fn only_if_room(weight: usize) -> Self {
        Self {
            weight,
            admit: Admit::OnlyIfRoom,
            now: None,
        }
    }

    pub const fn with_admit(weight: usize, admit: Admit) -> Self {
        Self {
            weight,
            admit,
            now: None,
        }
    }

    #[must_use]
    pub const fn at(mut self, now: Instant) -> Self {
        self.now = Some(now);
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EvictionReport {
    pub by_count: u64,
    pub by_bytes: u64,
    pub expired: u64,
    pub bytes: u64,
}

impl EvictionReport {
    pub const fn total_evicted(self) -> u64 {
        self.by_count + self.by_bytes
    }

    pub const fn total_removed(self) -> u64 {
        self.by_count + self.by_bytes + self.expired
    }

    pub const fn is_empty(self) -> bool {
        self.by_count == 0 && self.by_bytes == 0 && self.expired == 0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    pub count: u64,
    pub bytes: u64,
}

impl Removed {
    pub const fn is_empty(self) -> bool {
        self.count == 0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InsertOutcome {
    pub stored: bool,
    pub replaced: bool,
    pub evicted: EvictionReport,
}
