use crate::data::DataSource;
use crate::data::error::DataError;
use crate::error::MintError;
use crate::inspect::{BlockLayout, describe};
use crate::layout::abi::uniform_address_unit_octets;
use crate::layout::emit;
pub use crate::layout::selection::{BlockSelector, NamedLayout};
use crate::layout::selection::{FileSelection, PreparedSelection, SelectedBlock, SelectionError};
use crate::layout::used_values::ValueCollector;
use crate::output;
use crate::output::error::OutputError;
use crate::output::{DataRange, OutputFormat};
use rayon::prelude::*;
use std::ops::Deref;
use std::path::{Path, PathBuf};

/// Space in octets fixed by a block's layout, independent of input values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutStats {
    /// Configured block length.
    pub allocated_size: u32,
    /// Size of the complete structure, including padding.
    pub reserved_size: u32,
    /// Gaps between fields, aggregate tails and array stride padding.
    pub alignment_padding: u32,
}

impl LayoutStats {
    /// Storage for all field elements, including unused slots.
    pub fn field_capacity(&self) -> u32 {
        self.reserved_size - self.alignment_padding
    }

    /// Unreserved octets beyond the structure, omitted from the image.
    pub fn free_space(&self) -> u32 {
        self.allocated_size - self.reserved_size
    }

    pub fn space_reserved_pct(&self) -> f64 {
        percentage(self.reserved_size.into(), self.allocated_size.into())
    }
}

#[derive(Debug, Clone)]
pub struct BlockStat {
    pub layout: PathBuf,
    pub block: String,
    /// Start address in target addressable units.
    pub start_address: u32,
    /// Width of one target addressable unit.
    pub address_unit_bits: usize,
    pub layout_stats: LayoutStats,
    /// Octets in unused array, string, matrix and reference list slots.
    pub unused_capacity: u32,
    pub checksum_values: Vec<u32>,
}

impl BlockStat {
    pub fn display_name(&self) -> String {
        format!("{}#{}", self.layout.display(), self.block)
    }

    pub fn allocated_address_units(&self) -> u64 {
        let allocated = self.layout_stats.allocated_size;
        debug_assert!(
            self.address_unit_bits >= 8
                && self.address_unit_bits.is_multiple_of(8)
                && (allocated as usize).is_multiple_of(self.address_unit_bits / 8),
            "build statistics must contain a whole number of target address units"
        );
        let unit_octets = (self.address_unit_bits / 8).max(1) as u64;
        u64::from(allocated) / unit_octets
    }

    pub fn space_reserved_pct(&self) -> f64 {
        self.layout_stats.space_reserved_pct()
    }

    /// Octets occupied by applied values, including generated fields.
    pub fn data_size(&self) -> u32 {
        self.layout_stats.field_capacity() - self.unused_capacity
    }

    pub fn utilisation_pct(&self) -> f64 {
        percentage(
            self.data_size().into(),
            self.layout_stats.allocated_size.into(),
        )
    }
}

fn percentage(size: u64, allocated: u64) -> f64 {
    if allocated == 0 {
        0.0
    } else {
        (size as f64 / allocated as f64) * 100.0
    }
}

#[derive(Debug, Default)]
pub struct BuildStats {
    pub blocks_processed: usize,
    pub total_allocated: u64,
    pub total_reserved: u64,
    pub total_alignment_padding: u64,
    pub total_unused_capacity: u64,
    pub block_stats: Vec<BlockStat>,
}

impl BuildStats {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_block(&mut self, stat: BlockStat) {
        self.blocks_processed += 1;
        self.total_allocated += u64::from(stat.layout_stats.allocated_size);
        self.total_reserved += u64::from(stat.layout_stats.reserved_size);
        self.total_alignment_padding += u64::from(stat.layout_stats.alignment_padding);
        self.total_unused_capacity += u64::from(stat.unused_capacity);
        self.block_stats.push(stat);
    }

    pub fn space_reserved_pct(&self) -> f64 {
        percentage(self.total_reserved, self.total_allocated)
    }

    pub fn field_capacity(&self) -> u64 {
        self.total_reserved - self.total_alignment_padding
    }

    pub fn free_space(&self) -> u64 {
        self.total_allocated - self.total_reserved
    }

    pub fn data_size(&self) -> u64 {
        self.field_capacity() - self.total_unused_capacity
    }

    pub fn utilisation_pct(&self) -> f64 {
        percentage(self.data_size(), self.total_allocated)
    }
}

