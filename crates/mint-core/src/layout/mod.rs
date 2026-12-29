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
pub const MAX_RESOLVED_BLOCK_SIZE: usize = 256 * 1024 * 1024;

pub fn load_layout(filename: impl AsRef<Path>) -> Result<Layout, LayoutError> {
    let filename = filename.as_ref();
    let text = std::fs::read_to_string(filename).map_err(|error| {
        LayoutError::FileError(format!(
            "failed to read file {}: {error}",
            filename.display()
        ))
    })?;

    let ext = filename
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "toml" => parse_toml_layout_with_context(&text, &format!("file {}", filename.display())),
        _ => Err(LayoutError::FileError(
            "Unsupported layout file format; use .toml".to_owned(),
        )),
    }
}

pub fn parse_toml_layout(text: &str) -> Result<Layout, LayoutError> {
    parse_toml_layout_with_context(text, "TOML layout")
}

fn parse_toml_layout_with_context(text: &str, context: &str) -> Result<Layout, LayoutError> {
    Layout::parse(text)
        .map_err(|e| LayoutError::FileError(format!("failed to parse {}: {}", context, e)))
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
