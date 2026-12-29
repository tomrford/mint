mod writer;

use crate::args::{AbiArgs, AbiCommand, Args, FingerprintArgs, HeaderArgs, LayoutCommand};
use crate::visuals;
use mint_core::abi::{Abi, ScalarType};
use mint_core::error::{LayoutError, MintError};
use mint_core::{BuildOptions, Layout, Selection};

pub fn header(args: &HeaderArgs) -> Result<(), MintError> {
    let inputs = args.blocks.iter().map(|block| block.layout.as_path());
    let output = writer::inspect_one(inputs, args.out.as_path())?;
    output.write(&Selection::load(&args.blocks)?.header()?)?;
    Ok(())
}

pub fn fingerprint(args: &FingerprintArgs) -> Result<(), MintError> {
    let fingerprints =
        Layout::load(&args.block.layout)?.fingerprints(args.block.block.as_deref())?;
    if args.block.block.is_some() {
        for fingerprint in fingerprints {
            println!("{}", fingerprint.hex());
        }
    } else {
        for fingerprint in fingerprints {
            println!("{} {}", fingerprint.block, fingerprint.hex());
        }
    }
    Ok(())
}

pub fn layout(command: &LayoutCommand) -> Result<(), MintError> {
    let LayoutCommand::Show { selector, block } = command;
    if selector.block.is_some() && block.is_some() {
        return Err(LayoutError::InvalidBlockArgument(
            "specify the block only once, as FILE#BLOCK or FILE BLOCK".into(),
        )
        .into());
    }
    let config = Layout::load(&selector.layout)?;
    let selected = selector.block.as_deref().or(block.as_deref());
    for block in config.inspect(selected)? {
        visuals::print_layout(&block)?;
    }
    Ok(())
}

pub fn abi(args: &AbiArgs) {
    match args.command {
        AbiCommand::List => {
            for abi in Abi::ALL {
                println!("{:<18} {}", abi.name(), abi.description());
            }
        }
        AbiCommand::Show { abi } => {
            println!("name: {}", abi.name());
            println!("family: {}", abi.family().name());
            println!("description: {}", abi.description());
            println!("byte order: {}", abi.endianness());
            println!("target addressable unit: {} bits", abi.address_unit_bits());
            println!("output addresses: {}", abi.output_addressing());
            println!("aggregate rules: {}", abi.family().aggregate_rules());
            println!();
            println!("type  storage  alignment  stride  C type");
            for scalar in ScalarType::PRIMITIVES {
                match abi.scalar(scalar) {
                    Ok(layout) => println!(
                        "{:<4}  {:>7}  {:>9}  {:>6}  {}",
                        scalar,
                        layout.storage_size,
                        layout.alignment,
                        layout.array_stride,
                        layout.c_type
                    ),
                    Err(_) => println!("{scalar:<4}  unsupported"),
                }
            }
            println!("all sizes, alignments and strides are in octets");
            println!("fixed-point values use the matching-width signed or unsigned integer layout");
        }
    }
}

pub fn build(args: &Args) -> Result<(), MintError> {
    if !args.output.quiet
        && let Some(warning) = args.output.extension_warning()
    {
        eprintln!("warning: {warning}");
    }

    let (data_file, load_data) = args.data.input();
    let inputs = args
        .layout
        .blocks
        .iter()
        .map(|block| block.layout.as_path())
        .chain(data_file);
    let destinations = writer::inspect_build(
        inputs,
        args.output.out.as_path(),
        args.output.export_json.as_deref(),
    )?;
    let selection = Selection::load(&args.layout.blocks)?;
    let plan = selection.prepare()?;
    let data = load_data()?;
    let artifact = plan.build(
        data.as_deref(),
        BuildOptions {
            conversion: args.layout.conversion(),
            capture_values: args.output.export_json.is_some(),
        },
    )?;
    let contents = artifact.render(args.output.format, args.output.record_width as usize)?;
    let report = artifact
        .used_values
        .as_ref()
        .map(|values| format!("{values:#}"));
    destinations.image.write(&contents)?;
    if let (Some(destination), Some(report)) = (destinations.report, report) {
        destination.write(&report)?;
    }

    if !args.output.quiet {
        if args.output.stats {
            visuals::print_detailed(&artifact.stats);
        } else {
            visuals::print_summary(&artifact.stats);
        }
    }

    Ok(())
}
