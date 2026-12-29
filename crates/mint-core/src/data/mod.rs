pub mod error;
#[cfg(feature = "excel")]
mod excel;
mod json;

use crate::layout::value::{DataValue, ValueSource};
use error::DataError;
#[cfg(feature = "excel")]
pub use excel::{ExcelDataSource, ExcelDataSourceOptions};
pub use json::JsonDataSource;

/// Values retrieved by input name. An explicit binding can differ from the
/// field path. A column supplies an entire array, while each named bitmap
/// region supplies a scalar.
/// Return [`DataError::MissingValue`] for absent inputs to allow layout defaults.
pub trait DataSource: Sync {
    /// Retrieves a single numeric or boolean value.
    fn retrieve_single_value(&self, name: &str) -> Result<DataValue, DataError>;

    fn retrieve_1d_array_or_string(&self, name: &str) -> Result<ValueSource, DataError>;

    fn retrieve_2d_array(&self, name: &str) -> Result<Vec<Vec<DataValue>>, DataError>;
}
