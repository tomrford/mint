use super::error::LayoutError;
use super::scalar_type::{IntWidth, ScalarType, unsupported_fixed_point_error};
use super::value::{DataValue, InputValue, ValueSource};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};

const LEAF_SOURCE_KEYS: &[&str] = &["value", "bitmap", "ref", "checksum", "const", "fingerprint"];
const LEAF_KEYS: &[&str] = &[
    "type",
    "exact_size",
    "name",
    "default",
    "value",
    "bitmap",
    "ref",
    "checksum",
    "const",
    "fingerprint",
];
const BITMAP_SOURCE_KEYS: &[&str] = &["name", "value"];
const BITMAP_KEYS: &[&str] = &["bits", "name", "value"];

#[derive(Debug)]
pub struct LeafEntry {
    pub storage: Storage,
    pub source: EntrySource,
}

#[derive(Debug, Clone, Copy)]
pub struct Storage {
    pub scalar_type: ScalarType,
    pub size: Option<SizeSource>,
    exact_size: bool,
}

#[derive(Deserialize)]
struct RawLeafEntry {
    #[serde(rename = "type")]
    field_type: FieldType,
    exact_size: Option<bool>,
    name: Option<String>,
    default: Option<toml::Value>,
    #[serde(flatten)]
    source: toml::Table,
}

#[derive(Debug, Default)]
pub struct Input {
    pub name: Option<String>,
    pub default: Option<InputValue>,
}

impl LeafEntry {
    pub(super) fn input(field_type: FieldType) -> Self {
        Self {
            storage: Storage {
                scalar_type: field_type.scalar,
                size: field_type.size,
                exact_size: false,
            },
            source: EntrySource::Input(Input::default()),
        }
    }
}

impl<'de> Deserialize<'de> for LeafEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let table = toml::Table::deserialize(deserializer)?;
        validate_keys::<D::Error>(&table, "leaf", LEAF_KEYS, LEAF_SOURCE_KEYS, false)?;

        let raw: RawLeafEntry = toml::Value::Table(table)
            .try_into()
            .map_err(D::Error::custom)?;
        let size = raw.field_type.size;
        if size.is_none() && raw.exact_size.is_some() {
            return Err(D::Error::custom("exact_size requires an array type"));
        }
        let source = if raw.source.is_empty() {
            let default = raw
                .default
                .map(|value| parse_default(value, size))
                .transpose()
                .map_err(|e| D::Error::custom(format!("invalid default: {e}")))?;
            EntrySource::Input(Input {
                name: raw.name,
                default,
            })
        } else {
            let source = toml::Value::Table(raw.source)
                .try_into()
                .map_err(D::Error::custom)?;
            if !matches!(source, EntrySource::Value(_))
                && (raw.name.is_some() || raw.default.is_some())
            {
                return Err(D::Error::custom(
                    "only input fields accept name or default alongside their type",
                ));
            }
            source
        };
        Ok(Self {
            storage: Storage {
                scalar_type: raw.field_type.scalar,
                size,
                exact_size: raw.exact_size.unwrap_or(false),
            },
            source,
        })
    }
}

pub(super) fn parse_default(
    value: toml::Value,
    size: Option<SizeSource>,
) -> Result<InputValue, toml::de::Error> {
    match size {
        None => value.try_into().map(InputValue::Scalar),
        Some(SizeSource::OneD(_)) => value.try_into().map(InputValue::OneD),
        Some(SizeSource::TwoD(_)) => value.try_into().map(InputValue::TwoD),
    }
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
pub(super) struct FieldType {
    scalar: ScalarType,
    size: Option<SizeSource>,
}

impl TryFrom<String> for FieldType {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        let (base, size) = split_dimensions(&value)?;
        Ok(Self {
            scalar: base.parse()?,
            size,
        })
    }
}

pub(super) fn split_dimensions(value: &str) -> Result<(&str, Option<SizeSource>), String> {
    let invalid = || {
        format!(
            "invalid array type '{value}', expected T[N] or T[rows][cols] with decimal dimensions"
        )
    };
    let extent = |part: &str| {
        let digits = part.strip_suffix(']').ok_or_else(invalid)?;
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        digits.parse::<usize>().map_err(|_| invalid())
    };
    let mut parts = value.split('[');
    let base = parts.next().unwrap_or_default();
    let size = match (parts.next(), parts.next(), parts.next()) {
        (None, _, _) => None,
        (Some(n), None, _) => Some(SizeSource::OneD(extent(n)?)),
        (Some(rows), Some(cols), None) => Some(SizeSource::TwoD([extent(rows)?, extent(cols)?])),
        _ => return Err(invalid()),
    };
    Ok((base, size))
}

