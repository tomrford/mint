use super::abi::Abi;
use super::block::Entry;
use super::entry::split_dimensions;
use super::entry::{EntrySource, Input, SizeSource, parse_default};
use super::path::{self, Segment};
use super::resolved::{self, LayoutLeaf, ResolvedCoordinates, ValidatedLiteral};
use super::value::{InputValue, ValueSource};
use super::{IdentifierKind, scalar_type::ScalarType, validate_c_identifier};
use indexmap::IndexMap;
use serde::Deserialize;
use std::borrow::Cow;
use std::sync::Arc;

fn validate_type_name(name: &str) -> Result<(), String> {
    validate_c_identifier(name, IdentifierKind::Type)?;
    // C11 typedefs supplied by Mint's default <stddef.h> and <stdint.h>.
    let stddef = matches!(name, "size_t" | "ptrdiff_t" | "wchar_t" | "max_align_t");
    let stdint = matches!(
        name.strip_prefix('u').unwrap_or(name),
        "int8_t"
            | "int16_t"
            | "int32_t"
            | "int64_t"
            | "int_fast8_t"
            | "int_fast16_t"
            | "int_fast32_t"
            | "int_fast64_t"
            | "int_least8_t"
            | "int_least16_t"
            | "int_least32_t"
            | "int_least64_t"
            | "intptr_t"
            | "intmax_t"
    );
    if name.parse::<ScalarType>().is_ok() || stddef || stdint {
        return Err(format!("type name '{name}' conflicts with a built-in type"));
    }
    Ok(())
}

pub(super) type Types = IndexMap<String, Arc<Record>>;

#[derive(Debug)]
pub(crate) struct Record {
    pub name: String,
    pub members: IndexMap<String, Member>,
    pub size: usize,
    pub alignment: usize,
    pub capacity: usize,
    pub tail_padding: usize,
    depth: usize,
}

#[derive(Debug)]
pub(crate) struct Member {
    pub offset: usize,
    pub kind: Kind,
}

#[derive(Debug)]
pub(crate) enum Kind {
    Scalar(LayoutLeaf<Option<InputValue>>),
    Record(Shape),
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
                alignment: record.element.alignment,
            },
        }
    }
}

pub(super) fn resolve(mut declarations: toml::Table, abi: Abi) -> Result<Types, String> {
    let mut types = Types::with_capacity(declarations.len());
    let names: Vec<_> = declarations.keys().cloned().collect();
    let mut stack = Vec::new();
    for name in names {
        resolve_type(&name, &mut declarations, &mut types, abi, &mut stack)?;
    }
    Ok(types)
}

// Flat TOML type declarations can still form a deep chain of by-value C types.
// Bound recursion both while resolving forward references and when reusing cached types.
const MAX_RECORD_DEPTH: usize = 64;

fn resolve_type(
    name: &str,
    declarations: &mut toml::Table,
    types: &mut Types,
    abi: Abi,
    stack: &mut Vec<String>,
) -> Result<Arc<Record>, String> {
    if let Some(record) = types.get(name) {
        return Ok(Arc::clone(record));
    }
    validate_type_name(name)?;
    if stack.len() >= MAX_RECORD_DEPTH {
        return Err(format!(
            "'{name}' exceeds the limit of {MAX_RECORD_DEPTH} nested records"
        ));
    }
    if stack.iter().any(|part| part == name) {
        return Err(format!(
            "recursive record declaration: {} -> {name}",
            stack.join(" -> ")
        ));
    }
    // Leave all names in place for forward references. Removing the first
    // entry from an ordered TOML table shifts every remaining declaration.
    let Some(toml::Value::Table(fields)) = declarations.get_mut(name) else {
        return Err(format!("expected a table for record '{name}'"));
    };
    if fields.is_empty() {
        return Err(format!("record '{name}' must have at least one member"));
    }
    let fields = std::mem::take(fields);
    stack.push(name.to_owned());
    let mut members = IndexMap::with_capacity(fields.len());
    let mut layout = resolved::AggregateLayout::new();
    let mut depth = 1;
    for (key, value) in fields {
        validate_c_identifier(&key, IdentifierKind::Field)?;
        let type_name = value
            .as_str()
            .or_else(|| value.get("type").and_then(toml::Value::as_str));
        let name_and_size = type_name.map(split_dimensions).transpose()?;
        let kind = if let Some((target, size)) =
            name_and_size.filter(|(t, _)| declarations.contains_key(*t))
        {
            if value.as_table().is_some_and(|t| t.len() != 1) {
                return Err(format!("'{name}.{key}' can only declare a record type"));
            }
            let record = Shape::new(resolve_type(target, declarations, types, abi, stack)?, size)?;
            depth = depth.max(1 + record.element.depth);
            if depth > MAX_RECORD_DEPTH {
                return Err(format!(
                    "'{name}' exceeds the limit of {MAX_RECORD_DEPTH} nested records"
                ));
            }
            Kind::Record(record)
        } else {
            let entry = Entry::parse(value, &Types::new())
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
            Kind::Scalar(field)
        };
        let capacity = match &kind {
            Kind::Scalar(field) => field.capacity().map_err(|e| e.to_string())?,
            Kind::Record(shape) => shape.capacity,
        };
        let offset = layout
            .place(kind.coordinates(0), capacity)
            .map_err(|e| format!("record '{name}': {e}"))?;
        members.insert(key, Member { offset, kind });
    }
    let coords = layout
        .finish(abi)
        .map_err(|e| format!("record '{name}': {e}"))?;
    let record = Arc::new(Record {
        name: name.to_owned(),
        members,
        size: coords.size,
        alignment: coords.alignment,
        capacity: layout.capacity,
        tail_padding: coords.size - layout.end,
        depth,
    });
    stack.pop();
    types.insert(name.to_owned(), Arc::clone(&record));
    Ok(record)
}

