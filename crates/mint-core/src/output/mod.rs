pub mod checksum;
pub mod error;
pub mod report;

use crate::layout::abi::{
    Abi, AddressUnitError, address_unit_octets, check_unit_multiple, checked_octet_range,
    checked_octet_start, uniform_address_unit_octets,
};
use crate::layout::header::Header;
use error::OutputError;

use bin_file::{BinFile, IHexFormat};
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

#[deprecated(note = "Scheduled for removal in mint-core 3.0")]
pub fn bytestream_to_datarange(
    bytestream: Vec<u8>,
    header: &Header,
    abi: Abi,
) -> Result<DataRange, OutputError> {
    if bytestream.len() > header.length as usize {
        return Err(OutputError::HexOutputError(
            "Bytestream length exceeds block length.".to_owned(),
        ));
    }

    let unit_octets = abi.address_unit_octets();
    check_unit_multiple("block length", header.length as usize, unit_octets)
        .map_err(OutputError::AddressRangeError)?;
    check_unit_multiple("bytestream length", bytestream.len(), unit_octets)
        .map_err(OutputError::AddressRangeError)?;
    checked_octet_start(header.start_address, unit_octets)
        .map_err(OutputError::AddressRangeError)?;

    Ok(DataRange::from_block(bytestream, header, abi))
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

    let mut bf = BinFile::new();
    let mut max_end = 0u64;

    for range in ranges {
        let len = range.bytestream.len();
        check_unit_multiple("bytestream length", len, unit_octets)
            .map_err(OutputError::AddressRangeError)?;
        let allocation = checked_octet_range(range.start_address, len as u64, unit_octets)
            .map_err(OutputError::AddressRangeError)?;
        bf.add_bytes(
            range.bytestream.as_slice(),
            Some(allocation.start as usize),
            false,
        )
        .map_err(|e| OutputError::HexOutputError(format!("Failed to add bytes: {}", e)))?;

        max_end = max_end.max(allocation.end);
    }

    match format {
        OutputFormat::Hex => {
            let ihex_format = if max_end <= 0x1_0000 {
                IHexFormat::IHex16
            } else {
                IHexFormat::IHex32
            };
            let lines = bf.to_ihex(Some(record_width), ihex_format).map_err(|e| {
                OutputError::HexOutputError(format!("Failed to generate Intel HEX: {}", e))
            })?;
            Ok(lines.join("\n"))
        }
        OutputFormat::Mot => {
            use bin_file::SRecordAddressLength;
            let addr_len = if max_end <= 0x1_0000 {
                SRecordAddressLength::Length16
            } else if max_end <= 0x100_0000 {
                SRecordAddressLength::Length24
            } else {
                SRecordAddressLength::Length32
            };
            let lines = bf.to_srec(Some(record_width), addr_len).map_err(|e| {
                OutputError::HexOutputError(format!("Failed to generate S-Record: {}", e))
            })?;
            Ok(lines.join("\n"))
        }
    }
}
