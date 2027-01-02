#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub privacy_keys: &'static [&'static str],
    pub dotted_groups: bool,
}
