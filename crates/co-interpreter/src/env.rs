//! Runtime environment / scope management.

use co_symbol::SymbolId;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::value::Value;

#[derive(Default, Debug)]
pub struct Scope {
    pub values: HashMap<SymbolId, Value>,
    pub parent: Option<SharedEnv>,
}

#[derive(Default, Debug, Clone)]
pub struct SharedEnv {
    inner: Rc<RefCell<Scope>>,
}

impl SharedEnv {
    pub fn new() -> Self {
        Self {
            inner: Rc::new(RefCell::new(Scope::default())),
        }
    }

    pub fn with_parent(parent: SharedEnv) -> Self {
        Self {
            inner: Rc::new(RefCell::new(Scope {
                values: HashMap::new(),
                parent: Some(parent),
            })),
        }
    }

    pub fn get(&self, name: &SymbolId) -> Option<Value> {
        let scope = self.inner.borrow();
        if let Some(v) = scope.values.get(name) {
            return Some(v.clone());
        }
        if let Some(parent) = &scope.parent {
            return parent.get(name);
        }
        None
    }

    pub fn set_local(&self, name: SymbolId, value: Value) {
        self.inner.borrow_mut().values.insert(name, value);
    }

    pub fn assign(&self, name: SymbolId, value: Value) -> Result<(), crate::error::RuntimeError> {
        {
            let mut scope = self.inner.borrow_mut();
            if let std::collections::hash_map::Entry::Occupied(mut e) = scope.values.entry(name) {
                e.insert(value);
                return Ok(());
            }
        }
        if let Some(parent) = self.inner.borrow().parent.clone() {
            return parent.assign(name, value);
        }
        Err(crate::error::RuntimeError::UndefinedVariable(format!(
            "undefined: {}",
            name.0
        )))
    }

    pub fn lookup(&self, name: &SymbolId) -> Option<Value> {
        self.get(name)
    }

    pub fn raw(&self) -> std::cell::Ref<'_, Scope> {
        self.inner.borrow()
    }

    pub fn raw_mut(&self) -> std::cell::RefMut<'_, Scope> {
        self.inner.borrow_mut()
    }
}

/// 디버거 중단점 훅 — 문장 시작 바이트 오프셋, 현재 호출 깊이, 그리고
/// 문장 실행 시점의 라이브 `Environment`를 받아 `true`면 평가를
/// `RuntimeError::DebugBreak`로 unwind시킨다.
/// 세 번째 인자는 조건부 중단점(DAP `condition`)이 표현식을 평가할 수
/// 있게 현재 바인딩에 대한 가변 접근을 제공한다 — 평가 중 재진입은
/// 호출자(co-debug)가 가드한다.
/// `Rc<RefCell>`이라 `Environment` Clone 시 훅도 공유된다.
#[derive(Clone)]
pub struct DebugHook(pub Rc<RefCell<HookFn>>);

/// 디버그 훅 콜백 — (문장 시작 오프셋, 호출 깊이, 라이브 환경) → 정지 여부.
pub type HookFn = dyn FnMut(u32, u32, &mut Environment) -> bool;

impl std::fmt::Debug for DebugHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DebugHook(..)")
    }
}

impl Default for DebugHook {
    fn default() -> Self {
        Self(Rc::new(RefCell::new(
            |_: u32, _: u32, _: &mut Environment| false,
        )))
    }
}

