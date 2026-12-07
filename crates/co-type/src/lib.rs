//! Co lang Type System
//!
//! Provides type interning, comparison, and basic type operations.

use std::collections::HashMap;
use std::fmt;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TypeId(pub u32);

impl TypeId {
    pub const fn new(idx: u32) -> Self {
        TypeId(idx)
    }

    pub const fn index(self) -> u32 {
        self.0
    }

    pub const BOOL: Self = TypeId(0);
    pub const INT8: Self = TypeId(1);
    pub const INT16: Self = TypeId(2);
    pub const INT32: Self = TypeId(3);
    pub const INT64: Self = TypeId(4);
    pub const UINT8: Self = TypeId(5);
    pub const UINT16: Self = TypeId(6);
    pub const UINT32: Self = TypeId(7);
    pub const UINT64: Self = TypeId(8);
    pub const FLOAT32: Self = TypeId(9);
    pub const FLOAT64: Self = TypeId(10);
    pub const CHAR: Self = TypeId(11);
    pub const STRING: Self = TypeId(12);
    pub const UNIT: Self = TypeId(13);
    pub const NEVER: Self = TypeId(14);
    pub const ERROR: Self = TypeId(u32::MAX);
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TypeData {
    Primitive(TypeId),
    Tuple(Vec<TypeId>),
    Array(TypeId, usize),
    Slice(TypeId),
    List(TypeId),
    Map(TypeId, TypeId),
    Set(TypeId),
    Ref(TypeId, bool),
    Option(TypeId),
    Result(TypeId, TypeId),
    Func(Vec<TypeId>, TypeId),
    Named { name: String, params: Vec<TypeId> },
    Generic { name: String, index: u32 },
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Type {
    pub id: TypeId,
    pub data: TypeData,
}

impl Type {
    pub fn new(id: TypeId, data: TypeData) -> Self {
        Type { id, data }
    }

    pub fn unit() -> Self {
        Type {
            id: TypeId::UNIT,
            data: TypeData::Primitive(TypeId::UNIT),
        }
    }

    pub fn bool_() -> Self {
        Type {
            id: TypeId::BOOL,
            data: TypeData::Primitive(TypeId::BOOL),
        }
    }

    pub fn int64() -> Self {
        Type {
            id: TypeId::INT64,
            data: TypeData::Primitive(TypeId::INT64),
        }
    }

    pub fn int32() -> Self {
        Type {
            id: TypeId::INT32,
            data: TypeData::Primitive(TypeId::INT32),
        }
    }

    pub fn float64() -> Self {
        Type {
            id: TypeId::FLOAT64,
            data: TypeData::Primitive(TypeId::FLOAT64),
        }
    }

    pub fn string() -> Self {
        Type {
            id: TypeId::STRING,
            data: TypeData::Primitive(TypeId::STRING),
        }
    }

    pub fn char_() -> Self {
        Type {
            id: TypeId::CHAR,
            data: TypeData::Primitive(TypeId::CHAR),
        }
    }

    pub fn never() -> Self {
        Type {
            id: TypeId::NEVER,
            data: TypeData::Primitive(TypeId::NEVER),
        }
    }

    pub fn is_unit(&self) -> bool {
        self.id == TypeId::UNIT
    }

    pub fn is_primitive(&self) -> bool {
        matches!(self.data, TypeData::Primitive(_))
    }

    pub fn is_copyable(&self) -> bool {
        matches!(
            self.data,
            TypeData::Primitive(id) if id != TypeId::STRING && id != TypeId::NEVER
        )
    }

    pub fn is_reference(&self) -> bool {
        matches!(self.data, TypeData::Ref(_, _))
    }

    pub fn is_error(&self) -> bool {
        matches!(self.data, TypeData::Error)
    }
}

pub struct TypeTable {
    types: Vec<Type>,
    cache: HashMap<TypeData, TypeId>,
}

impl TypeTable {
    pub fn new() -> Self {
        let mut t = Self {
            types: Vec::new(),
            cache: HashMap::new(),
        };
        t.intern_primitive(TypeId::BOOL, "Bool");
        t.intern_primitive(TypeId::INT8, "Int8");
        t.intern_primitive(TypeId::INT16, "Int16");
        t.intern_primitive(TypeId::INT32, "Int32");
        t.intern_primitive(TypeId::INT64, "Int64");
        t.intern_primitive(TypeId::UINT8, "UInt8");
        t.intern_primitive(TypeId::UINT16, "UInt16");
        t.intern_primitive(TypeId::UINT32, "UInt32");
        t.intern_primitive(TypeId::UINT64, "UInt64");
        t.intern_primitive(TypeId::FLOAT32, "Float32");
        t.intern_primitive(TypeId::FLOAT64, "Float64");
        t.intern_primitive(TypeId::CHAR, "Char");
        t.intern_primitive(TypeId::STRING, "String");
        t.intern_primitive(TypeId::UNIT, "Unit");
        t.intern_primitive(TypeId::NEVER, "Never");
        t
    }

    fn intern_primitive(&mut self, id: TypeId, _name: &str) {
        self.types.resize((id.index() + 1) as usize, Type::unit());
        let data = TypeData::Primitive(id);
        self.types[id.index() as usize] = Type {
            id,
            data: data.clone(),
        };
        self.cache.insert(data, id);
    }

    pub fn intern(&mut self, data: TypeData) -> TypeId {
        if let Some(&id) = self.cache.get(&data) {
            return id;
        }
        let id = TypeId(self.types.len() as u32);
        self.types.push(Type {
            id,
            data: data.clone(),
        });
        self.cache.insert(data, id);
        id
    }

    pub fn get(&self, id: TypeId) -> &Type {
        &self.types[id.index() as usize]
    }

    pub fn bool_(&mut self) -> TypeId {
        self.intern(TypeData::Primitive(TypeId::BOOL))
    }

    pub fn int64(&mut self) -> TypeId {
        self.intern(TypeData::Primitive(TypeId::INT64))
    }

    pub fn int32(&mut self) -> TypeId {
        self.intern(TypeData::Primitive(TypeId::INT32))
    }

    pub fn float64(&mut self) -> TypeId {
        self.intern(TypeData::Primitive(TypeId::FLOAT64))
    }

    pub fn string(&mut self) -> TypeId {
        self.intern(TypeData::Primitive(TypeId::STRING))
    }

    pub fn unit(&mut self) -> TypeId {
        self.intern(TypeData::Primitive(TypeId::UNIT))
    }

    pub fn never(&mut self) -> TypeId {
        self.intern(TypeData::Primitive(TypeId::NEVER))
    }

    pub fn tuple(&mut self, elements: Vec<TypeId>) -> TypeId {
        self.intern(TypeData::Tuple(elements))
    }

    pub fn list(&mut self, inner: TypeId) -> TypeId {
        self.intern(TypeData::List(inner))
    }

    pub fn array(&mut self, inner: TypeId, size: usize) -> TypeId {
        self.intern(TypeData::Array(inner, size))
    }

    pub fn slice(&mut self, inner: TypeId) -> TypeId {
        self.intern(TypeData::Slice(inner))
    }

    pub fn map(&mut self, k: TypeId, v: TypeId) -> TypeId {
        self.intern(TypeData::Map(k, v))
    }

    pub fn set(&mut self, inner: TypeId) -> TypeId {
        self.intern(TypeData::Set(inner))
    }

    pub fn option(&mut self, inner: TypeId) -> TypeId {
        self.intern(TypeData::Option(inner))
    }

    pub fn result(&mut self, ok: TypeId, err: TypeId) -> TypeId {
        self.intern(TypeData::Result(ok, err))
    }

    pub fn ref_(&mut self, inner: TypeId, mutable: bool) -> TypeId {
        self.intern(TypeData::Ref(inner, mutable))
    }

    pub fn func(&mut self, params: Vec<TypeId>, ret: TypeId) -> TypeId {
        self.intern(TypeData::Func(params, ret))
    }

    pub fn named(&mut self, name: String, params: Vec<TypeId>) -> TypeId {
        self.intern(TypeData::Named { name, params })
    }

    pub fn generic(&mut self, name: String, index: u32) -> TypeId {
        self.intern(TypeData::Generic { name, index })
    }

    pub fn error(&mut self) -> TypeId {
        self.intern(TypeData::Error)
    }

    pub fn type_count(&self) -> usize {
        self.types.len()
    }

    pub fn is_primitive(&self, id: TypeId) -> bool {
        id.index() <= TypeId::NEVER.index()
    }
}

impl Default for TypeTable {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.data {
            TypeData::Primitive(id) => {
                let name = match *id {
                    TypeId::BOOL => "Bool",
                    TypeId::INT8 => "Int8",
                    TypeId::INT16 => "Int16",
                    TypeId::INT32 => "Int32",
                    TypeId::INT64 => "Int64",
                    TypeId::UINT8 => "UInt8",
                    TypeId::UINT16 => "UInt16",
                    TypeId::UINT32 => "UInt32",
                    TypeId::UINT64 => "UInt64",
                    TypeId::FLOAT32 => "Float32",
                    TypeId::FLOAT64 => "Float64",
                    TypeId::CHAR => "Char",
                    TypeId::STRING => "String",
                    TypeId::UNIT => "Unit",
                    TypeId::NEVER => "Never",
                    _ => "Unknown",
                };
                write!(f, "{}", name)
            }
            TypeData::Tuple(elems) => {
                write!(
                    f,
                    "({})",
                    elems
                        .iter()
                        .map(|id| {
                            let t = Type {
                                id: *id,
                                data: TypeData::Primitive(*id),
                            };
                            format!("{}", t)
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
            TypeData::List(inner) => {
                let t = Type {
                    id: *inner,
                    data: TypeData::Primitive(*inner),
                };
                write!(f, "[{}]", t)
            }
            TypeData::Array(inner, size) => {
                let t = Type {
                    id: *inner,
                    data: TypeData::Primitive(*inner),
                };
                write!(f, "[{}; {}]", t, size)
            }
            TypeData::Slice(inner) => {
                let t = Type {
                    id: *inner,
                    data: TypeData::Primitive(*inner),
                };
                write!(f, "[{}]", t)
            }
            TypeData::Option(inner) => {
                let t = Type {
                    id: *inner,
                    data: TypeData::Primitive(*inner),
                };
                write!(f, "{}?", t)
            }
            TypeData::Result(ok, err) => {
                let ot = Type {
                    id: *ok,
                    data: TypeData::Primitive(*ok),
                };
                let et = Type {
                    id: *err,
                    data: TypeData::Primitive(*err),
                };
                write!(f, "Result({}, {})", ot, et)
            }
            TypeData::Ref(inner, mutable) => {
                let t = Type {
                    id: *inner,
                    data: TypeData::Primitive(*inner),
                };
                write!(f, "&{}{}", if *mutable { "mut " } else { "" }, t)
            }
            TypeData::Func(params, ret) => {
                let ps: Vec<String> = params
                    .iter()
                    .map(|p| {
                        let t = Type {
                            id: *p,
                            data: TypeData::Primitive(*p),
                        };
                        format!("{}", t)
                    })
                    .collect();
                let rt = Type {
                    id: *ret,
                    data: TypeData::Primitive(*ret),
                };
                write!(f, "fn({}) -> {}", ps.join(", "), rt)
            }
            TypeData::Named { name, params } if params.is_empty() => write!(f, "{}", name),
            TypeData::Named { name, params } => {
                let ps: Vec<String> = params
                    .iter()
                    .map(|p| {
                        let t = Type {
                            id: *p,
                            data: TypeData::Primitive(*p),
                        };
                        format!("{}", t)
                    })
                    .collect();
                write!(f, "{}<{}>", name, ps.join(", "))
            }
            TypeData::Generic { name, .. } => write!(f, "${}", name),
            TypeData::Map(k, v) => {
                let kt = Type {
                    id: *k,
                    data: TypeData::Primitive(*k),
                };
                let vt = Type {
                    id: *v,
                    data: TypeData::Primitive(*v),
                };
                write!(f, "Map<{}, {}>", kt, vt)
            }
            TypeData::Set(inner) => {
                let t = Type {
                    id: *inner,
                    data: TypeData::Primitive(*inner),
                };
                write!(f, "Set<{}>", t)
            }
            TypeData::Error => write!(f, "Error"),
        }
    }
}

impl fmt::Display for TypeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "t{}", self.0)
    }
}

impl fmt::Display for TypeData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TypeData::Primitive(id) => {
                let t = Type {
                    id: *id,
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Tuple(_) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::List(_) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Array(_, _) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Slice(_) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Option(_) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Result(_, _) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Ref(_, _) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Func(_, _) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Named { .. } => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Generic { .. } => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Map(_, _) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Set(_) => {
                let t = Type {
                    id: TypeId::new(u32::MAX),
                    data: self.clone(),
                };
                write!(f, "{}", t)
            }
            TypeData::Error => write!(f, "Error"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_type_id_constants() {
        assert_eq!(TypeId::BOOL.index(), 0);
        assert_eq!(TypeId::INT64.index(), 4);
        assert_eq!(TypeId::STRING.index(), 12);
        assert_eq!(TypeId::NEVER.index(), 14);
    }

    #[test]
    fn test_type_id_new() {
        let id = TypeId::new(42);
        assert_eq!(id.index(), 42);
    }

    #[test]
    fn test_type_constructors() {
        let u = Type::unit();
        let b = Type::bool_();
        let i = Type::int64();
        let s = Type::string();
        let n = Type::never();
        assert!(u.is_unit());
        assert!(b.is_primitive());
        assert!(i.is_primitive());
        assert!(!s.is_copyable());
        assert!(n.is_primitive());
        assert!(!s.is_unit());
    }

    #[test]
    fn test_type_is_reference() {
        assert!(!Type::unit().is_reference());
        assert!(!Type::string().is_reference());
    }

    #[test]
    fn test_type_is_error() {
        assert!(!Type::unit().is_error());
    }

    #[test]
    fn test_type_table_new() {
        let table = TypeTable::new();
        assert_eq!(table.type_count(), 15);
    }

    #[test]
    fn test_type_table_primitives() {
        let mut table = TypeTable::new();
        let b = table.bool_();
        let i = table.int64();
        let s = table.string();
        let u = table.unit();
        assert_eq!(b, TypeId::BOOL);
        assert_eq!(i, TypeId::INT64);
        assert_eq!(s, TypeId::STRING);
        assert_eq!(u, TypeId::UNIT);
    }

    #[test]
    fn test_type_table_interning() {
        let mut table = TypeTable::new();
        let list1 = table.list(TypeId::INT64);
        let list2 = table.list(TypeId::INT64);
        assert_eq!(list1, list2);
    }

    #[test]
    fn test_type_table_tuple() {
        let mut table = TypeTable::new();
        let tuple = table.tuple(vec![TypeId::INT64, TypeId::STRING]);
        assert_ne!(tuple, TypeId::INT64);
    }

    #[test]
    fn test_type_table_complex_types() {
        let mut table = TypeTable::new();
        let option = table.option(TypeId::INT64);
        let result = table.result(TypeId::INT64, TypeId::STRING);
        let func = table.func(vec![TypeId::INT64], TypeId::STRING);

        assert_ne!(option, result);
        assert_ne!(option, func);
        assert_ne!(result, func);
    }

    #[test]
    fn test_type_table_ref() {
        let mut table = TypeTable::new();
        let immut_ref = table.ref_(TypeId::INT64, false);
        let mut_ref = table.ref_(TypeId::INT64, true);

        assert_ne!(immut_ref, mut_ref);
    }

    #[test]
    fn test_type_table_named() {
        let mut table = TypeTable::new();
        let named1 = table.named("MyType".to_string(), vec![]);
        let named2 = table.named("MyType".to_string(), vec![]);

        assert_eq!(named1, named2);
    }

    #[test]
    fn test_type_table_generic() {
        let mut table = TypeTable::new();
        let generic = table.generic("T".to_string(), 0);
        assert_ne!(generic, TypeId::INT64);
    }

    #[test]
    fn test_type_table_map_and_set() {
        let mut table = TypeTable::new();
        let map = table.map(TypeId::STRING, TypeId::INT64);
        let set = table.set(TypeId::STRING);

        assert_ne!(map, set);
    }

    #[test]
    fn test_type_table_get() {
        let mut table = TypeTable::new();
        let id = table.int64();
        let t = table.get(id);

        assert_eq!(t.id, id);
        assert!(t.is_primitive());
    }

    #[test]
    fn test_type_table_error() {
        let mut table = TypeTable::new();
        let err = table.error();
        let t = table.get(err);

        assert!(t.is_error());
    }

    #[test]
    fn test_type_display_primitive() {
        assert_eq!(format!("{}", Type::int64()), "Int64");
        assert_eq!(format!("{}", Type::string()), "String");
        assert_eq!(format!("{}", Type::bool_()), "Bool");
        assert_eq!(format!("{}", Type::unit()), "Unit");
    }

    #[test]
    fn test_type_display_complex() {
        let mut table = TypeTable::new();
        let list_id = table.list(TypeId::INT64);
        let list = table.get(list_id);
        assert_eq!(format!("{}", list), "[Int64]");

        let opt_id = table.option(TypeId::STRING);
        let opt = table.get(opt_id);
        assert_eq!(format!("{}", opt), "String?");
    }

    #[test]
    fn test_type_display_ref() {
        let mut table = TypeTable::new();
        let immut_id = table.ref_(TypeId::INT64, false);
        let mut_t_id = table.ref_(TypeId::INT64, true);
        let immut = table.get(immut_id);
        let mut_t = table.get(mut_t_id);

        assert_eq!(format!("{}", immut), "&Int64");
        assert_eq!(format!("{}", mut_t), "&mut Int64");
    }

    #[test]
    fn test_type_display_named() {
        let mut table = TypeTable::new();
        let named_id = table.named("MyStruct".to_string(), vec![]);
        let generic_id = table.named("Box".to_string(), vec![TypeId::INT64]);
        let named = table.get(named_id);
        let generic = table.get(generic_id);
        assert_eq!(format!("{}", named), "MyStruct");
        assert_eq!(format!("{}", generic), "Box<Int64>");
    }

    #[test]
    fn test_type_display_func() {
        let mut table = TypeTable::new();
        let func_id = table.func(vec![TypeId::INT64, TypeId::STRING], TypeId::BOOL);
        let func = table.get(func_id);
        assert_eq!(format!("{}", func), "fn(Int64, String) -> Bool");
    }

    #[test]
    fn test_type_display_tuple() {
        let mut table = TypeTable::new();
        let tuple_id = table.tuple(vec![TypeId::INT64, TypeId::STRING]);
        let tuple = table.get(tuple_id);
        assert_eq!(format!("{}", tuple), "(Int64, String)");
    }

    #[test]
    fn test_type_display_result() {
        let mut table = TypeTable::new();
        let result_id = table.result(TypeId::INT64, TypeId::STRING);
        let result = table.get(result_id);
        assert_eq!(format!("{}", result), "Result(Int64, String)");
    }

    #[test]
    fn test_type_display_map() {
        let mut table = TypeTable::new();
        let map_id = table.map(TypeId::STRING, TypeId::INT64);
        let m = table.get(map_id);
        assert_eq!(format!("{}", m), "Map<String, Int64>");
    }

    #[test]
    fn test_type_display_set() {
        let mut table = TypeTable::new();
        let set_id = table.set(TypeId::INT64);
        let s = table.get(set_id);
        assert_eq!(format!("{}", s), "Set<Int64>");
    }

    #[test]
    fn test_type_display_array() {
        let mut table = TypeTable::new();
        let arr_id = table.array(TypeId::INT64, 42);
        let arr = table.get(arr_id);
        assert_eq!(format!("{}", arr), "[Int64; 42]");
    }

    #[test]
    fn test_type_display_slice() {
        let mut table = TypeTable::new();
        let slice_id = table.slice(TypeId::STRING);
        let sl = table.get(slice_id);
        assert_eq!(format!("{}", sl), "[String]");
    }

    #[test]
    fn test_type_display_error() {
        let mut table = TypeTable::new();
        let err_id = table.error();
        let e = table.get(err_id);
        assert_eq!(format!("{}", e), "Error");
    }

    #[test]
    fn test_type_id_display() {
        assert_eq!(format!("{}", TypeId::INT64), "t4");
        assert_eq!(format!("{}", TypeId::BOOL), "t0");
    }

    #[test]
    fn test_type_data_display() {
        assert_eq!(format!("{}", TypeData::Primitive(TypeId::INT64)), "Int64");
        assert_eq!(format!("{}", TypeData::Error), "Error");
    }

    #[test]
    fn test_type_equality() {
        assert_eq!(Type::int64(), Type::int64());
        assert_eq!(Type::string(), Type::string());
        assert_ne!(Type::int64(), Type::string());
    }

    #[test]
    fn test_type_id_equality() {
        assert_eq!(TypeId::INT64, TypeId::INT64);
        assert_ne!(TypeId::INT64, TypeId::STRING);
    }

    #[test]
    fn test_is_copyable() {
        assert!(Type::bool_().is_copyable());
        assert!(Type::int64().is_copyable());
        assert!(Type::char_().is_copyable());
        assert!(!Type::string().is_copyable());
        assert!(!Type::never().is_copyable());
    }

    #[test]
    fn test_type_table_is_primitive() {
        let table = TypeTable::new();
        assert!(table.is_primitive(TypeId::BOOL));
        assert!(table.is_primitive(TypeId::INT64));
        assert!(!table.is_primitive(TypeId::new(100)));
    }

    #[test]
    fn test_type_table_default() {
        let table = TypeTable::default();
        assert_eq!(table.type_count(), 15);
    }
}
