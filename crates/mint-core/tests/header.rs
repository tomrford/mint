#[path = "common/mod.rs"]
mod common;

use mint_core::build::{BlockSelector, ConversionMode};

fn generate(name: &str, layout: &str, blocks: impl FnOnce(&str) -> Vec<BlockSelector>) -> String {
    let path = common::write_layout_file(name, layout);
    mint_core::header::generate(&blocks(&path)).expect("header generates")
}

fn error(name: &str, layout: &str) -> String {
    let path = common::write_layout_file(name, layout);
    let error = mint_core::header::generate(&[BlockSelector::all(path)])
        .expect_err("header generation should fail");
    common::error_chain(&error)
}

fn include_layout(block: &str, settings: &str) -> String {
    format!(
        r#"
[mint]
abi = "generic-le"
{settings}
[{block}.header]
start_address = 0
length = 16
[{block}.data]
schema = {{ fingerprint = true, type = "u64" }}
value = {{ value = 42, type = "u32" }}
"#
    )
}

#[test]
fn header_includes_default_replace_and_suppress_without_changing_layout() {
    let default_path = common::write_layout_file("default-includes", &include_layout("block", ""));
    let default_header = mint_core::header::generate(&[BlockSelector::all(&default_path)]).unwrap();
    let default_bytes =
        common::build_block(&default_path, "block", ConversionMode::Checked, None).unwrap();

    for (settings, expected) in [
        (
            "",
            vec![
                "#include <limits.h>",
                "#include <stddef.h>",
                "#include <stdint.h>",
            ],
        ),
        (
            "[mint.header]",
            vec![
                "#include <limits.h>",
                "#include <stddef.h>",
                "#include <stdint.h>",
            ],
        ),
        (
            "[mint.header]\nincludes = ['\"platform/types.h\"', '<project/extra.h>']",
            vec![
                "#include \"platform/types.h\"",
                "#include <project/extra.h>",
            ],
        ),
        ("[mint.header]\nincludes = []", vec![]),
    ] {
        let path = common::write_layout_file("includes", &include_layout("block", settings));
        let header = mint_core::header::generate(&[BlockSelector::all(&path)]).unwrap();
        assert_eq!(
            header
                .lines()
                .filter(|line| line.starts_with("#include"))
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            header.split_once("#define BLOCK_START_ADDRESS").unwrap().1,
            default_header
                .split_once("#define BLOCK_START_ADDRESS")
                .unwrap()
                .1
        );
        assert_eq!(
            common::build_block(&path, "block", ConversionMode::Checked, None).unwrap(),
            default_bytes
        );
    }
}

#[test]
fn rejects_invalid_header_include_tokens() {
    for include in [
        "",
        "types.h",
        "<>",
        "\"\"",
        "<types.h\"",
        "<types.h> trailing",
        "\"types.h\"\n#error injected",
        "<types\r.h>",
        "<types\0.h>",
        "<types\\name.h>",
        "<<types.h>>",
        "\"types\"name.h\"",
    ] {
        let settings = format!(
            "[mint.header]\nincludes = {}",
            serde_json::to_string(&[include]).unwrap()
        );
        let message = error("invalid-include", &include_layout("block", &settings));
        assert!(
            message.contains("invalid [mint.header].includes entry"),
            "{message}"
        );
        assert!(message.contains("invalid-include"), "{message}");
    }
    let message = error(
        "unknown-header-setting",
        &include_layout("block", "[mint.header]\ninclude = []"),
    );
    assert!(message.contains("unknown field `include`"), "{message}");
}

