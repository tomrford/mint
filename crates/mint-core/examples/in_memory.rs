use mint_core::data::JsonDataSource;
use mint_core::inspect::{FieldKind, Source};
use mint_core::{BuildOptions, ConversionMode, Layout, OutputFormat};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let layout = Layout::parse(
        "flash.toml",
        r#"
[mint]
abi = "generic-le"
[device.header]
start_address = 0x1000
length = 2
[device.data]
id = { name = "DeviceId", type = "u16", default = 7 }

[metadata.header]
start_address = 0x2000
length = 8
[metadata.data]
schema = { fingerprint = "device", type = "u64" }
"#,
    )?;
    let fingerprints = layout.fingerprints(Some("device"))?;
    let header = layout.header(None)?;
    assert!(header.contains("uint16_t id;"));
    assert!(header.contains(&format!(
        "#define METADATA_SCHEMA_FINGERPRINT UINT64_C(0x{:016X})",
        fingerprints[0].value
    )));

    let device = layout.prepare(Some("device"))?;
    let block = device.inspect().next().ok_or("missing device block")?;
    assert!(device.header()?.contains("uint16_t id;"));
    assert!(block.fields.iter().any(|field| field.path == "id"
        && matches!(
            field.kind,
            FieldKind::Leaf {
                source: Source::Input { ref name, default: Some(_) },
                ..
            } if name == "DeviceId"
        )));

    let options = BuildOptions {
        conversion: ConversionMode::Strict,
        capture_values: true,
    };
    let variants = ["User".into(), "Default".into()];
    assert_eq!(device.build(None, options)?.ranges[0].bytestream, [7, 0]);
    let encode = |json: &str| {
        let source = JsonDataSource::from_str(json, &variants)?;
        device.build(Some(&source), options)
    };
    let edited = encode(r#"{"User":{"DeviceId":0},"Default":{"DeviceId":4660}}"#)?;
    assert_eq!(edited.ranges[0].bytestream, [0, 0]);
    let values = edited.used_values.ok_or("missing applied values")?;
    assert_eq!(values["flash.toml"]["device"]["id"], 0);
    assert!(encode(r#"{"User":{"DeviceId":65536},"Default":{"DeviceId":4660}}"#).is_err());

    let artifact = encode(r#"{"User":{},"Default":{"DeviceId":4660}}"#)?;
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
