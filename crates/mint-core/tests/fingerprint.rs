use mint_core::{BuildOptions, Layout};

#[path = "common/mod.rs"]
mod common;

fn fingerprint_of(source: &str) -> u64 {
    let config = Layout::parse("fingerprints.toml", source).expect("layout parses");
    config.fingerprints(None).expect("fingerprint calculates")[0].value
}

fn layout_with(data: &str) -> String {
    format!(
        r#"
[mint]
abi = "generic-le"

[block.header]
start_address = 0x1000
length = 0x100

[block.data]
{data}
"#
    )
}

#[test]
fn names_values_and_producer_sources_do_not_change_the_abi_fingerprint() {
    let first = fingerprint_of(
        r#"
[mint]
abi = "generic-le"

[first.header]
start_address = 0x1000
length = 0x100
padding = 0xFF

[first.data]
alpha = { value = 1, type = "u16" }
nested.beta = { value = [1, 2], type = "u8[2]" }
flags = { type = "u8", bitmap = [{ bits = 1, value = 0 }, { bits = 7, name = "Mode" }] }
target = { value = 3, type = "u32" }
pointer = { ref = "target", type = "u32" }
schema = { fingerprint = true, type = "u64" }
"#,
    );
    let second = fingerprint_of(
        r#"
[mint]
abi = "generic-le"

[renamed.header]
start_address = 0x9000
length = 0x400
padding = 0x00

[renamed.data]
different = { name = "External", type = "u16" }
group.items = { value = [8, 9], type = "u8[2]", exact_size = true }
bits = { type = "u8", bitmap = [{ bits = 1, name = "Enabled" }, { bits = 7, value = 4 }] }
destination = { const = "renamed.length", type = "u32" }
address = { ref = "destination", type = "u32" }
compatibility = { fingerprint = true, type = "u64" }
"#,
    );

    assert_eq!(first, second);

    let automatic = fingerprint_of(&layout_with(
        "schema = { fingerprint = true, type = \"u64\" }",
    ));
    let literal = fingerprint_of(&layout_with("renamed = { value = 123, type = \"u64\" }"));
    assert_eq!(automatic, literal);
}

#[test]
fn type_shape_abi_and_ref_topology_change_the_fingerprint() {
    let scalar = fingerprint_of(&layout_with("value = { value = 1, type = \"u32\" }"));
    let floating = fingerprint_of(&layout_with("value = { value = 1, type = \"f32\" }"));
    let array = fingerprint_of(&layout_with(
        "value = { value = [1, 2], type = \"u16[2]\" }",
    ));
    let big_endian = fingerprint_of(
        &layout_with("value = { value = 1, type = \"u32\" }")
            .replace("abi = \"generic-le\"", "abi = \"generic-be\""),
    );
    let left_ref = fingerprint_of(&layout_with(
        r#"
prefix = { value = 0, type = "u8" }
left = { value = 1, type = "u32" }
right = { value = 2, type = "u32" }
pointer = { ref = "left", type = "u32" }
"#,
    ));
    let right_ref = fingerprint_of(&layout_with(
        r#"
prefix = { value = 0, type = "u8" }
left = { value = 1, type = "u32" }
right = { value = 2, type = "u32" }
pointer = { ref = "right", type = "u32" }
"#,
    ));

    assert_ne!(scalar, floating);
    assert_ne!(scalar, array);
    assert_ne!(scalar, big_endian);
    assert_ne!(left_ref, right_ref);
}

