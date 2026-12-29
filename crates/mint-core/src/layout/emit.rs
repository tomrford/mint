use super::abi::{EncodedScalar, EndianBytes, Endianness, ScalarAbi};
use super::checksum;
use super::conversions::{clamp_bitfield_value, encode_scalar};
use super::entry::{BitmapField, BitmapFieldSource, LeafDimensions, RefWidth, bitmap_regions};
use super::error::LayoutError;
use super::path::{self, Segment, at_path};
use super::resolved::{
    BoundLeafKind, LayoutNode, PlannedBlock, PlannedBranch, PlannedLeaf, StringWidth,
    ValidatedLiteral, check_1d_length, check_matrix,
};
use super::scalar_type::{IntWidth, ScalarType};
use super::used_values::{ValueCollector, i128_to_json};
use super::value::{DataValue, InputValue, ValueSource};
use crate::build::ConversionMode;
use crate::data::DataSource;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{HashMap, hash_map::Entry};

pub(crate) struct BuildOutput {
    pub(crate) bytestream: Vec<u8>,
    pub(crate) unused_capacity: u32,
    pub(crate) checksum_values: Vec<u32>,
}

struct EmitContext<'a, 'b> {
    endianness: Endianness,
    conversion: ConversionMode,
    data_source: Option<&'a dyn DataSource>,
    columns: HashMap<&'a str, Option<Vec<DataValue>>>,
    input_name: String,
    buffer: Vec<u8>,
    unused_capacity: usize,
    checksum_values: Vec<u32>,
    value_sink: &'b mut ValueCollector,
}

pub(crate) fn emit_block(
    plan: &PlannedBlock<'_>,
    data_source: Option<&dyn DataSource>,
    conversion: ConversionMode,
    value_sink: &mut ValueCollector,
) -> Result<BuildOutput, LayoutError> {
    let total_size = plan.total_size();
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(total_size).map_err(|error| {
        LayoutError::DataValueExportFailed(format!(
            "failed to allocate {total_size}-byte block buffer: {error}"
        ))
    })?;
    buffer.resize(total_size, plan.block.header.padding);

    let mut ctx = EmitContext {
        endianness: plan.abi.endianness(),
        conversion,
        data_source,
        columns: HashMap::new(),
        input_name: String::new(),
        buffer,
        unused_capacity: 0,
        checksum_values: Vec::new(),
        value_sink,
    };
    ctx.emit_branch(&plan.root, &mut Vec::new())?;

    Ok(BuildOutput {
        bytestream: ctx.buffer,
        unused_capacity: ctx.unused_capacity as u32,
        checksum_values: ctx.checksum_values,
    })
}

impl<'a> EmitContext<'a, '_> {
    fn emit_branch(
        &mut self,
        branch: &PlannedBranch<'a>,
        path: &mut Vec<Segment<'a>>,
    ) -> Result<(), LayoutError> {
        for &(name, ref node) in &branch.children {
            path.push(Segment::Field(name));
            match node {
                LayoutNode::Record(r) => r.instance.record.visit(
                    &r.instance.binding,
                    r.coordinates.offset,
                    path,
                    &mut |path, event| {
                        if let super::record::Visit::Leaf(leaf) = event {
                            self.emit_leaf(&leaf, path)
                                .map_err(|error| at_path(path, error))?;
                        }
                        Ok::<_, LayoutError>(())
                    },
                )?,
                LayoutNode::Branch(sub) => self.emit_branch(sub, path)?,
                LayoutNode::Leaf(leaf) => self
                    .emit_leaf(leaf, path)
                    .map_err(|error| at_path(path, error))?,
            }
            path.pop();
        }
        Ok(())
    }

    fn emit_leaf(
        &mut self,
        leaf: &PlannedLeaf<'a>,
        path: &[Segment<'_>],
    ) -> Result<(), LayoutError> {
        let (prefix, rest) = self.buffer.split_at_mut(leaf.coordinates.offset);
        let mut writer = LeafWriter {
            slot: Slot::new(&mut rest[..leaf.coordinates.size], leaf.scalar_abi),
            endianness: self.endianness,
            conversion: self.conversion,
            data_source: self.data_source,
            value_sink: self.value_sink,
            unused_capacity: &mut self.unused_capacity,
            path,
        };

        match &leaf.kind {
            BoundLeafKind::Column(column) => {
                let value = column_value(&mut self.columns, self.data_source, *column)?;
                writer
                    .emit_scalar(leaf.scalar_type, value)
                    .map_err(|source| LayoutError::InInput {
                        name: format!("{}[{}]", column.name, column.index),
                        source: Box::new(source),
                    })
            }
            BoundLeafKind::DataSource { name, default } => {
                let name = name.as_deref().unwrap_or_else(|| {
                    path::write(path, &mut self.input_name);
                    &self.input_name
                });
                writer.emit_data_source(name, *default, leaf.scalar_type, leaf.dimensions)
            }
            BoundLeafKind::Bitmap {
                width,
                signed,
                fields,
            } => writer.emit_bitmap(*width, *signed, fields),
            BoundLeafKind::Literal(literal) => writer.emit_literal(leaf.scalar_type, literal),
            BoundLeafKind::Ref { width, address } => {
                writer
                    .slot
                    .write_scalar(encode_ref_address(*width, *address, self.endianness));
                writer
                    .value_sink
                    .record_value(path, || Ok((*address).into()))
            }
            BoundLeafKind::RefList {
                width,
                capacity,
                addresses,
            } => {
                for (index, &address) in addresses.iter().enumerate() {
                    writer
                        .slot
                        .write_element(index, encode_ref_address(*width, address, self.endianness));
                }
                writer.record_array_usage(addresses.len());
                // Unused entries encode address zero.
                let zero = encode_ref_address(*width, 0, self.endianness);
                for index in addresses.len()..*capacity {
                    writer.slot.write_element(index, zero);
                }
                writer
                    .value_sink
                    .record_value(path, || Ok(addresses.as_slice().into()))
            }
            BoundLeafKind::Checksum(config) => {
                let crc = checksum::calculate_crc(prefix, config);
                self.checksum_values.push(crc);
                writer
                    .slot
                    .write_scalar(crc.to_endian_bytes(self.endianness));
                writer
                    .value_sink
                    .record_value(path, || Ok(u64::from(crc).into()))
            }
            BoundLeafKind::Fingerprint(digest) => {
                writer
                    .slot
                    .write_scalar(digest.to_endian_bytes(self.endianness));
                writer
                    .value_sink
                    .record_value(path, || Ok((*digest).into()))
            }
        }
    }
}

