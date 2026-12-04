pub fn cleanup_spacing(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut newlines = 0;
    for (number, raw) in input.split('\n').enumerate() {
        if number > 0 {
            newlines += 1;
        }
        let line = if raw.trim_start_matches([' ', '\t']).is_empty() {
            raw
        } else {
            raw.trim_end_matches([' ', '\t'])
        };
        if !line.is_empty() {
            push_newlines(&mut output, newlines);
            output.push_str(line);
            newlines = 0;
        }
    }
    push_newlines(&mut output, newlines);
    output
}

fn push_newlines(output: &mut String, count: usize) {
    for _ in 0..count.min(2) {
        output.push('\n');
    }
}
