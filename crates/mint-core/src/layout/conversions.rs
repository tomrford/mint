use super::abi::{EncodedScalar, EndianBytes, Endianness};
use super::error::LayoutError;
use super::scalar_type::{FixedPointType, IntWidth, ScalarType, bit_bounds};
use super::value::DataValue;
use crate::build::ConversionMode;
use std::fmt;

macro_rules! impl_saturating_unsigned_try_from_data_value {
    ($($t:ty),* $(,)?) => {$(
        impl TryFrom<&DataValue> for $t {
            type Error = LayoutError;
            fn try_from(value: &DataValue) -> Result<Self, LayoutError> {
                match value {
                    DataValue::Bool(val) => {
                        let n: u8 = if *val { 1 } else { 0 };
                        Ok(n as $t)
                    }
                    DataValue::U64(val) => Ok((*val).min(<$t>::MAX as u64) as $t),
                    DataValue::I64(val) => {
                        if *val < 0 {
                            Ok(<$t>::MIN)
                        } else {
                            Ok((*val as u64).min(<$t>::MAX as u64) as $t)
                        }
                    }
                    DataValue::F64(val) => Ok(*val as $t),
                    DataValue::Str(_) => {
                        return Err(LayoutError::DataValueExportFailed(
                            "Cannot convert string to scalar type.".to_owned(),
                        ));
                    }
                }
            }
        }
    )* }; }

macro_rules! impl_saturating_signed_try_from_data_value {
    ($($t:ty),* $(,)?) => {$(
        impl TryFrom<&DataValue> for $t {
            type Error = LayoutError;
            fn try_from(value: &DataValue) -> Result<Self, LayoutError> {
                match value {
                    DataValue::Bool(val) => {
                        let n: u8 = if *val { 1 } else { 0 };
                        Ok(n as $t)
                    }
                    DataValue::U64(val) => Ok((*val).min(<$t>::MAX as u64) as $t),
                    DataValue::I64(val) => {
                        let clamped = i128::from(*val).clamp(<$t>::MIN as i128, <$t>::MAX as i128);
                        Ok(clamped as $t)
                    }
                    DataValue::F64(val) => Ok(*val as $t),
                    DataValue::Str(_) => {
                        return Err(LayoutError::DataValueExportFailed(
                            "Cannot convert string to scalar type.".to_owned(),
                        ));
                    }
                }
            }
        }
    )* }; }

macro_rules! impl_float_try_from_data_value {
    ($t:ty, |$v:ident| $from_f64:expr) => {
        impl TryFrom<&DataValue> for $t {
            type Error = LayoutError;
            fn try_from(value: &DataValue) -> Result<Self, LayoutError> {
                match value {
                    DataValue::Bool(val) => {
                        let n: u8 = if *val { 1 } else { 0 };
                        Ok(n as $t)
                    }
                    DataValue::U64(val) => Ok(*val as $t),
                    DataValue::I64(val) => Ok(*val as $t),
                    DataValue::F64($v) => Ok($from_f64),
                    DataValue::Str(_) => {
                        return Err(LayoutError::DataValueExportFailed(
                            "Cannot convert string to scalar type.".to_owned(),
                        ));
                    }
                }
            }
        }
    };
}

impl_saturating_unsigned_try_from_data_value!(u8, u16, u32, u64);
impl_saturating_signed_try_from_data_value!(i8, i16, i32, i64, i128);
impl_float_try_from_data_value!(f32, |val| if val.is_finite() {
    val.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32
} else {
    *val as f32
});
impl_float_try_from_data_value!(f64, |val| *val);

macro_rules! err {
    ($msg:expr) => {
        LayoutError::DataValueExportFailed($msg.to_owned())
    };
}

fn require_finite(value: &DataValue) -> Result<(), LayoutError> {
    if let DataValue::F64(value) = value
        && !value.is_finite()
    {
        return Err(err!("cannot encode non-finite value"));
    }
    Ok(())
}

