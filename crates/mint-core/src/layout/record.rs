use super::abi::Abi;
use super::block::Entry;
use super::entry::{EntrySource, Input, SizeSource, parse_default};
use super::resolved::{self, LayoutLeaf, ResolvedCoordinates, ValidatedLiteral};
use super::value::{InputValue, ValueSource};
use super::{IdentifierKind, scalar_type::ScalarType, validate_c_identifier};
use indexmap::IndexMap;
use serde::Deserialize;
use std::borrow::Cow;
use std::sync::Arc;

fn validate_type_name(name: &str) -> Result<(), String> {
    const C_TYPES: &[&str] = &[
        "int8_t",
        "int16_t",
        "int32_t",
        "int64_t",
        "uint8_t",
        "uint16_t",
        "uint32_t",
        "uint64_t",
        "size_t",
        "ptrdiff_t",
        "intptr_t",
        "uintptr_t",
    ];
    validate_c_identifier(name, IdentifierKind::Type)?;
    if name.parse::<ScalarType>().is_ok() || C_TYPES.contains(&name) {
        return Err(format!("type name '{name}' conflicts with a built-in type"));
    }
    Ok(())
}

pub(super) type Types = IndexMap<String, Arc<Record>>;

#[derive(Debug)]
pub(crate) struct Record {
    pub name: String,
    pub abi: Abi,
    pub members: IndexMap<String, Member>,
    pub size: usize,
    pub alignment: usize,
    pub capacity: usize,
    pub tail_padding: usize,
}

#[derive(Debug)]
pub(crate) struct Member {
    pub offset: usize,
    pub kind: Kind,
}

#[derive(Debug)]
pub(crate) enum Kind {
    Scalar(LayoutLeaf<Option<InputValue>>),
    Record(Arc<Record>),
}

impl Kind {
    pub fn coordinates(&self, offset: usize) -> ResolvedCoordinates {
        match self {
            Self::Scalar(field) => ResolvedCoordinates {
                offset,
                ..field.coordinates
            },
            Self::Record(record) => ResolvedCoordinates {
                offset,
                size: record.size,
                alignment: record.alignment,
            },
        }
    }
}

pub(super) fn resolve(mut declarations: toml::Table, abi: Abi) -> Result<Types, String> {
    let mut types = Types::new();
    while let Some(name) = declarations.keys().next().cloned() {
        resolve_type(&name, &mut declarations, &mut types, abi, &mut Vec::new())?;
    }
    Ok(types)
}

