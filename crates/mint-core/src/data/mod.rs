pub(crate) mod error;
#[cfg(feature = "excel")]
mod excel;
mod json;

pub use crate::layout::value::{DataValue, InputValue, ValueSource};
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

    /// Return [`ValueSource::Array`] for a vector or column, or
    /// [`ValueSource::Single`] containing [`DataValue::Str`] for text.
    fn retrieve_1d_array_or_string(&self, name: &str) -> Result<ValueSource, DataError>;

    /// Return the supplied rows without padding them to the layout capacity.
    fn retrieve_2d_array(&self, name: &str) -> Result<Vec<Vec<DataValue>>, DataError>;
}