#[test]
fn combined_layouts_require_identical_effective_include_lists() {
    for (first, second, expected_includes) in [
        (
            "",
            "[mint.header]\nincludes = ['<limits.h>', '<stddef.h>', '<stdint.h>']",
            Some(
                [
                    "#include <limits.h>",
                    "#include <stddef.h>",
                    "#include <stdint.h>",
                ]
                .as_slice(),
            ),
        ),
        (
            "[mint.header]\nincludes = ['\"types.h\"']",
            "[mint.header]\nincludes = ['\"types.h\"']",
            Some(["#include \"types.h\""].as_slice()),
        ),
        (
            "[mint.header]\nincludes = []",
            "[mint.header]\nincludes = []",
            Some([].as_slice()),
        ),
        ("", "[mint.header]\nincludes = ['\"types.h\"']", None),
        ("[mint.header]\nincludes = []", "", None),
        (
            "[mint.header]\nincludes = ['<a.h>', '<b.h>']",
            "[mint.header]\nincludes = ['<b.h>', '<a.h>']",
            None,
        ),
    ] {
        let first_path =
            common::write_layout_file("first-includes", &include_layout("first", first));
        let second_path =
            common::write_layout_file("second-includes", &include_layout("second", second));
        let result = mint_core::header::generate(&[
            BlockSelector::all(&first_path),
            BlockSelector::all(&second_path),
        ]);
        if let Some(expected_includes) = expected_includes {
            let header = result.unwrap();
            assert!(header.contains("} first_t;"));
            assert!(header.contains("} second_t;"));
            assert_eq!(
                header
                    .lines()
                    .filter(|line| line.starts_with("#include"))
                    .collect::<Vec<_>>(),
                expected_includes
            );
        } else {
            let message = common::error_chain(&result.unwrap_err());
            assert!(
                message.contains("[mint.header].includes must match"),
                "{message}"
            );
            assert!(message.contains(&first_path), "{message}");
            assert!(message.contains(&second_path), "{message}");
        }
    }
}

#[test]
fn generated_fields_can_omit_storage_without_reinterpreting_nested_inputs() {
    let layout = r#"
[mint]
abi = "generic-le"
[mint.checksum.crc32]
polynomial = 0x04C11DB7
start = 0xFFFFFFFF
xor_out = 0xFFFFFFFF
ref_in = true
ref_out = true

[config.header]
start_address = 0
length = 64
[config.data]
meta.checksum = "u32"
other.fingerprint = "u16[1]"
schema = { fingerprint = true }
crc = { checksum = "crc32" }

[manifest.header]
start_address = 64
length = 8
[manifest.data]
expected = { fingerprint = "config" }
"#;
    let header = generate("generated_fields", layout, |path| {
        vec![BlockSelector::all(path)]
    });
    for field in [
        "uint32_t checksum;",
        "uint16_t fingerprint[",
        "uint64_t schema;",
        "uint32_t crc;",
        "uint64_t expected;",
    ] {
        assert!(header.contains(field), "{header}");
    }
}

#[test]
fn maps_all_scalar_fixed_point_and_storage_types() {
    let header = generate(
        "header-types",
        r#"
[mint]
abi = "generic-le"

[mint.checksum.crc32]
polynomial = 0x04C11DB7
start = 0xFFFFFFFF
xor_out = 0xFFFFFFFF
ref_in = true
ref_out = true

[types.header]
start_address = 0
length = 0x200

[types.data]
u8_value = { name = "U8", type = "u8" }
u16_value = { name = "U16", type = "u16" }
u32_value = { name = "U32", type = "u32" }
u64_value = { name = "U64", type = "u64" }
i8_value = { name = "I8", type = "i8" }
i16_value = { name = "I16", type = "i16" }
i32_value = { name = "I32", type = "i32" }
i64_value = { name = "I64", type = "i64" }
f32_value = { name = "F32", type = "f32" }
f64_value = { name = "F64", type = "f64" }
q8_value = { name = "Q8", type = "q3.4" }
q16_value = { name = "Q16", type = "q7.8" }
q32_value = { name = "Q32", type = "q15.16" }
q64_value = { name = "Q64", type = "q31.32" }
uq8_value = { name = "UQ8", type = "uq4.4" }
uq16_value = { name = "UQ16", type = "uq8.8" }
uq32_value = { name = "UQ32", type = "uq16.16" }
uq64_value = { name = "UQ64", type = "uq32.32" }
target = { value = 1, type = "u8" }
pointer = { ref = "target", type = "u32" }
pointers = { ref = ["target", 0], type = "u32[3]" }
checksum = { checksum = "crc32", type = "u32" }
bitmap = { type = "u64", bitmap = [{ bits = 64, name = "WholeField" }] }
"#,
        |path| vec![BlockSelector::all(path)],
    );

    for declaration in [
        "uint8_t u8_value;",
        "uint16_t u16_value;",
        "uint32_t u32_value;",
        "uint64_t u64_value;",
        "int8_t i8_value;",
        "int16_t i16_value;",
        "int32_t i32_value;",
        "int64_t i64_value;",
        "float f32_value;",
        "double f64_value;",
        "int8_t q8_value; /* q3.4 */",
        "int16_t q16_value; /* q7.8 */",
        "int32_t q32_value; /* q15.16 */",
        "int64_t q64_value; /* q31.32 */",
        "uint8_t uq8_value; /* uq4.4 */",
        "uint16_t uq16_value; /* uq8.8 */",
        "uint32_t uq32_value; /* uq16.16 */",
        "uint64_t uq64_value; /* uq32.32 */",
        "uint32_t pointer; /* ref address */",
        "uint32_t pointers[TYPES_POINTERS_LEN]; /* ref addresses */",
        "uint32_t checksum;",
        "uint64_t bitmap; /* bitmap storage */",
    ] {
        assert!(
            header.contains(declaration),
            "missing {declaration}\n{header}"
        );
    }
    assert!(header.contains("#define TYPES_START_ADDRESS 0x0u"));
    assert!(header.contains("#define TYPES_LENGTH 0x200u"));
    assert!(header.contains("#define TYPES_BITMAP_WHOLE_FIELD_SHIFT 0u"));
    assert!(header.contains("#define TYPES_BITMAP_WHOLE_FIELD_MASK UINT64_C(0xFFFFFFFFFFFFFFFF)"));
    assert!(header.contains("#define TYPES_POINTERS_LEN 3u"));
}