#[derive(Debug, Clone, Copy)]
pub enum SizeSource {
    OneD(usize),
    TwoD([usize; 2]),
}

#[derive(Debug, Deserialize)]
pub enum EntrySource {
    #[serde(skip)]
    Input(Input),
    #[serde(rename = "value")]
    Value(ValueSource),
    #[serde(rename = "bitmap")]
    Bitmap(Vec<BitmapField>),
    #[serde(rename = "ref")]
    Ref(RefSource),
    #[serde(rename = "checksum")]
    Checksum(String),
    #[serde(rename = "const")]
    Const(String),
    #[serde(rename = "fingerprint")]
    Fingerprint(FingerprintTarget),
}

#[derive(Debug, Clone)]
pub enum RefTarget {
    Path(String),
    Address(u64),
}

#[derive(Debug, Clone)]
pub enum RefSource {
    Scalar(RefTarget),
    List(Vec<RefTarget>),
}

impl<'de> Deserialize<'de> for RefSource {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = toml::Value::deserialize(deserializer)?;
        match value {
            toml::Value::Array(values) => values
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    ref_target(value).map_err(|message| {
                        D::Error::custom(format!("invalid ref target at index {index}: {message}"))
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Self::List),
            value => ref_target(value)
                .map(Self::Scalar)
                .map_err(D::Error::custom),
        }
    }
}

fn ref_target(value: toml::Value) -> Result<RefTarget, String> {
    match value {
        toml::Value::String(path) => Ok(RefTarget::Path(path)),
        toml::Value::Integer(address) if address >= 0 => Ok(RefTarget::Address(address as u64)),
        toml::Value::Integer(address) => Err(format!(
            "ref address must be an unsigned integer; got {address}"
        )),
        value => Err(format!(
            "ref target must be a path string or unsigned integer address; got {}",
            value.type_str()
        )),
    }
}

impl RefSource {
    pub(crate) fn targets(&self) -> &[RefTarget] {
        match self {
            Self::Scalar(target) => std::slice::from_ref(target),
            Self::List(targets) => targets,
        }
    }

    pub(crate) fn is_list(&self) -> bool {
        matches!(self, Self::List(_))
    }
}

#[derive(Debug, Clone)]
pub enum FingerprintTarget {
    SelfBlock,
    Block(String),
}

impl FingerprintTarget {
    pub(crate) fn block_name<'a>(&'a self, current_block: &'a str) -> &'a str {
        match self {
            Self::SelfBlock => current_block,
            Self::Block(name) => name,
        }
    }
}

impl<'de> Deserialize<'de> for FingerprintTarget {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct TargetVisitor;

        impl serde::de::Visitor<'_> for TargetVisitor {
            type Value = FingerprintTarget;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("`true` for the containing block or a non-empty block name")
            }

            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<Self::Value, E> {
                if value {
                    Ok(FingerprintTarget::SelfBlock)
                } else {
                    Err(E::custom(
                        "fingerprint must be `true` for the containing block or a block name",
                    ))
                }
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                if value.is_empty() {
                    Err(E::custom("fingerprint block name must not be empty"))
                } else {
                    Ok(FingerprintTarget::Block(value.to_owned()))
                }
            }
        }

        deserializer.deserialize_any(TargetVisitor)
    }
}

#[derive(Debug)]
pub struct BitmapField {
    pub bits: usize,
    pub source: BitmapFieldSource,
}

#[derive(Deserialize)]
struct RawBitmapField {
    bits: usize,
    #[serde(flatten)]
    source: BitmapFieldSource,
}

impl<'de> Deserialize<'de> for BitmapField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let table = toml::Table::deserialize(deserializer)?;
        validate_keys::<D::Error>(
            &table,
            "bitmap field",
            BITMAP_KEYS,
            BITMAP_SOURCE_KEYS,
            true,
        )?;
        let raw: RawBitmapField = toml::Value::Table(table)
            .try_into()
            .map_err(D::Error::custom)?;
        Ok(Self {
            bits: raw.bits,
            source: raw.source,
        })
    }
}