fn integer_input(value: &DataValue, mode: ConversionMode) -> Result<i128, LayoutError> {
    if mode != ConversionMode::Lenient
        && let DataValue::F64(v) = value
        && v.fract() != 0.0
    {
        return Err(err!(format!(
            "float to integer conversion not allowed unless value is an exact integer (got {v})"
        )));
    }
    // Even a saturated f64 -> i128 cast is outside every supported storage width.
    i128::try_from(value)
}

fn check_exact_float(value: &DataValue, stored: f64) -> Result<(), LayoutError> {
    // Compare integers in a wider integer type. Converting the input to f64
    // first would lose the low bits, and casting back to u64 can saturate.
    let exact = match value {
        DataValue::U64(v) => stored as i128 == i128::from(*v),
        DataValue::I64(v) => stored as i128 == i128::from(*v),
        DataValue::F64(v) if *v != stored => {
            return Err(err!(format!(
                "lossy float conversion to f32 not allowed in strict mode ({v} would become {stored})"
            )));
        }
        _ => true,
    };
    if !exact {
        return Err(err!(format!(
            "lossy integer to float conversion not allowed in strict mode ({} would become {stored})",
            data_value_display(value)
        )));
    }
    Ok(())
}

pub(crate) fn clamp_bitfield_value(
    value: &DataValue,
    bits: usize,
    signed: bool,
    mode: ConversionMode,
) -> Result<i128, LayoutError> {
    require_finite(value)?;
    let raw = integer_input(value, mode)?;

    let (min, max) = bit_bounds(bits, signed);

    if mode != ConversionMode::Lenient && (raw < min || raw > max) {
        return Err(LayoutError::BitfieldOutOfRange {
            value: raw,
            bits,
            signedness: if signed { "signed" } else { "unsigned" },
            min,
            max,
        });
    }
    Ok(raw.clamp(min, max))
}

fn data_value_display(value: &DataValue) -> String {
    match value {
        DataValue::Bool(value) => value.to_string(),
        DataValue::U64(value) => value.to_string(),
        DataValue::I64(value) => value.to_string(),
        DataValue::F64(value) => value.to_string(),
        DataValue::Str(value) => format!("{value:?}"),
    }
}

fn fixed_point_overflow_error(
    fixed: FixedPointType,
    value: &DataValue,
    scaled: impl fmt::Display,
) -> LayoutError {
    LayoutError::DataValueExportFailed(format!(
        "fixed-point type '{}' overflows {} for value {} (scaled to {})",
        fixed,
        fixed.storage_label(),
        data_value_display(value),
        scaled
    ))
}

fn encode_fixed_point_value(
    value: &DataValue,
    fixed: FixedPointType,
    mode: ConversionMode,
) -> Result<i128, LayoutError> {
    let (min, max) = fixed.encoded_bounds();
    let scale = 1i128 << fixed.fractional_bits;
    let raw = if let DataValue::F64(input) = value {
        let scaled = input * scale as f64;
        // Compare before rounding, keeping the endpoints as integers. For
        // example, u64::MAX as f64 would admit an extra value at 2^64.
        if mode != ConversionMode::Lenient
            && ((scaled.floor() as i128) < min || scaled.ceil() as i128 > max)
        {
            return Err(fixed_point_overflow_error(fixed, value, scaled));
        }
        if mode == ConversionMode::Strict && scaled.fract() != 0.0 {
            return Err(err!(format!(
                "value {input} cannot be represented exactly as {fixed}"
            )));
        }
        scaled.round_ties_even() as i128
    } else {
        let scaled = i128::try_from(value)?.saturating_mul(scale);
        if mode != ConversionMode::Lenient && !(min..=max).contains(&scaled) {
            return Err(fixed_point_overflow_error(fixed, value, scaled));
        }
        scaled
    };
    Ok(raw.clamp(min, max))
}