fn resolve_type(
    name: &str,
    pending: &mut toml::Table,
    types: &mut Types,
    abi: Abi,
    stack: &mut Vec<String>,
) -> Result<Arc<Record>, String> {
    if let Some(record) = types.get(name) {
        return Ok(Arc::clone(record));
    }
    validate_type_name(name)?;
    if stack.iter().any(|part| part == name) {
        return Err(format!(
            "recursive record declaration: {} -> {name}",
            stack.join(" -> ")
        ));
    }
    let Some(toml::Value::Table(fields)) = pending.remove(name) else {
        return Err(format!("expected a table for record '{name}'"));
    };
    if fields.is_empty() {
        return Err(format!("record '{name}' must have at least one member"));
    }
    stack.push(name.to_owned());
    let mut members = IndexMap::with_capacity(fields.len());
    let mut cursor = 0;
    let mut alignment = 1;
    let mut capacity = 0;
    for (key, value) in fields {
        validate_c_identifier(&key, IdentifierKind::Field)?;
        let type_name = value
            .as_str()
            .or_else(|| value.get("type").and_then(toml::Value::as_str));
        let kind = if let Some(target) = type_name.filter(|t| {
            types.contains_key(*t) || pending.contains_key(*t) || stack.iter().any(|part| part == t)
        }) {
            if value.as_table().is_some_and(|t| t.len() != 1) {
                return Err(format!("'{name}.{key}' can only declare a record type"));
            }
            let record = resolve_type(target, pending, types, abi, stack)?;
            capacity += record.capacity;
            Kind::Record(record)
        } else {
            let entry: Entry = value
                .try_into()
                .map_err(|e| format!("member '{name}.{key}': {e}"))?;
            let Entry::Leaf(leaf) = entry else {
                return Err(format!("expected a type for '{name}.{key}'"));
            };
            let EntrySource::Input(Input {
                name: None,
                default,
            }) = leaf.source
            else {
                return Err(format!(
                    "'{name}.{key}' may only specify type, default and exact_size"
                ));
            };
            let field = resolved::resolve_storage(leaf.storage, abi, &[name, &key], default)
                .map_err(|e| format!("member '{name}.{key}': {e}"))?;
            if let Some(value) = &field.kind {
                resolved::validate_default(value, field.scalar_type, field.dimensions)
                    .map_err(|e| format!("member '{name}.{key}': {e}"))?;
            }
            capacity += resolved::element_count(field.dimensions).map_err(|e| e.to_string())?
                * field.scalar_abi.storage_size;
            Kind::Scalar(field)
        };
        let coords = kind.coordinates(0);
        alignment = alignment.max(coords.alignment);
        let offset =
            resolved::aligned_offset(cursor, coords.alignment).map_err(|e| e.to_string())?;
        cursor = offset
            .checked_add(coords.size)
            .filter(|n| *n <= super::MAX_RESOLVED_BLOCK_SIZE)
            .ok_or_else(|| format!("record '{name}' exceeds the block size limit"))?;
        members.insert(key, Member { offset, kind });
    }
    if cursor > 1 {
        alignment = alignment.max(abi.family().min_aggregate_alignment());
    }
    let size = resolved::aligned_offset(cursor, alignment).map_err(|e| e.to_string())?;
    let record = Arc::new(Record {
        name: name.to_owned(),
        abi,
        members,
        size,
        alignment,
        capacity,
        tail_padding: size - cursor,
    });
    stack.pop();
    types.insert(name.to_owned(), Arc::clone(&record));
    Ok(record)
}

