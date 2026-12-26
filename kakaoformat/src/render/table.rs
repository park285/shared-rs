use std::ops::Range;

pub const MAX_TABLE_COLUMNS: usize = 32;
pub const MAX_TABLE_ROWS: usize = 200;
pub const MAX_TABLE_OUTPUT_LINES: usize = 4000;

pub enum TableOutput<'a> {
    Formatted(String),
    Raw { text: &'a str, line_start: bool },
}

pub struct TableState {
    pub start: usize,
    pub end: usize,
    pub line_start: bool,
    pub overflow: bool,
    pub header_columns: usize,
    pub rows: Vec<Vec<String>>,
    pub current_row: Vec<String>,
    pub current_cell: Option<String>,
}

impl TableState {
    pub const fn new(start: usize, end: usize, line_start: bool, already_full: bool) -> Self {
        Self {
            start,
            end,
            line_start,
            overflow: already_full,
            header_columns: 0,
            rows: Vec::new(),
            current_row: Vec::new(),
            current_cell: None,
        }
    }

    pub fn start_head_row(&mut self) {
        self.current_row.clear();
    }

    pub fn start_body_row(&mut self, input: &str, range: Range<usize>, budget: usize) {
        self.current_row.clear();
        if self.overflow {
            return;
        }
        let data_rows = self.rows.len();
        let over_rows = data_rows > MAX_TABLE_ROWS;
        let over_budget = self.header_columns.saturating_mul(data_rows + 2) > budget;
        if over_rows || over_budget || table_column_count(&input[range]) > self.header_columns {
            self.overflow = true;
            self.rows.clear();
            self.current_cell = None;
        }
    }

    pub fn end_row(&mut self, is_head: bool, budget: usize) {
        if is_head {
            self.header_columns = self.current_row.len();
            if self.header_columns == 0
                || self.header_columns > MAX_TABLE_COLUMNS
                || self.header_columns.saturating_mul(2) > budget
            {
                self.overflow = true;
            }
        }
        if !self.overflow {
            self.rows.push(std::mem::take(&mut self.current_row));
        }
    }

    pub fn finish<'a>(self, input: &'a str, table_lines: &mut usize) -> TableOutput<'a> {
        if !self.overflow
            && !self.rows.is_empty()
            && let Some((text, lines)) = self.format(MAX_TABLE_OUTPUT_LINES - *table_lines)
        {
            let cells = self.header_columns * (self.rows.len() + 1);
            *table_lines += cells.max(lines);
            return TableOutput::Formatted(text);
        }
        TableOutput::Raw {
            text: table_source(input, self.start, self.end, self.line_start),
            line_start: self.line_start,
        }
    }

    fn format(&self, budget: usize) -> Option<(String, usize)> {
        let mut output = String::new();
        let mut lines = 0;
        for row in &self.rows {
            let mut cells = [""; MAX_TABLE_COLUMNS];
            let cells = &mut cells[..self.header_columns];
            for (cell, value) in cells.iter_mut().zip(row) {
                *cell = value;
            }
            loop {
                if lines == budget {
                    return None;
                }
                if lines > 0 {
                    output.push('\n');
                }
                lines += 1;
                if !push_table_line(&mut output, cells) {
                    break;
                }
            }
        }
        Some((output, lines))
    }
}

fn push_table_line(output: &mut String, cells: &mut [&str]) -> bool {
    let single = cells.len() == 1;
    let mut more = false;
    for (column, cell) in cells.iter_mut().enumerate() {
        if column > 0 {
            output.push_str(" | ");
        }
        let line = match cell.split_once('\n') {
            Some((line, rest)) => {
                *cell = rest;
                more = true;
                line
            }
            None => std::mem::take(cell),
        };
        if single && line.is_empty() {
            output.push('|');
        } else {
            output.push_str(line);
        }
    }
    more
}

fn table_source(input: &str, mut start: usize, mut end: usize, line_start: bool) -> &str {
    let bytes = input.as_bytes();
    if line_start {
        while start > 0 && !matches!(bytes[start - 1], b'\n' | b'\r') {
            start -= 1;
        }
    }
    while end > start && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    while end < bytes.len() && !matches!(bytes[end], b'\n' | b'\r') {
        end += 1;
    }
    &input[start..end]
}

fn table_column_count(line: &str) -> usize {
    let line = line
        .trim_end_matches([' ', '\t', '\x0b', '\x0c', '\r', '\n'])
        .trim_prefix('|')
        .trim_suffix('|');
    let mut columns = 1;
    let mut after_backslash = false;
    for byte in line.bytes() {
        if byte == b'|' && !after_backslash {
            columns += 1;
        }
        after_backslash = byte == b'\\';
    }
    columns
}
