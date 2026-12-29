use super::error::LayoutError;
use std::fmt::Write as _;

#[derive(Clone, Copy)]
pub(crate) enum Segment<'a> {
    Field(&'a str),
    Index(usize),
}

pub(crate) fn display(path: &[Segment<'_>]) -> String {
    let capacity = path
        .iter()
        .map(|part| match part {
            Segment::Field(name) => name.len() + 1,
            Segment::Index(i) => i.checked_ilog10().unwrap_or(0) as usize + 3,
        })
        .sum();
    let mut result = String::with_capacity(capacity);
    write(path, &mut result);
    result
}

pub(crate) fn write(path: &[Segment<'_>], result: &mut String) {
    result.clear();
    for part in path {
        match part {
            Segment::Field(name) => {
                if !result.is_empty() {
                    result.push('.');
                }
                result.push_str(name);
            }
            Segment::Index(i) => {
                let _ = write!(result, "[{i}]");
            }
        }
    }
}

pub(super) fn at_path(path: &[Segment<'_>], error: LayoutError) -> LayoutError {
    path.iter().rev().fold(error, |source, part| match part {
        Segment::Field(name) => LayoutError::InField {
            field: (*name).to_owned(),
            source: Box::new(source),
        },
        Segment::Index(index) => LayoutError::InElement {
            index: index.to_string(),
            source: Box::new(source),
        },
    })
}
