//! KO Lang Borrow Checker
//!
//! Tracks ownership, moves, and borrows to ensure memory safety.
//!
//! MIR-level analysis passes live in submodules:
//! - [`lifetime`] — region/lifetime set inference over MIR borrow sites,
//! - [`moves`] — use-after-move detection and mutable-aliasing detection
//!   over the MIR control-flow graph.

pub mod lifetime;
pub mod moves;

use ko_span::Span;
use ko_symbol::SymbolId;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnershipState {
    Owned,
    Moved,
    BorrowedShared,
    BorrowedMutable,
    Dropped,
}

#[derive(Clone, Debug)]
pub struct Loan {
    pub kind: LoanKind,
    pub lender: SymbolId,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoanKind {
    Shared,
    Mutable,
    Move,
}

#[derive(Default, Debug)]
pub struct BorrowChecker {
    pub states: HashMap<SymbolId, OwnershipState>,
    pub loans: Vec<Loan>,
    pub errors: Vec<BorrowError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BorrowError {
    UseAfterMove {
        name: String,
        span: Span,
    },
    BorrowWhileMutablyBorrowed {
        name: String,
        span: Span,
    },
    MoveOutWhileBorrowed {
        name: String,
        span: Span,
    },
    ImmutableAssignment {
        name: String,
        span: Span,
    },
    /// Two mutable borrows of the same value are live at the same time
    /// (aliasing violation).
    MutableAlias {
        name: String,
        span: Span,
    },
    /// A reference outlives the value it points to (lender reassigned or
    /// dropped while the reference region is live).
    BorrowOutlivesOwner {
        name: String,
        span: Span,
    },
}

impl std::fmt::Display for BorrowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UseAfterMove { name, .. } => write!(f, "use of moved value: {}", name),
            Self::BorrowWhileMutablyBorrowed { name, .. } => {
                write!(
                    f,
                    "cannot borrow `{}` as shared because it is already mutably borrowed",
                    name
                )
            }
            Self::MoveOutWhileBorrowed { name, .. } => {
                write!(f, "cannot move out of `{}` because it is borrowed", name)
            }
            Self::ImmutableAssignment { name, .. } => {
                write!(f, "cannot assign to immutable variable: {}", name)
            }
            Self::MutableAlias { name, .. } => {
                write!(
                    f,
                    "cannot borrow `{}` as mutable more than once at a time",
                    name
                )
            }
            Self::BorrowOutlivesOwner { name, .. } => {
                write!(f, "`{}` does not live long enough (borrowed value reassigned while reference is live)", name)
            }
        }
    }
}

impl std::error::Error for BorrowError {}

