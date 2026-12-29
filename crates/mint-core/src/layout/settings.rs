use super::abi::Abi;
use super::error::LayoutError;
use super::value::ValueSource;
use serde::Deserialize;
use std::collections::HashMap;

/// Top-level `[mint]` configuration section.
#[derive(Debug, Deserialize)]
#[serde(try_from = "RawMint")]
pub struct MintConfig {
    pub abi: Abi,
    pub header: HeaderConfig,
    pub checksum: HashMap<String, ChecksumConfig>,
    /// Explicit values. See [`Layout::const_value`](super::block::Layout::const_value).
    pub consts: HashMap<String, ValueSource>,
    pub(super) types: super::record::Types,
}

impl TryFrom<RawMint> for MintConfig {
    type Error = String;
    fn try_from(raw: RawMint) -> Result<Self, String> {
        Ok(Self {
            abi: raw.abi,
            header: raw.header,
            checksum: raw.checksum,
            consts: raw.consts,
            types: super::record::resolve(raw.types, raw.abi)?,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMint {
    #[serde(default)]
    types: toml::Table,
    pub abi: Abi,
    #[serde(default)]
    pub header: HeaderConfig,
    #[serde(default)]
    pub checksum: HashMap<String, ChecksumConfig>,
    /// Explicit `[mint.const]` values. Use [`Layout::const_value`](super::block::Layout::const_value)
    /// to resolve both explicit and promoted block header constants.
    #[serde(rename = "const", default)]
    pub consts: HashMap<String, ValueSource>,
}

/// C header generation settings from `[mint.header]`.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeaderConfig {
    /// Complete ordered include list, with C quote or angle-bracket delimiters.
    /// An empty list suppresses all includes.
    pub includes: Vec<String>,
}

impl Default for HeaderConfig {
    fn default() -> Self {
        Self {
            includes: ["<limits.h>", "<stddef.h>", "<stdint.h>"]
                .map(str::to_owned)
                .to_vec(),
        }
    }
}

impl MintConfig {
    pub(crate) fn checksum_config(&self, name: &str) -> Result<&ChecksumConfig, LayoutError> {
        if name.is_empty() {
            return Err(LayoutError::DataValueExportFailed(
                "Checksum config name must not be empty.".to_owned(),
            ));
        }
        self.checksum.get(name).ok_or_else(|| {
            let mut available = self.checksum.keys().map(String::as_str).collect::<Vec<_>>();
            available.sort_unstable();
            LayoutError::DataValueExportFailed(format!(
                "Checksum config '{name}' not found in [mint.checksum]. Available: [{}]",
                available.join(", ")
            ))
        })
    }
}

/// Named checksum algorithm configuration, referenced by leaf entries via `checksum = "name"`.
/// All fields are required.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ChecksumConfig {
    pub polynomial: u32,
    pub start: u32,
    pub xor_out: u32,
    pub ref_in: bool,
    pub ref_out: bool,
}
