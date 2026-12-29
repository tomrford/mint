use mint_core::OutputFormat;
use mint_core::{BlockSelector, BuildOptions, Layout, Selection};
use std::path::PathBuf;

#[path = "common/mod.rs"]
mod common;

fn simple_block_selector(file: &str) -> BlockSelector {
    BlockSelector::named(file, "simple_block")
}

#[test]
fn build_deduplicates_equivalent_layout_paths() {
    let first_path = "tests/data/blocks.toml";
    let artifact = Selection::load(&[
        simple_block_selector(first_path),
        simple_block_selector("tests/data/./blocks.toml"),
    ])
    .unwrap()
    .prepare()
    .unwrap()
    .build(None, BuildOptions::default())
    .expect("equivalent layout paths should be deduplicated");

    assert_eq!(artifact.stats.block_stats.len(), 1);
    assert_eq!(
        artifact.stats.block_stats[0].layout,
        PathBuf::from(first_path)
    );

    #[cfg(target_os = "linux")]
    Selection::load(&[
        simple_block_selector(first_path),
        simple_block_selector("tests/data/blocks.toml/"),
    ])
    .expect_err("invalid trailing-slash spelling must not reuse a cached valid selector");
}

#[test]
fn in_memory_selection_preserves_input_names_and_requested_order() {
    let layout = |name, start, input| {
        Layout::parse(
            name,
            &format!(
                r#"
[mint]
abi = "generic-le"
[device.header]
start_address = {start}
length = 2
[device.data]
limit = {{type="u16", name="{input}", default=24}}
"#
            ),
        )
        .unwrap()
    };
    let layouts = [
        layout("front.toml", 0, "Front limit"),
        layout("rear.toml", 2, "Rear limit"),
    ];
    let rear = BlockSelector::named("rear.toml", "device");
    let selection = Selection::from_layouts(
        &layouts,
        &[rear.clone(), BlockSelector::all("front.toml"), rear],
    )
    .unwrap();
    let plan = selection.prepare().unwrap();
    let names = plan.inspect().map(|b| b.layout).collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            std::path::Path::new("rear.toml"),
            std::path::Path::new("front.toml")
        ]
    );
    let data = mint_core::data::JsonDataSource::from_str(
        r#"{"User":{"Rear limit":48}}"#,
        &["User".into()],
    )
    .unwrap();
    let result = plan
        .build(
            Some(&data),
            BuildOptions {
                capture_values: true,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(result.ranges[0].bytestream, [48, 0]);
    assert_eq!(result.ranges[1].bytestream, [24, 0]);
    assert_eq!(
        result.used_values.unwrap(),
        serde_json::json!({
            "rear.toml":{"device":{"limit":48}}, "front.toml":{"device":{"limit":24}}
        })
    );
}

#[test]
fn prepared_layout_separates_alignment_from_unused_capacity_across_edits() {
    use mint_core::data::JsonDataSource;

    let config = Layout::parse(
        "device.toml",
        r#"
[mint]
abi = "generic-le"
[sample.header]
start_address = 0
length = 32
[sample.data]
tag = { type = "u8", value = 255 }
count = { type = "u32", value = 0xFFFFFFFF }
items = { type = "u8[5]", default = [255,255] }

[other.header]
start_address = 32
length = 96
[other.data]
grid = { type = "u16[2][2]", default = [[1,2]] }
links = { type = "u32[2]", ref = [0] }
label = { type = "u16[4]", value = "é" }
bytes = { type = "u8[4]", value = [255] }
"#,
    )
    .unwrap();
    let plan = config.prepare(None).unwrap();
    let sample = plan.inspect().next().unwrap();
    let layout = sample.layout_stats;
    assert_eq!(layout.allocated_size, 32);
    assert_eq!(layout.reserved_size, 16);
    assert_eq!(layout.alignment_padding, 6); // three before count and three at the tail
    assert_eq!(layout.field_capacity(), 10);
    assert_eq!(layout.free_space(), 16);
    assert_eq!(layout.space_reserved_pct(), 50.0);

    let first = plan.build(None, BuildOptions::default()).unwrap();
    assert_eq!(first.ranges[0].bytestream, [0xff; 16]);
    let stats = &first.stats;
    let sample = &stats.block_stats[0];
    assert_eq!(sample.layout_stats, layout);
    assert_eq!(sample.unused_capacity, 3);
    assert_eq!(sample.data_size(), 7);
    assert_eq!(sample.utilisation_pct(), 21.875);
    // Unused row, zero-filled address, widened string tail and short literal array.
    assert_eq!(stats.block_stats[1].unused_capacity, 4 + 4 + 4 + 3);
    assert_eq!(stats.total_alignment_padding, 6);
    assert_eq!(stats.total_unused_capacity, 18);
    assert_eq!(stats.field_capacity(), 38);
    assert_eq!(stats.data_size(), 20);
    assert_eq!(stats.free_space(), 84);
    assert_eq!(stats.utilisation_pct(), 15.625);

    let edit = JsonDataSource::from_str(
        r#"{"Edit":{"items":[255,255,255,255,255]}}"#,
        &["Edit".into()],
    )
    .unwrap();
    let full = plan.build(Some(&edit), BuildOptions::default()).unwrap();
    assert_eq!(full.ranges[0].bytestream, [0xff; 16]);
    assert_eq!(full.stats.block_stats[0].unused_capacity, 0);
    assert_eq!(full.stats.data_size(), 23);
}

#[test]
fn c28x_build_renders_standard_octet_addresses() {
    let config = Layout::parse(
        "c28x.toml",
        r#"
[mint]
abi = "ti-c28x-eabi"

[block.header]
start_address = 0x1000
length = 8

[block.data]
first = { value = 0x1234, type = "u16" }
label = { value = "OK", type = "u16[2]" }
second = { value = 0x5678, type = "u16" }
"#,
    )
    .expect("layout string should parse");

    let artifact = config
        .prepare(Some("block"))
        .and_then(|plan| plan.build(None, BuildOptions::default()))
        .expect("C28x block should build");

    assert_eq!(artifact.ranges[0].start_address, 0x1000);
    assert_eq!(artifact.ranges[0].output_start_address().unwrap(), 0x2000);
    assert_eq!(
        artifact.ranges[0].bytestream,
        [0x34, 0x12, 0x4F, 0x00, 0x4B, 0x00, 0x78, 0x56]
    );
    let output = artifact.render(OutputFormat::Hex, 16).expect("hex renders");
    assert!(
        output.lines().any(|line| line.starts_with(":08200000")),
        "{output}"
    );
}

#[test]
fn c28x_hex_preserves_word_pointer_and_crc_over_padded_octets() {
    let path = common::write_layout_file(
        "c28x_crc",
        r#"
[mint]
abi = "ti-c28x-eabi"
[mint.checksum.crc32]
polynomial = 0x04C11DB7
start = 0xFFFFFFFF
xor_out = 0xFFFFFFFF
ref_in = true
ref_out = true

[config.header]
start_address = 0x87FFE
length = 32
padding = 0xFF
[config.data]
tag = { type = "u16", value = 0x1234 }
target = { type = "u32", value = 0xABCDEF01 }
ptr = { type = "u32", ref = "target" }
crc = { type = "u32", checksum = "crc32" }
"#,
    );
    let artifact = Layout::load(path)
        .unwrap()
        .prepare(Some("config"))
        .unwrap()
        .build(None, BuildOptions::default())
        .unwrap();

    // The pointer holds word address 0x88000. CRC-32 over octets
    // 0x10FFFC..=0x110007 (including FF FF) is 0x88478944.
    assert_eq!(
        artifact.render(OutputFormat::Hex, 16).unwrap(),
        ":020000040010EA
:04FFFC003412FFFFBD
:020000040011E9
:0C00000001EFCDAB008008004489478868
:00000001FF"
    );
}

#[test]
fn u16_strings_encode_utf8_bytes_in_abi_byte_order() {
    for (abi, expected) in [
        ("generic-le", [0x41, 0x00, 0xC3, 0x00, 0xA9, 0x00]),
        ("generic-be", [0x00, 0x41, 0x00, 0xC3, 0x00, 0xA9]),
    ] {
        let source = format!(
            r#"
[mint]
abi = "{abi}"

[block.header]
start_address = 0
length = 6

[block.data]
label = {{ value = "Aé", type = "u16[3]" }}
"#
        );
        let config = Layout::parse("string.toml", &source).expect("layout string should parse");
        let artifact = config
            .prepare(Some("block"))
            .and_then(|plan| plan.build(None, BuildOptions::default()))
            .expect("u16 string should build");

        assert_eq!(artifact.ranges[0].bytestream, expected, "ABI {abi}");
    }
}

#[test]
fn c28x_rejects_scaled_output_address_overflow() {
    let config = Layout::parse(
        "c28x-overflow.toml",
        r#"
[mint]
abi = "ti-c28x-eabi"

[overflow.header]
start_address = 0x80000000
length = 2

[overflow.data]
value = { value = 1, type = "u16" }
"#,
    )
    .expect("layout string should parse");

    let error = config
        .prepare(Some("overflow"))
        .and_then(|plan| plan.build(None, BuildOptions::default()))
        .expect_err("scaled C28x range should be rejected");

    assert!(
        common::error_chain(&error).contains("octet-addressed output range"),
        "{error}"
    );
}
