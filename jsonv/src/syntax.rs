#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Syntax {
    pub max_depth: u8,
    pub finite_numbers: bool,
    pub require_all_struct_fields: bool,
}

impl Syntax {
    pub const STRICT: Self = Self {
        max_depth: 127,
        finite_numbers: true,
        require_all_struct_fields: false,
    };

    pub const STRICT_EXACT: Self = Self {
        require_all_struct_fields: true,
        ..Self::STRICT
    };
}

impl Default for Syntax {
    fn default() -> Self {
        Self::STRICT
    }
}
