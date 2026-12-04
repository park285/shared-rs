pub fn is_open_chat(room_type: &str, room_link_id: &str) -> bool {
    if !room_link_id.trim().is_empty() {
        return true;
    }
    room_type.trim().starts_with(['o', 'O'])
}

#[cfg(test)]
#[path = "openchat/tests.rs"]
mod tests;