fn column_value<'a, 'layout>(
    columns: &'a mut HashMap<&'layout str, Option<Vec<DataValue>>>,
    source: Option<&dyn DataSource>,
    column: super::record::Column<'layout>,
) -> Result<&'a DataValue, LayoutError> {
    let name = column.name;
    let default = column.default;
    // Data sources return owned arrays. Fetch each column only once per block build.
    let values = match columns.entry(name) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => {
            let loaded = match source.map(|source| source.retrieve_1d_array_or_string(name)) {
                Some(Ok(ValueSource::Array(values))) => Some(values),
                Some(Ok(_)) => {
                    return Err(LayoutError::DataValueExportFailed(format!(
                        "column '{name}' must be an array"
                    )));
                }
                Some(Err(error)) if !error.is_missing() || default.is_none() => {
                    return Err(error.into());
                }
                _ => None,
            };
            entry.insert(loaded)
        }
    };
    match (values.as_deref(), default) {
        (Some(values), _) if values.len() == column.len => Ok(&values[column.index]),
        (Some(values), _) => Err(LayoutError::DataValueExportFailed(format!(
            "column '{name}' expects {} values, got {}",
            column.len,
            values.len()
        ))),
        (None, Some(InputValue::Scalar(value))) => Ok(value),
        (None, _) => Err(LayoutError::MissingDataSheet(format!(
            "missing column '{name}'"
        ))),
    }
}

struct LeafWriter<'a, 'b> {
    slot: Slot<'a>,
    endianness: Endianness,
    conversion: ConversionMode,
    data_source: Option<&'b dyn DataSource>,
    value_sink: &'a mut ValueCollector,
    unused_capacity: &'a mut usize,
    path: &'a [Segment<'a>],
}

impl LeafWriter<'_, '_> {
    fn record_array_usage(&mut self, used: usize) {
        let slots = self.slot.bytes.len() / self.slot.abi.array_stride;
        *self.unused_capacity += (slots - used) * self.slot.abi.storage_size;
    }