#[test]
fn emits_fingerprint_values_for_firmware_comparison() {
    let header = generate(
        "header-fingerprint",
        r#"
[mint]
abi = "generic-le"

[block.header]
start_address = 0x1000
length = 0x100

[block.data]
schema = { fingerprint = true, type = "u64" }
version = { value = 1, type = "u16" }
payload = { value = [1, 2, 3], type = "u8[3]" }

[invalid.header]
start_address = 0x2000
length = 0x20

[invalid.data]
pointer = { ref = "missing", type = "u32" }
"#,
        |path| vec![BlockSelector::named(path, "block")],
    );

    assert!(header.contains("#define BLOCK_START_ADDRESS 0x1000u"));
    assert!(header.contains("#define BLOCK_LENGTH 0x100u"));
    assert!(header.contains("#define BLOCK_SCHEMA_FINGERPRINT UINT64_C(0x9F2050E2FAA654D7)"));
    assert!(header.contains("uint64_t schema; /* fingerprint */"));
}

#[test]
fn emits_array_macros_nested_structs_and_selected_order_deterministically() {
    let layout = r#"
[mint]
abi = "generic-le"

[first.header]
start_address = 0
length = 0x100

[first.data]
outer.inner.value = { value = 1, type = "u32" }
outer.tail = { value = 2, type = "u16" }
name = { name = "Name", type = "u8[16]", exact_size = true }
name_padded = { name = "NamePadded", type = "u8[16]" }
matrix = { name = "Matrix", type = "i16[2][3]" }

[second.header]
start_address = 0x100
length = 0x100

[second.data]
value = { value = 3, type = "u8" }
"#;
    let path = common::write_layout_file("header-order", layout);
    let selectors = [
        BlockSelector::named(&path, "second"),
        BlockSelector::named(&path, "first"),
    ];
    let first = mint_core::header::generate(&selectors).expect("header generates");
    let second = mint_core::header::generate(&selectors).expect("header regenerates");

    assert_eq!(first, second);
    assert!(first.contains("#define FIRST_START_ADDRESS 0x0u"));
    assert!(first.contains("#define FIRST_LENGTH 0x100u"));
    assert!(first.contains("#define SECOND_START_ADDRESS 0x100u"));
    assert!(first.contains("#define SECOND_LENGTH 0x100u"));
    assert!(first.contains("#define FIRST_NAME_LEN 16u"));
    assert!(first.contains("#define FIRST_NAME_PADDED_LEN 16u"));
    assert!(first.contains("#define FIRST_MATRIX_ROWS 2u"));
    assert!(first.contains("#define FIRST_MATRIX_COLS 3u"));
    assert!(first.contains("uint8_t name[FIRST_NAME_LEN];"));
    assert!(first.contains("uint8_t name_padded[FIRST_NAME_PADDED_LEN];"));
    assert!(first.contains("int16_t matrix[FIRST_MATRIX_ROWS][FIRST_MATRIX_COLS];"));
    assert!(first.contains(
        "struct {\n    struct {\n      uint32_t value;\n    } inner;\n    uint16_t tail;\n  } outer;"
    ));
    assert!(
        first.find("} second_t;").expect("second typedef")
            < first.find("} first_t;").expect("first typedef")
    );
}

