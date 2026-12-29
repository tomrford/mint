use mint_core::data::JsonDataSource;
use mint_core::{ConversionMode, Layout};

#[path = "common/mod.rs"]
mod common;

#[test]
fn materialized_block_limit_fails_before_allocation() {
    let size = 256 * 1024 * 1024 + 1;
    let layout = format!(
        r#"
[mint]
abi = "generic-le"

[block.header]
start_address = 0
length = {size}

[block.data]
value = {{ value = "", type = "u8[{size}]" }}
"#
    );

    let error = Layout::parse("large.toml", &layout)
        .unwrap()
        .prepare(None)
        .err()
        .expect("oversized materialized block should be rejected before allocation");
    let chain = common::error_chain(&error);
    assert!(
        chain.contains("exceeds Mint's materialized block limit"),
        "{chain}"
    );
}

#[test]
fn zero_extent_arrays_fail_during_block_build() {
    let layout = literal_layout(r#"values = { value = [], type = "u8[0]" }"#);
    let error = common::build_block(&layout, ConversionMode::Checked, None)
        .expect_err("zero-extent arrays are invalid layouts");
    let chain = common::error_chain(&error);
    assert!(
        chain.contains("array 'values' has a zero extent"),
        "{chain}"
    );
}

fn literal_layout(data: &str) -> String {
    format!(
        r#"
[mint]
abi = "generic-le"

[mint.const]
magic = 0xDEADBEEF
label = "AB"
octets = [192, 168, 1, 10]
mixed = [1, "A"]

[block.header]
start_address = 0x1000
length = 0x40

[block.data]
{data}
"#
    )
}

/// Reject static errors before any data source is opened, including in an editor.
fn assert_static_error(toml: &str, expected: &[&str]) {
    let layout = Layout::parse("invalid.toml", toml).unwrap();
    for (operation, result) in [
        ("prepare", layout.prepare(None).map(drop)),
        ("header", layout.header(None).map(drop)),
        (
            "inspect",
            layout.inspect(None).map(drop).map_err(Into::into),
        ),
        (
            "fingerprint",
            layout.fingerprints(None).map(drop).map_err(Into::into),
        ),
    ] {
        let Err(error) = result else {
            panic!("{operation} accepted {toml}, expected {expected:?}");
        };
        let message = common::error_chain(&error);
        assert!(
            message.contains("block 'block'") && expected.iter().all(|part| message.contains(part)),
            "{operation} expected {expected:?} for {toml}, got {message}"
        );
    }
}

#[test]
fn valid_literal_shapes_build_and_describe_the_same_block() {
    let valid = literal_layout(
        r#"
scalar = { const = "magic", type = "u32" }
text = { value = "AB", type = "u16[2]", exact_size = true }
named = { const = "label", type = "u8[4]" }
octets = { const = "octets", type = "u8[4]", exact_size = true }
padded = { value = [1, 2], type = "u8[4]" }
"#,
    );
    let layout = Layout::parse("valid.toml", &valid).unwrap();
    let plan = layout.prepare(None).unwrap();
    let image = plan.build(None, Default::default()).unwrap();
    assert_eq!(
        layout.inspect(None).unwrap()[0].layout_stats.reserved_size,
        20
    );
    assert_eq!(
        image.ranges[0].bytestream,
        [
            0xef, 0xbe, 0xad, 0xde, b'A', 0, b'B', 0, b'A', b'B', 0xff, 0xff, 192, 168, 1, 10, 1,
            2, 0xff, 0xff
        ]
    );
    layout.header(None).unwrap();
    layout.fingerprints(None).unwrap();
}

#[test]
fn static_validation_rejects_invalid_blocks_across_operations() {
    for (toml, expected) in [
        (
            r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0x1000
length = 0x40
[block.data]
type = "u8"
value = 7
"#,
            vec!["block data must be a table of fields"],
        ),
        (
            r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0x1000
length = 4
[block.data]
value = { value = 1, type = "u64" }
"#,
            vec!["resolved layout size (8 octets) exceeds configured block length (4 octets)"],
        ),
        (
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
start_address = 0
length = 16
[block.data]
checksum = { checksum = "crc32", type = "u32" }
"#,
            vec!["Checksum must follow at least one data byte"],
        ),
        (
            r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0x10000
length = 16
[block.data]
target = { value = 1, type = "u32" }
pointer = { ref = "target", type = "u16" }
"#,
            vec![
                "ref 'pointer' target 'target'",
                "does not fit storage type u16",
            ],
        ),
        (
            r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0xFFFFFFFF
length = 8
[block.data]
value = { value = 1, type = "u64" }
"#,
            vec!["exceeds the 32-bit address space"],
        ),
        (
            r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0xFFFFF000
length = 0x2000
[block.data]
value = { value = 1, type = "u8" }
"#,
            vec!["exceeds the 32-bit address space"],
        ),
    ] {
        assert_static_error(toml, &expected);
    }
}

#[test]
fn static_validation_rejects_invalid_literal_shapes_across_operations() {
    for (data, expected) in [
        (
            r#"v = { type = "u8[2]", exact_size = true, default = [1] }"#,
            vec!["smaller than defined size"],
        ),
        (
            r#"m = { type = "u8[2][2]", default = [[1]] }"#,
            vec!["column count mismatch"],
        ),
        (
            r#"nested.value = { const = "missing", type = "u32" }"#,
            vec![
                "in field 'nested': in field 'value'",
                "Const 'missing' not found in [mint.const]",
            ],
        ),
        (
            r#"x = { value = [1, 2, 3, 4], type = "u8[2][2]" }"#,
            vec!["2D arrays within the layout file are not supported"],
        ),
        (
            r#"x = { value = 5, type = "u8[4]" }"#,
            vec!["Array dimensions are invalid for scalar value"],
        ),
        (
            r#"x = { const = "magic", type = "u8[4]" }"#,
            vec!["Array dimensions are invalid for scalar const"],
        ),
        (
            r#"x = { value = [1, 2], type = "u8" }"#,
            vec!["Array value requires a one-dimensional array type"],
        ),
        (
            r#"x = { value = "AB", type = "u8" }"#,
            vec!["String value requires a one-dimensional array type"],
        ),
        (
            r#"x = { const = "octets", type = "u8" }"#,
            vec!["Array const requires a one-dimensional array type"],
        ),
        (
            r#"x = { const = "label", type = "u8" }"#,
            vec!["String const requires a one-dimensional array type"],
        ),
        (
            r#"x = { value = "AB", type = "u32[4]" }"#,
            vec!["Strings should have type u8 or u16"],
        ),
        (
            r#"x = { const = "label", type = "i16[4]" }"#,
            vec!["Strings should have type u8 or u16"],
        ),
        (
            r#"x = { value = [1, 2, 3], type = "u8[2]" }"#,
            vec!["Array/string is larger than defined size"],
        ),
        (
            r#"x = { const = "label", type = "u8[3]", exact_size = true }"#,
            vec!["Array/string is smaller than defined size (exact_size = true)"],
        ),
        (
            r#"x = { value = [1, "A"], type = "u8[2]" }"#,
            vec!["Cannot convert string to scalar type"],
        ),
        (
            r#"x = { const = "mixed", type = "u8[2]" }"#,
            vec!["Cannot convert string to scalar type"],
        ),
    ] {
        assert_static_error(&literal_layout(data), &expected);
    }
}

#[test]
fn exact_size_accepts_exact_and_rejects_underfilled_1d() {
    let exact = literal_layout(
        r#"values = { value = [1, 2, 3, 4, 5], type = "u16[5]", exact_size = true }"#,
    );
    let bytes = common::build_block(&exact, ConversionMode::Checked, None)
        .expect("exact_size should accept an exact array length");
    assert_eq!(&bytes[..10], &[1, 0, 2, 0, 3, 0, 4, 0, 5, 0]);

    let underfilled =
        literal_layout(r#"values = { value = [1, 2, 3], type = "u16[5]", exact_size = true }"#);
    let error = common::build_block(&underfilled, ConversionMode::Checked, None)
        .expect_err("exact_size should reject underfilled array");
    let chain = common::error_chain(&error);
    assert!(
        chain.contains("in field 'values'") && chain.contains("smaller than defined size"),
        "{chain}"
    );
}

#[test]
fn exact_size_rejects_underfilled_2d() {
    let layout = literal_layout(
        r#"matrix = { name = "CalibrationMatrix", type = "i16[5][3]", exact_size = true }"#,
    );

    let ds = JsonDataSource::from_str(
        r#"{"Default":{"CalibrationMatrix":[[1,2,3],[4,5,6],[7,8,9]]}}"#,
        &["Default".into()],
    )
    .expect("matrix loads");

    let error = common::build_block(&layout, ConversionMode::Checked, Some(&ds))
        .expect_err("exact_size should reject underfilled 2D array");
    let chain = common::error_chain(&error);
    assert!(
        chain.contains(
            "in field 'matrix': data value export failed: 2D array row count smaller than defined size (exact_size = true)"
        ),
        "{chain}"
    );
}

#[test]
fn removed_size_keys_are_unknown_fields() {
    for (keys, unknown) in [
        ("size = 5", "'size'"),
        ("SIZE = 5", "'SIZE'"),
        ("size = 5, SIZE = 10", "'size', 'SIZE'"),
    ] {
        let layout = literal_layout(&format!(r#"values = {{ type = "u16", {keys} }}"#));
        let error = Layout::parse("size_enforcement.toml", &layout)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("unknown leaf key") && error.contains(unknown),
            "{error}"
        );
    }
}

#[test]
fn shorthand_preserves_single_element_arrays_and_matrix_padding() {
    let layout = literal_layout("single = \"u8[1]\"\ngrid = \"uq8.8[2][2]\"");
    let ds = JsonDataSource::from_str(
        r#"{"Default":{"single":[7],"grid":[[1.5,2]]}}"#,
        &["Default".into()],
    )
    .unwrap();
    let bytes = common::build_block(&layout, ConversionMode::Strict, Some(&ds)).unwrap();
    assert_eq!(bytes, [7, 0xff, 0x80, 1, 0, 2, 0xff, 0xff, 0xff, 0xff]);
}

#[test]
fn invalid_array_types_and_scalar_length_checks_are_rejected() {
    for ty in [
        "u8[]",
        "u8[2",
        "u8[+2]",
        "u8[2][3][4]",
        "u8[2]x",
        "u8[18446744073709551616]",
    ] {
        let layout = literal_layout(&format!(r#"values = "{ty}""#));
        let error = Layout::parse("size_enforcement.toml", &layout)
            .unwrap_err()
            .to_string();
        assert!(error.contains(ty), "{error}");
    }
    let layout = literal_layout(r#"value = { type = "u16", exact_size = true }"#);
    let error = Layout::parse("size_enforcement.toml", &layout)
        .unwrap_err()
        .to_string();
    assert!(error.contains("exact_size requires an array"), "{error}");
}