    fn lookup<'a>(
        &self,
        name: &str,
        dimensions: LeafDimensions,
        default: Option<&'a InputValue>,
    ) -> Result<Cow<'a, InputValue>, LayoutError> {
        let Some(source) = self.data_source else {
            return default.map(Cow::Borrowed).ok_or_else(|| {
                LayoutError::MissingDataSheet(format!(
                    "Field '{name}' requires a value from a data source, but none was provided."
                ))
            });
        };
        let result = match dimensions {
            LeafDimensions::Scalar => source.retrieve_single_value(name).map(InputValue::Scalar),
            LeafDimensions::OneD { .. } => source
                .retrieve_1d_array_or_string(name)
                .map(InputValue::OneD),
            LeafDimensions::TwoD { .. } => source.retrieve_2d_array(name).map(InputValue::TwoD),
        };
        match (result, default) {
            (Ok(value), _) => Ok(Cow::Owned(value)),
            (Err(error), Some(value)) if error.is_missing() => Ok(Cow::Borrowed(value)),
            (Err(error), _) => Err(error.into()),
        }
    }

    fn emit_data_source(
        &mut self,
        name: &str,
        default: Option<&InputValue>,
        scalar_type: ScalarType,
        dimensions: LeafDimensions,
    ) -> Result<(), LayoutError> {
        let value = self.lookup(name, dimensions, default)?;
        match (dimensions, &*value) {
            (LeafDimensions::Scalar, InputValue::Scalar(value)) => {
                self.emit_scalar(scalar_type, value)
            }
            (
                LeafDimensions::OneD {
                    len,
                    strict: strict_size,
                },
                InputValue::OneD(value),
            ) => match value {
                ValueSource::Array(values) => {
                    check_1d_length(values.len(), len, strict_size)?;
                    self.emit_1d_array(scalar_type, values)
                }
                ValueSource::Single(DataValue::Str(text)) => {
                    check_1d_length(text.len(), len, strict_size)?;
                    let width = StringWidth::from_scalar(scalar_type).ok_or_else(|| {
                        LayoutError::DataValueExportFailed(
                            "Strings should have type u8 or u16.".to_owned(),
                        )
                    })?;
                    self.emit_string(text, width)
                }
                ValueSource::Single(_) => Err(LayoutError::DataValueExportFailed(
                    "Array or string expected for a one-dimensional array field.".into(),
                )),
            },
            (LeafDimensions::TwoD { rows, cols, strict }, InputValue::TwoD(data)) => {
                check_matrix(data, rows, cols, strict)?;
                self.record_array_usage(data.len() * cols);
                self.emit_2d_array(scalar_type, data)
            }
            _ => Err(LayoutError::InvalidLayout(format!(
                "Input '{name}' has the wrong dimensions."
            ))),
        }
        .map_err(|source| {
            if name == path::display(self.path) {
                source
            } else {
                LayoutError::InInput {
                    name: name.to_owned(),
                    source: Box::new(source),
                }
            }
        })
    }

    fn emit_bitmap(
        &mut self,
        width: IntWidth,
        signed: bool,
        fields: &[BitmapField],
    ) -> Result<(), LayoutError> {
        let mut accumulator: u128 = 0;
        let mut captured = self.value_sink.enabled().then(Map::new);
        for (offset, field) in bitmap_regions(fields) {
            let value = resolve_bitmap_field_value(field, self.data_source)?;
            let clamped = clamp_bitfield_value(&value, field.bits, signed, self.conversion)
                .map_err(|source| LayoutError::InInput {
                    name: bitmap_field_key(field, offset),
                    source: Box::new(source),
                })?;

            let mask = (1u128 << field.bits) - 1;
            let pattern = (clamped as u128) & mask;
            accumulator |= pattern << offset;

            if let Some(captured) = &mut captured {
                let mut key = bitmap_field_key(field, offset);
                if captured.contains_key(&key) {
                    key = format!("bits_{offset}_{}", field.bits);
                    while captured.contains_key(&key) {
                        key.push('_');
                    }
                }
                captured.insert(key, i128_to_json(clamped)?);
            }
        }

        if let Some(captured) = captured {
            self.value_sink
                .record_value(self.path, || Ok(Value::Object(captured)))?;
        }

        self.slot
            .write_scalar(encode_int_bits(width, accumulator, self.endianness));
        Ok(())
    }

    fn emit_literal(
        &mut self,
        scalar_type: ScalarType,
        literal: &ValidatedLiteral<'_>,
    ) -> Result<(), LayoutError> {
        match literal {
            ValidatedLiteral::Scalar(value) => self.emit_scalar(scalar_type, value),
            ValidatedLiteral::Array(values) => self.emit_1d_array(scalar_type, values),
            ValidatedLiteral::String { text, width } => self.emit_string(text, *width),
        }
    }

    fn emit_scalar(
        &mut self,
        scalar_type: ScalarType,
        value: &DataValue,
    ) -> Result<(), LayoutError> {
        let (encoded, applied) =
            encode_scalar(value, scalar_type, self.endianness, self.conversion)?;
        self.slot.write_scalar(encoded);
        self.value_sink
            .record_value(self.path, || applied.into_json())
    }

    fn emit_1d_array(
        &mut self,
        scalar_type: ScalarType,
        values: &[DataValue],
    ) -> Result<(), LayoutError> {
        self.record_array_usage(values.len());
        let row = self.emit_row(scalar_type, values, None)?;
        self.value_sink
            .record_value(self.path, || Ok(Value::Array(row)))
    }

    fn emit_row(
        &mut self,
        scalar_type: ScalarType,
        values: &[DataValue],
        row: Option<usize>,
    ) -> Result<Vec<Value>, LayoutError> {
        let capture = self.value_sink.enabled();
        let mut applied = Vec::with_capacity(if capture { values.len() } else { 0 });
        let offset = row.unwrap_or(0) * values.len();
        for (index, value) in values.iter().enumerate() {
            let (encoded, stored) =
                encode_scalar(value, scalar_type, self.endianness, self.conversion).map_err(
                    |source| LayoutError::InElement {
                        index: match row {
                            Some(row) => format!("[{row}][{index}]"),
                            None => format!("[{index}]"),
                        },
                        source: Box::new(source),
                    },
                )?;
            self.slot.write_element(offset + index, encoded);
            if capture {
                applied.push(stored.into_json()?);
            }
        }
        Ok(applied)
    }

    fn emit_string(&mut self, text: &str, width: StringWidth) -> Result<(), LayoutError> {
        self.record_array_usage(text.len());
        match width {
            StringWidth::U8 if self.slot.abi.array_stride == 1 => {
                self.slot.bytes[..text.len()].copy_from_slice(text.as_bytes());
            }
            StringWidth::U8 => {
                for (index, byte) in text.bytes().enumerate() {
                    self.slot
                        .write_element(index, byte.to_endian_bytes(self.endianness));
                }
            }
            StringWidth::U16 => {
                for (index, byte) in text.bytes().enumerate() {
                    self.slot
                        .write_element(index, u16::from(byte).to_endian_bytes(self.endianness));
                }
            }
        }
        self.value_sink
            .record_value(self.path, || Ok(Value::String(text.to_owned())))
    }

    fn emit_2d_array(
        &mut self,
        scalar_type: ScalarType,
        data: &[Vec<DataValue>],
    ) -> Result<(), LayoutError> {
        let capture = self.value_sink.enabled();
        let mut applied = Vec::with_capacity(if capture { data.len() } else { 0 });
        for (index, values) in data.iter().enumerate() {
            let row = self.emit_row(scalar_type, values, Some(index))?;
            if capture {
                applied.push(Value::Array(row));
            }
        }
        self.value_sink
            .record_value(self.path, || Ok(Value::Array(applied)))
    }
}

