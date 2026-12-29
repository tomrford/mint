#![allow(dead_code)]

use mint_core::data::DataSource;
use mint_core::error::MintError;
use mint_core::{BuildArtifact, BuildOptions, ConversionMode, Layout};

pub fn numeric_layout(data: &str) -> String {
    format!(
        r#"
[mint]
abi = "generic-le"

[block.header]
start_address = 0x80000
length = 0x100
padding = 0x00

[block.data]
{data}
"#
    )
}

fn build(
    toml: &str,
    conversion: ConversionMode,
    data_source: Option<&dyn DataSource>,
    capture_values: bool,
) -> Result<BuildArtifact, MintError> {
    Layout::parse("test.toml", toml)?
        .prepare(Some("block"))?
        .build(
            data_source,
            BuildOptions {
                conversion,
                capture_values,
            },
        )
}

pub fn build_block(
    toml: &str,
    conversion: ConversionMode,
    data_source: Option<&dyn DataSource>,
) -> Result<Vec<u8>, MintError> {
    let mut artifact = build(toml, conversion, data_source, false)?;
    Ok(artifact.ranges.remove(0).bytestream)
}

pub fn build_block_with_values(
    toml: &str,
    conversion: ConversionMode,
    data_source: Option<&dyn DataSource>,
) -> Result<(Vec<u8>, serde_json::Value), MintError> {
    let mut artifact = build(toml, conversion, data_source, true)?;
    let mut report = artifact.used_values.expect("captured values report");
    Ok((
        artifact.ranges.remove(0).bytestream,
        report["test.toml"]["block"].take(),
    ))
}

pub fn error_chain(err: &dyn std::error::Error) -> String {
    let mut message = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}
