use super::error::LayoutError;
use std::fmt::Write as _;

#[derive(Clone, Copy)]
pub(crate) enum Segment<'a> {
    Field(&'a str),
    Index(usize),
}

pub(crate) fn display(path: &[Segment<'_>]) -> String {
    let mut result = String::new();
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
    result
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
