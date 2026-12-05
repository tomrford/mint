use std::fmt;
use std::ops::Range;
use std::str::FromStr;

use serde::Deserialize;

use super::error::LayoutError;
use super::scalar_type::{IntWidth, ScalarType};

/// Named ABI profile selected by a layout's `[mint].abi` setting.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(try_from = "String")]
#[non_exhaustive]
pub enum Abi {
    GenericLe,
    GenericBe,
    ArmAapcs32Le,
    TricoreEabiLe,
    RiscvIlp32Le,
    TiC28xEabi,
}

/// Shared rule set used by one or more named ABI profiles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum AbiFamily {
    GenericNatural,
    NaturalAlign4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Endianness {
    Little,
    Big,
}

/// One scalar in target byte order, held inline because no scalar exceeds 8 octets.
#[derive(Clone, Copy)]
pub(crate) struct EncodedScalar {
    bytes: [u8; 8],
    len: usize,
}

impl EncodedScalar {
    pub(crate) fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

pub(crate) trait EndianBytes {
    fn to_endian_bytes(self, endianness: Endianness) -> EncodedScalar;
}

macro_rules! impl_endian_bytes {
    ($($type:ty),* $(,)?) => {$(
        const _: () = assert!(size_of::<$type>() <= 8);
        impl EndianBytes for $type {
            fn to_endian_bytes(self, endianness: Endianness) -> EncodedScalar {
                let raw = match endianness {
                    Endianness::Little => self.to_le_bytes(),
                    Endianness::Big => self.to_be_bytes(),
                };
                let mut bytes = [0; 8];
                bytes[..raw.len()].copy_from_slice(&raw);
                EncodedScalar { bytes, len: raw.len() }
            }
        }
    )*};
}
impl_endian_bytes!(u8, u16, u32, u64, i8, i16, i32, i64, f32, f64);

/// Effective layout properties for one scalar type under an ABI profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScalarAbi {
    /// Octets occupied by one encoded scalar value.
    pub storage_size: usize,
    /// Octet alignment required for the scalar.
    pub alignment: usize,
    /// Octet distance between adjacent values in an array.
    pub array_stride: usize,
    pub c_type: &'static str,
}

struct AbiSpec {
    name: &'static str,
    family: AbiFamily,
    description: &'static str,
    endianness: Endianness,
    address_unit_bits: usize,
    output_addressing: &'static str,
    unsupported_8bit_reason: Option<&'static str>,
}

const OCTET_OUTPUT_ADDRESSING: &str = "octet addresses (standard Intel HEX and Motorola S-record)";

impl Abi {
    /// Profiles accepted by layout parsing and the CLI.
    pub const ALL: [Self; 6] = [
        Self::GenericLe,
        Self::GenericBe,
        Self::ArmAapcs32Le,
        Self::TricoreEabiLe,
        Self::RiscvIlp32Le,
        Self::TiC28xEabi,
    ];

