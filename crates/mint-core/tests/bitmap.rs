use mint_core::build::ConversionMode;

#[path = "common/mod.rs"]
mod common;

fn bitmap_layout(data_content: &str) -> String {
    format!(
        r#"
[mint]
abi = "generic-le"

[block.header]
start_address = 0x80000
length = 0x100
padding = 0x00

[block.data]
{data_content}
"#
    )
}

fn build_bitmap(
    name: &str,
    data_content: &str,
    conversion: ConversionMode,
) -> Result<Vec<u8>, mint_core::error::MintError> {
    let layout = bitmap_layout(data_content);
    let path = common::write_layout_file(name, &layout);
    common::build_block(path, "block", conversion, None)
}

#[test]
fn bitmap_storage_packs_literal_signed_and_high_bit_values() {
    let bytes = build_bitmap(
        "bitmap-storage",
        r#"u8_fields = { type = "u8", bitmap = [
    { bits = 1, value = 1 },
    { bits = 2, value = 3 },
    { bits = 5, value = 21 },
] }
u16_fields = { type = "u16", bitmap = [
    { bits = 8, value = 0xAB },
    { bits = 8, value = 0xCD },
] }
signed_fields = { type = "i16", bitmap = [
    { bits = 4, value = -1 },
    { bits = 4, value = -8 },
    { bits = 8, value = 0 },
] }
u32_fields = { type = "u32", bitmap = [
    { bits = 1, value = true },
    { bits = 8, value = 255 },
    { bits = 23, value = 0 },
] }
i8_high_bit = { type = "i8", bitmap = [
    { bits = 8, value = -1 },
] }
i16_high_bit = { type = "i16", bitmap = [
    { bits = 16, value = -32768 },
] }"#,
        ConversionMode::Lenient,
    )
    .expect("bitmap storage should build");

    assert_eq!(
        &bytes[..16],
        &[
            0xAF, 0x00, 0xAB, 0xCD, 0x8F, 0x00, 0x00, 0x00, 0xFF, 0x01, 0x00, 0x00, 0xFF, 0x00,
            0x00, 0x80,
        ]
    );
}

#[test]
fn bitmap_out_of_range_value_saturates_or_errors_by_strictness() {
    let data_content = r#"field = { type = "u8", bitmap = [
    { bits = 3, value = 10 },
    { bits = 5, value = 0 },
] }"#;

    let bytes = build_bitmap("bitmap-saturation", data_content, ConversionMode::Lenient)
        .expect("lenient bitmap value should saturate");
    assert_eq!(bytes[0], 7);

    let error = build_bitmap("bitmap-strict", data_content, ConversionMode::Strict)
        .expect_err("strict bitmap value should be rejected");
    let chain = common::error_chain(&error);
    assert!(
        chain.contains("bitfield value 10 out of range for 3-bit unsigned field (0..=7)"),
        "unexpected error: {chain}"
    );
}

#[test]
fn bitmap_validation_rejects_invalid_shapes() {
    let cases = [
        (
            "wrong-bit-sum",
            r#"field = { type = "u8", bitmap = [
    { bits = 3, value = 0 },
    { bits = 4, value = 0 },
] }"#,
            "Bitmap total bits (7) must equal storage width (8).",
        ),
        (
            "zero-bit-field",
            r#"field = { type = "u8", bitmap = [
    { bits = 0, value = 0 },
    { bits = 8, value = 0 },
] }"#,
            "Bitmap field bits must be > 0.",
        ),
        (
            "float-storage",
            r#"field = { type = "f32", bitmap = [
    { bits = 16, value = 0 },
    { bits = 16, value = 0 },
] }"#,
            "Bitmap requires integer storage type.",
        ),
        (
            "size-key",
            r#"field = { type = "u8", size = 2, bitmap = [
    { bits = 8, value = 0 },
] }"#,
            "size/SIZE keys are forbidden with bitmap.",
        ),
        (
            "field-wider-than-storage",
            r#"field = { type = "u64", bitmap = [
    { bits = 9223372036854775807, value = 0 },
    { bits = 9223372036854775807, value = 0 },
    { bits = 66, value = 0 },
] }"#,
            "Bitmap field bits (9223372036854775807) exceed storage width (64).",
        ),
    ];

    for (name, data_content, expected) in cases {
        let error = build_bitmap(name, data_content, ConversionMode::Lenient)
            .expect_err("invalid bitmap shape should be rejected");
        let chain = common::error_chain(&error);
        assert!(
            chain.contains(expected),
            "{name}: unexpected error: {chain}"
        );
    }
}

#[test]
fn capture_preserves_each_bitmap_subfield_when_names_collide() {
    use mint_core::build::{BlockSelector, BuildRequest, build};
    use mint_core::data::JsonDataSource;
    use mint_core::inspect::{FieldKind, Source};
    use serde_json::json;

    let layout = bitmap_layout(
        r#"flags = { type = "u16", bitmap = [
    { bits = 2, value = 1 },
    { bits = 2, name = "reserved_0_2" },
    { bits = 2, name = "mode" },
    { bits = 2, name = "bits_8_2" },
    { bits = 2, name = "mode" },
    { bits = 6, value = 0 },
] }"#,
    );
    let path = common::write_layout_file("bitmap-report", &layout);
    let config = mint_core::layout::load_layout(&path).unwrap();
    let report = mint_core::inspect::layout(&config, Some("block")).unwrap();
    let flags = report[0].fields.iter().find(|f| f.path == "flags").unwrap();
    let FieldKind::Leaf {
        source: Source::Bitmap(bits),
        ..
    } = &flags.kind
    else {
        panic!("expected bitmap storage");
    };
    let uses: Vec<_> = bits
        .iter()
        .filter(|b| b.input == Some("mode"))
        .map(|b| (b.offset, b.bits))
        .collect();
    assert_eq!(uses, [(4, 2), (8, 2)]);

    let source = JsonDataSource::from_value(
        json!({"Default": {"reserved_0_2": 2, "bits_8_2": 2, "mode": 1}}),
        &["Default".into()],
    )
    .unwrap();
    let artifact = build(BuildRequest {
        blocks: vec![BlockSelector::all(&path)],
        data_source: Some(&source),
        conversion: ConversionMode::Strict,
        capture_values: true,
    })
    .expect("reusing source names should still produce a report");

    assert_eq!(artifact.ranges[0].bytestream, [0x99, 0x01]);
    assert_eq!(
        artifact.used_values.unwrap()[&path]["block"]["flags"],
        json!({
            "reserved_0_2": 1, "bits_2_2": 2, "mode": 1, "bits_8_2": 2, "bits_8_2_": 1,
            "reserved_10_6": 0
        })
    );
}
