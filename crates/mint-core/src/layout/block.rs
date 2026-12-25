use super::entry::{FieldType, LeafEntry};
use super::error::LayoutError;
use super::header::Header;
use super::settings::MintConfig;
use super::value::{DataValue, ValueSource};
use std::borrow::Cow;

use indexmap::IndexMap;
use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::fmt;

#[derive(Debug)]
pub struct Config {
    pub mint: MintConfig,
    pub blocks: IndexMap<String, Block>,
}

const HEADER_CONSTS: [&str; 2] = ["start_address", "length"];

impl Config {
    fn header_const(&self, name: &str) -> Option<u32> {
        let (block, field) = name.rsplit_once('.')?;
        let header = &self.blocks.get(block)?.header;
        match field {
            "start_address" => Some(header.start_address),
            "length" => Some(header.length),
            _ => None,
        }
    }

    /// Look up an explicit `[mint.const]` or live `<block>.start_address` / `<block>.length` const.
    pub fn const_value(&self, name: &str) -> Result<Cow<'_, ValueSource>, LayoutError> {
        if name.is_empty() {
            return Err(LayoutError::DataValueExportFailed(
                "Const name must not be empty.".into(),
            ));
        }
        if let Some(value) = self.header_const(name) {
            return Ok(Cow::Owned(ValueSource::Single(DataValue::U64(u64::from(
                value,
            )))));
        }
        self.mint
            .consts
            .get(name)
            .map(Cow::Borrowed)
            .ok_or_else(|| {
                let mut available = self.mint.consts.keys().cloned().collect::<Vec<_>>();
                available.extend(
                    self.blocks
                        .keys()
                        .flat_map(|block| HEADER_CONSTS.map(|field| format!("{block}.{field}"))),
                );
                available.sort_unstable();
                LayoutError::DataValueExportFailed(format!(
                    "Const '{name}' not found in [mint.const]. Available: [{}]",
                    available.join(", ")
                ))
            })
    }
}

impl<'de> Deserialize<'de> for Config {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ConfigVisitor;

        impl<'de> Visitor<'de> for ConfigVisitor {
            type Value = Config;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a layout configuration table")
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut mint = None;
                let mut blocks = IndexMap::new();

                while let Some(name) = map.next_key::<String>()? {
                    if name == "mint" {
                        if mint.is_some() {
                            return Err(M::Error::duplicate_field("mint"));
                        }
                        mint = Some(map.next_value()?);
                    } else {
                        super::validate_c_identifier(&name, super::IdentifierKind::Block)
                            .map_err(M::Error::custom)?;
                        blocks.insert(name, map.next_value()?);
                    }
                }

                let mint = mint.ok_or_else(|| M::Error::missing_field("mint"))?;
                let config = Config { mint, blocks };
                if let Some(key) = config
                    .mint
                    .consts
                    .keys()
                    .filter(|key| config.header_const(key).is_some())
                    .min()
                {
                    return Err(M::Error::custom(format!(
                        "[mint.const] key '{key}' collides with auto-promoted block header const"
                    )));
                }
                Ok(config)
            }
        }

        deserializer.deserialize_map(ConfigVisitor)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub header: Header,
    pub data: Entry,
}

#[derive(Debug)]
pub enum Entry {
    Leaf(LeafEntry),
    Branch(IndexMap<String, Entry>),
}

fn generated_type(table: &toml::Table) -> Option<&'static str> {
    if table.len() != 1 {
        return None;
    }
    let (key, value) = table.iter().next()?;
    let (storage, target) = match (key.as_str(), value) {
        ("fingerprint", toml::Value::Boolean(_)) => return Some("u64"),
        ("fingerprint", toml::Value::String(name)) => ("u64", name),
        ("checksum", toml::Value::String(name)) => ("u32", name),
        _ => return None,
    };
    // Preserve existing fields such as meta.checksum = "u32". TOML gives
    // dotted paths and inline tables the same representation.
    FieldType::try_from(target.clone())
        .is_err()
        .then_some(storage)
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = toml::Value::deserialize(deserializer)?;
        if let toml::Value::String(field_type) = value {
            return field_type
                .try_into()
                .map(LeafEntry::input)
                .map(Entry::Leaf)
                .map_err(D::Error::custom);
        }
        let toml::Value::Table(mut table) = value else {
            return Err(D::Error::custom("expected a type string or field table"));
        };
        if let Some(storage) = generated_type(&table) {
            table.insert("type".into(), toml::Value::String(storage.into()));
        }
        if matches!(table.get("type"), Some(toml::Value::String(_))) {
            return toml::Value::Table(table)
                .try_into()
                .map(Entry::Leaf)
                .map_err(D::Error::custom);
        }

        let mut branch = IndexMap::with_capacity(table.len());
        for (name, value) in table {
            super::validate_c_identifier(&name, super::IdentifierKind::Field)
                .map_err(D::Error::custom)?;
            let entry = value
                .try_into()
                .map_err(|error| D::Error::custom(format!("in data field '{name}': {error}")))?;
            branch.insert(name, entry);
        }
        Ok(Entry::Branch(branch))
    }
}
