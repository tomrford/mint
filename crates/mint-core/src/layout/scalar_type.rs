use std::fmt;
use std::str::FromStr;

use serde::Deserialize;
use serde::Deserializer;

use super::error::LayoutError;

/// Scalar types accepted by a layout field's `type` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarType {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Fixed(FixedPointType),
}

/// Validated integer bit widths supported by fixed-point storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntWidth {
    Bits8,
    Bits16,
    Bits32,
    Bits64,
}

impl IntWidth {
    pub(crate) const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            8 => Some(Self::Bits8),
            16 => Some(Self::Bits16),
            32 => Some(Self::Bits32),
            64 => Some(Self::Bits64),
            _ => None,
        }
    }

    pub(crate) const fn bits(self) -> u8 {
        match self {
            Self::Bits8 => 8,
            Self::Bits16 => 16,
            Self::Bits32 => 32,
            Self::Bits64 => 64,
        }
    }

    pub(crate) const fn bytes(self) -> usize {
        match self {
            Self::Bits8 => 1,
            Self::Bits16 => 2,
            Self::Bits32 => 4,
            Self::Bits64 => 8,
        }
    }
}

/// Signed or unsigned two's-complement inclusive bounds for a `bits`-wide integer (`1..=64`).
pub(crate) const fn bit_bounds(bits: usize, signed: bool) -> (i128, i128) {
    if signed {
        let half = 1i128 << (bits - 1);
        (-half, half - 1)
    } else {
        (0, (1i128 << bits) - 1)
    }
}

/// A validated fixed-point type, obtained by parsing a `ScalarType` such as `q7.8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedPointType {
    pub(crate) signed: bool,
    pub(crate) integer_bits: u8,
    pub(crate) fractional_bits: u8,
    pub(crate) width: IntWidth,
}

impl FixedPointType {
    pub fn total_bits(&self) -> u8 {
        self.width.bits()
    }

    pub fn size_bytes(&self) -> usize {
        self.width.bytes()
    }

    pub fn is_signed(&self) -> bool {
        self.signed
    }

    /// A step of one in the encoded integer represents `2^(-fractional_bits)`.
    pub fn fractional_bits(&self) -> u8 {
        self.fractional_bits
    }

    pub(crate) fn storage_label(&self) -> String {
        format!(
            "{} {}-bit storage",
            if self.signed { "signed" } else { "unsigned" },
            self.total_bits()
        )
    }

    pub fn encoded_bounds(&self) -> (i128, i128) {
        bit_bounds(usize::from(self.total_bits()), self.signed)
    }
}

impl ScalarType {
    /// Non-fixed-point primitive scalar types in display order.
    pub const PRIMITIVES: [Self; 10] = [
        Self::U8,
        Self::I8,
        Self::U16,
        Self::I16,
        Self::U32,
        Self::I32,
        Self::U64,
        Self::I64,
        Self::F32,
        Self::F64,
    ];

    pub fn size_bytes(&self) -> usize {
        match self {
            ScalarType::U8 | ScalarType::I8 => 1,
            ScalarType::U16 | ScalarType::I16 => 2,
            ScalarType::U32 | ScalarType::I32 | ScalarType::F32 => 4,
            ScalarType::U64 | ScalarType::I64 | ScalarType::F64 => 8,
            ScalarType::Fixed(fixed) => fixed.size_bytes(),
        }
    }

