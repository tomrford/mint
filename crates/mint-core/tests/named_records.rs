mod common;

use mint_core::data::JsonDataSource;
use mint_core::{BlockSelector, BuildOptions, Layout, Selection};

const LAYOUT: &str = r#"
[mint]
abi = "generic-le"

[mint.types.calibration_t]
gain = { type = "f32", default = 1.0 }
offset = "i16"
limits = "u16[2]"

[config.header]
start_address = 0x8000
length = 64

[config.data]
front = { type = "calibration_t", bind = {
    offset = "Front offset", gain = "Front gain", limits = "Front limits",
} }
rear = { type = "calibration_t", bind = {
    gain = { name = "CTRL_R.K", default = 2.0 },
    offset = { value = -1 },
    limits = { default = [3, 4] },
} }
ptr = { type = "u32", ref = "rear.offset" }
"#;

#[test]
fn repeated_records_share_a_c_type_but_keep_independent_inputs_and_offsets() {
    let config = Layout::parse("cal.toml", LAYOUT).unwrap();
    let inline = Layout::parse(
        "cal.toml",
        r#"
[mint]
abi = "generic-le"
[config.header]
start_address = 0x8000
length = 64
[config.data]
front.gain = "f32"
front.offset = "i16"
front.limits = "u16[2]"
rear.gain = "f32"
rear.offset = "i16"
rear.limits = "u16[2]"
ptr = { type = "u32", ref = "rear.offset" }
"#,
    )
    .unwrap();
    assert_eq!(
        config.fingerprints(None).unwrap()[0].value,
        inline.fingerprints(None).unwrap()[0].value
    );

    let plan = config.prepare(None).unwrap();
    let block = plan.inspect().next().unwrap();
    assert!(
        block
            .fields
            .iter()
            .any(|f| f.path == "rear.offset" && f.offset == 16)
    );
    let header = plan.header().unwrap();
    assert_eq!(header.matches("} calibration_t;").count(), 1);
    assert!(header.contains("calibration_t front;"));
    assert!(header.contains("calibration_t rear;"));
    assert!(header.contains("offsetof(config_t, rear) * CHAR_BIT == 12u * 8u"));
    assert_eq!(
        header
            .matches("offsetof(calibration_t, offset) * CHAR_BIT == 4u * 8u")
            .count(),
        1
    );
    assert!(!header.contains("offsetof(config_t, rear."));
    assert!(header.contains("#define CONFIG_FRONT_LIMITS_LEN 2u"));
    assert!(header.contains("#define CONFIG_REAR_LIMITS_LEN 2u"));
    let source = JsonDataSource::from_str(
        r#"{"Default":{"Front offset":5,"Front limits":[1,2]}}"#,
        &["Default".into()],
    )
    .unwrap();
    let build = plan.build(Some(&source), BuildOptions::default()).unwrap();
    assert_eq!(
        build.ranges[0].bytestream,
        [
            0, 0, 128, 63, 5, 0, 1, 0, 2, 0, 255, 255, 0, 0, 0, 64, 255, 255, 3, 0, 4, 0, 255, 255,
            16, 128, 0, 0,
        ]
    );
}

#[test]
fn combined_header_rejects_distinct_definitions_of_the_same_c_type() {
    let other = LAYOUT
        .replace("[config.", "[other.")
        .replace("f32", "u32")
        .replace("0x8000", "0x9000");
    let layouts = [
        Layout::parse("cal.toml", LAYOUT).unwrap(),
        Layout::parse("other.toml", &other).unwrap(),
    ];
    let blocks = [
        BlockSelector::all("other.toml"),
        BlockSelector::all("cal.toml"),
    ];
    let selection = Selection::from_layouts(&layouts, &blocks).unwrap();
    let header = selection.header();
    let error = common::error_chain(&header.unwrap_err());
    assert!(
        error.contains("duplicate C type name 'calibration_t'"),
        "{error}"
    );
}

#[test]
fn record_names_cannot_redefine_standard_header_types() {
    for name in ["int_fast16_t", "uint_least32_t", "uintmax_t", "max_align_t"] {
        let err = Layout::parse("cal.toml", &LAYOUT.replace("calibration_t", name)).unwrap_err();
        assert!(err.to_string().contains(name), "{err}");
    }
}

