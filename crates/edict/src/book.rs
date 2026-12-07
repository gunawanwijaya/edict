// crates/edict/src/book.rs
use crate::types::{EdictErr, EdictResult, Law};
use crate::validate::Validator;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub const DEFAULT_MAX_LAWS: usize = 65_536;

#[derive(Debug, Clone)]
pub struct LawBook<A> {
    active: BTreeMap<String, (String, A)>,
    max_laws: usize,
}

impl<A> Default for LawBook<A> {
    fn default() -> Self {
        Self::with_limit(DEFAULT_MAX_LAWS)
    }
}

impl<A> LawBook<A> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_limit(max_laws: usize) -> Self {
        Self {
            active: BTreeMap::new(),
            max_laws,
        }
    }

    pub fn clear(&mut self) {
        self.active.clear();
    }

    pub fn len(&self) -> usize {
        self.active.len()
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    pub fn amend(&mut self, laws: impl IntoIterator<Item = Law<A>>) -> Result<usize, EdictErr<()>> {
        for law in laws {
            if law.on == 0 {
                self.active.remove(&law.id);
            } else if !self.active.contains_key(&law.id) && self.active.len() >= self.max_laws {
                return Err(EdictErr {
                    code: 507,
                    err: "E_BOOK_FULL",
                    resp: None,
                });
            } else {
                self.active.insert(law.id, (law.op, law.args));
            }
        }
        Ok(self.active.len())
    }

    pub fn check<U: ?Sized, R, V: Validator<A, U, R>>(
        &self,
        mux: &V,
        law_id: &str,
        user_arg: &U,
    ) -> EdictResult<R> {
        let (op, store_args) = self.active.get(law_id).ok_or(EdictErr {
            code: 404,
            err: "E_LAW_NOT_FOUND",
            resp: None,
        })?;
        mux.validate(op, store_args, user_arg)
    }

    pub fn check_batch<'a, U: ?Sized + 'a, R, V: Validator<A, U, R>>(
        &self,
        mux: &V,
        batch: &[(&str, &'a U)],
    ) -> Vec<EdictResult<R>> {
        batch
            .iter()
            .map(|(id, arg)| self.check(mux, id, *arg))
            .collect()
    }
}
