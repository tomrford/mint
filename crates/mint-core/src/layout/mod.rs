pub mod abi;
mod block;
pub(crate) mod checksum;
mod conversions;
pub(crate) mod emit;
pub(crate) mod entry;
pub mod error;
pub(crate) mod fingerprint;
mod header;
pub(crate) mod path;
pub(crate) mod record;
pub(crate) mod resolved;
pub mod scalar_type;
pub(crate) mod selection;
pub(crate) mod settings;
pub(crate) mod used_values;
pub mod value;

pub use block::Layout;
use error::LayoutError;
use std::path::Path;

/// Largest resolved block payload Mint materializes in octets.
pub(crate) const MAX_RESOLVED_BLOCK_SIZE: usize = 256 * 1024 * 1024;

impl Layout {
    /// Parse TOML in memory. The name identifies this layout in selectors,
    /// diagnostics and applied values. It need not exist on disk.
    pub fn parse(name: impl AsRef<Path>, text: &str) -> Result<Self, LayoutError> {
        let name = name.as_ref();
        Self::parse_toml(name, text).map_err(|e| {
            LayoutError::FileError(format!("failed to parse file {}: {e}", name.display()))
        })
    }

    /// Load a TOML file using the supplied path as its name.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, LayoutError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|error| {
            LayoutError::FileError(format!("failed to read file {}: {error}", path.display()))
        })?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            return Err(LayoutError::FileError(
                "Unsupported layout file format; use .toml".to_owned(),
            ));
        }
        Self::parse(path, &text)
    }

    pub fn name(&self) -> &Path {
        &self.name
    }

    /// Discover blocks in declaration order without resolving their dependencies.
    pub fn block_names(&self) -> impl ExactSizeIterator<Item = &str> {
        self.blocks.keys().map(String::as_str)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum IdentifierKind {
    Block,
    Field,
    Type,
}

impl IdentifierKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Field => "field",
            Self::Type => "type",
        }
    }
}

pub(crate) fn validate_c_identifier(name: &str, kind: IdentifierKind) -> Result<(), String> {
    let label = kind.label();
    if name.contains('.') {
        return Err(format!(
            "quoted dotted {label} name '{name}' would create a flat field with no C struct equivalent; use a nested table instead"
        ));
    }

    let mut chars = name.chars();
    let valid_start = chars
        .next()
        .is_some_and(|character| character == '_' || character.is_ascii_alphabetic());
    if !valid_start || !chars.all(|character| character == '_' || character.is_ascii_alphanumeric())
    {
        return Err(format!("{label} name '{name}' is not a valid C identifier"));
    }
    if C_KEYWORDS.contains(&name) {
        return Err(format!("{label} name '{name}' is a C keyword"));
    }
    let reserved_underscore = name.starts_with("__")
        || name.strip_prefix('_').is_some_and(|suffix| {
            suffix
                .chars()
                .next()
                .is_some_and(|character| character.is_ascii_uppercase())
        })
        || (kind != IdentifierKind::Field && name.starts_with('_'));
    if reserved_underscore {
        return Err(format!("{label} name '{name}' is reserved by C"));
    }
    Ok(())
}

const C_KEYWORDS: &[&str] = &[
    "_Alignas",
    "_Alignof",
    "_Atomic",
    "_Bool",
    "_Complex",
    "_Generic",
    "_Imaginary",
    "_Noreturn",
    "_Static_assert",
    "_Thread_local",
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
];
