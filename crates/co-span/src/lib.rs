//! Source Spans
//!
//! Tracks source locations for error reporting.

use co_source::FileId;
use core::fmt;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub const fn new(start: u32, end: u32) -> Self {
        Span { start, end }
    }
    pub const fn single(pos: u32) -> Self {
        Span {
            start: pos,
            end: pos,
        }
    }
    pub const fn zero() -> Self {
        Span { start: 0, end: 0 }
    }
    pub fn len(self) -> u32 {
        self.end - self.start
    }
    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
    pub fn merge(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
    pub fn with_file(self, file: FileId) -> Spanned<()> {
        Spanned {
            node: (),
            span: self,
            file,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Spanned<T> {
    pub node: T,
    pub span: Span,
    pub file: FileId,
}

impl<T> Spanned<T> {
    pub fn new(node: T, span: Span, file: FileId) -> Self {
        Spanned { node, span, file }
    }
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Spanned<U> {
        Spanned {
            node: f(self.node),
            span: self.span,
            file: self.file,
        }
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.start, self.end)
    }
}
