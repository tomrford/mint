use mint_core::ConversionMode;
use mint_core::data::{DataSource, JsonDataSource};
use mint_core::error::MintError;

#[path = "common/mod.rs"]
mod common;

fn build_inline(
    data: &str,
    conversion: ConversionMode,
    data_source: Option<&dyn DataSource>,
) -> Result<Vec<u8>, MintError> {
    let layout = common::write_layout_file(
        "strict_conversions",
        &format!(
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
        ),
    );
    common::build_block(layout, "block", conversion, data_source)
}

#[test]
fn lenient_conversions_saturate() {
    let bytes = build_inline(
        r#"
overflow.u8_high = { value = 256, type = "u8" }
overflow.u8_low = { value = -1, type = "u8" }
overflow.i8_high = { value = 128, type = "i8" }
overflow.i8_low = { value = -129, type = "i8" }
overflow.u8_float_trunc = { value = 1.5, type = "u8" }
overflow.u8_float_high = { value = 300.0, type = "u8" }
overflow.f32_high = { value = 1e39, type = "f32" }
overflow.f32_low = { value = -1e39, type = "f32" }
"#,
        ConversionMode::Lenient,
        None,
    )
    .expect("lenient converts");

    let mut expected = vec![0xff, 0x00, 0x7f, 0x80, 0x01, 0xff, 0x00, 0x00];
    expected.extend_from_slice(&f32::MAX.to_le_bytes());
    expected.extend_from_slice(&f32::MIN.to_le_bytes());
    assert_eq!(
        &bytes[..16],
        expected.as_slice(),
        "lenient integer and f32 conversions should saturate, while floats to ints truncate"
    );
}

#[test]
fn strict_conversions_reject_lossy_inline_values() {
    for (entry, expected_error) in [
        (
            r#"bad = { value = 16777217.0, type = "f32" }"#,
            "lossy float conversion to f32",
        ),
        (
            r#"bad = { value = 1e39, type = "f32" }"#,
            "out of range for f32",
        ),
        (
            r#"bad = { value = 1.5, type = "u8" }"#,
            "float to integer conversion not allowed unless value is an exact integer",
        ),
        (
            r#"bad = { value = 9007199254740993, type = "f64" }"#,
            "lossy integer to float conversion not allowed in strict mode",
        ),
        (
            r#"bad = { value = 18446744073709551616.0, type = "u64" }"#,
            "out of range for u64",
        ),
        (
            r#"bad = { value = 9223372036854775808.0, type = "i64" }"#,
            "out of range for i64",
        ),
    ] {
        let error = build_inline(entry, ConversionMode::Strict, None)
            .expect_err("strict mode should reject a lossy inline conversion");
        let message = common::error_chain(&error);
        assert!(message.contains(expected_error), "{entry}: {message}");
    }
}

