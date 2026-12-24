use mint_core::build::{BlockSelector, BuildFromLayoutsRequest, NamedLayout, build_from_layouts};
use mint_core::data::JsonDataSource;
use mint_core::layout::parse_toml_layout;
use mint_core::output::OutputFormat;
use mint_core::{fingerprint, header};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = parse_toml_layout(
        r#"
[mint]
abi = "generic-le"
[device.header]
start_address = 0x1000
length = 2
[device.data]
id = { name = "DeviceId", type = "u16" }

[metadata.header]
start_address = 0x2000
length = 8
[metadata.data]
schema = { fingerprint = "device", type = "u64" }
"#,
    )?;
    let source = JsonDataSource::from_str(r#"{"Default":{"DeviceId":4660}}"#, &["Default".into()])?;
    let digest = fingerprint::calculate_block(&config, "device")?;
    let layouts = vec![NamedLayout {
        name: "flash.toml".into(),
        config,
    }];
    let header = header::generate_from_layouts(&layouts, &[BlockSelector::all("flash.toml")])?;
    assert!(header.contains("uint16_t id;"));
    assert!(header.contains(&format!(
        "#define METADATA_SCHEMA_FINGERPRINT UINT64_C(0x{:016X})",
        digest.value
    )));

    let artifact = build_from_layouts(BuildFromLayoutsRequest {
        layouts,
        blocks: vec![BlockSelector::named("flash.toml", "device")],
        data_source: Some(&source),
        strict: true,
        capture_values: false,
    })?;
    assert_eq!(
        artifact.render(OutputFormat::Hex, 16)?,
        ":021000003412A8\n:00000001FF"
    );
    assert_eq!(
        artifact.render(OutputFormat::Mot, 16)?,
        "S10510003412A4\nS5030001FB"
    );
    Ok(())
}
