use thiserror::Error;

pub use crate::data::error::DataError;
pub use crate::layout::error::LayoutError;
pub use crate::output::error::OutputError;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum MintError {
    #[error(transparent)]
    Layout(#[from] LayoutError),

    #[error(transparent)]
    Data(#[from] DataError),

    #[error(transparent)]
    Output(#[from] OutputError),

    #[error("while building block '{block_name}' from '{layout_file}'")]
    InBlock {
        block_name: String,
        layout_file: String,
        #[source]
        source: Box<MintError>,
    },

    #[error("while generating a header for block '{block_name}' from '{layout_file}'")]
    InHeaderBlock {
        block_name: String,
        layout_file: String,
        #[source]
        source: Box<MintError>,
    },
}
