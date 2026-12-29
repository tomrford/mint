use serde_json::{Map, Number, Value};

use super::conversions::AppliedValue;
use super::path::{self, Segment};
use crate::layout::error::LayoutError;

#[derive(Debug, Default)]
pub(crate) struct ValueCollector {
    root: Option<Map<String, Value>>,
}

impl ValueCollector {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            root: enabled.then(Map::new),
        }
    }

    pub(crate) fn into_value(self) -> Option<Value> {
        self.root.map(Value::Object)
    }

    /// Records `value` under the field `path` segments when capture is enabled.
    pub(crate) fn record_value(
        &mut self,
        path: &[Segment<'_>],
        value: impl FnOnce() -> Result<Value, LayoutError>,
    ) -> Result<(), LayoutError> {
        match &mut self.root {
            Some(root) => insert_value(root, path, value()?),
            None => Ok(()),
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.root.is_some()
    }
}

impl AppliedValue {
    pub(super) fn into_json(self) -> Result<Value, LayoutError> {
        match self {
            Self::Integer(value) => i128_to_json(value),
            Self::Float(value) => Ok(value.into()),
            Self::Fixed {
                raw,
                fractional_bits,
            } => fixed_to_json(raw, fractional_bits),
        }
    }
}

fn fixed_to_json(raw: i128, fractional_bits: u8) -> Result<Value, LayoutError> {
    if fractional_bits == 0 {
        return i128_to_json(raw);
    }
    let scale = 1i128 << fractional_bits;
    if raw as f64 as i128 == raw {
        return Ok((raw as f64 / scale as f64).into());
    }
    if raw % scale == 0 {
        return i128_to_json(raw / scale);
    }

    // A saturated 64-bit maximum can round past the field limit in f64.
    // Long division by 2^F terminates in at most F decimal places.
    let mut decimal = format!("{}{}.", if raw < 0 { "-" } else { "" }, raw.abs() / scale);
    let mut remainder = raw.abs() % scale;
    while remainder != 0 {
        remainder *= 10;
        decimal.push(char::from(b'0' + (remainder / scale) as u8));
        remainder %= scale;
    }
    Ok(Value::String(decimal))
}

pub(crate) fn i128_to_json(value: i128) -> Result<Value, LayoutError> {
    Number::from_i128(value).map(Value::Number).ok_or_else(|| {
        LayoutError::DataValueExportFailed("Value out of range for JSON number.".to_owned())
    })
}

fn insert_value(
    root: &mut Map<String, Value>,
    path: &[Segment<'_>],
    value: Value,
) -> Result<(), LayoutError> {
    if path.is_empty() {
        return Err(LayoutError::DataValueExportFailed(
            "Cannot record value with empty path.".to_owned(),
        ));
    }

    let Segment::Field(key) = path[0] else {
        return Err(LayoutError::DataValueExportFailed(
            "Expected a field name".into(),
        ));
    };
    if path.len() == 1 {
        let serde_json::map::Entry::Vacant(entry) = root.entry(key.to_owned()) else {
            return Err(LayoutError::DataValueExportFailed(format!(
                "Duplicate value path '{}'.",
                path::display(path)
            )));
        };
        entry.insert(value);
        return Ok(());
    }

    // Most parent keys recur for every field in a record array. Borrow on hits.
    let entry = if let Some(entry) = root.get_mut(key) {
        entry
    } else {
        root.entry(key.to_owned()).or_insert_with(|| match path[1] {
            Segment::Index(_) => Value::Array(Vec::new()),
            Segment::Field(_) => Value::Object(Map::new()),
        })
    };
    if let Segment::Index(index) = path[1] {
        if let Value::Array(rows) = entry {
            if index == rows.len() {
                rows.push(Value::Object(Map::new()));
            }
            if let Some(Value::Object(row)) = rows.get_mut(index) {
                return insert_value(row, &path[2..], value);
            }
        }
        return Err(LayoutError::DataValueExportFailed(format!(
            "Invalid array path '{}'",
            path::display(path)
        )));
    }

    match entry {
        Value::Object(child) => insert_value(child, &path[1..], value),
        _ => Err(LayoutError::DataValueExportFailed(format!(
            "Path '{}' collides with existing value.",
            path::display(path)
        ))),
    }
}
