use comfy_table::{Attribute, Cell, ContentArrangement, Table};
use mint_core::build::BuildStats;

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
        .set_content_arrangement(ContentArrangement::Dynamic)
        .set_header(vec![
            Cell::new("Build Summary")
                .add_attribute(Attribute::Bold)
                .set_alignment(comfy_table::CellAlignment::Left),
            Cell::new(""),
        ]);

    summary_table.add_row(vec![
        "Blocks Processed",
        &format!("{}", stats.blocks_processed),
    ]);
    summary_table.add_row(vec![
        "Total Allocated",
        &format_bytes(stats.total_allocated),
    ]);
    summary_table.add_row(vec!["Total Reserved", &format_bytes(stats.total_reserved)]);
    summary_table.add_row(vec![
        "Space Reserved",
        &format!("{:.1}%", stats.space_reserved_pct()),
    ]);

    println!("{summary_table}\n");

    let mut detail_table = Table::new();
    detail_table
        .set_content_arrangement(ContentArrangement::Dynamic)
        .set_header(vec![
            Cell::new("Block").add_attribute(Attribute::Bold),
            Cell::new("Address Range (target units)").add_attribute(Attribute::Bold),
            Cell::new("Reserved/Allocated (bytes)").add_attribute(Attribute::Bold),
            Cell::new("Space Reserved").add_attribute(Attribute::Bold),
            Cell::new("Checksum Value").add_attribute(Attribute::Bold),
        ]);

    for block in &stats.block_stats {
        detail_table.add_row(vec![
            Cell::new(block.display_name()),
            Cell::new(format_address_range(
                block.start_address,
                block.allocated_address_units(),
            )),
            Cell::new(format!(
                "{}/{}",
                format_bytes(u64::from(block.reserved_size)),
                format_bytes(u64::from(block.allocated_size))
            )),
            Cell::new(format!("{:.1}%", block.space_reserved_pct())),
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