fn resolve_bitmap_field_value(
    field: &BitmapField,
    data_source: Option<&dyn DataSource>,
) -> Result<DataValue, LayoutError> {
    match &field.source {
        BitmapFieldSource::Name(name) => {
            let Some(ds) = data_source else {
                return Err(LayoutError::MissingDataSheet(format!(
                    "Bitmap field '{}' requires a value from a data source, but none was provided.",
                    name
                )));
            };
            Ok(ds.retrieve_single_value(name)?)
        }
        BitmapFieldSource::Value(value) => Ok(value.clone()),
    }
}

fn bitmap_field_key(field: &BitmapField, offset: usize) -> String {
    match &field.source {
        BitmapFieldSource::Name(name) => name.clone(),
        BitmapFieldSource::Value(_) => format!("reserved_{}_{}", offset, field.bits),
    }
}

fn encode_ref_address(width: RefWidth, address: u64, endianness: Endianness) -> EncodedScalar {
    match width {
        RefWidth::U16 => (address as u16).to_endian_bytes(endianness),
        RefWidth::U32 => (address as u32).to_endian_bytes(endianness),
        RefWidth::U64 => address.to_endian_bytes(endianness),
    }
}

fn encode_int_bits(width: IntWidth, bits: u128, endianness: Endianness) -> EncodedScalar {
    match width {
        IntWidth::Bits8 => (bits as u8).to_endian_bytes(endianness),
        IntWidth::Bits16 => (bits as u16).to_endian_bytes(endianness),
        IntWidth::Bits32 => (bits as u32).to_endian_bytes(endianness),
        IntWidth::Bits64 => (bits as u64).to_endian_bytes(endianness),
    }
}

/// One leaf's resolved octets in the block buffer, already filled with the
/// block's padding byte. Anything a leaf does not write stays padding.
struct Slot<'a> {
    bytes: &'a mut [u8],
    abi: ScalarAbi,
}

impl<'a> Slot<'a> {
    fn new(bytes: &'a mut [u8], abi: ScalarAbi) -> Self {
        Self { bytes, abi }
    }

    fn write_scalar(&mut self, value: EncodedScalar) {
        self.bytes.copy_from_slice(value.as_bytes());
    }

    /// Writes array element `index` over its resolved storage size; the stride
    /// gap after it keeps its padding.
    fn write_element(&mut self, index: usize, value: EncodedScalar) {
        let start = index * self.abi.array_stride;
        self.bytes[start..start + self.abi.storage_size].copy_from_slice(value.as_bytes());
    }
}
