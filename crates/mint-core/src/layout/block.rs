use super::entry::{LeafEntry, split_dimensions};
use super::error::LayoutError;
use super::header::Header;
use super::record::{Instance, Types};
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

struct RawConfig<T> {
    mint: MintConfig,
    blocks: IndexMap<String, Block<T>>,
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for RawConfig<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ConfigVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ConfigVisitor<T> {
            type Value = RawConfig<T>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a layout configuration table")
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut mint: Option<MintConfig> = None;
                // A type declaration can follow the blocks that use it.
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

                Ok(RawConfig { mint, blocks })
            }
        }

        deserializer.deserialize_map(ConfigVisitor(std::marker::PhantomData))
    }
}

impl<T> RawConfig<T> {
    fn resolve(self, parse: impl Fn(T, &Types) -> Result<Entry, String>) -> Result<Config, String> {
        let mint = self.mint;
        let mut blocks = IndexMap::with_capacity(self.blocks.len());
        for (name, block) in self.blocks {
            let data = parse(block.data, &mint.types)
                .map_err(|err| format!("in block '{name}': {err}"))?;
            blocks.insert(
                name,
                Block {
                    header: block.header,
                    data,
                },
            );
        }
        let config = Config { mint, blocks };
        if let Some(key) = config
            .mint
            .consts
            .keys()
            .filter(|key| config.header_const(key).is_some())
            .min()
        {
            return Err(format!(
                "[mint.const] key '{key}' collides with auto-promoted block header const"
            ));
        }
        Ok(config)
    }
}

impl Config {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        toml::from_str::<RawConfig<toml::Spanned<toml::Value>>>(text)
            .map_err(|e| e.to_string())?
            .resolve(|data, types| {
                let start = data.span().start;
                Entry::parse(data.into_inner(), types).map_err(|err| {
                    let before = &text[..start];
                    let line = before.matches('\n').count() + 1;
                    let last = before.rsplit_once('\n').map_or(before, |(_, tail)| tail);
                    let column = last.chars().count() + 1;
                    format!("at line {line}, column {column}: {err}")
                })
            })
    }
}

impl<'de> Deserialize<'de> for Config {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        RawConfig::deserialize(deserializer)?
            .resolve(Entry::parse)
            .map_err(D::Error::custom)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block<T = Entry> {
    pub header: Header,
    pub data: T,
}

#[derive(Debug)]
pub enum Entry {
    Leaf(LeafEntry),
    Branch(IndexMap<String, Entry>),
    Record(Instance),
}

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::parse(toml::Value::deserialize(deserializer)?, &IndexMap::new())
            .map_err(D::Error::custom)
    }
}

impl Entry {
    fn parse(value: toml::Value, types: &Types) -> Result<Self, String> {
        let mut path = String::new();
        Self::parse_at(value, types, &mut path).map_err(|e| {
            if path.is_empty() {
                e
            } else {
                format!("in data field '{path}': {e}")
            }
        })
    }

    // Restore the parent path on success. On failure keep the offending field and row.
    fn parse_at(value: toml::Value, types: &Types, path: &mut String) -> Result<Self, String> {
        if let toml::Value::String(field_type) = value {
            let (base, size) = split_dimensions(&field_type)?;
            if let Some(record) = types.get(base) {
                return Instance::new(record, size, None, path).map(Entry::Record);
            }
            return field_type.try_into().map(LeafEntry::input).map(Entry::Leaf);
        }
        let toml::Value::Table(table) = value else {
            return Err("expected a type string or field table".into());
        };
        if let Some(toml::Value::String(name)) = table.get("type") {
            let (base, size) = split_dimensions(name)?;
            if let Some(record) = types.get(base) {
                return Instance::new(record, size, Some(table), path).map(Entry::Record);
            }
            return toml::Value::Table(table)
                .try_into()
                .map(Entry::Leaf)
                .map_err(|e| e.to_string());
        }

        let mut branch = IndexMap::with_capacity(table.len());
        for (name, value) in table {
            super::validate_c_identifier(&name, super::IdentifierKind::Field)?;
            let parent = path.len();
            if parent != 0 {
                path.push('.');
            }
            path.push_str(&name);
            let entry = Self::parse_at(value, types, path)?;
            path.truncate(parent);
            branch.insert(name, entry);
        }
        Ok(Entry::Branch(branch))
    }
}
