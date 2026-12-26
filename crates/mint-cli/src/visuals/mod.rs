use comfy_table::{
    Attribute, Cell, CellAlignment, ContentArrangement, Table,
    presets::{ASCII_FULL_CONDENSED, NOTHING},
};
use mint_core::build::BuildStats;
use mint_core::inspect::{BlockLayout, Dimensions, FieldKind};
use mint_core::layout::error::LayoutError;

pub fn print_layout(block: &BlockLayout<'_>) -> Result<(), LayoutError> {
    let word_addressed = block.abi.address_unit_octets() > 1;
    let mut headings = vec![
        "Path", "Type", "Offset", "Size", "Align", "Storage", "Stride", "Tail",
    ];
    if word_addressed {
        headings.insert(3, "Words");
    }
    let mut table = Table::new();
    table.load_preset(NOTHING).set_header(headings);
    for column in table.column_iter_mut().skip(2) {
        column.set_cell_alignment(CellAlignment::Right);
    }
    for field in &block.fields {
        let path = if field.path.is_empty() {
            "<root>"
        } else {
            &field.path
        };
        let (kind, storage, stride, tail) = match &field.kind {
            FieldKind::RecordArray {
                type_name,
                len,
                stride,
            } => (format!("{type_name}[{len}]"), None, Some(*stride), None),
            FieldKind::Aggregate {
                type_name,
                tail_padding,
            } => (
                type_name.unwrap_or("struct").to_owned(),
                None,
                None,
                Some(*tail_padding),
            ),
            FieldKind::Leaf {
                scalar_type,
                scalar_abi,
                dimensions,
                ..
            } => {
                let stride = Some(scalar_abi.array_stride);
                let (kind, stride) = match dimensions {
                    Dimensions::Scalar => (scalar_type.to_string(), None),
                    Dimensions::OneD { len, .. } => (format!("{scalar_type}[{len}]"), stride),
                    Dimensions::TwoD { rows, cols, .. } => {
                        (format!("{scalar_type}[{rows}][{cols}]"), stride)
                    }
                };
                (kind, Some(scalar_abi.storage_size), stride, None)
            }
        };
        let optional = |v: Option<usize>| v.map_or_else(|| Cell::new("-"), Cell::new);
        let mut row = vec![
            Cell::new(path),
            Cell::new(kind),
            Cell::new(field.offset),
            Cell::new(field.size),
            Cell::new(field.alignment),
            optional(storage),
            optional(stride),
            optional(tail),
        ];
        if word_addressed {
            row.insert(
                3,
                Cell::new(block.abi.offset_to_address_units(field.offset)?),
            );
        }
        table.add_row(row);
    }
    let stats = block.layout_stats;
    println!(
        "{} ({})  start 0x{:X}  length {} octets",
        block.name,
        block.abi.name(),
        block.start_address,
        stats.allocated_size
    );
    println!(
        "{} reserved ({:.1}%)  {} field capacity  {} alignment padding  {} free",
        stats.reserved_size,
        stats.space_reserved_pct(),
        stats.field_capacity(),
        stats.alignment_padding,
        stats.free_space()
    );
    println!("{table}\n");
    Ok(())
}

pub fn print_summary(stats: &BuildStats) {
    let block_label = if stats.blocks_processed == 1 {
        "block"
    } else {
        "blocks"
    };
    println!(
        "✓ Built {} {} ({:.1}% space reserved)",
        stats.blocks_processed,
        block_label,
        stats.space_reserved_pct()
    );
}

pub fn print_detailed(stats: &BuildStats) {
    let mut summary_table = Table::new();
    summary_table
        .load_preset(ASCII_FULL_CONDENSED)
        .set_content_arrangement(ContentArrangement::Dynamic)
        .set_header([
            Cell::new("Build Summary").add_attribute(Attribute::Bold),
            Cell::new(""),
        ]);
    if let Some(values) = summary_table.column_mut(1) {
        values.set_cell_alignment(CellAlignment::Right);
    }
    summary_table.add_row(["Blocks Processed", &stats.blocks_processed.to_string()]);
    for (label, bytes) in [
        ("Total Allocated", stats.total_allocated),
        ("Total Reserved", stats.total_reserved),
        ("  Alignment Padding", stats.total_alignment_padding),
        ("  Field Capacity", stats.field_capacity()),
        ("    Data", stats.data_size()),
        ("    Unused Capacity", stats.total_unused_capacity),
        ("Free Space", stats.free_space()),
    ] {
        summary_table.add_row([label, &format_bytes(bytes)]);
    }
    summary_table.add_row([
        "Space Reserved",
        &format!("{:.1}%", stats.space_reserved_pct()),
    ]);
    summary_table.add_row(["Utilisation", &format!("{:.1}%", stats.utilisation_pct())]);

    println!("{summary_table}\n");

    let mut detail_table = Table::new();
    detail_table
        .set_content_arrangement(ContentArrangement::Dynamic)
        .set_header(vec![
            Cell::new("Block").add_attribute(Attribute::Bold),
            Cell::new("Address Range (target units)").add_attribute(Attribute::Bold),
            Cell::new("Reserved/Allocated (bytes)").add_attribute(Attribute::Bold),
            Cell::new("Usage (bytes)").add_attribute(Attribute::Bold),
            Cell::new("Checksum Value").add_attribute(Attribute::Bold),
        ]);

    for block in &stats.block_stats {
        let layout = block.layout_stats;
        detail_table.add_row(vec![
            Cell::new(block.display_name()),
            Cell::new(format_address_range(
                block.start_address,
                block.allocated_address_units(),
            )),
            Cell::new(format!(
                "{}/{} ({:.1}%)\n{} field capacity\n{} free",
                layout.reserved_size,
                layout.allocated_size,
                block.space_reserved_pct(),
                layout.field_capacity(),
                layout.free_space()
            )),
            Cell::new(format!(
                "{} data ({:.1}%)\n{} unused capacity\n{} alignment padding",
                block.data_size(),
                block.utilisation_pct(),
                block.unused_capacity,
                layout.alignment_padding
            )),
            Cell::new(format_checksum_values(&block.checksum_values)),
        ]);
    }

    println!("{detail_table}");
}

fn format_checksum_values(values: &[u32]) -> String {
    if values.is_empty() {
        return "N/A".to_owned();
    }

    values
        .iter()
        .map(|value| format!("0x{value:08X}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_bytes(bytes: u64) -> String {
    let s = bytes.to_string();
    let mut result = String::new();
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            result.push(',');
        }
        result.push(c);
    }
    result.chars().rev().collect::<String>() + " bytes"
}

fn format_address_range(start: u32, allocated_address_units: u64) -> String {
    if allocated_address_units == 0 {
        return format!("0x{start:X}");
    }

    let end = u64::from(start) + allocated_address_units - 1;
    format!("0x{start:X}-0x{end:X}")
}
