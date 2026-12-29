use mint_core::{ConversionMode, Layout};

#[path = "common/mod.rs"]
mod common;

fn layout_error(file_stem: &str, block_name: &str, data: &str) -> String {
    let layout = format!(
        r#"
[mint]
abi = "generic-le"

[{block_name}.header]
start_address = 0x1000
length = 0x20

[{block_name}.data]
{data}
"#
    );
    Layout::parse(file_stem, &layout)
        .expect_err("layout should be rejected")
        .to_string()
}

#[test]
fn toml_requires_a_supported_abi_and_rejects_unknown_settings() {
    for (settings, expected, detail) in [
        ("", "missing field", "abi"),
        (r#"abi = "unknown""#, "unknown ABI", "generic-le"),
        (
            "abi = \"generic-le\"\nunknown = true",
            "unknown field",
            "unknown",
        ),
        (r#"endianness = "little""#, "unknown field", "endianness"),
        (
            "abi = \"generic-le\"\nvirtual_offset = 0",
            "unknown field",
            "virtual_offset",
        ),
        (
            "abi = \"generic-le\"\n[block]\nunexpected = true",
            "unknown field",
            "unexpected",
        ),
    ] {
        let layout = format!(
            r#"
[mint]
{settings}
[block.header]
start_address = 0x1000
length = 0x20
[block.data]
value = {{ value = 1, type = "u16" }}
"#
        );
        let message = Layout::parse("settings.toml", &layout)
            .expect_err("layout should be rejected")
            .to_string();
        assert!(
            message.contains(expected) && message.contains(detail),
            "{settings:?}: {message}"
        );
    }
}

#[test]
fn leaf_errors_preserve_the_field_and_location() {
    let error = layout_error(
        "unknown-scalar-type",
        "block",
        r#"bad_field = { value = 1, type = "u33" }"#,
    );
    assert!(error.contains("unknown scalar type 'u33'"), "{error}");
    assert!(error.contains("bad_field"), "{error}");
    assert!(
        error.contains("line") && error.contains("column"),
        "{error}"
    );
}

#[test]
fn leaf_rejects_malformed_and_unsupported_fixed_point_types() {
    for (scalar_type, expected) in [
        ("q8", "invalid fixed-point type"),
        ("q8.8.8", "invalid fixed-point type"),
        ("q16.-1", "invalid fixed-point type"),
        ("uq", "invalid fixed-point type"),
        ("uq8.", "invalid fixed-point type"),
        ("q3.10", "unsupported fixed-point width"),
    ] {
        let error = layout_error(
            "invalid-fixed-point",
            "block",
            &format!(r#"field = {{ value = 1, type = "{scalar_type}" }}"#),
        );
        assert!(
            error.contains(expected) && error.contains(scalar_type),
            "expected '{expected}' for {scalar_type}, got: {error}"
        );
    }
}

#[test]
fn leaf_rejects_unknown_keys_and_conflicting_sources() {
    let unknown = layout_error(
        "unknown-leaf-key",
        "block",
        r#"field = { value = 1, type = "u8", sizee = 4 }"#,
    );
    assert!(
        unknown.contains("unknown leaf key") && unknown.contains("sizee"),
        "{unknown}"
    );

    let multiple = layout_error(
        "multiple-leaf-sources",
        "block",
        r#"field = { ref = 0, value = 1, type = "u16" }"#,
    );
    assert!(
        multiple.contains("exactly one source key")
            && multiple.contains("ref")
            && multiple.contains("value"),
        "{multiple}"
    );
}

#[test]
fn bitmap_field_rejects_unknown_keys() {
    let error = layout_error(
        "unknown-bitmap-key",
        "block",
        r#"flags = { type = "u8", bitmap = [{ bit = 8, value = 0 }] }"#,
    );
    assert!(
        error.contains("unknown bitmap field key") && error.contains("bit"),
        "{error}"
    );
}

#[test]
fn nested_members_named_type_and_value_build() {
    let layout = r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0x1000
length = 0x20
[block.data]
outer.type = { value = 1, type = "u8" }
outer.value = { value = 2, type = "u8" }
"#;
    let bytes = common::build_block(layout, ConversionMode::Checked, None).expect("block builds");
    assert_eq!(bytes, [1, 2]);
}

#[test]
fn parse_rejects_quoted_dotted_keys() {
    let error = layout_error(
        "aliased-paths",
        "block",
        r#""a.b" = { value = 0x11, type = "u32" }"#,
    );
    assert!(error.contains("quoted dotted field name 'a.b'"), "{error}");
    assert!(error.contains("use a nested table instead"), "{error}");
}

#[test]
fn parse_rejects_invalid_field_and_block_names() {
    for (file_stem, block_name, data, expected) in [
        (
            "keyword-field",
            "block",
            r#"for = { value = 1, type = "u8" }"#,
            "field name 'for' is a C keyword",
        ),
        (
            "invalid-field",
            "block",
            r#""not-valid" = { value = 1, type = "u8" }"#,
            "field name 'not-valid' is not a valid C identifier",
        ),
        (
            "invalid-block",
            "not-valid",
            r#"field = { value = 1, type = "u8" }"#,
            "block name 'not-valid' is not a valid C identifier",
        ),
        (
            "reserved-field",
            "block",
            r#"__value = { value = 1, type = "u8" }"#,
            "field name '__value' is reserved by C",
        ),
        (
            "reserved-block",
            "_config",
            r#"field = { value = 1, type = "u8" }"#,
            "block name '_config' is reserved by C",
        ),
    ] {
        let error = layout_error(file_stem, block_name, data);
        assert!(
            error.contains(expected),
            "expected {expected:?}, got: {error}"
        );
    }
}
