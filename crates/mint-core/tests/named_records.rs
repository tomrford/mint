use mint_core::build::{BlockSelector, BuildOptions, NamedLayout, PreparedBuild};
use mint_core::data::JsonDataSource;
use mint_core::{fingerprint, layout};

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
    let config = layout::parse_toml_layout(LAYOUT).unwrap();
    let inline = layout::parse_toml_layout(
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
        fingerprint::calculate(&config).unwrap()[0].value,
        fingerprint::calculate(&inline).unwrap()[0].value
    );

    let layouts = [NamedLayout {
        name: "cal.toml".into(),
        config,
    }];
    let plan = PreparedBuild::new(&layouts, &[BlockSelector::all("cal.toml")]).unwrap();
    let header = plan.header().unwrap();
    assert_eq!(header.matches("} calibration_t;").count(), 1);
    assert!(header.contains("calibration_t front;"));
    assert!(header.contains("calibration_t rear;"));
    assert!(header.contains("offsetof(config_t, rear.offset)"));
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
fn bindings_must_cover_the_declared_members_without_changing_their_types() {
    for (bad, expected) in [
        ("", "gain"),
        (r#"gain = "Front gain", typo = "unused","#, "typo"),
        (r#"gain = { type = "i32", value = 1 },"#, "type"),
    ] {
        let input = LAYOUT.replace(r#"gain = "Front gain","#, bad);
        let error = layout::parse_toml_layout(&input).unwrap_err().to_string();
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
    let config = layout::parse_toml_layout(toml).unwrap();
    let layouts = [NamedLayout {
        name: "axis".into(),
        config,
    }];
    let plan = PreparedBuild::new(&layouts, &[BlockSelector::all("axis")]).unwrap();
    let header = plan.header().unwrap();
    assert!(header.find("} pi_t;").unwrap() < header.find("} axis_t;").unwrap());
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
    let err = layout::parse_toml_layout(&cycle).unwrap_err().to_string();
    assert!(err.contains("axis_t -> pi_t -> axis_t"), "{err}");
}