#[test]
fn strict_conversions_reject_lossy_u64_json_value() {
    let variants = vec!["Default".to_owned()];
    let data_source =
        JsonDataSource::from_str(r#"{"Default":{"Value":18446744073709551615}}"#, &variants)
            .expect("datasource loads");

    let error = build_inline(
        r#"bad = { name = "Value", type = "f64" }"#,
        ConversionMode::Strict,
        Some(&data_source),
    )
    .expect_err("strict mode should reject a lossy u64 to f64 conversion");
    assert!(
        common::error_chain(&error)
            .contains("lossy integer to float conversion not allowed in strict mode"),
        "{error}"
    );
}

#[test]
fn strict_conversions_accept_exact_values_and_bool_literals() {
    let bytes = build_inline(
        r#"
exact.float_to_i16 = { value = 42.0, type = "i16" }
exact.int_to_f32 = { value = 16777216, type = "f32" }
bools.true_flag = { value = true, type = "u8" }
bools.false_flag = { value = false, type = "u8" }
bools.array_flags = { value = [true, false, true], type = "u8[3]" }
"#,
        ConversionMode::Strict,
        None,
    )
    .expect("exact strict conversions and bool literals convert");

    assert_eq!(
        &bytes[..13],
        &[
            0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0x4B, 1, 0, 1, 0, 1
        ]
    );
}

#[test]
fn non_finite_inputs_are_rejected_in_all_modes() {
    for value in ["nan", "inf", "-inf"] {
        let entries = ["u8", "f32", "f64", "uq8.8"]
            .map(|scalar| format!(r#"bad = {{ value = {value}, type = "{scalar}" }}"#))
            .into_iter()
            .chain([format!(
                r#"bad = {{ type = "u8", bitmap = [{{ bits = 8, value = {value} }}] }}"#
            )]);
        for entry in entries {
            for conversion in [
                ConversionMode::Checked,
                ConversionMode::Lenient,
                ConversionMode::Strict,
            ] {
                let error = build_inline(&entry, conversion, None)
                    .expect_err("non-finite input should be rejected");
                let message = common::error_chain(&error);
                assert!(
                    message.contains("cannot encode non-finite"),
                    "{entry} {conversion:?}: {message}"
                );
            }
        }
    }
}

#[test]
fn checked_rejects_f32_overflow_even_when_the_cast_would_round_down() {
    let beyond = f64::from(f32::MAX).next_up();
    let entry = format!(r#"gain = {{ type = "f32", value = {beyond:e} }}"#);
    let error = build_inline(&entry, ConversionMode::Checked, None).unwrap_err();
    assert!(common::error_chain(&error).contains("out of range for f32"));
}

#[test]
fn strict_accepts_json_round_tripped_from_a_browser_float32() {
    let source = JsonDataSource::from_str(
        r#"{"Default":{"gain":0.029999999329447746}}"#,
        &["Default".to_owned()],
    )
    .unwrap();
    let bytes = build_inline(r#"gain = "f32""#, ConversionMode::Strict, Some(&source)).unwrap();
    assert_eq!(bytes, 0.03_f32.to_le_bytes());
}

#[test]
fn captured_values_follow_the_encoded_scalars_arrays_and_matrices() {
    use mint_core::BuildOptions;
    let path = common::write_layout_file(
        "applied",
        r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0
length = 64
[block.data]
gain = { type = "f32", default = 3.3 }
samples = { type = "f32[2]", value = [16777217, 1] }
grid = { type = "uq8.8[1][2]" }
"#,
    );
    let source = JsonDataSource::from_str(
        r#"{"Default":{"grid":[[1.3,0.5]]}}"#,
        &["Default".to_owned()],
    )
    .unwrap();
    let artifact = mint_core::Layout::load(&path)
        .unwrap()
        .prepare(None)
        .unwrap()
        .build(
            Some(&source),
            BuildOptions {
                conversion: ConversionMode::Checked,
                capture_values: true,
            },
        )
        .unwrap();
    assert_eq!(
        artifact.ranges[0].bytestream,
        [
            0x33, 0x33, 0x53, 0x40, 0, 0, 0x80, 0x4b, 0, 0, 0x80, 0x3f, 0x4d, 1, 0x80, 0
        ]
    );
    assert_eq!(
        artifact.used_values.unwrap()[&path]["block"],
        serde_json::json!({
            "gain": f64::from(3.3_f32), "samples": [16777216.0, 1.0], "grid": [[1.30078125, 0.5]]
        })
    );
}

#[test]
fn lenient_capture_reports_saturation_and_truncation() {
    let layout = common::write_layout_file(
        "clamped",
        r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0
length = 64
[block.data]
counts = { type = "u8[2]", value = [300, 1.5] }
limit = { type = "uq64.0", value = 1e30 }
ratio = { type = "uq0.64", value = 1.0 }
"#,
    );
    let (_, values) =
        common::build_block_with_values(&layout, "block", ConversionMode::Lenient).unwrap();
    assert_eq!(values["counts"], serde_json::json!([255, 1]));
    assert_eq!(values["limit"], u64::MAX);
    assert_eq!(
        values["ratio"],
        "0.9999999999999999999457898913757247782996273599565029144287109375"
    );
}
