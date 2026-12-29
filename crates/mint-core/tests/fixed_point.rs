use mint_core::data::JsonDataSource;
use mint_core::{BuildOptions, ConversionMode, Layout};

#[path = "common/mod.rs"]
mod common;

#[test]
fn fixed_point_literals_and_arrays_encode_little_endian() {
    let layout = &common::numeric_layout(
        r#"
gain = { value = 1.5, type = "uq8.8" }
round_up = { value = 0.005859375, type = "uq8.8" }
round_even = { value = 0.009765625, type = "uq8.8" }
samples = { value = [0.5, 1.0], type = "uq8.8[2]" }
"#,
    );

    common::build_block(layout, ConversionMode::Strict, None).expect_err("strict rejects rounding");
    let bytes = common::build_block(layout, ConversionMode::Checked, None).expect("build succeeds");
    assert_eq!(
        bytes,
        vec![0x80, 0x01, 0x02, 0x00, 0x02, 0x00, 0x80, 0x00, 0x00, 0x01]
    );
}

#[test]
fn fixed_point_signed_big_endian_values_encode() {
    let layout = r#"
[mint]
abi = "generic-be"

[block.header]
start_address = 0x80000
length = 0x100
padding = 0x00

[block.data]
offset = { value = -1.25, type = "q7.8" }
unit = { value = 1.0, type = "uq8.8" }
"#;

    let bytes = common::build_block(layout, ConversionMode::Strict, None).expect("build succeeds");
    assert_eq!(bytes, vec![0xFE, 0xC0, 0x01, 0x00]);
}

#[test]
fn fixed_point_json_values_and_2d_arrays_encode() {
    let layout = &common::numeric_layout(
        r#"
ratio = { name = "Ratio", type = "uq0.16" }
grid = { name = "Grid", type = "uq8.8[2][2]" }
"#,
    );

    let variants = vec!["Default".to_owned()];
    let ds = JsonDataSource::from_str(
        r#"{"Default":{"Ratio":0.25,"Grid":[[0.5,1.0],[1.5,2.0]]}}"#,
        &variants,
    )
    .expect("datasource loads");

    let bytes =
        common::build_block(layout, ConversionMode::Strict, Some(&ds)).expect("build succeeds");
    assert_eq!(
        bytes,
        vec![0x00, 0x40, 0x80, 0x00, 0x00, 0x01, 0x80, 0x01, 0x00, 0x02]
    );
}

#[test]
fn fixed_point_strict_rejects_overflow_and_lenient_clamps() {
    let layout = &common::numeric_layout(
        r#"
gain = { value = 300.5, type = "uq8.8" }
"#,
    );

    let err =
        common::build_block(layout, ConversionMode::Strict, None).expect_err("strict should fail");
    let message = common::error_chain(&err);
    assert!(
        message.contains("fixed-point type 'uq8.8'") && message.contains("300.5"),
        "unexpected error: {message}"
    );

    let bytes = common::build_block(layout, ConversionMode::Lenient, None)
        .expect("lenient overflow should clamp");
    assert_eq!(bytes, vec![0xFF, 0xFF]);
}

#[test]
fn fixed_point_64bit_float_overflow_clamps_in_lenient_mode() {
    let layout = &common::numeric_layout(
        r#"
unsigned_limit = { value = 18446744073709551616.0, type = "uq64.0" }
signed_limit = { value = 9223372036854775808.0, type = "q63.0" }
"#,
    );

    let err =
        common::build_block(layout, ConversionMode::Strict, None).expect_err("strict should fail");
    assert!(
        common::error_chain(&err).contains("fixed-point type 'uq64.0'"),
        "unexpected strict error: {err}"
    );

    let bytes = common::build_block(layout, ConversionMode::Lenient, None)
        .expect("lenient overflow should clamp");
    assert_eq!(
        bytes,
        vec![
            0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
            0xFF, 0x7F,
        ]
    );
}

#[test]
fn fixed_point_export_json_reports_resolved_numbers() {
    let layout = r#"
[mint]
abi = "generic-le"

[config.header]
start_address = 0x1000
length = 0x40

[config.data]
ratio = { value = 1.5, type = "uq8.8" }
phase = { name = "Phase", type = "uq0.16" }
samples = { value = [0.5, 1.0], type = "uq8.8[2]" }
"#;

    let layout_key = "fixed-point-export.toml";
    let variants = vec!["Default".to_owned()];
    let ds = JsonDataSource::from_str(r#"{"Default":{"Phase":0.25}}"#, &variants)
        .expect("datasource loads");

    let artifact = Layout::parse(layout_key, layout)
        .unwrap()
        .prepare(None)
        .unwrap()
        .build(
            Some(&ds),
            BuildOptions {
                conversion: ConversionMode::Strict,
                capture_values: true,
            },
        )
        .expect("build should succeed");
    let json = artifact.used_values.expect("used values");
    assert_eq!(json[layout_key]["config"]["ratio"].as_f64(), Some(1.5));
    assert_eq!(json[layout_key]["config"]["phase"].as_f64(), Some(0.25));
    assert_eq!(
        json[layout_key]["config"]["samples"],
        serde_json::json!([0.5, 1.0])
    );
}

#[test]
fn fixed_point_rejects_bitmap_ref_and_checksum_storage() {
    for (case, layout, expected) in [
        (
            "fixed-point-bitmap",
            common::numeric_layout(
                r#"
flags = { type = "uq8.8", bitmap = [
    { bits = 8, value = 0 },
    { bits = 8, value = 0 }
] }
"#,
            ),
            "Bitmap does not support fixed-point",
        ),
        (
            "fixed-point-ref",
            common::numeric_layout(
                r#"
target = { value = 1, type = "u16" }
ptr = { ref = "target", type = "uq8.8" }
"#,
            ),
            "Ref does not support fixed-point",
        ),
        (
            "fixed-point-checksum",
            r#"
[mint]
abi = "generic-le"

[mint.checksum.crc32]
polynomial = 0x04C11DB7
start = 0xFFFFFFFF
xor_out = 0xFFFFFFFF
ref_in = true
ref_out = true

[block.header]
start_address = 0x80000
length = 0x100
padding = 0x00

[block.data]
value = { value = 1, type = "u16" }
checksum = { checksum = "crc32", type = "uq8.8" }
"#
            .to_owned(),
            "Checksum does not support fixed-point",
        ),
    ] {
        let err = common::build_block(&layout, ConversionMode::Strict, None)
            .expect_err("build should fail");
        assert!(
            common::error_chain(&err).contains(expected),
            "{case} expected '{expected}', got: {err}"
        );
    }
}
