use std::path::PathBuf;
use std::str::FromStr;

use clap::Args;
pub use mint_core::OutputFormat;

#[derive(Args, Debug, Clone)]
pub struct OutputArgs {
    #[arg(
        short = 'o',
        long,
        value_name = "FILE",
        default_value = "out.hex",
        help = "Output file path; missing parent directories are created"
    )]
    pub out: PathBuf,

    #[arg(
        long,
        value_name = "N",
        default_value_t = 32u16,
        value_parser = clap::value_parser!(u16).range(1..=128),
        help = "Data bytes per output record (1..=128; C28x layouts need an even width)",
    )]
    pub record_width: u16,

    #[arg(
        long,
        value_parser = OutputFormat::from_str,
        default_value = "hex",
        help = "Output format: hex (Intel HEX) or mot (Motorola S-Record)",
    )]
    pub format: OutputFormat,

    #[arg(
        long,
        value_name = "FILE",
        help = "Write the applied values after conversion as JSON, keyed by layout file then block"
    )]
    pub export_json: Option<PathBuf>,

    #[arg(
        long,
        help = "Show reserved space, utilisation, unused capacity and alignment padding, plus block addresses and checksums"
    )]
    pub stats: bool,

    #[arg(long, help = "Suppress all output except errors")]
    pub quiet: bool,
}

impl OutputArgs {
    pub fn extension_warning(&self) -> Option<String> {
        let extension = self.out.extension()?.to_str()?.to_ascii_lowercase();
        let expected = match (self.format, extension.as_str()) {
            (OutputFormat::Hex, "mot" | "srec" | "s19" | "s28" | "s37") => "Intel HEX",
            (OutputFormat::Mot, "hex" | "ihex" | "ihx") => "Motorola S-Record",
            _ => return None,
        };
        Some(format!(
            "output extension '.{extension}' does not match {expected} format"
        ))
    }
}