    /// Whether this type supports bitmap storage; excludes fixed-point types.
    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            ScalarType::U8
                | ScalarType::U16
                | ScalarType::U32
                | ScalarType::U64
                | ScalarType::I8
                | ScalarType::I16
                | ScalarType::I32
                | ScalarType::I64
        )
    }

    /// Whether this is a signed integer; excludes floats and fixed-point types.
    pub fn is_signed(&self) -> bool {
        matches!(
            self,
            ScalarType::I8 | ScalarType::I16 | ScalarType::I32 | ScalarType::I64
        )
    }

    /// For primitive integer scalar types (excluding fixed-point), returns `(width, signed)`.
    pub(crate) const fn integer_storage(self) -> Option<(IntWidth, bool)> {
        match self {
            Self::U8 => Some((IntWidth::Bits8, false)),
            Self::U16 => Some((IntWidth::Bits16, false)),
            Self::U32 => Some((IntWidth::Bits32, false)),
            Self::U64 => Some((IntWidth::Bits64, false)),
            Self::I8 => Some((IntWidth::Bits8, true)),
            Self::I16 => Some((IntWidth::Bits16, true)),
            Self::I32 => Some((IntWidth::Bits32, true)),
            Self::I64 => Some((IntWidth::Bits64, true)),
            Self::F32 | Self::F64 | Self::Fixed(_) => None,
        }
    }

    pub fn fixed_point(&self) -> Option<FixedPointType> {
        match self {
            ScalarType::Fixed(fixed) => Some(*fixed),
            _ => None,
        }
    }

    pub fn name(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for ScalarType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScalarType::U8 => write!(f, "u8"),
            ScalarType::U16 => write!(f, "u16"),
            ScalarType::U32 => write!(f, "u32"),
            ScalarType::U64 => write!(f, "u64"),
            ScalarType::I8 => write!(f, "i8"),
            ScalarType::I16 => write!(f, "i16"),
            ScalarType::I32 => write!(f, "i32"),
            ScalarType::I64 => write!(f, "i64"),
            ScalarType::F32 => write!(f, "f32"),
            ScalarType::F64 => write!(f, "f64"),
            ScalarType::Fixed(fixed) => write!(f, "{fixed}"),
        }
    }
}

impl fmt::Display for FixedPointType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.signed {
            write!(f, "q{}.{}", self.integer_bits, self.fractional_bits)
        } else {
            write!(f, "uq{}.{}", self.integer_bits, self.fractional_bits)
        }
    }
}

impl FromStr for ScalarType {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "u8" => return Ok(ScalarType::U8),
            "u16" => return Ok(ScalarType::U16),
            "u32" => return Ok(ScalarType::U32),
            "u64" => return Ok(ScalarType::U64),
            "i8" => return Ok(ScalarType::I8),
            "i16" => return Ok(ScalarType::I16),
            "i32" => return Ok(ScalarType::I32),
            "i64" => return Ok(ScalarType::I64),
            "f32" => return Ok(ScalarType::F32),
            "f64" => return Ok(ScalarType::F64),
            _ => {}
        }

        parse_fixed_point_type(value).map(ScalarType::Fixed)
    }
}

impl<'de> Deserialize<'de> for ScalarType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        ScalarType::from_str(&raw).map_err(serde::de::Error::custom)
    }
}

fn parse_fixed_point_type(value: &str) -> Result<FixedPointType, String> {
    let (signed, body) = if let Some(rest) = value.strip_prefix("uq") {
        (false, rest)
    } else if let Some(rest) = value.strip_prefix('q') {
        (true, rest)
    } else {
        return Err(format!("unknown scalar type '{value}'"));
    };

    let mut parts = body.split('.');
    let integer_bits = parts.next().unwrap_or_default();
    let fractional_bits = parts.next().unwrap_or_default();
    if integer_bits.is_empty()
        || fractional_bits.is_empty()
        || parts.next().is_some()
        || !integer_bits.chars().all(|c| c.is_ascii_digit())
        || !fractional_bits.chars().all(|c| c.is_ascii_digit())
    {
        return Err(format!(
            "invalid fixed-point type '{value}'; expected qI.F or uqI.F with non-negative integer bit counts"
        ));
    }

    let integer_bits = integer_bits
        .parse::<u8>()
        .map_err(|_| format!("invalid fixed-point type '{value}'; integer bits must fit in u8"))?;
    let fractional_bits = fractional_bits.parse::<u8>().map_err(|_| {
        format!("invalid fixed-point type '{value}'; fractional bits must fit in u8")
    })?;

    let total_bits = if signed {
        1u8.checked_add(integer_bits)
            .and_then(|bits| bits.checked_add(fractional_bits))
    } else {
        integer_bits.checked_add(fractional_bits)
    }
    .ok_or_else(|| format!("invalid fixed-point type '{value}'; total width overflowed"))?;

    let Some(width) = IntWidth::from_bits(total_bits) else {
        return Err(format!(
            "unsupported fixed-point width in type '{value}'; total width must be 8, 16, 32, or 64 bits"
        ));
    };

    Ok(FixedPointType {
        signed,
        integer_bits,
        fractional_bits,
        width,
    })
}

pub(crate) fn unsupported_fixed_point_error(kind: &str, scalar_type: ScalarType) -> LayoutError {
    LayoutError::InvalidLayout(format!(
        "{kind} does not support fixed-point storage type '{}'.",
        scalar_type
    ))
}
