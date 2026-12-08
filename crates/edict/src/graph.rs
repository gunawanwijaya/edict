use crate::book::LawBook;
use crate::types::{Edge, EdictErr, EdictResult, NodeExt};
use crate::validate::Validator;
use crate::vec::{IntVec, dot_int};
use alloc::collections::{BTreeSet, VecDeque};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

pub trait HasGraphVec {
    fn edges(&self) -> &[Edge] {
        &[]
    }
    fn vec(&self) -> &IntVec {
        &IntVec::Empty
    }
}

impl HasGraphVec for () {}

impl<M> HasGraphVec for NodeExt<M> {
    fn edges(&self) -> &[Edge] {
        &self.edges
    }
    fn vec(&self) -> &IntVec {
        &self.vec
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EdgeFilter<'a> {
    pub rel: &'a str,
    pub target: Option<&'a str>,
}

impl<A, X: HasGraphVec> LawBook<A, X> {
    /// Cycle-safe BFS over active (`on != 0`) nodes up to `max_depth` hops.
    pub fn walk_ids(&self, root_id: &str, rel_filter: Option<&str>, max_depth: u8) -> Vec<String> {
        if !self.active.contains_key(root_id) {
            return Vec::new();
        }
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        let mut order = Vec::new();

        visited.insert(String::from(root_id));
        queue.push_back((String::from(root_id), 0_u8));

        while let Some((curr, depth)) = queue.pop_front() {
            let Some(entry) = self.active.get(&curr) else {
                continue;
            };
            order.push(curr);
            if depth >= max_depth {
                continue;
            }
            for edge in entry.ext.edges() {
                if rel_filter.is_some_and(|r| !r.is_empty() && edge.rel != r) {
                    continue;
                }
                if self.active.contains_key(&edge.target) && visited.insert(edge.target.clone()) {
                    queue.push_back((edge.target.clone(), depth + 1));
                }
            }
        }
        order
    }

    /// Validates `root_id` and every active reachable neighbor (fail-closed if `root_id` missing).
    pub fn walk_check<U: ?Sized, R, V: Validator<A, U, R>>(
        &self,
        mux: &V,
        root_id: &str,
        rel_filter: Option<&str>,
        max_depth: u8,
        user_arg: &U,
    ) -> Vec<(String, EdictResult<R>)> {
        let ids = self.walk_ids(root_id, rel_filter, max_depth);
        if ids.is_empty() {
            return vec![(
                String::from(root_id),
                Err(EdictErr {
                    code: 404,
                    err: "E_LAW_NOT_FOUND",
                    resp: None,
                }),
            )];
        }
        ids.into_iter()
            .map(|id| {
                let res = self.check(mux, &id, user_arg);
                (id, res)
            })
            .collect()
    }

    /// Deterministic integer dot-product top-k recall over active nodes.
    pub fn top_k(
        &self,
        query: &IntVec,
        filter: Option<EdgeFilter<'_>>,
        k: usize,
    ) -> Result<Vec<(String, i64)>, &'static str> {
        if matches!(query, IntVec::Empty) || k == 0 {
            return Ok(Vec::new());
        }
        let mut hits = Vec::new();
        for (id, entry) in &self.active {
            if matches!(entry.ext.vec(), IntVec::Empty) {
                continue;
            }
            if let Some(f) = filter {
                let matched = entry.ext.edges().iter().any(|e| {
                    (f.rel.is_empty() || e.rel == f.rel) && f.target.is_none_or(|t| e.target == t)
                });
                if !matched {
                    continue;
                }
            }
            let score = dot_int(query, entry.ext.vec())?;
            hits.push((id.clone(), score));
        }
        hits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        hits.truncate(k);
        Ok(hits)
    }
}
