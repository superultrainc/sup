//! Read-only windows into a shared buffer. A diff has tens of thousands of lines,
//! so each hunk makes one buffer of each kind instead of one allocation per line.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

/// A line's text.
#[derive(Clone, Default)]
pub struct Text {
    buf: Option<Arc<String>>,
    start: u32,
    len: u32,
}

impl Text {
    /// A window whose buffer is still being built; empty until `attach`.
    pub(crate) fn pending(start: usize, len: usize) -> Self {
        Self {
            buf: None,
            start: start as u32,
            len: len as u32,
        }
    }

    pub(crate) fn attach(&mut self, buf: &Arc<String>) {
        if self.len > 0 {
            self.buf = Some(buf.clone());
        }
    }

    pub fn as_str(&self) -> &str {
        match &self.buf {
            Some(buf) => &buf[self.start as usize..][..self.len as usize],
            None => "",
        }
    }
}

impl Deref for Text {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl From<String> for Text {
    fn from(s: String) -> Self {
        let mut text = Self::pending(0, s.len());
        text.attach(&Arc::new(s));
        text
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Self {
        s.to_string().into()
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Text) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for Text {}

impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// A line's run of spans.
#[derive(Clone)]
pub struct Slice<T> {
    buf: Option<Arc<Vec<T>>>,
    start: u32,
    len: u32,
}

impl<T> Slice<T> {
    pub(crate) fn pending(start: usize, len: usize) -> Self {
        Self {
            buf: None,
            start: start as u32,
            len: len as u32,
        }
    }

    pub(crate) fn attach(&mut self, buf: &Arc<Vec<T>>) {
        if self.len > 0 && self.buf.is_none() {
            self.buf = Some(buf.clone());
        }
    }
}

impl<T> Default for Slice<T> {
    fn default() -> Self {
        Self::pending(0, 0)
    }
}

impl<T> Deref for Slice<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        match &self.buf {
            Some(buf) => &buf[self.start as usize..][..self.len as usize],
            None => &[],
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Slice<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<'a, T> IntoIterator for &'a Slice<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