#[test]
fn bindings_must_cover_the_declared_members_without_changing_their_types() {
    for (bad, expected) in [
        ("", "gain"),
        (r#"gain = "Front gain", typo = "unused","#, "typo"),
        (r#"gain = { type = "i32", value = 1 },"#, "type"),
    ] {
        let input = LAYOUT.replace(r#"gain = "Front gain","#, bad);
        let error = Layout::parse("cal.toml", &input).unwrap_err().to_string();
        assert!(
            error.contains("front") && error.contains(expected),
            "{error}"
        );
    }
}

#[test]
fn nested_records_resolve_forward_types_and_bind_in_declaration_order() {
    let toml = r#"
[mint]
abi = "generic-le"
[mint.types.axis_t]
enabled = "u16"
current = "pi_t"
speed = "pi_t"
[mint.types.pi_t]
kp = "f32"
ki = { type = "i16", default = 1 }
[config.header]
start_address=0x8000
length=64
[config.data.axis]
type = "axis_t"
[config.data.axis.bind]
speed = { kp = "Speed P", ki = "Speed I" }
current = { kp = "Current P", ki = {value = -2} }
enabled = { value = 1 }
"#;
    let config = Layout::parse("axis", toml).unwrap();
    let plan = config.prepare(None).unwrap();
    let header = plan.header().unwrap();
    assert!(header.find("} pi_t;").unwrap() < header.find("} axis_t;").unwrap());
    assert!(header.contains("offsetof(axis_t, speed) * CHAR_BIT == 12u * 8u"));
    assert_eq!(header.matches("offsetof(pi_t, ki)").count(), 1);
    let source = JsonDataSource::from_str(
        r#"{"Default":{"Speed P":2,"Current P":1}}"#,
        &["Default".into()],
    )
    .unwrap();
    assert_eq!(
        plan.build(Some(&source), BuildOptions::default())
            .unwrap()
            .ranges[0]
            .bytestream,
        [
            1, 0, 255, 255, 0, 0, 128, 63, 254, 255, 255, 255, 0, 0, 0, 64, 1, 0, 255, 255
        ]
    );
    let cycle = toml.replace("kp = \"f32\"", "kp = \"axis_t\"");
    let err = Layout::parse("cal.toml", &cycle).unwrap_err().to_string();
    assert!(err.contains("axis_t -> pi_t -> axis_t"), "{err}");
}

const CONTROLLERS: &str = r#"
[mint]
abi = "generic-le"
[mint.types.controller_t]
kp = "u32"
ki = { type = "i16", default = -3 }

[config.header]
start_address = 0x8000
length = 64
[config.data]
controllers = { type = "controller_t[2]", BINDINGS }
ptr = { type = "u32", ref = "controllers[1].ki" }
"#;

#[test]
fn record_rows_and_columns_produce_the_same_interleaved_array() {
    let mut fingerprints = Vec::new();
    for (bindings, json) in [
        (
            r#"bind = [{kp = "A P", ki = "A I"}, {ki = {value = -3}, kp = "B P"}]"#,
            r#"{"Default":{"A P":11,"A I":2,"B P":33}}"#,
        ),
        (
            r#"bind_columns = {ki = "I", kp = "P"}"#,
            r#"{"Default":{"P":[11,33],"I":[2,-3]}}"#,
        ),
        (
            "",
            r#"{"Default":{"controllers[0].kp":11,"controllers[0].ki":2,"controllers[1].kp":33}}"#,
        ),
    ] {
        let config = Layout::parse("cal.toml", &CONTROLLERS.replace("BINDINGS", bindings)).unwrap();
        fingerprints.push(config.fingerprints(None).unwrap()[0].value);
        let plan = config.prepare(None).unwrap();
        let header = plan.header().unwrap();
        assert!(header.contains("controller_t controllers[CONFIG_CONTROLLERS_LEN];"));
        let source = JsonDataSource::from_str(json, &["Default".into()]).unwrap();
        let result = plan
            .build(
                Some(&source),
                BuildOptions {
                    capture_values: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            result.ranges[0].bytestream,
            [
                11, 0, 0, 0, 2, 0, 255, 255, 33, 0, 0, 0, 253, 255, 255, 255, 12, 128, 0, 0
            ]
        );
        assert_eq!(
            result.used_values.unwrap()["cal.toml"]["config"]["controllers"],
            serde_json::json!([{"kp":11,"ki":2},{"kp":33,"ki":-3}])
        );
    }
    assert!(fingerprints.iter().all(|f| *f == fingerprints[0]));
}

#[test]
fn nested_record_arrays_keep_singletons_and_use_word_addresses() {
    let toml = r#"
[mint]
abi="ti-c28x-eabi"
[mint.types.axis_t]
loop_cfg = "pi_t[1]"
[mint.types.pi_t]
kp="u32"
ki="i16"
[config.header]
start_address=0x8000
length=64
[config.data]
axes="axis_t[2]"
ptr={ type="u32", ref="axes[1].loop_cfg[0].ki" }
"#;
    let config = Layout::parse("demo", toml).unwrap();
    let plan = config.prepare(None).unwrap();
    let data = JsonDataSource::from_value(
        serde_json::json!({"Default": {
            "axes[0].loop_cfg[0].kp": 10, "axes[0].loop_cfg[0].ki": 11,
            "axes[1].loop_cfg[0].kp": 20, "axes[1].loop_cfg[0].ki": 21,
        }}),
        &["Default".into()],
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
    assert_eq!(
        result.ranges[0].bytestream,
        [
            10, 0, 0, 0, 11, 0, 255, 255, 20, 0, 0, 0, 21, 0, 255, 255, 6, 128, 0, 0
        ]
    );
    assert_eq!(
        result.used_values.unwrap()["demo"]["config"]["axes"],
        serde_json::json!([
            {"loop_cfg": [{"kp":10, "ki":11}]},
            {"loop_cfg": [{"kp":20, "ki":21}]},
        ])
    );
    let block = plan.inspect().next().unwrap();
    let field = block
        .fields
        .iter()
        .find(|f| f.path == "axes[1].loop_cfg[0].ki")
        .unwrap();
    assert_eq!(field.offset, 12);
    assert!(matches!(
        &field.kind,
        mint_core::inspect::FieldKind::Leaf { source: mint_core::inspect::Source::Input { name, .. }, .. }
        if name == &field.path
    ));
    for bad in [
        "axes[2].loop_cfg[0].ki",
        "axes.loop_cfg[0].ki",
        "axes[1].loop_cfg[1].ki",
    ] {
        let cfg = Layout::parse("cal.toml", &toml.replace("axes[1].loop_cfg[0].ki", bad)).unwrap();
        assert!(cfg.fingerprints(None).is_err());
    }
}

#[test]
fn a_single_record_array_still_requires_one_row_or_a_full_column() {
    let layout = CONTROLLERS
        .replace("[2]", "[1]")
        .replace("controllers[1]", "controllers[0]");
    for bad in [
        r#"bind = {kp="P",ki="I"}"#,
        "bind = []",
        r#"bind_columns = {kp="P"}"#,
        r#"bind = [{kp="P",ki="I"}], bind_columns = {kp="P",ki="I"}"#,
    ] {
        assert!(
            Layout::parse("cal.toml", &layout.replace("BINDINGS", bad)).is_err(),
            "{bad}"
        );
    }
    let config = Layout::parse(
        "cal.toml",
        &layout.replace("BINDINGS", r#"bind_columns = {kp="P",ki="I"}"#),
    )
    .unwrap();
    let plan = config.prepare(None).unwrap();
    let build = |p: &str| {
        let source = JsonDataSource::from_str(
            &format!(r#"{{"Default":{{"P":{p}}}}}"#),
            &["Default".into()],
        )
        .unwrap();
        plan.build(Some(&source), BuildOptions::default())
    };
    let fields = plan.inspect().next().unwrap().fields;
    assert!(fields.iter().any(|field| field.path == "controllers[0].kp" &&
        matches!(&field.kind, mint_core::inspect::FieldKind::Leaf{source:mint_core::inspect::Source::Column {name, index:0,len:1,..},..} if *name=="P")));
    for p in ["[]", "[1,2]", "1"] {
        assert!(build(p).is_err(), "{p}");
    }
    assert_eq!(
        &build("[42]").unwrap().ranges[0].bytestream[..6],
        &[42, 0, 0, 0, 253, 255]
    );
}

#[test]
fn missing_nested_binding_reports_the_indexed_input_path() {
    let toml = r#"
[mint]
abi = "generic-le"
[mint.types.gains_t]
kp = "f32"
ki = "i16"
[mint.types.axis_t]
speed = "gains_t"
[config.header]
start_address = 0x8000
length = 64
[config.data.axes]
type = "axis_t[2]"
[[config.data.axes.bind]]
speed = { kp = "Left P", ki = "Left I" }
[[config.data.axes.bind]]
speed = { kp = "Right P" }
"#;
    let err = Layout::parse("cal.toml", toml).unwrap_err().to_string();
    assert!(err.contains("axes[1].speed.ki"), "{err}");
}

#[test]
fn oversized_record_members_are_rejected_before_building() {
    let bad = LAYOUT.replace(
        "limits = \"u16[2]\"",
        &format!("limits = \"u8[{}]\"", usize::MAX),
    );
    let error = Layout::parse("cal.toml", &bad).unwrap_err().to_string();
    assert!(
        error.contains("calibration_t") && error.contains("size limit"),
        "{error}"
    );
}