#[derive(Debug)]
pub struct Instance {
    pub(crate) record: Shape,
    pub(crate) binding: Binding,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInstance {
    #[serde(rename = "type")]
    _name: String,
    bind: Option<toml::Value>,
    bind_columns: Option<std::collections::HashMap<String, String>>,
}

impl Instance {
    pub(super) fn new(
        record: &Arc<Record>,
        size: Option<SizeSource>,
        table: Option<toml::Table>,
        path: &mut String,
    ) -> Result<Self, String> {
        let raw: Option<RawInstance> = table
            .map(|t| toml::Value::Table(t).try_into())
            .transpose()
            .map_err(|e: toml::de::Error| e.to_string())?;
        let record = Shape::new(Arc::clone(record), size)?;
        let binding = match raw.map(|r| (r.bind, r.bind_columns)).unwrap_or_default() {
            (Some(_), Some(_)) => return Err("choose either bind or bind_columns".into()),
            (Some(fields), None) => record.bind(fields, path)?,
            (None, Some(columns)) => record.bind_columns(columns)?,
            (None, None) => Binding::Implicit,
        };
        Ok(Self { record, binding })
    }
}

#[derive(Debug)]
pub(crate) enum Binding {
    Implicit,
    Fields(Vec<Binding>),
    Rows(Vec<Binding>),
    Column { name: String, len: usize },
    Input(Input),
    Fixed(ValidatedLiteral<'static>),
}

impl Binding {
    fn member(&self, index: usize) -> &Self {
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
    fn bind(
        &self,
        fields: toml::Table,
        path: &mut String,
        ordered: &mut [Option<toml::Value>],
    ) -> Result<Binding, String> {
        for (key, value) in fields {
            let Some(index) = self.members.get_index_of(&key) else {
                return Err(format!("unknown binding '{key}' for '{}'", self.name));
            };
            ordered[index] = Some(value);
        }
        let mut bindings = Vec::with_capacity(self.members.len());
        for ((key, member), value) in self.members.iter().zip(ordered) {
            let parent = path.len();
            path.push('.');
            path.push_str(key);
            let value = value
                .take()
                .ok_or_else(|| format!("missing binding '{key}' for '{}'", self.name))?;
            let binding = match &member.kind {
                Kind::Record(record) => record.bind(value, path),
                Kind::Scalar(field) => bind_scalar(field, value),
            }?;
            path.truncate(parent);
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

#[derive(Debug)]
pub(crate) struct Shape {
    pub element: Arc<Record>,
    pub len: Option<usize>,
    pub size: usize,
    pub capacity: usize,
}

impl Shape {
    fn new(element: Arc<Record>, size: Option<SizeSource>) -> Result<Self, String> {
        let len = match size {
            None => None,
            Some(SizeSource::OneD(n)) if n > 0 => Some(n),
            _ => return Err("record arrays need one positive dimension".into()),
        };
        let count = len.unwrap_or(1);
        let size = element
            .size
            .checked_mul(count)
            .filter(|n| *n <= super::MAX_RESOLVED_BLOCK_SIZE)
            .ok_or_else(|| format!("'{}' exceeds the block size limit", element.name))?;
        Ok(Self {
            size,
            capacity: element.capacity * count,
            element,
            len,
        })
    }

    fn bind_columns(
        &self,
        mut names: std::collections::HashMap<String, String>,
    ) -> Result<Binding, String> {
        let len = self.len.ok_or("bind_columns requires a record array")?;
        let mut fields = Vec::with_capacity(self.element.members.len());
        for (key, member) in &self.element.members {
            if !matches!(
                &member.kind,
                Kind::Scalar(LayoutLeaf {
                    dimensions: resolved::LeafDimensions::Scalar,
                    ..
                })
            ) {
                return Err(format!(
                    "bind_columns requires scalar members, but '{}.{key}' is an aggregate",
                    self.element.name
                ));
            }
            let name = names
                .remove(key)
                .ok_or_else(|| format!("missing column binding '{key}'"))?;
            fields.push(Binding::Column { name, len });
        }
        if let Some(extra) = names.keys().min() {
            return Err(format!("unknown column binding '{extra}'"));
        }
        Ok(Binding::Fields(fields))
    }

    fn bind(&self, value: toml::Value, path: &mut String) -> Result<Binding, String> {
        // Reuse the slots across rows. Each row fills them in input order and
        // takes them in declaration order, without shifting the TOML table.
        let mut ordered = vec![None; self.element.members.len()];
        match (self.len, value) {
            (None, toml::Value::Table(fields)) => self.element.bind(fields, path, &mut ordered),
            (None, _) => Err(format!("'{}' expects one binding table", self.element.name)),
            (Some(n), toml::Value::Array(rows)) if rows.len() == n => rows
                .into_iter()
                .enumerate()
                .map(|(i, row)| {
                    let toml::Value::Table(fields) = row else {
                        return Err(format!("expected a binding table at row {i}"));
                    };
                    use std::fmt::Write as _;
                    let parent = path.len();
                    let _ = write!(path, "[{i}]");
                    let row = self.element.bind(fields, path, &mut ordered)?;
                    path.truncate(parent);
                    Ok(row)
                })
                .collect::<Result<_, _>>()
                .map(Binding::Rows),
            (Some(n), toml::Value::Array(rows)) => {
                Err(format!("expected {n} binding tables, got {}", rows.len()))
            }
            (Some(n), _) => Err(format!(
                "'{}[{n}]' expects {n} binding tables",
                self.element.name
            )),
        }
    }

    pub(crate) fn visit<'a, E>(
        &'a self,
        binding: &'a Binding,
        base: usize,
        path: &mut Vec<Segment<'a>>,
        f: &mut impl FnMut(&[Segment<'_>], Visit<'a>) -> Result<(), E>,
    ) -> Result<(), E> {
        let Some(len) = self.len else {
            return self.element.visit(binding, 0, base, path, f);
        };
        f(path, Visit::Array(self, base, len))?;
        for index in 0..len {
            path.push(Segment::Index(index));
            let row = match binding {
                Binding::Rows(rows) => &rows[index],
                _ => binding,
            };
            self.element
                .visit(row, index, base + index * self.element.size, path, f)?;
            path.pop();
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Column<'a> {
    pub name: &'a str,
    pub index: usize,
    pub len: usize,
    pub default: Option<&'a InputValue>,
}

pub(crate) enum Visit<'a> {
    Array(&'a Shape, usize, usize),
    Record(&'a Record, usize),
    Leaf(resolved::PlannedLeaf<'a>),
}

impl Record {
    fn visit<'a, E>(
        &'a self,
        binding: &'a Binding,
        index: usize,
        base: usize,
        path: &mut Vec<Segment<'a>>,
        f: &mut impl FnMut(&[Segment<'_>], Visit<'a>) -> Result<(), E>,
    ) -> Result<(), E> {
        f(path, Visit::Record(self, base))?;
        for (i, (name, member)) in self.members.iter().enumerate() {
            path.push(Segment::Field(name));
            let binding = binding.member(i);
            let offset = base + member.offset;
            match &member.kind {
                Kind::Record(record) => record.visit(binding, offset, path, f)?,
                Kind::Scalar(leaf) => {
                    let kind = match binding {
                        Binding::Column { name, len } => resolved::BoundLeafKind::Column(Column {
                            name,
                            len: *len,
                            index,
                            default: leaf.kind.as_ref(),
                        }),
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
                                .unwrap_or_else(|| Cow::Owned(path::display(path))),
                            default: input.default.as_ref().or(leaf.kind.as_ref()),
                        },
                        Binding::Implicit => resolved::BoundLeafKind::DataSource {
                            name: Cow::Owned(path::display(path)),
                            default: leaf.kind.as_ref(),
                        },
                        Binding::Fields(_) | Binding::Rows(_) => unreachable!(),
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