#[test]
fn c28x_rejects_exact_width_8_bit_fields() {
    for scalar_type in ["u8", "i8", "q3.4", "uq4.4"] {
        let message = error(
            "header-c28x-8-bit",
            &format!(
                r#"
[mint]
abi = "ti-c28x-eabi"
[block.header]
start_address = 0
length = 16
[block.data]
value = {{ value = 1, type = "{scalar_type}" }}
"#
            ),
        );

        assert!(
            message.contains(&format!("does not support scalar type {scalar_type}")),
            "{message}"
        );
        assert!(message.contains("16-bit char"), "{message}");
    }
}

#[test]
fn rejects_names_that_collapse_to_the_same_macro() {
    let array_collision = error(
        "header-array-collision",
        r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0
length = 32
[block.data]
fooBar = { name = "One", type = "u8[2]" }
foo_bar = { name = "Two", type = "u8[2]" }
"#,
    );
    assert!(array_collision.contains("both generate macro 'BLOCK_FOO_BAR_LEN'"));

    let bitmap_collision = error(
        "header-bitmap-collision",
        r#"
[mint]
abi = "generic-le"
[block.header]
start_address = 0
length = 16
[block.data]
flags = { type = "u8", bitmap = [
  { bits = 4, name = "fooBar" },
  { bits = 4, name = "foo_bar" },
] }
"#,
    );
    assert!(bitmap_collision.contains("both generate macro 'BLOCK_FLAGS_FOO_BAR_SHIFT'"));

    let block_collision = error(
        "header-block-collision",
        r#"
[mint]
abi = "generic-le"
[fooBar.header]
start_address = 0
length = 16
[fooBar.data]
value = { value = 1, type = "u8" }
[foo_bar.header]
start_address = 16
length = 16
[foo_bar.data]
value = { value = 2, type = "u8" }
"#,
    );
    assert!(block_collision.contains("both convert to macro prefix 'FOO_BAR'"));
}

#[test]
fn rejects_fields_that_collide_with_generated_macros_or_the_guard() {
    for (member, expected) in [
        ("B_X_LEN", "field 'B_X_LEN' collides with a generated macro"),
        (
            "B_START_ADDRESS",
            "field 'B_START_ADDRESS' collides with a generated macro",
        ),
        (
            "MINT_B_H",
            "field 'MINT_B_H' collides with a generated macro",
        ),
        (
            "CHAR_BIT",
            "field 'CHAR_BIT' collides with the required CHAR_BIT macro",
        ),
    ] {
        let message = error(
            "header-member-macro",
            &format!(
                r#"
[mint]
abi = "generic-le"
[b.header]
start_address = 0
length = 16
[b.data]
nested.{member} = {{ value = 3, type = "u8" }}
x = {{ value = [1, 2], type = "u8[2]" }}
"#
            ),
        );
        assert!(message.contains(expected), "{message}");
    }
}

#[test]
fn combined_layouts_require_compatible_abi_rules() {
    let layout = |block, abi| {
        common::write_layout_file(
            block,
            &format!(
                r#"
[mint]
abi = "{abi}"
[{block}.header]
start_address = 0
length = 16
[{block}.data]
value = {{ value = 2, type = "u16" }}
"#
            ),
        )
    };
    let generic = layout("generic", "generic-le");
    let arm = layout("arm", "arm-aapcs32-le");
    let tricore = layout("tricore", "tricore-eabi-le");
    let c28x = layout("c28x", "ti-c28x-eabi");

    for (first, second) in [(&generic, &tricore), (&tricore, &c28x)] {
        let err =
            mint_core::header::generate(&[BlockSelector::all(first), BlockSelector::all(second)])
                .expect_err("incompatible ABIs should be rejected in one header");
        assert!(
            common::error_chain(&err).contains("cannot combine incompatible ABIs in one header"),
            "{err}"
        );
    }

    let header =
        mint_core::header::generate(&[BlockSelector::all(generic), BlockSelector::all(arm)])
            .expect("ABIs sharing layout family and address-unit width combine cleanly");
    assert!(header.contains("} generic_t;") && header.contains("} arm_t;"));
}
