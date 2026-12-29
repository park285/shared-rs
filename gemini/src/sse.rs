use std::borrow::Cow;
use std::fmt;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub event_bytes: usize,
    pub stream_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LimitError {
    #[error("event exceeds {0} bytes")]
    Event(usize),
    #[error("event stream exceeds {0} bytes")]
    Stream(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("event stream block has an unknown field")]
pub struct UnknownField;

pub struct Decoder {
    limits: Limits,
    buffer: Vec<u8>,
    start: usize,
    searched: usize,
    received: usize,
    finished: bool,
}

impl fmt::Debug for Decoder {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Decoder")
            .field("limits", &self.limits)
            .field("received", &self.received)
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    pub const fn new(limits: Limits) -> Self {
        Self {
            limits,
            buffer: Vec::new(),
            start: 0,
            searched: 0,
            received: 0,
            finished: false,
        }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Result<(), LimitError> {
        let limit = self.limits.stream_bytes;
        self.received = self
            .received
            .checked_add(chunk.len())
            .filter(|received| *received <= limit)
            .ok_or(LimitError::Stream(limit))?;
        self.buffer.drain(..self.start);
        self.searched -= self.start;
        self.start = 0;
        self.buffer.extend_from_slice(chunk);
        Ok(())
    }

    pub const fn finish(&mut self) {
        self.finished = true;
    }

    pub fn next_event(&mut self) -> Result<Option<Event<'_>>, LimitError> {
        if let Some((end, next)) = self.separator() {
            return self.take(end, next).map(Some);
        }
        let end = self.buffer.len();
        if self.finished && self.start < end {
            return self.take(end, end).map(Some);
        }
        if end - self.start > self.limits.event_bytes {
            return Err(LimitError::Event(self.limits.event_bytes));
        }
        Ok(None)
    }

    fn take(&mut self, end: usize, next: usize) -> Result<Event<'_>, LimitError> {
        let start = self.start;
        if end - start > self.limits.event_bytes {
            return Err(LimitError::Event(self.limits.event_bytes));
        }
        self.start = next;
        self.searched = next;
        Ok(Event(&self.buffer[start..end]))
    }

    fn separator(&mut self) -> Option<(usize, usize)> {
        while let Some(offset) = self.buffer[self.searched..]
            .iter()
            .position(|byte| *byte == b'\n')
        {
            let newline = self.searched + offset;
            match &self.buffer[newline + 1..] {
                [b'\n', ..] => return Some((newline, newline + 2)),
                [b'\r', b'\n', ..] => return Some((newline, newline + 3)),
                [] | [b'\r'] => {
                    self.searched = newline;
                    return None;
                }
                _ => self.searched = newline + 1,
            }
        }
        self.searched = self.buffer.len();
        None
    }
}

#[derive(Clone, Copy)]
pub struct Event<'a>(&'a [u8]);

impl fmt::Debug for Event<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Event({} bytes)", self.0.len())
    }
}

impl<'a> Event<'a> {
    pub const fn block(self) -> &'a [u8] {
        self.0
    }

    pub fn data(self) -> Result<Option<Cow<'a, [u8]>>, UnknownField> {
        let mut data: Option<Cow<'a, [u8]>> = None;
        for line in self.0.split(|byte| *byte == b'\n') {
            let line = line.trim_suffix(b"\r");
            if line.is_empty() || line.starts_with(b":") {
                continue;
            }
            let (field, value) = line.split_once(|byte| *byte == b':').unwrap_or((line, &[]));
            match field {
                b"data" => append(&mut data, value.trim_prefix(b" ")),
                b"event" | b"id" | b"retry" => {}
                _ => return Err(UnknownField),
            }
        }
        Ok(data)
    }
}

fn append<'a>(data: &mut Option<Cow<'a, [u8]>>, line: &'a [u8]) {
    match data {
        None => *data = Some(Cow::Borrowed(line)),
        Some(joined) => {
            let joined = joined.to_mut();
            joined.push(b'\n');
            joined.extend_from_slice(line);
        }
    }
}
