use serde::Deserialize;

/// A supplied input or its layout default, grouped by field dimensions.
#[derive(Debug, Clone)]
pub enum InputValue {
    Scalar(DataValue),
    OneD(ValueSource),
    TwoD(Vec<Vec<DataValue>>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ValueSource {
    Single(DataValue),
    Array(Vec<DataValue>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum DataValue {
    Bool(bool),
    U64(u64),
    I64(i64),
    F64(f64),
    Str(String),
}