fn validate_keys<E>(
    table: &toml::Table,
    kind: &str,
    valid_keys: &[&str],
    source_keys: &[&str],
    required: bool,
) -> Result<(), E>
where
    E: serde::de::Error,
{
    let unknown = table
        .keys()
        .filter(|key| !valid_keys.contains(&key.as_str()))
        .map(String::as_str)
        .collect::<Vec<_>>();
    if !unknown.is_empty() {
        return Err(E::custom(format!(
            "unknown {kind} key(s) {}; valid keys are {}",
            quoted_list(&unknown),
            quoted_list(valid_keys),
        )));
    }

    let sources = table
        .keys()
        .filter(|key| source_keys.contains(&key.as_str()))
        .map(String::as_str)
        .collect::<Vec<_>>();
    if sources.len() > 1 || (required && sources.is_empty()) {
        let found = if sources.is_empty() {
            "none".to_owned()
        } else {
            quoted_list(&sources)
        };
        return Err(E::custom(format!(
            "expected exactly one source key for {kind} with an explicit source; found {found}; valid source keys are {}",
            quoted_list(source_keys)
        )));
    }
    Ok(())
}

fn quoted_list(values: &[&str]) -> String {
    values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, Deserialize)]
pub enum BitmapFieldSource {
    #[serde(rename = "name")]
    Name(String),
    #[serde(rename = "value")]
    Value(DataValue),
}

impl BitmapField {
    pub(crate) fn data_name(&self) -> Option<&str> {
        match &self.source {
            BitmapFieldSource::Name(name) => Some(name.as_str()),
            BitmapFieldSource::Value(_) => None,
        }
    }
}

pub(crate) fn bitmap_regions(
    fields: &[BitmapField],
) -> impl Iterator<Item = (usize, &BitmapField)> {
    let mut offset = 0;
    fields.iter().map(move |field| {
        let start = offset;
        offset += field.bits;
        (start, field)
    })
}

/// Validated non-zero dimensions for a leaf field.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeafDimensions {
    Scalar,
    OneD {
        len: usize,
        strict: bool,
    },
    TwoD {
        rows: usize,
        cols: usize,
        strict: bool,
    },
}

/// Validated storage width for a `ref` or `ref` list field (`u16`, `u32`, or `u64`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RefWidth {
    U16,
    U32,
    U64,
}

impl RefWidth {
    pub(crate) const fn max_address(self) -> u64 {
        match self {
            Self::U16 => u16::MAX as u64,
            Self::U32 => u32::MAX as u64,
            Self::U64 => u64::MAX,
        }
    }

    pub(crate) const fn scalar_type(self) -> ScalarType {
        match self {
            Self::U16 => ScalarType::U16,
            Self::U32 => ScalarType::U32,
            Self::U64 => ScalarType::U64,
        }
    }
}

pub(crate) enum ValidatedRef<'a> {
    Scalar {
        width: RefWidth,
        target: &'a RefTarget,
    },
    List {
        width: RefWidth,
        capacity: usize,
        targets: &'a [RefTarget],
    },
}

impl Storage {
    pub(crate) fn validate_dimensions(&self, path: &[&str]) -> Result<LeafDimensions, LayoutError> {
        match self.size {
            None => Ok(LeafDimensions::Scalar),
            Some(SizeSource::OneD(0)) => Err(LayoutError::InvalidLayout(format!(
                "array '{}' has a zero extent",
                path.join(".")
            ))),
            Some(SizeSource::OneD(len)) => Ok(LeafDimensions::OneD {
                len,
                strict: self.exact_size,
            }),
            Some(SizeSource::TwoD([rows, cols])) if rows == 0 || cols == 0 => Err(
                LayoutError::InvalidLayout(format!("array '{}' has a zero extent", path.join("."))),
            ),
            Some(SizeSource::TwoD([rows, cols])) => Ok(LeafDimensions::TwoD {
                rows,
                cols,
                strict: self.exact_size,
            }),
        }
    }

    pub fn validate_ref(&self, source: &RefSource) -> Result<(), LayoutError> {
        self.validate_ref_typed(source).map(|_| ())
    }

