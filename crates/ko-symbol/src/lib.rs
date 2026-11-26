//! Symbol Interning
//!
//! All identifiers are interned to avoid duplicate storage and enable fast comparison.

use std::collections::HashMap;
use std::sync::Arc;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SymbolId(pub u32);

impl SymbolId {
    pub const fn new(idx: u32) -> Self {
        SymbolId(idx)
    }
    pub const fn index(self) -> u32 {
        self.0
    }
    pub const INVALID: Self = SymbolId(u32::MAX);
}

#[derive(Default, Debug, Clone)]
pub struct SymbolTable {
    strings: Vec<Arc<str>>,
    map: HashMap<Arc<str>, SymbolId>,
}

impl SymbolTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&mut self, s: &str) -> SymbolId {
        if let Some(&id) = self.map.get(s) {
            return id;
        }
        let s_arc: Arc<str> = Arc::from(s);
        let id = SymbolId(self.strings.len() as u32);
        self.strings.push(s_arc.clone());
        self.map.insert(s_arc, id);
        id
    }

    pub fn resolve(&self, id: SymbolId) -> &str {
        &self.strings[id.0 as usize]
    }

    pub fn get(&self, name: &str) -> Option<SymbolId> {
        self.map.get(name).copied()
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }
    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_intern() {
        let mut st = SymbolTable::new();
        let a = st.intern("hello");
        let b = st.intern("world");
        let c = st.intern("hello");
        assert_eq!(a, c);
        assert_ne!(a, b);
        assert_eq!(st.resolve(a), "hello");
    }
}