    const fn spec(self) -> &'static AbiSpec {
        match self {
            Self::GenericLe => &AbiSpec {
                name: "generic-le",
                family: AbiFamily::GenericNatural,
                description: "Natural-width C layout with little-endian values",
                endianness: Endianness::Little,
                address_unit_bits: 8,
                output_addressing: OCTET_OUTPUT_ADDRESSING,
                unsupported_8bit_reason: None,
            },
            Self::GenericBe => &AbiSpec {
                name: "generic-be",
                family: AbiFamily::GenericNatural,
                description: "Natural-width C layout with big-endian values",
                endianness: Endianness::Big,
                address_unit_bits: 8,
                output_addressing: OCTET_OUTPUT_ADDRESSING,
                unsupported_8bit_reason: None,
            },
            Self::ArmAapcs32Le => &AbiSpec {
                name: "arm-aapcs32-le",
                family: AbiFamily::GenericNatural,
                description: "ARM AAPCS32 layout with little-endian values",
                endianness: Endianness::Little,
                address_unit_bits: 8,
                output_addressing: OCTET_OUTPUT_ADDRESSING,
                unsupported_8bit_reason: None,
            },
            Self::TricoreEabiLe => &AbiSpec {
                name: "tricore-eabi-le",
                family: AbiFamily::NaturalAlign4,
                description: "Infineon TriCore EABI layout with little-endian values and 4-byte 64-bit alignment",
                endianness: Endianness::Little,
                address_unit_bits: 8,
                output_addressing: OCTET_OUTPUT_ADDRESSING,
                unsupported_8bit_reason: None,
            },
            Self::RiscvIlp32Le => &AbiSpec {
                name: "riscv-ilp32-le",
                family: AbiFamily::GenericNatural,
                description: "RISC-V ILP32 layout with little-endian values",
                endianness: Endianness::Little,
                address_unit_bits: 8,
                output_addressing: OCTET_OUTPUT_ADDRESSING,
                unsupported_8bit_reason: None,
            },
            Self::TiC28xEabi => &AbiSpec {
                name: "ti-c28x-eabi",
                family: AbiFamily::NaturalAlign4,
                description: "TI C28x EABI layout with 16-bit address units and no exact-width 8-bit types",
                endianness: Endianness::Little,
                address_unit_bits: 16,
                output_addressing: "octet addresses (2 × target word address; standard Intel HEX and Motorola S-record)",
                unsupported_8bit_reason: Some(
                    "TI C28x EABI has 16-bit char and no exact-width 8-bit C type",
                ),
            },
        }
    }

    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn family(self) -> AbiFamily {
        self.spec().family
    }

    pub fn description(self) -> &'static str {
        self.spec().description
    }

    pub fn endianness(self) -> Endianness {
        self.spec().endianness
    }

    /// Width of one addressable unit; always a positive multiple of 8 bits.
    pub fn address_unit_bits(self) -> usize {
        self.spec().address_unit_bits
    }

    pub fn address_unit_octets(self) -> usize {
        self.address_unit_bits() / 8
    }

    /// Address convention used by the supported text output formats.
    pub fn output_addressing(self) -> &'static str {
        self.spec().output_addressing
    }

    pub fn scalar(self, scalar: ScalarType) -> Result<ScalarAbi, LayoutError> {
        let spec = self.spec();
        if scalar.size_bytes() == 1
            && let Some(reason) = spec.unsupported_8bit_reason
        {
            return Err(LayoutError::InvalidLayout(format!(
                "ABI '{}' does not support scalar type {scalar}; {reason}",
                spec.name
            )));
        }
        Ok(spec.family.scalar(scalar))
    }

    /// Converts an octet offset into this profile's addressable units.
    pub fn offset_to_address_units(self, offset: usize) -> Result<u64, LayoutError> {
        let unit_octets = self.address_unit_octets();
        debug_assert!(
            unit_octets > 0 && self.address_unit_bits().is_multiple_of(8),
            "ABI addressable units must be a positive multiple of 8 bits"
        );
        if !offset.is_multiple_of(unit_octets) {
            return Err(LayoutError::InvalidLayout(format!(
                "offset {offset} bytes cannot be represented in ABI '{}' with {}-bit addressable units",
                self.name(),
                self.address_unit_bits()
            )));
        }
        u64::try_from(offset / unit_octets)
            .map_err(|_| LayoutError::InvalidLayout("address offset exceeds u64".to_owned()))
    }
}

impl AbiFamily {
    pub const fn name(self) -> &'static str {
        match self {
            Self::GenericNatural => "generic-natural",
            Self::NaturalAlign4 => "natural-align4",
        }
    }

    pub const fn aggregate_rules(self) -> &'static str {
        match self {
            Self::GenericNatural => {
                "aggregates align to their maximum member alignment and pad tails to that alignment"
            }
            Self::NaturalAlign4 => {
                "aggregates align to their maximum member alignment, raised to 2 octets when larger than one octet, and pad tails to that alignment"
            }
        }
    }

    /// Minimum alignment for aggregates larger than one octet.
    pub const fn min_aggregate_alignment(self) -> usize {
        match self {
            Self::GenericNatural => 1,
            Self::NaturalAlign4 => 2,
        }
    }

    fn scalar(self, scalar: ScalarType) -> ScalarAbi {
        match self {
            Self::GenericNatural => natural_scalar(scalar),
            Self::NaturalAlign4 => {
                let scalar = natural_scalar(scalar);
                ScalarAbi {
                    alignment: scalar.alignment.min(4),
                    ..scalar
                }
            }
        }
    }
}

impl fmt::Display for Endianness {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Little => "little",
            Self::Big => "big",
        })
    }
}