/// Numeric conversion policy, applied after parsing inputs and layout values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConversionMode {
    /// Saturate out-of-range values and truncate fractional integer inputs.
    Lenient,
    /// Check bounds before rounding and require whole numbers for integer
    /// and bitfield storage. Allow floating-point and fixed-point rounding.
    #[default]
    Checked,
    /// Require exact representation of the parsed numeric value.
    Strict,
}

#[derive(Clone)]
pub struct BuildRequest<'a> {
    pub blocks: Vec<BlockSelector>,
    pub data_source: Option<&'a dyn DataSource>,
    pub conversion: ConversionMode,
    pub capture_values: bool,
}

pub struct BuildFromLayoutsRequest<'a> {
    pub layouts: Vec<NamedLayout>,
    pub blocks: Vec<BlockSelector>,
    pub data_source: Option<&'a dyn DataSource>,
    pub conversion: ConversionMode,
    pub capture_values: bool,
}

#[derive(Debug)]
pub struct BuildArtifact {
    /// Emitted payloads in the same order as [`BuildStats::block_stats`].
    pub ranges: Vec<DataRange>,
    pub stats: BuildStats,
    /// Values applied after numeric conversion, by layout, block and field path.
    /// Fractional fixed-point values that exceed f64 precision are decimal strings.
    pub used_values: Option<serde_json::Value>,
}

impl BuildArtifact {
    /// Render the emitted ranges at their octet addresses.
    pub fn render(&self, format: OutputFormat, record_width: usize) -> Result<String, OutputError> {
        output::render(&self.ranges, record_width, format)
    }
}

struct BlockBuildResult {
    data_range: DataRange,
    stat: BlockStat,
    used_values: Option<serde_json::Value>,
}

pub fn build(request: BuildRequest<'_>) -> Result<BuildArtifact, MintError> {
    build_from_files(
        &request.blocks,
        request.conversion,
        request.capture_values,
        || Ok(request.data_source),
    )
}

/// Build selected blocks, loading the data source after their static validation.
pub fn build_with_data_source(
    blocks: &[BlockSelector],
    conversion: ConversionMode,
    capture_values: bool,
    load_data_source: impl FnOnce() -> Result<Option<Box<dyn DataSource>>, DataError>,
) -> Result<BuildArtifact, MintError> {
    build_from_files(blocks, conversion, capture_values, load_data_source)
}

fn build_from_files<'a, S: Deref<Target = dyn DataSource + 'a>>(
    blocks: &[BlockSelector],
    conversion: ConversionMode,
    capture_values: bool,
    load_data_source: impl FnOnce() -> Result<Option<S>, DataError>,
) -> Result<BuildArtifact, MintError> {
    let files = FileSelection::load(blocks)?;
    let prepared = PreparedBuild::from_selection(files.prepare())?;
    let source = load_data_source()?;
    prepared.build(
        source.as_deref(),
        BuildOptions {
            conversion,
            capture_values,
        },
    )
}

pub fn build_from_layouts(
    request: BuildFromLayoutsRequest<'_>,
) -> Result<BuildArtifact, MintError> {
    PreparedBuild::new(&request.layouts, &request.blocks)?.build(
        request.data_source,
        BuildOptions {
            conversion: request.conversion,
            capture_values: request.capture_values,
        },
    )
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BuildOptions {
    pub conversion: ConversionMode,
    /// Include the used-values report in the returned artifact.
    pub capture_values: bool,
}

/// Selected blocks with their layouts, static values and allocations resolved.
/// Borrows the parsed layouts. Data sources are supplied separately for each build.
pub struct PreparedBuild<'a> {
    selection: PreparedSelection<'a>,
}

impl<'a> PreparedBuild<'a> {
    pub fn new(layouts: &'a [NamedLayout], blocks: &[BlockSelector]) -> Result<Self, MintError> {
        Self::from_selection(PreparedSelection::named(layouts, blocks))
    }

    fn from_selection(
        selection: Result<PreparedSelection<'a>, SelectionError>,
    ) -> Result<Self, MintError> {
        let selection = selection.map_err(|error| match error {
            SelectionError::Layout(error) => error.into(),
            SelectionError::InBlock {
                block,
                layout_file,
                source,
            } => MintError::InBlock {
                block_name: block,
                layout_file,
                source: Box::new((*source).into()),
            },
        })?;
        check_allocations(&selection)?;
        Ok(Self { selection })
    }

    /// Inspect input bindings and storage in selection order, paired with the layout name.
    pub fn inspect(&self) -> impl ExactSizeIterator<Item = (&Path, BlockLayout<'_>)> {
        self.selection
            .blocks()
            .map(|job| (job.path, describe(job.name, job.plan)))
    }

