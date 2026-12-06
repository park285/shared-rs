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
        let over_cols = row_column_count(input, range) > self.header_columns;
        if over_rows || over_budget || over_cols {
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
        if self.overflow || self.rows.is_empty() {
            return TableOutput::Raw {
                text: table_source(input, self.start, self.end, self.line_start),
                line_start: self.line_start,
            };
        }
        let data_rows = self.rows.len().saturating_sub(1);
        *table_lines += self.header_columns * (data_rows + 2);
        TableOutput::Formatted(format_table(&self.rows, self.header_columns))
    }
}

fn format_table(rows: &[Vec<String>], columns: usize) -> String {
    let mut output = String::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            output.push('\n');
        }
        push_table_row(&mut output, row, columns);
    }
    output
}

fn push_table_row(output: &mut String, row: &[String], columns: usize) {
    let mut cells: Vec<&str> = row.iter().map(String::as_str).collect();
    cells.resize(columns, "");
    let lines: Vec<Vec<&str>> = cells
        .iter()
        .map(|cell| cell.split('\n').collect())
        .collect();
    let height = lines.iter().map(Vec::len).max().unwrap_or(0);
    for line in 0..height {
        if line > 0 {
            output.push('\n');
        }
        push_table_line(output, &lines, line);
    }
}

fn push_table_line(output: &mut String, lines: &[Vec<&str>], line: usize) {
    for (column, values) in lines.iter().enumerate() {
        if column > 0 {
            output.push_str(" | ");
        }
        match values.get(line) {
            Some(&"") if lines.len() == 1 => output.push('|'),
            Some(value) => output.push_str(value),
            None => {}
        }
    }
}

fn table_source(input: &str, mut start: usize, mut end: usize, line_start: bool) -> &str {
    let bytes = input.as_bytes();
    if line_start {
        while start > 0 && bytes[start - 1] != b'\n' {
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

fn row_column_count(input: &str, range: Range<usize>) -> usize {
    let start = range.start.min(input.len());
    let end = input[start..]
        .find('\n')
        .map_or(input.len(), |offset| start + offset);
    table_column_count(&input[start..end])
}

fn table_column_count(line: &str) -> usize {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let bytes = line.as_bytes();
    let mut pipes = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if bytes[i] == b'|' {
            pipes += 1;
        }
        i += 1;
    }
    pipes + 1
}