impl FromStr for Abi {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|abi| abi.name() == value)
            .ok_or_else(|| {
                format!(
                    "unknown ABI '{value}'; supported ABIs are {}",
                    Self::ALL
                        .iter()
                        .map(|abi| abi.name())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    }
}

impl TryFrom<String> for Abi {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

pub(crate) enum AddressUnitError {
    MixedWidths,
    InvalidWidth(String),
}

impl AddressUnitError {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::MixedWidths => {
                "one output file cannot mix target addressable-unit widths".to_owned()
            }
            Self::InvalidWidth(message) => message,
        }
    }
}

pub(crate) fn address_unit_octets(address_unit_bits: usize) -> Result<usize, String> {
    if address_unit_bits == 0 || !address_unit_bits.is_multiple_of(8) {
        return Err(format!(
            "addressable unit width must be a positive multiple of 8 bits, got {address_unit_bits}"
        ));
    }
    Ok(address_unit_bits / 8)
}

pub(crate) fn uniform_address_unit_octets(
    widths: impl IntoIterator<Item = usize>,
) -> Result<usize, AddressUnitError> {
    let mut iter = widths.into_iter();
    let Some(first) = iter.next() else {
        return Ok(1);
    };
    if iter.any(|width| width != first) {
        return Err(AddressUnitError::MixedWidths);
    }
    address_unit_octets(first).map_err(AddressUnitError::InvalidWidth)
}

pub(crate) fn check_unit_multiple(
    what: &str,
    len: usize,
    unit_octets: usize,
) -> Result<(), String> {
    if len.is_multiple_of(unit_octets) {
        Ok(())
    } else {
        Err(format!(
            "{what} {len} octets is not divisible by the {unit_octets}-octet addressable unit"
        ))
    }
}

pub(crate) fn checked_octet_start(start_address: u32, unit_octets: usize) -> Result<u32, String> {
    let start = u64::from(start_address)
        .checked_mul(unit_octets as u64)
        .ok_or_else(|| {
            "target start address cannot be represented as an octet address".to_owned()
        })?;
    u32::try_from(start).map_err(|_| {
        format!(
            "target start address 0x{start_address:08X} with {}-bit addressable units exceeds the 32-bit output address space",
            unit_octets * 8
        )
    })
}

pub(crate) fn checked_octet_range(
    start_address: u32,
    length_octets: u64,
    unit_octets: usize,
) -> Result<Range<u64>, String> {
    let output_start = u64::from(start_address)
        .checked_mul(unit_octets as u64)
        .ok_or_else(|| {
            "target start address cannot be represented as an octet address".to_owned()
        })?;
    let output_end = output_start
        .checked_add(length_octets)
        .ok_or_else(|| "octet-addressed output range overflow".to_owned())?;
    if output_end > u64::from(u32::MAX) + 1 {
        return Err(format!(
            "octet-addressed output range 0x{output_start:08X}-0x{:08X} exceeds the 32-bit address space",
            output_end.saturating_sub(1)
        ));
    }
    if output_start > u64::from(u32::MAX) {
        return Err(format!(
            "target start address 0x{start_address:08X} with {}-bit addressable units exceeds the 32-bit output address space",
            unit_octets * 8
        ));
    }
    Ok(output_start..output_end)
}

fn natural_scalar(scalar: ScalarType) -> ScalarAbi {
    let (storage_size, c_type) = match scalar {
        ScalarType::U8 => (1, "uint8_t"),
        ScalarType::U16 => (2, "uint16_t"),
        ScalarType::U32 => (4, "uint32_t"),
        ScalarType::U64 => (8, "uint64_t"),
        ScalarType::I8 => (1, "int8_t"),
        ScalarType::I16 => (2, "int16_t"),
        ScalarType::I32 => (4, "int32_t"),
        ScalarType::I64 => (8, "int64_t"),
        ScalarType::F32 => (4, "float"),
        ScalarType::F64 => (8, "double"),
        ScalarType::Fixed(fixed) => {
            let c_type = match (fixed.signed, fixed.width) {
                (true, IntWidth::Bits8) => "int8_t",
                (true, IntWidth::Bits16) => "int16_t",
                (true, IntWidth::Bits32) => "int32_t",
                (true, IntWidth::Bits64) => "int64_t",
                (false, IntWidth::Bits8) => "uint8_t",
                (false, IntWidth::Bits16) => "uint16_t",
                (false, IntWidth::Bits32) => "uint32_t",
                (false, IntWidth::Bits64) => "uint64_t",
            };
            (fixed.width.bytes(), c_type)
        }
    };
    ScalarAbi {
        storage_size,
        alignment: storage_size,
        array_stride: storage_size,
        c_type,
    }
}
