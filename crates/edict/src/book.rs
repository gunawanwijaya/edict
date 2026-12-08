use crate::types::{EdictErr, EdictResult, Law};
use crate::validate::Validator;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub const DEFAULT_MAX_LAWS: usize = 65_536;

#[derive(Debug, Clone)]
pub(crate) struct BookEntry<A, X> {
    pub op: String,
    pub args: A,
    pub ext: X,
}

#[derive(Debug, Clone)]
pub struct LawBook<A, X = ()> {
    pub(crate) active: BTreeMap<String, BookEntry<A, X>>,
    max_laws: usize,
}

impl<A, X> Default for LawBook<A, X> {
    fn default() -> Self {
        Self::with_limit(DEFAULT_MAX_LAWS)
    }
}

impl<A, X> LawBook<A, X> {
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

    pub fn get_node(&self, id: &str) -> Option<(&str, &A, &X)> {
        self.active
            .get(id)
            .map(|e| (e.op.as_str(), &e.args, &e.ext))
    }

    pub fn amend(
        &mut self,
        laws: impl IntoIterator<Item = Law<A, X>>,
    ) -> Result<usize, EdictErr<()>> {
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
                self.active.insert(
                    law.id,
                    BookEntry {
                        op: law.op,
                        args: law.args,
                        ext: law.ext,
                    },
                );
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
        let entry = self.active.get(law_id).ok_or(EdictErr {
            code: 404,
            err: "E_LAW_NOT_FOUND",
            resp: None,
        })?;
        mux.validate(&entry.op, &entry.args, user_arg)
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