#[test]
fn reflist_fingerprint_tracks_topology_but_not_literal_values_or_underfill() {
    let reflist = |targets: &str| {
        fingerprint_of(&layout_with(&format!(
            r#"
target = {{ value = 1, type = "u32" }}
other = {{ value = 2, type = "u32" }}
ptrs = {{ ref = {targets}, type = "u32[3]" }}
"#
        )))
    };
    let underfilled = reflist(r#"["target"]"#);
    let explicit_zero = reflist(r#"["target", 0, 0]"#);
    let arbitrary_literals = reflist(r#"["target", 0x1234, 0x5678]"#);
    let changed_topology = reflist(r#"["target", "other", 0]"#);
    let ordinary_values = fingerprint_of(&layout_with(
        r#"
target = { value = 1, type = "u32" }
other = { value = 2, type = "u32" }
ptrs = { value = [0, 0, 0], type = "u32[3]" }
"#,
    ));

    assert_eq!(underfilled, explicit_zero);
    assert_eq!(underfilled, arbitrary_literals);
    assert_ne!(underfilled, changed_topology);
    assert_ne!(underfilled, ordinary_values);

    let null = fingerprint_of(&layout_with("pointer = { ref = 0, type = \"u32\" }"));
    let external = fingerprint_of(&layout_with(
        "pointer = { ref = 0x40001000, type = \"u32\" }",
    ));
    let ordinary = fingerprint_of(&layout_with("pointer = { value = 0, type = \"u32\" }"));
    assert_eq!(null, external);
    assert_ne!(null, ordinary);
}

#[test]
fn profile_names_do_not_affect_fingerprints_but_effective_layout_does() {
    let generic_source = layout_with(
        r#"
word = { value = 1, type = "u32" }
wide = { value = 2, type = "u64" }
"#,
    );
    let generic = fingerprint_of(&generic_source);
    let arm =
        fingerprint_of(&generic_source.replace("abi = \"generic-le\"", "abi = \"arm-aapcs32-le\""));
    let tricore = fingerprint_of(
        &generic_source.replace("abi = \"generic-le\"", "abi = \"tricore-eabi-le\""),
    );
    let riscv =
        fingerprint_of(&generic_source.replace("abi = \"generic-le\"", "abi = \"riscv-ilp32-le\""));
    let c28x =
        fingerprint_of(&generic_source.replace("abi = \"generic-le\"", "abi = \"ti-c28x-eabi\""));

    assert_eq!(generic, arm);
    assert_eq!(generic, riscv);
    assert_ne!(generic, tricore);
    assert_ne!(generic, c28x);

    let generic_u32 = layout_with("word = { value = 1, type = \"u32\" }");
    let tricore_u32 = generic_u32.replace("abi = \"generic-le\"", "abi = \"tricore-eabi-le\"");
    assert_eq!(fingerprint_of(&generic_u32), fingerprint_of(&tricore_u32));
}

#[test]
fn self_and_cross_block_fingerprints_are_emitted_and_reported() {
    let source = r#"
[mint]
abi = "generic-le"

[config.header]
start_address = 0x1000
length = 0x20

[config.data]
schema = { fingerprint = true, type = "u64" }
value = { value = 7, type = "u16" }

[manifest.header]
start_address = 0x2000
length = 0x20

[manifest.data]
config_schema = { fingerprint = "config", type = "u64" }
manifest_schema = { fingerprint = true, type = "u64" }
"#;
    let config = Layout::parse("fingerprints.toml", source).expect("layout parses");
    let config_fingerprint = 0xA5833E1FC2507C0Eu64;
    let manifest_fingerprint = 0x06EB269D7E8A1153u64;

    let artifact = config
        .prepare(None)
        .and_then(|plan| {
            plan.build(
                None,
                BuildOptions {
                    capture_values: true,
                    ..Default::default()
                },
            )
        })
        .expect("build succeeds");

    assert_eq!(
        &artifact.ranges[0].bytestream[..8],
        &config_fingerprint.to_le_bytes()
    );
    assert_eq!(
        &artifact.ranges[1].bytestream[..8],
        &config_fingerprint.to_le_bytes()
    );
    assert_eq!(
        &artifact.ranges[1].bytestream[8..16],
        &manifest_fingerprint.to_le_bytes()
    );
    let used = artifact.used_values.expect("used values captured");
    assert_eq!(
        used["fingerprints.toml"]["manifest"]["config_schema"].as_u64(),
        Some(config_fingerprint)
    );
}

#[test]
fn fingerprint_targets_are_validated_at_parse_time() {
    let error = Layout::parse(
        "fingerprints.toml",
        &layout_with("schema = { fingerprint = false, type = \"u64\" }"),
    )
    .expect_err("false target fails to parse");
    assert!(
        error
            .to_string()
            .contains("fingerprint must be `true` for the containing block or a block name"),
        "unexpected error: {error}"
    );

    let error = Layout::parse(
        "fingerprints.toml",
        &layout_with("schema = { fingerprint = \"\", type = \"u64\" }"),
    )
    .expect_err("empty target fails to parse");
    assert!(
        error
            .to_string()
            .contains("fingerprint block name must not be empty"),
        "unexpected error: {error}"
    );
}

#[test]
fn selected_blocks_build_despite_invalid_non_target_siblings() {
    let source = r#"
[mint]
abi = "generic-le"

[good.header]
start_address = 0x1000
length = 0x20

[good.data]
schema = { fingerprint = true, type = "u64" }
value = { value = 7, type = "u16" }

[dependent.header]
start_address = 0x1800
length = 0x20

[dependent.data]
bad_schema = { fingerprint = "bad", type = "u64" }

[bad.header]
start_address = 0x2000
length = 0x20

[bad.data]
pointer = { ref = "missing", type = "u32" }
"#;
    let config = Layout::parse("siblings.toml", source).expect("layout parses");
    config
        .fingerprints(None)
        .expect_err("whole-file calculation rejects the bad ref");

    let artifact = config
        .prepare(Some("good"))
        .and_then(|plan| plan.build(None, BuildOptions::default()))
        .expect("selected block builds without touching the invalid sibling");
    assert_eq!(artifact.ranges.len(), 1);

    let error = config
        .prepare(Some("dependent"))
        .and_then(|plan| plan.build(None, BuildOptions::default()))
        .expect_err("selected block fails when the invalid sibling is its fingerprint target");
    let message = common::error_chain(&error);
    assert!(
        message.contains("ref target 'missing' not found in block"),
        "{message}"
    );
}

#[test]
fn fingerprint_static_range_accepts_the_last_address() {
    let config = Layout::parse(
        "test.toml",
        r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0xFFFFFFFF
length = 1
[block.data]
value = { value = 1, type = "u8" }
"#,
    )
    .expect("layout parses");

    config
        .fingerprints(Some("block"))
        .expect("last address is valid");
}

#[test]
fn fingerprint_fields_reject_invalid_storage_and_unknown_blocks() {
    let wrong_type = Layout::parse(
        "test.toml",
        &layout_with("schema = { fingerprint = true, type = \"u32\" }"),
    )
    .expect("layout parses");
    let error = wrong_type.fingerprints(None).expect_err("wrong type fails");
    assert!(error.to_string().contains("Fingerprint type must be u64"));

    let unknown = Layout::parse(
        "test.toml",
        &layout_with("schema = { fingerprint = \"missing\", type = \"u64\" }"),
    )
    .expect("layout parses");
    let error = unknown.fingerprints(None).expect_err("unknown block fails");
    assert!(error.to_string().contains("fingerprint target 'missing'"));
}

#[test]
fn fingerprint_only_targets_obey_the_resolved_size_limit() {
    let config = Layout::parse(
        "test.toml",
        r#"
[mint]
abi = "generic-le"
[large.header]
start_address = 0
length = 8
[large.data]
refs = { ref = [], type = "u64[33554433]" }
[small.header]
start_address = 0
length = 8
[small.data]
schema = { fingerprint = "large", type = "u64" }
"#,
    )
    .unwrap();
    let error = config.fingerprints(Some("small")).unwrap_err();
    assert!(
        error.to_string().contains("materialized block limit"),
        "{error}"
    );
}

#[test]
fn fingerprints_require_at_least_one_selected_block() {
    use mint_core::error::LayoutError;

    let toml = "[mint]\nabi = \"generic-le\"\n";
    let config = Layout::parse("test.toml", toml).expect("empty layout parses");
    assert_eq!(config.block_names().count(), 0);
    assert!(matches!(
        config.fingerprints(None),
        Err(LayoutError::NoBlocksProvided)
    ));

    let path = common::write_layout_file("empty_fingerprint_layout", toml);
    let loaded = Layout::load(&path).unwrap();
    assert!(matches!(
        loaded.fingerprints(None),
        Err(LayoutError::NoBlocksProvided)
    ));
    assert!(matches!(
        loaded.fingerprints(Some("missing")),
        Err(LayoutError::BlockNotFound(_))
    ));
}