    /// Generate a C11 header for these same blocks.
    pub fn header(&self) -> Result<String, MintError> {
        crate::header::generate_prepared(&self.selection)
    }

    /// Emit fresh blocks without retaining any values from previous builds.
    pub fn build(
        &self,
        data_source: Option<&dyn DataSource>,
        options: BuildOptions,
    ) -> Result<BuildArtifact, MintError> {
        let mut results = self
            .selection
            .par_blocks()
            .map(|job| build_single_bytestream(job, data_source, options))
            .collect::<Result<Vec<_>, _>>()?;

        let used_values = if options.capture_values {
            Some(take_used_values_report(&mut results)?)
        } else {
            None
        };

        let mut stats = BuildStats::new();
        let ranges = results
            .into_iter()
            .map(|result| {
                stats.add_block(result.stat);
                result.data_range
            })
            .collect();

        Ok(BuildArtifact {
            ranges,
            stats,
            used_values,
        })
    }
}

fn build_single_bytestream(
    job: SelectedBlock<'_>,
    data_source: Option<&dyn DataSource>,
    options: BuildOptions,
) -> Result<BlockBuildResult, MintError> {
    let result = (|| {
        let block = job.plan.block;
        let mut collector = ValueCollector::new(options.capture_values);

        let build_output =
            emit::emit_block(job.plan, data_source, options.conversion, &mut collector)?;

        let data_range = DataRange {
            start_address: block.header.start_address,
            address_unit_bits: job.plan.abi.address_unit_bits(),
            bytestream: build_output.bytestream,
        };

        let stat = BlockStat {
            layout: job.path.to_path_buf(),
            block: job.name.to_owned(),
            start_address: data_range.start_address,
            address_unit_bits: data_range.address_unit_bits,
            layout_stats: job.plan.layout_stats,
            unused_capacity: build_output.unused_capacity,
            checksum_values: build_output.checksum_values,
        };

        Ok(BlockBuildResult {
            data_range,
            stat,
            used_values: collector.into_value(),
        })
    })();

    result.map_err(|e| MintError::InBlock {
        block_name: job.name.to_owned(),
        layout_file: job.path.display().to_string(),
        source: Box::new(e),
    })
}

fn check_allocations(selection: &PreparedSelection<'_>) -> Result<(), MintError> {
    uniform_address_unit_octets(
        selection
            .blocks()
            .map(|job| job.plan.abi.address_unit_bits()),
    )
    .map_err(|error| OutputError::AddressRangeError(error.into_message()))?;

    let mut sorted = selection.blocks().collect::<Vec<_>>();
    sorted.sort_by_key(|job| job.plan.allocation.start);
    for pair in sorted.windows(2) {
        let first = &pair[0];
        let second = &pair[1];
        let a_start = first.plan.allocation.start;
        let b_start = second.plan.allocation.start;
        let a_end = first.plan.allocation.end;
        if b_start < a_end {
            let b_end = second.plan.allocation.end;
            let overlap_end = a_end.min(b_end);
            return Err(OutputError::BlockOverlapError(format!(
                "Block '{}#{}' (0x{a_start:08X}-0x{:08X}) overlaps with block '{}#{}' (0x{b_start:08X}-0x{:08X}). Overlap: 0x{b_start:08X}-0x{:08X} ({} bytes)",
                first.path.display(), first.name, a_end - 1,
                second.path.display(), second.name, b_end - 1,
                overlap_end - 1, overlap_end - b_start,
            )).into());
        }
    }
    Ok(())
}

fn take_used_values_report(
    results: &mut [BlockBuildResult],
) -> Result<serde_json::Value, MintError> {
    let mut report = serde_json::Map::new();
    for result in results {
        let value = result.used_values.take().ok_or_else(|| {
            OutputError::FileError("JSON export requested but values were not captured.".to_owned())
        })?;
        let file_entry = report
            .entry(result.stat.layout.display().to_string())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        let serde_json::Value::Object(blocks) = file_entry else {
            return Err(OutputError::FileError(
                "JSON export contains unexpected non-object entry.".to_owned(),
            )
            .into());
        };
        let block_name = result.stat.block.as_str();
        if blocks.contains_key(block_name) {
            return Err(OutputError::FileError(format!(
                "Duplicate block '{}' in JSON export for file '{}'.",
                block_name,
                result.stat.layout.display()
            ))
            .into());
        }
        blocks.insert(block_name.to_owned(), value);
    }
    Ok(serde_json::Value::Object(report))
}