fn encode_integer_bytes(
    encoded: i128,
    fixed: FixedPointType,
    endianness: Endianness,
) -> Result<EncodedScalar, LayoutError> {
    match (fixed.signed, fixed.width) {
        (false, IntWidth::Bits8) => Ok((encoded as u8).to_endian_bytes(endianness)),
        (false, IntWidth::Bits16) => Ok((encoded as u16).to_endian_bytes(endianness)),
        (false, IntWidth::Bits32) => Ok((encoded as u32).to_endian_bytes(endianness)),
        (false, IntWidth::Bits64) => Ok(u64::try_from(encoded)
            .map_err(|_| {
                LayoutError::DataValueExportFailed(format!(
                    "fixed-point type '{}' encoded value {} could not be written as u64",
                    fixed, encoded
                ))
            })?
            .to_endian_bytes(endianness)),
        (true, IntWidth::Bits8) => Ok((encoded as i8).to_endian_bytes(endianness)),
        (true, IntWidth::Bits16) => Ok((encoded as i16).to_endian_bytes(endianness)),
        (true, IntWidth::Bits32) => Ok((encoded as i32).to_endian_bytes(endianness)),
        (true, IntWidth::Bits64) => Ok(i64::try_from(encoded)
            .map_err(|_| {
                LayoutError::DataValueExportFailed(format!(
                    "fixed-point type '{}' encoded value {} could not be written as i64",
                    fixed, encoded
                ))
            })?
            .to_endian_bytes(endianness)),
    }
}

pub(super) enum AppliedValue {
    Integer(i128),
    Float(f64),
    Fixed { raw: i128, fractional_bits: u8 },
}

pub(super) fn encode_scalar(
    value: &DataValue,
    scalar_type: ScalarType,
    endianness: Endianness,
    mode: ConversionMode,
) -> Result<(EncodedScalar, AppliedValue), LayoutError> {
    require_finite(value)?;
    macro_rules! integer {
        ($t:ty) => {{
            let raw = integer_input(value, mode)?;
            let stored = raw.clamp(i128::from(<$t>::MIN), i128::from(<$t>::MAX));
            if mode != ConversionMode::Lenient && raw != stored {
                return Err(err!(format!(
                    "value {} out of range for {}",
                    data_value_display(value),
                    stringify!($t)
                )));
            }
            Ok((
                (stored as $t).to_endian_bytes(endianness),
                AppliedValue::Integer(stored),
            ))
        }};
    }
    macro_rules! float {
        ($t:ty) => {{
            let stored = <$t>::try_from(value)?;
            if mode == ConversionMode::Strict {
                check_exact_float(value, f64::from(stored))?;
            }
            Ok((
                stored.to_endian_bytes(endianness),
                AppliedValue::Float(f64::from(stored)),
            ))
        }};
    }

    match scalar_type {
        ScalarType::U8 => integer!(u8),
        ScalarType::I8 => integer!(i8),
        ScalarType::U16 => integer!(u16),
        ScalarType::I16 => integer!(i16),
        ScalarType::U32 => integer!(u32),
        ScalarType::I32 => integer!(i32),
        ScalarType::U64 => integer!(u64),
        ScalarType::I64 => integer!(i64),
        ScalarType::F32 => {
            if mode != ConversionMode::Lenient
                && let DataValue::F64(v) = value
                && v.abs() > f64::from(f32::MAX)
            {
                return Err(err!(format!("float value {v} out of range for f32")));
            }
            float!(f32)
        }
        ScalarType::F64 => float!(f64),
        ScalarType::Fixed(fixed) => {
            let raw = encode_fixed_point_value(value, fixed, mode)?;
            Ok((
                encode_integer_bytes(raw, fixed, endianness)?,
                AppliedValue::Fixed {
                    raw,
                    fractional_bits: fixed.fractional_bits,
                },
            ))
        }
    }
}
