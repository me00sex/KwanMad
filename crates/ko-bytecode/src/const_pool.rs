//! Bytecode constant pool.

/// A constant stored in a module's constant pool.
#[derive(Clone, Debug, PartialEq)]
pub enum Constant {
    Int(i64),
    Float(f64),
    Str(String),
    Char(char),
}

/// Index-addressed pool of literals referenced by instructions.
///
/// Indices are `u16`, so a module may hold at most 65536 constants.
#[derive(Default, Debug, Clone)]
pub struct ConstPool {
    entries: Vec<Constant>,
}

impl ConstPool {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a constant and return its index.
    ///
    /// Panics if the pool exceeds `u16::MAX` entries (checked by the compiler
    /// via [`Self::try_add`]).
    pub fn add(&mut self, constant: Constant) -> u16 {
        self.try_add(constant).expect("constant pool overflow")
    }

    /// Add a constant, returning `None` when the pool is full.
    pub fn try_add(&mut self, constant: Constant) -> Option<u16> {
        if self.entries.len() >= u16::MAX as usize {
            return None;
        }
        self.entries.push(constant);
        Some((self.entries.len() - 1) as u16)
    }

    pub fn add_str(&mut self, s: impl Into<String>) -> u16 {
        self.add(Constant::Str(s.into()))
    }

    pub fn add_int(&mut self, v: i64) -> u16 {
        self.add(Constant::Int(v))
    }

    pub fn get(&self, idx: u16) -> Option<&Constant> {
        self.entries.get(idx as usize)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Constant> {
        self.entries.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_and_get() {
        let mut pool = ConstPool::new();
        let a = pool.add_int(42);
        let b = pool.add_str("hello");
        let c = pool.add(Constant::Float(1.5));
        assert_eq!(pool.get(a), Some(&Constant::Int(42)));
        assert_eq!(pool.get(b), Some(&Constant::Str("hello".into())));
        assert_eq!(pool.get(c), Some(&Constant::Float(1.5)));
        assert_eq!(pool.get(999), None);
        assert_eq!(pool.len(), 3);
    }
}