    pub(crate) fn validate_ref_typed<'a>(
        &self,
        source: &'a RefSource,
    ) -> Result<ValidatedRef<'a>, LayoutError> {
        if self.scalar_type.fixed_point().is_some() {
            return Err(unsupported_fixed_point_error("Ref", self.scalar_type));
        }
        let width = match self.scalar_type {
            ScalarType::U16 => RefWidth::U16,
            ScalarType::U32 => RefWidth::U32,
            ScalarType::U64 => RefWidth::U64,
            _ => {
                return Err(LayoutError::InvalidLayout(
                    "Ref requires unsigned integer storage type (u16, u32, u64).".into(),
                ));
            }
        };

        let validated = match (source, self.size) {
            (RefSource::Scalar(target), None) => ValidatedRef::Scalar { width, target },
            (RefSource::Scalar(_), Some(_)) => {
                return Err(LayoutError::InvalidLayout(
                    "Array dimensions require a ref list, not a scalar ref.".into(),
                ));
            }
            (RefSource::List(_), None) => {
                return Err(LayoutError::InvalidLayout(
                    "Ref list requires a one-dimensional array type.".into(),
                ));
            }
            (RefSource::List(_), Some(SizeSource::TwoD(_))) => {
                return Err(LayoutError::InvalidLayout(
                    "Ref list supports only one-dimensional array types.".into(),
                ));
            }
            (RefSource::List(targets), Some(SizeSource::OneD(capacity))) => {
                if targets.len() > capacity {
                    return Err(LayoutError::InvalidLayout(format!(
                        "Ref list has {} entries, which exceeds its declared size ({capacity}).",
                        targets.len()
                    )));
                }
                if self.exact_size && targets.len() < capacity {
                    return Err(LayoutError::InvalidLayout(format!(
                        "Ref list has {} entries, which is smaller than its required length ({capacity}).",
                        targets.len()
                    )));
                }
                ValidatedRef::List {
                    width,
                    capacity,
                    targets,
                }
            }
        };

        for (index, target) in source.targets().iter().enumerate() {
            if matches!(target, RefTarget::Path(path) if path.is_empty()) {
                let location = if source.is_list() {
                    format!(" at index {index}")
                } else {
                    String::new()
                };
                return Err(LayoutError::InvalidLayout(format!(
                    "Ref target path{location} must not be empty."
                )));
            }
        }
        Ok(validated)
    }

    pub(crate) fn validate_checksum_storage(&self) -> Result<(), LayoutError> {
        if self.scalar_type.fixed_point().is_some() {
            return Err(unsupported_fixed_point_error("Checksum", self.scalar_type));
        }
        if self.size.is_some() {
            return Err(LayoutError::InvalidLayout(
                "Array dimensions are invalid for checksum.".into(),
            ));
        }
        if !matches!(self.scalar_type, ScalarType::U32) {
            return Err(LayoutError::InvalidLayout(format!(
                "Checksum type must be u32 (4 bytes), got {} ({} bytes).",
                self.scalar_type.name(),
                self.scalar_type.size_bytes()
            )));
        }
        Ok(())
    }

    pub fn validate_fingerprint(&self) -> Result<(), LayoutError> {
        if self.size.is_some() {
            return Err(LayoutError::InvalidLayout(
                "Array dimensions are invalid for fingerprint.".into(),
            ));
        }
        if !matches!(self.scalar_type, ScalarType::U64) {
            return Err(LayoutError::InvalidLayout(format!(
                "Fingerprint type must be u64 (8 bytes), got {} ({} bytes).",
                self.scalar_type.name(),
                self.scalar_type.size_bytes()
            )));
        }
        Ok(())
    }

    pub(crate) fn validate_bitmap_typed(
        &self,
        fields: &[BitmapField],
    ) -> Result<(IntWidth, bool), LayoutError> {
        if self.scalar_type.fixed_point().is_some() {
            return Err(unsupported_fixed_point_error("Bitmap", self.scalar_type));
        }
        if self.size.is_some() {
            return Err(LayoutError::InvalidLayout(
                "Array dimensions are invalid for bitmap.".into(),
            ));
        }

        let Some((width, signed)) = self.scalar_type.integer_storage() else {
            return Err(LayoutError::InvalidLayout(
                "Bitmap requires integer storage type.".into(),
            ));
        };

        let expected_bits = usize::from(width.bits());
        let mut total_bits = 0usize;
        for field in fields {
            if field.bits == 0 {
                return Err(LayoutError::InvalidLayout(
                    "Bitmap field bits must be > 0.".into(),
                ));
            }
            if field.bits > expected_bits {
                return Err(LayoutError::InvalidLayout(format!(
                    "Bitmap field bits ({}) exceed storage width ({}).",
                    field.bits, expected_bits
                )));
            }
            total_bits += field.bits;
        }

        if total_bits != expected_bits {
            return Err(LayoutError::InvalidLayout(format!(
                "Bitmap total bits ({}) must equal storage width ({}).",
                total_bits, expected_bits
            )));
        }

        Ok((width, signed))
    }
}
