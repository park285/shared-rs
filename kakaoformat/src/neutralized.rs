use crate::store::Store;

const NEUTRALIZED_MARKERS: &[u8] = b"*_`~]#&<\\";
const ZERO_WIDTH_SPACE: &str = "\u{200b}";

pub fn protect_neutralized_markers(input: &str, store: &mut Store) -> String {
    if !input.contains(ZERO_WIDTH_SPACE) {
        return input.to_owned();
    }
    let mut tokens: [Option<String>; NEUTRALIZED_MARKERS.len()] = Default::default();
    let mut output = String::with_capacity(input.len());
    let mut start = 0;
    let mut index = 0;
    let bytes = input.as_bytes();
    while index < bytes.len() {
        let marker = NEUTRALIZED_MARKERS
            .iter()
            .position(|&byte| byte == bytes[index]);
        let Some(marker) = marker.filter(|_| input[index + 1..].starts_with(ZERO_WIDTH_SPACE))
        else {
            index += 1;
            continue;
        };
        let end = index + 1 + ZERO_WIDTH_SPACE.len();
        let token = tokens[marker].get_or_insert_with(|| store.put(input[index..end].to_owned()));
        output.push_str(&input[start..index]);
        output.push_str(token);
        start = end;
        index = end;
    }
    output.push_str(&input[start..]);
    output
}
