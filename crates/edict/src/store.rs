use crate::model::DEFAULT_MAX_LOOPS;
use crate::vec::{IntVec, rank_vecs};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKind {
    Guard,
    State,
    History,
}

impl NodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guard => "G",
            Self::State => "S",
            Self::History => "H",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "G" => Some(Self::Guard),
            "S" => Some(Self::State),
            "H" => Some(Self::History),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub rel: String,
    pub target: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRow<A> {
    pub kind: NodeKind,
    pub id: String,
    pub enabled: bool,
    pub op: String,
    pub args: A,
    pub guards: Vec<String>,
    pub edges: Vec<Edge>,
    pub read_only: bool,
    pub max_loops: u16,
    pub is_start: bool,
    pub vec: IntVec,
    pub ts: u64,
    pub decision: String,
}

impl<A> NodeRow<A> {
    pub fn guard(id: impl Into<String>, op: impl Into<String>, args: A) -> Self {
        Self {
            kind: NodeKind::Guard,
            id: id.into(),
            enabled: true,
            op: op.into(),
            args,
            guards: Vec::new(),
            edges: Vec::new(),
            read_only: true,
            max_loops: DEFAULT_MAX_LOOPS,
            is_start: false,
            vec: IntVec::Empty,
            ts: 0,
            decision: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreErr {
    EmptyId,
    EmptyGuardOp(String),
    KindMismatch {
        id: String,
        expected: NodeKind,
        got: NodeKind,
    },
    AmendOpMismatch {
        id: String,
        expected: String,
        got: String,
    },
    NodeNotFound(String),
}

pub trait GraphStore<A> {
    fn get_node(&self, id: &str) -> Option<&NodeRow<A>>;
    fn nodes(&self) -> Vec<&NodeRow<A>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemStore<A> {
    rows: BTreeMap<String, NodeRow<A>>,
    seq: u64,
}

impl<A> Default for MemStore<A> {
    fn default() -> Self {
        Self {
            rows: BTreeMap::new(),
            seq: 0,
        }
    }
}

impl<A: Clone> GraphStore<A> for MemStore<A> {
    fn get_node(&self, id: &str) -> Option<&NodeRow<A>> {
        self.rows.get(id)
    }
    fn nodes(&self) -> Vec<&NodeRow<A>> {
        self.rows.values().collect()
    }
}

impl<A: Clone> MemStore<A> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn clear(&mut self) {
        self.rows.clear();
        self.seq = 0;
    }

    pub fn amend(&mut self, mut row: NodeRow<A>) -> Result<Option<String>, StoreErr> {
        if row.id.trim().is_empty() {
            return Err(StoreErr::EmptyId);
        }
        if row.kind == NodeKind::Guard && row.op.trim().is_empty() {
            return Err(StoreErr::EmptyGuardOp(row.id));
        }
        if row.kind == NodeKind::History {
            row.enabled = false;
            self.rows.insert(row.id.clone(), row);
            return Ok(None);
        }
        let mut snap_id = None;
        if let Some(prev) = self.rows.get(&row.id) {
            if prev.kind != row.kind {
                return Err(StoreErr::KindMismatch {
                    id: row.id,
                    expected: prev.kind,
                    got: row.kind,
                });
            }
            if prev.kind == NodeKind::Guard && prev.op != row.op {
                return Err(StoreErr::AmendOpMismatch {
                    id: row.id,
                    expected: prev.op.clone(),
                    got: row.op,
                });
            }
            let mut snap = prev.clone();
            let sid = self.next_snapshot_id(&row.id);
            snap.kind = NodeKind::History;
            snap.id = sid.clone();
            snap.enabled = false;
            snap.is_start = false;
            snap.edges = vec![Edge {
                rel: String::from("amended_by"),
                target: row.id.clone(),
                enabled: true,
            }];
            self.rows.insert(sid.clone(), snap);
            snap_id = Some(sid);
        }
        if row.is_start {
            for existing in self.rows.values_mut() {
                if existing.kind == NodeKind::State {
                    existing.is_start = false;
                }
            }
        }
        self.rows.insert(row.id.clone(), row);
        Ok(snap_id)
    }

    pub fn amend_batch(
        &mut self,
        rows: impl IntoIterator<Item = NodeRow<A>>,
    ) -> Result<usize, StoreErr> {
        let (mut candidate, mut count) = (self.clone(), 0);
        for r in rows {
            candidate.amend(r)?;
            count += 1;
        }
        *self = candidate;
        Ok(count)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), StoreErr> {
        let row = self
            .rows
            .get_mut(id)
            .filter(|r| r.kind != NodeKind::History)
            .ok_or_else(|| StoreErr::NodeNotFound(String::from(id)))?;
        row.enabled = enabled;
        Ok(())
    }

    pub fn remove(&mut self, id: &str) -> Result<(), StoreErr> {
        self.rows
            .remove(id)
            .map(|_| ())
            .ok_or_else(|| StoreErr::NodeNotFound(String::from(id)))
    }

    pub fn prune_history(&mut self) -> usize {
        let before = self.rows.len();
        self.rows.retain(|_, r| r.kind != NodeKind::History);
        before - self.rows.len()
    }

    pub fn walk_ids(&self, root: &str, rel: Option<&str>, max_depth: u8) -> Vec<String> {
        let mut out = Vec::new();
        let Some(start) = self
            .rows
            .get(root)
            .filter(|r| r.enabled && r.kind != NodeKind::History)
        else {
            return out;
        };
        let (mut seen, mut q) = (BTreeSet::new(), VecDeque::new());
        seen.insert(start.id.clone());
        q.push_back((start.id.as_str(), 0_u8));
        while let Some((curr_id, depth)) = q.pop_front() {
            out.push(String::from(curr_id));
            if depth < max_depth
                && let Some(node) = self.rows.get(curr_id)
            {
                for e in &node.edges {
                    if e.enabled
                        && rel.is_none_or(|r| e.rel == r)
                        && let Some(tgt) = self.rows.get(&e.target)
                        && tgt.enabled
                        && tgt.kind != NodeKind::History
                        && seen.insert(tgt.id.clone())
                    {
                        q.push_back((tgt.id.as_str(), depth + 1));
                    }
                }
            }
        }
        out
    }

    pub fn top_k(
        &self,
        query: &IntVec,
        edge_filter: Option<(&str, Option<&str>)>,
        k: usize,
    ) -> Result<Vec<(String, i64)>, &'static str> {
        let cands = self.rows.values().filter_map(|r| {
            let active = r.enabled && r.kind != NodeKind::History && !r.vec.is_empty();
            let edge_ok = edge_filter.is_none_or(|(rel, tgt)| {
                r.edges.iter().any(|e| {
                    e.enabled
                        && (rel.is_empty() || e.rel == rel)
                        && tgt.is_none_or(|t| e.target == t)
                })
            });
            (active && edge_ok).then_some((r.id.as_str(), &r.vec))
        });
        rank_vecs(query, cands, k)
    }

    fn next_snapshot_id(&mut self, base: &str) -> String {
        loop {
            self.seq = self.seq.saturating_add(1);
            let candidate = format!("{base}@{}", self.seq);
            if !self.rows.contains_key(&candidate) {
                return candidate;
            }
        }
    }
}