#[derive(Debug)]
pub struct Instance {
    pub(crate) record: Arc<Record>,
    pub(crate) binding: Binding,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInstance {
    #[serde(rename = "type")]
    _name: String,
    bind: Option<toml::Table>,
}

impl Instance {
    pub(super) fn new(record: &Arc<Record>, table: Option<toml::Table>) -> Result<Self, String> {
        let raw: Option<RawInstance> = table
            .map(|t| toml::Value::Table(t).try_into())
            .transpose()
            .map_err(|e: toml::de::Error| e.to_string())?;
        let binding = match raw.and_then(|r| r.bind) {
            Some(fields) => record.bind(fields)?,
            None => Binding::Implicit,
        };
        Ok(Self {
            record: Arc::clone(record),
            binding,
        })
    }
}

#[derive(Debug)]
pub(crate) enum Binding {
    Implicit,
    Fields(Vec<Binding>),
    Input(Input),
    Fixed(ValidatedLiteral<'static>),
}

impl Binding {
    pub fn member(&self, index: usize) -> &Self {
        match self {
            Self::Fields(fields) => &fields[index],
            Self::Implicit => self,
            _ => unreachable!(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScalarBinding {
    name: Option<String>,
    default: Option<toml::Value>,
    value: Option<ValueSource>,
}

impl Record {
    fn bind(&self, mut fields: toml::Table) -> Result<Binding, String> {
        if let Some(extra) = fields.keys().find(|k| !self.members.contains_key(*k)) {
            return Err(format!("unknown binding '{extra}' for '{}'", self.name));
        }
        let mut bindings = Vec::with_capacity(self.members.len());
        for (key, member) in &self.members {
            let value = fields
                .remove(key)
                .ok_or_else(|| format!("missing binding '{key}' for '{}'", self.name))?;
            let binding = match &member.kind {
                Kind::Record(record) => match value {
                    toml::Value::Table(t) => record.bind(t),
                    _ => Err("expected a nested binding table".into()),
                },
                Kind::Scalar(field) => bind_scalar(field, value),
            }
            .map_err(|e| format!("binding '{}.{key}': {e}", self.name))?;
            bindings.push(binding);
        }
        Ok(Binding::Fields(bindings))
    }
}

fn bind_scalar(
    field: &LayoutLeaf<Option<InputValue>>,
    value: toml::Value,
) -> Result<Binding, String> {
    if let toml::Value::String(name) = value {
        return Ok(Binding::Input(Input {
            name: Some(name),
            default: None,
        }));
    }
    let raw: ScalarBinding = value
        .try_into()
        .map_err(|e: toml::de::Error| e.to_string())?;
    if let Some(value) = raw.value {
        return resolved::validate_literal(
            field.scalar_type,
            field.dimensions,
            "value",
            Cow::Owned(value),
        )
        .map(Binding::Fixed)
        .map_err(|e| e.to_string());
    }
    if raw.name.is_none() && raw.default.is_none() {
        return Err("expected a name, default or value".into());
    }
    let size = match field.dimensions {
        resolved::LeafDimensions::Scalar => None,
        resolved::LeafDimensions::OneD { len, .. } => Some(SizeSource::OneD(len)),
        resolved::LeafDimensions::TwoD { rows, cols, .. } => Some(SizeSource::TwoD([rows, cols])),
    };
    let default = raw
        .default
        .map(|v| parse_default(v, size))
        .transpose()
        .map_err(|e| e.to_string())?;
    if let Some(value) = &default {
        resolved::validate_default(value, field.scalar_type, field.dimensions)
            .map_err(|e| e.to_string())?;
    }
    Ok(Binding::Input(Input {
        name: raw.name,
        default,
    }))
}

pub(crate) enum Visit<'a> {
    Record(&'a Record, usize),
    Leaf(resolved::PlannedLeaf<'a>),
}

impl Record {
    pub(crate) fn visit<'a, E>(
        &'a self,
        binding: &'a Binding,
        base: usize,
        path: &mut Vec<&'a str>,
        f: &mut impl FnMut(&[&str], Visit<'a>) -> Result<(), E>,
    ) -> Result<(), E> {
        f(path, Visit::Record(self, base))?;
        for (i, (name, member)) in self.members.iter().enumerate() {
            path.push(name);
            let binding = binding.member(i);
            let offset = base + member.offset;
            match &member.kind {
                Kind::Record(record) => record.visit(binding, offset, path, f)?,
                Kind::Scalar(leaf) => {
                    let kind = match binding {
                        Binding::Fixed(value) => resolved::BoundLeafKind::Literal(match value {
                            ValidatedLiteral::Scalar(v) => {
                                ValidatedLiteral::Scalar(Cow::Borrowed(v))
                            }
                            ValidatedLiteral::Array(v) => ValidatedLiteral::Array(Cow::Borrowed(v)),
                            ValidatedLiteral::String { text, width } => ValidatedLiteral::String {
                                text: Cow::Borrowed(text),
                                width: *width,
                            },
                        }),
                        Binding::Input(input) => resolved::BoundLeafKind::DataSource {
                            name: input
                                .name
                                .as_deref()
                                .map(Cow::Borrowed)
                                .unwrap_or_else(|| Cow::Owned(path.join("."))),
                            default: input.default.as_ref().or(leaf.kind.as_ref()),
                        },
                        Binding::Implicit => resolved::BoundLeafKind::DataSource {
                            name: Cow::Owned(path.join(".")),
                            default: leaf.kind.as_ref(),
                        },
                        Binding::Fields(_) => unreachable!(),
                    };
                    f(
                        path,
                        Visit::Leaf(LayoutLeaf {
                            coordinates: member.kind.coordinates(offset),
                            scalar_abi: leaf.scalar_abi,
                            scalar_type: leaf.scalar_type,
                            dimensions: leaf.dimensions,
                            kind,
                        }),
                    )?;
                }
            }
            path.pop();
        }
        Ok(())
    }
}
