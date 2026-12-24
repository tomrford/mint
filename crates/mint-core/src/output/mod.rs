pub mod checksum;
pub mod error;
pub mod report;

use crate::layout::abi::{
    Abi, AddressUnitError, address_unit_octets, check_unit_multiple, checked_octet_range,
    checked_octet_start, uniform_address_unit_octets,
};
use crate::layout::header::Header;
use error::OutputError;

use std::ops::Range;
use std::str::FromStr;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum OutputFormat {
    Hex,
    Mot,
}

impl OutputFormat {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Hex => "Intel HEX",
            Self::Mot => "Motorola S-Record",
        }
    }

    pub fn extension_conflicts(self, extension: &str) -> bool {
        match self {
            Self::Hex => matches!(extension, "mot" | "srec" | "s19" | "s28" | "s37"),
            Self::Mot => matches!(extension, "hex" | "ihex" | "ihx"),
        }
    }
}

impl FromStr for OutputFormat {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "hex" => Ok(Self::Hex),
            "mot" => Ok(Self::Mot),
            _ => Err("unsupported output format; use hex or mot".to_owned()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DataRange {
    /// Start address in target addressable units.
    pub start_address: u32,
    /// Width of one target addressable unit.
    pub address_unit_bits: usize,
    pub bytestream: Vec<u8>,
    /// Emitted payload size in octets.
    pub reserved_size: u32,
    /// Allocated block size in octets.
    pub allocated_size: u32,
}

impl DataRange {
    pub(crate) fn from_block(bytestream: Vec<u8>, header: &Header, abi: Abi) -> Self {
        Self {
            start_address: header.start_address,
            address_unit_bits: abi.address_unit_bits(),
            reserved_size: bytestream.len() as u32,
            bytestream,
            allocated_size: header.length,
        }
    }

    /// Start address used in standard octet-addressed output formats.
    pub fn output_start_address(&self) -> Result<u32, OutputError> {
        let unit_octets =
            address_unit_octets(self.address_unit_bits).map_err(OutputError::AddressRangeError)?;
        checked_octet_start(self.start_address, unit_octets).map_err(OutputError::AddressRangeError)
    }
}

struct Segment<'a> {
    addresses: Range<u64>,
    bytes: &'a [u8],
}

pub(crate) fn render(
    ranges: &[DataRange],
    record_width: usize,
    format: OutputFormat,
) -> Result<String, OutputError> {
    if !(1..=128).contains(&record_width) {
        return Err(OutputError::HexOutputError(
            "Record width must be between 1 and 128".to_owned(),
        ));
    }

    let unit_octets = uniform_address_unit_octets(ranges.iter().map(|r| r.address_unit_bits))
        .map_err(|error| match error {
            AddressUnitError::MixedWidths => OutputError::HexOutputError(error.into_message()),
            AddressUnitError::InvalidWidth(message) => OutputError::AddressRangeError(message),
        })?;
    if !record_width.is_multiple_of(unit_octets) {
        return Err(OutputError::HexOutputError(format!(
            "record width {record_width} octets is not divisible by the target's {unit_octets}-octet addressable unit"
        )));
    }

    let mut segments = Vec::with_capacity(ranges.len());
    for range in ranges {
        let bytes = range.bytestream.as_slice();
        check_unit_multiple("bytestream length", bytes.len(), unit_octets)
            .map_err(OutputError::AddressRangeError)?;
        let addresses = checked_octet_range(range.start_address, bytes.len() as u64, unit_octets)
            .map_err(OutputError::AddressRangeError)?;
        if !bytes.is_empty() {
            segments.push(Segment { addresses, bytes });
        }
    }
    segments.sort_unstable_by_key(|segment| segment.addresses.start);
    for pair in segments.windows(2) {
        if pair[0].addresses.end > pair[1].addresses.start {
            return Err(OutputError::BlockOverlapError(format!(
                "overlapping output at octet address 0x{:08X}",
                pair[1].addresses.start
            )));
        }
    }

    write_records(&segments, record_width, format)
}

fn write_records(
    segments: &[Segment<'_>],
    record_width: usize,
    format: OutputFormat,
) -> Result<String, OutputError> {
    let end = segments.last().map_or(0, |s| s.addresses.end);
    let (data_kind, skip) = if end <= 0x1_0000 {
        (1, 2)
    } else if end <= 0x100_0000 {
        (2, 1)
    } else {
        (3, 0)
    };
    let mut out = String::new();
    let mut upper = 0;
    let mut count = 0u64;
    let mut data = Vec::with_capacity(record_width);

    // Fill a record across adjacent blocks, keeping gaps out of the image.
    for group in segments.chunk_by(|a, b| a.addresses.end == b.addresses.start) {
        let mut address = group[0].addresses.start;
        let end = group[group.len() - 1].addresses.end;
        if format == OutputFormat::Mot {
            count += (end - address).div_ceil(record_width as u64);
            if count > 0xFF_FFFF {
                return Err(OutputError::HexOutputError(
                    "S-record count exceeds 24 bits".into(),
                ));
            }
        }
        let mut bytes = group.iter().flat_map(|s| s.bytes.iter().copied());
        while address < end {
            let width = match format {
                OutputFormat::Hex => record_width.min(0x1_0000 - usize::from(address as u16)),
                OutputFormat::Mot => record_width,
            };
            data.clear();
            data.extend(bytes.by_ref().take(width));
            match format {
                OutputFormat::Hex => {
                    let page = (address >> 16) as u16;
                    if page != upper {
                        intel_record(&mut out, 0, 4, &page.to_be_bytes());
                        upper = page;
                    }
                    intel_record(&mut out, address as u16, 0, &data);
                }
                OutputFormat::Mot => {
                    let addr = (address as u32).to_be_bytes();
                    s_record(&mut out, data_kind, &addr[skip..], &data);
                }
            }
            address += data.len() as u64;
        }
    }
    match format {
        OutputFormat::Hex => intel_record(&mut out, 0, 1, &[]),
        OutputFormat::Mot if count <= 0xFFFF => {
            s_record(&mut out, 5, &(count as u16).to_be_bytes(), &[])
        }
        OutputFormat::Mot => s_record(&mut out, 6, &(count as u32).to_be_bytes()[1..], &[]),
    }
    out.pop();
    Ok(out)
}

fn intel_record(out: &mut String, address: u16, kind: u8, data: &[u8]) {
    let [high, low] = address.to_be_bytes();
    out.push(':');
    let header = [data.len() as u8, high, low, kind];
    let sum = write_bytes(out, &header).wrapping_add(write_bytes(out, data));
    write_bytes(out, &[sum.wrapping_neg()]);
    out.push('\n');
}

fn s_record(out: &mut String, kind: u8, address: &[u8], data: &[u8]) {
    out.push('S');
    out.push(char::from(b'0' + kind));
    let length = (data.len() + address.len() + 1) as u8;
    let sum = write_bytes(out, &[length])
        .wrapping_add(write_bytes(out, address))
        .wrapping_add(write_bytes(out, data));
    write_bytes(out, &[!sum]);
    out.push('\n');
}

fn write_bytes(out: &mut String, bytes: &[u8]) -> u8 {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut sum = 0u8;
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 15)]));
        sum = sum.wrapping_add(byte);
    }
    sum
}