impl BorrowChecker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn declare(&mut self, name: SymbolId) {
        self.states.insert(name, OwnershipState::Owned);
    }

    pub fn declare_with(&mut self, name: SymbolId, state: OwnershipState) {
        self.states.insert(name, state);
    }

    pub fn state(&self, name: SymbolId) -> Option<OwnershipState> {
        self.states.get(&name).copied()
    }

    pub fn mark_moved(&mut self, name: SymbolId, span: Span) {
        if let Some(state) = self.states.get(&name).copied() {
            match state {
                OwnershipState::Moved => return,
                OwnershipState::BorrowedShared | OwnershipState::BorrowedMutable => {
                    self.errors.push(BorrowError::MoveOutWhileBorrowed {
                        name: format!("{:?}", name),
                        span,
                    });
                    return;
                }
                OwnershipState::Dropped => {
                    self.errors.push(BorrowError::UseAfterMove {
                        name: format!("{:?}", name),
                        span,
                    });
                    return;
                }
                OwnershipState::Owned => {}
            }
        } else {
            self.errors.push(BorrowError::UseAfterMove {
                name: format!("{:?}", name),
                span,
            });
            return;
        }
        self.states.insert(name, OwnershipState::Moved);
    }

    pub fn mark_dropped(&mut self, name: SymbolId) {
        if let Some(state) = self.states.get_mut(&name) {
            *state = OwnershipState::Dropped;
        }
    }

    pub fn use_var(&mut self, name: SymbolId, span: Span) {
        if let Some(state) = self.states.get(&name) {
            if *state == OwnershipState::Moved || *state == OwnershipState::Dropped {
                self.errors.push(BorrowError::UseAfterMove {
                    name: format!("{:?}", name),
                    span,
                });
            }
        }
    }

    pub fn borrow_shared(&mut self, name: SymbolId, span: Span) {
        if let Some(state) = self.states.get(&name).copied() {
            match state {
                OwnershipState::BorrowedMutable => {
                    self.errors.push(BorrowError::BorrowWhileMutablyBorrowed {
                        name: format!("{:?}", name),
                        span,
                    });
                    return;
                }
                OwnershipState::Moved | OwnershipState::Dropped => {
                    self.errors.push(BorrowError::UseAfterMove {
                        name: format!("{:?}", name),
                        span,
                    });
                    return;
                }
                OwnershipState::Owned | OwnershipState::BorrowedShared => {}
            }
        }
        self.states.insert(name, OwnershipState::BorrowedShared);
    }

    pub fn borrow_mut(&mut self, name: SymbolId, span: Span) {
        if let Some(state) = self.states.get(&name).copied() {
            if state != OwnershipState::Owned {
                self.errors.push(BorrowError::BorrowWhileMutablyBorrowed {
                    name: format!("{:?}", name),
                    span,
                });
                return;
            }
        } else {
            self.errors.push(BorrowError::UseAfterMove {
                name: format!("{:?}", name),
                span,
            });
            return;
        }
        self.states.insert(name, OwnershipState::BorrowedMutable);
    }

    pub fn assign(&mut self, name: SymbolId, span: Span) {
        if let Some(state) = self.states.get(&name).copied() {
            match state {
                OwnershipState::BorrowedMutable => {
                    self.errors.push(BorrowError::ImmutableAssignment {
                        name: format!("{:?}", name),
                        span,
                    });
                }
                OwnershipState::Moved | OwnershipState::Dropped => {
                    self.errors.push(BorrowError::UseAfterMove {
                        name: format!("{:?}", name),
                        span,
                    });
                }
                _ => {}
            }
        }
    }

    pub fn end_loan(&mut self, name: SymbolId) {
        if let Some(state) = self.states.get(&name).copied() {
            if state == OwnershipState::BorrowedShared || state == OwnershipState::BorrowedMutable {
                self.states.insert(name, OwnershipState::Owned);
            }
        }
    }

    pub fn record_loan(&mut self, lender: SymbolId, kind: LoanKind, span: Span) {
        self.loans.push(Loan { kind, lender, span });
    }

    pub fn loans_for(&self, lender: SymbolId) -> Vec<&Loan> {
        self.loans.iter().filter(|l| l.lender == lender).collect()
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn error_count(&self) -> usize {
        self.errors.len()
    }

    pub fn clear_errors(&mut self) {
        self.errors.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span() -> Span {
        Span::default()
    }

    fn sid(n: u32) -> SymbolId {
        SymbolId(n)
    }

    #[test]
    fn new_checker_is_empty() {
        let c = BorrowChecker::new();
        assert!(c.states.is_empty());
        assert!(c.loans.is_empty());
        assert!(!c.has_errors());
        assert_eq!(c.error_count(), 0);
    }

    #[test]
    fn declare_sets_owned() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        assert_eq!(c.state(sid(1)), Some(OwnershipState::Owned));
    }

    #[test]
    fn mark_moved_then_use_is_error() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.mark_moved(sid(1), span());
        c.use_var(sid(1), span());
        assert!(c.has_errors());
        assert!(matches!(c.errors[0], BorrowError::UseAfterMove { .. }));
    }

    #[test]
    fn mark_moved_twice_is_noop() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.mark_moved(sid(1), span());
        c.mark_moved(sid(1), span());
        assert_eq!(c.error_count(), 0);
        assert_eq!(c.state(sid(1)), Some(OwnershipState::Moved));
    }

    #[test]
    fn move_while_borrowed_is_error() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.borrow_shared(sid(1), span());
        c.mark_moved(sid(1), span());
        assert!(c.has_errors());
        assert!(matches!(
            c.errors[0],
            BorrowError::MoveOutWhileBorrowed { .. }
        ));
    }

    #[test]
    fn shared_borrow_while_mutably_borrowed_is_error() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.borrow_mut(sid(1), span());
        c.borrow_shared(sid(1), span());
        assert!(c.has_errors());
        assert!(matches!(
            c.errors[0],
            BorrowError::BorrowWhileMutablyBorrowed { .. }
        ));
    }

    #[test]
    fn mut_borrow_while_shared_borrowed_is_error() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.borrow_shared(sid(1), span());
        c.borrow_mut(sid(1), span());
        assert!(c.has_errors());
    }

    #[test]
    fn two_shared_borrows_ok() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.borrow_shared(sid(1), span());
        c.borrow_shared(sid(1), span());
        assert!(!c.has_errors());
        assert_eq!(c.state(sid(1)), Some(OwnershipState::BorrowedShared));
    }

    #[test]
    fn mut_borrow_after_shared_release_ok() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.borrow_shared(sid(1), span());
        c.end_loan(sid(1));
        c.borrow_mut(sid(1), span());
        assert!(!c.has_errors());
        assert_eq!(c.state(sid(1)), Some(OwnershipState::BorrowedMutable));
    }

    #[test]
    fn end_loan_restores_owned() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.borrow_mut(sid(1), span());
        c.end_loan(sid(1));
        assert_eq!(c.state(sid(1)), Some(OwnershipState::Owned));
    }

    #[test]
    fn drop_then_use_is_error() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.mark_dropped(sid(1));
        c.use_var(sid(1), span());
        assert!(c.has_errors());
    }

    #[test]
    fn move_undeclared_is_error() {
        let mut c = BorrowChecker::new();
        c.mark_moved(sid(42), span());
        assert!(c.has_errors());
    }

    #[test]
    fn assign_to_moved_is_error() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.mark_moved(sid(1), span());
        c.assign(sid(1), span());
        assert!(c.has_errors());
    }

    #[test]
    fn record_and_query_loans() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.record_loan(sid(1), LoanKind::Shared, span());
        c.record_loan(sid(1), LoanKind::Mutable, span());
        c.record_loan(sid(2), LoanKind::Shared, span());
        let l1 = c.loans_for(sid(1));
        assert_eq!(l1.len(), 2);
        assert_eq!(c.loans_for(sid(2)).len(), 1);
    }

    #[test]
    fn display_messages() {
        let e = BorrowError::UseAfterMove {
            name: "x".into(),
            span: span(),
        };
        assert_eq!(e.to_string(), "use of moved value: x");

        let e = BorrowError::BorrowWhileMutablyBorrowed {
            name: "y".into(),
            span: span(),
        };
        assert!(e.to_string().contains("cannot borrow `y` as shared"));

        let e = BorrowError::MoveOutWhileBorrowed {
            name: "z".into(),
            span: span(),
        };
        assert!(e.to_string().contains("cannot move out of `z`"));

        let e = BorrowError::ImmutableAssignment {
            name: "w".into(),
            span: span(),
        };
        assert!(e
            .to_string()
            .contains("cannot assign to immutable variable: w"));
    }

    #[test]
    fn clear_errors_works() {
        let mut c = BorrowChecker::new();
        c.declare(sid(1));
        c.mark_moved(sid(1), span());
        c.use_var(sid(1), span());
        assert!(c.has_errors());
        c.clear_errors();
        assert!(!c.has_errors());
    }
}