#[derive(Default, Debug, Clone)]
pub struct Environment {
    pub global: SharedEnv,
    pub current: SharedEnv,
    pub locals: HashMap<SymbolId, usize>,
    pub scopes: Vec<SharedEnv>,
    /// `insert_builtin`으로 등록된 이름 — 로컬 별칭(`let f = pop`)과
    /// 구분해 가변 빌트인의 제자리 변형을 직접 이름 호출에만 허용한다.
    pub builtin_names: HashSet<SymbolId>,
    /// User-defined `impl` methods keyed by (type name, method name).
    /// Kept separate from the symbol-keyed scopes because method lookup
    /// happens by string pair, not by `SymbolId`.
    pub methods: HashMap<(String, String), Value>,
    /// trait 디폴트 메서드 — trait명 → [(메서드명, 함수값)].
    /// `impl Trait for T`가 메서드를 제공하지 않으면 exec_item이
    /// 이 테이블에서 (타입명, 메서드명)으로 합성 등록한다.
    pub trait_defaults: HashMap<String, Vec<(String, Value)>>,
    /// 디버거 중단점 훅 — 문장 시작 바이트 오프셋과 호출 깊이를 받아
    /// `true`면 `RuntimeError::DebugBreak`로 평가를 unwind한다.
    /// `None`이면 무비용.
    pub debug_hook: Option<DebugHook>,
    /// 예외 중단점 훅 — `throw` 식 평가 시점에 (throw 식 오프셋,
    /// 호출 깊이, 라이브 환경)으로 발화하고 `true`면 Control::Throw
    /// 전파 대신 `DebugBreak`로 unwind한다. catch 여부는 알 수 없으므로
    /// "raised" 의미론 — 포획될 throw도 정지한다(문서화된 근사).
    pub throw_hook: Option<DebugHook>,
    /// `call_value`가 사용자 함수/클로저 본문을 평가하는 동안의 중첩
    /// 깊이 — 디버거 훅의 두 번째 인자로 전달된다. 디버그 세션이
    /// stepOver/stepOut 판정에 사용한다.
    pub call_depth: std::cell::Cell<u32>,
}

impl Environment {
    pub fn new() -> Self {
        let global = SharedEnv::new();
        let current = global.clone();
        Self {
            global,
            current,
            locals: HashMap::new(),
            scopes: Vec::new(),
            builtin_names: HashSet::new(),
            methods: HashMap::new(),
            trait_defaults: HashMap::new(),
            debug_hook: None,
            throw_hook: None,
            call_depth: std::cell::Cell::new(0),
        }
    }

    pub fn insert(&mut self, name: SymbolId, value: Value) {
        self.current.set_local(name, value);
    }

    pub fn insert_builtin(&mut self, name: SymbolId, value: Value) {
        self.builtin_names.insert(name);
        self.global.set_local(name, value);
    }

    /// 이름이 빌트인/별칭 등록 이름인지 — 사용자 로컬 별칭과 구분한다.
    pub fn is_builtin_binding(&self, name: SymbolId) -> bool {
        self.builtin_names.contains(&name)
    }

    pub fn get(&self, name: &SymbolId) -> Option<Value> {
        self.current.get(name)
    }

    pub fn assign(&self, name: SymbolId, value: Value) -> Result<(), crate::error::RuntimeError> {
        self.current.assign(name, value)
    }

    pub fn push_scope(&mut self) {
        let new_scope = SharedEnv::with_parent(self.current.clone());
        self.scopes.push(new_scope.clone());
        self.current = new_scope;
    }

    pub fn pop_scope(&mut self) {
        if self.scopes.pop().is_some() {
            if let Some(prev) = self.scopes.last() {
                self.current = prev.clone();
            } else {
                self.current = self.global.clone();
            }
        }
    }

    pub fn insert_method(&mut self, type_name: String, method: String, value: Value) {
        self.methods.insert((type_name, method), value);
    }

    pub fn get_method(&self, type_name: &str, method: &str) -> Option<Value> {
        self.methods
            .get(&(type_name.to_string(), method.to_string()))
            .cloned()
    }

    pub fn insert_trait_defaults(&mut self, trait_name: String, defs: Vec<(String, Value)>) {
        self.trait_defaults.insert(trait_name, defs);
    }

    pub fn get_trait_defaults(&self, trait_name: &str) -> Option<Vec<(String, Value)>> {
        self.trait_defaults.get(trait_name).cloned()
    }

    pub fn snapshot(&self) -> SharedEnv {
        self.current.clone()
    }
}
