pub use crate::engine::{HotEngine, PeekReport};
use crate::model::{GuardId, LawBook, Machine, State, StateId, Transitions, Trigger};
use crate::store::{GraphStore, MemStore, NodeKind, NodeRow, StoreErr};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileErr {
    NoStart,
    StartUnavailable(String),
    UndeclaredTarget {
        from: String,
        trigger: Trigger,
        target: String,
    },
    DuplicateTransition {
        state: String,
        trigger: Trigger,
    },
    DisabledCycle {
        state: String,
    },
    RequiresCycle {
        guard: String,
    },
    UnknownGuard {
        from: String,
        guard: String,
    },
    LoopCapExceeded {
        state: String,
        max_loops: u16,
        hard_cap: u16,
    },
    TooManyStates,
    TooManyGuards,
    Store(StoreErr),
}

impl From<StoreErr> for CompileErr {
    fn from(e: StoreErr) -> Self {
        Self::Store(e)
    }
}

struct ActiveStateIndex<'a, A> {
    ids: BTreeMap<String, StateId>,
    rows: Vec<&'a NodeRow<A>>,
    start: Option<String>,
}

impl<A: Clone> MemStore<A> {
    /// Compiles active guards and flattens transitive `requires:<guard>` DAGs in topological order.
    pub fn compile_book(&self) -> Result<LawBook<A>, CompileErr> {
        let mut book = LawBook::new();
        for r in self.nodes() {
            if r.kind == NodeKind::Guard && r.enabled {
                book.insert(r.id.clone(), r.op.clone(), r.args.clone())?;
            }
        }
        let mut dep_pool = Vec::new();
        for idx in 0..book.len() {
            let root_name = book.guards[idx].name.clone();
            let (mut visiting, mut visited, mut order) =
                (BTreeSet::new(), BTreeSet::new(), Vec::new());
            self.collect_requires(&root_name, &book, &mut visiting, &mut visited, &mut order)?;
            let start = dep_pool.len();
            dep_pool.extend(order);
            book.guards[idx].deps = start..dep_pool.len();
        }
        book.dep_pool = dep_pool;
        Ok(book)
    }

    fn collect_requires(
        &self,
        curr: &str,
        book: &LawBook<A>,
        visiting: &mut BTreeSet<String>,
        visited: &mut BTreeSet<GuardId>,
        order: &mut Vec<GuardId>,
    ) -> Result<(), CompileErr> {
        if !visiting.insert(String::from(curr)) {
            return Err(CompileErr::RequiresCycle {
                guard: String::from(curr),
            });
        }
        if let Some(node) = self.get_node(curr) {
            for e in &node.edges {
                if !e.enabled || e.rel != "requires" {
                    continue;
                }
                let Some(tgt) = self
                    .get_node(&e.target)
                    .filter(|r| r.kind == NodeKind::Guard)
                else {
                    return Err(CompileErr::UnknownGuard {
                        from: String::from(curr),
                        guard: e.target.clone(),
                    });
                };
                if !tgt.enabled {
                    continue;
                }
                let gid = book.id_of(&tgt.id).expect("active guard indexed");
                if !visited.contains(&gid) {
                    self.collect_requires(&tgt.id, book, visiting, visited, order)?;
                    if visited.insert(gid) {
                        order.push(gid);
                    }
                }
            }
        }
        visiting.remove(curr);
        Ok(())
    }

    pub fn compile(&self, hard_cap: u16, rev: u64) -> Result<Machine<A>, CompileErr> {
        let book = self.compile_book()?;
        let idx_map = self.index_active_states(hard_cap)?;
        let Some(start_name) = idx_map.start else {
            return Err(CompileErr::NoStart);
        };
        let start = self
            .resolve_target("<start>", Trigger::OnPass, &start_name, &idx_map.ids)
            .map_err(|e| match e {
                CompileErr::UndeclaredTarget { .. } => {
                    CompileErr::StartUnavailable(start_name.clone())
                }
                other => other,
            })?
            .ok_or(CompileErr::StartUnavailable(start_name))?;

        let mut states = Vec::with_capacity(idx_map.rows.len());
        let mut guard_pool = Vec::new();
        for (idx, row) in idx_map.rows.into_iter().enumerate() {
            states.push(self.compile_state_node(idx, row, &book, &idx_map.ids, &mut guard_pool)?);
        }
        Ok(Machine {
            rev,
            start,
            states,
            by_name: idx_map.ids,
            guard_pool,
            book,
        })
    }

    fn index_active_states(&self, hard_cap: u16) -> Result<ActiveStateIndex<'_, A>, CompileErr> {
        let (mut ids, mut rows, mut explicit_start, mut first_state) =
            (BTreeMap::new(), Vec::new(), None, None);
        for r in self.nodes() {
            if r.kind != NodeKind::State {
                continue;
            }
            if first_state.is_none() {
                first_state = Some(r.id.clone());
            }
            if r.is_start {
                explicit_start = Some(r.id.clone());
            }
            if !r.enabled {
                continue;
            }
            if r.max_loops > hard_cap {
                return Err(CompileErr::LoopCapExceeded {
                    state: r.id.clone(),
                    max_loops: r.max_loops,
                    hard_cap,
                });
            }
            let raw = u16::try_from(rows.len()).map_err(|_| CompileErr::TooManyStates)?;
            ids.insert(r.id.clone(), StateId(raw));
            rows.push(r);
        }
        Ok(ActiveStateIndex {
            ids,
            rows,
            start: explicit_start.or(first_state),
        })
    }

    fn compile_state_node(
        &self,
        idx: usize,
        row: &NodeRow<A>,
        book: &LawBook<A>,
        active_ids: &BTreeMap<String, StateId>,
        guard_pool: &mut Vec<GuardId>,
    ) -> Result<State, CompileErr> {
        let g_start = guard_pool.len();
        for g_name in &row.guards {
            let Some(gn) = self.get_node(g_name).filter(|g| g.kind == NodeKind::Guard) else {
                return Err(CompileErr::UnknownGuard {
                    from: row.id.clone(),
                    guard: g_name.clone(),
                });
            };
            if gn.enabled {
                let gid = book.id_of(g_name).expect("indexed");
                for &dep in book.deps_of(gid) {
                    if !guard_pool[g_start..].contains(&dep) {
                        guard_pool.push(dep);
                    }
                }
                if !guard_pool[g_start..].contains(&gid) {
                    guard_pool.push(gid);
                }
            }
        }
        let g_end = guard_pool.len();
        let (mut transitions, mut seen_tr) = (Transitions::default(), BTreeSet::new());
        for e in &row.edges {
            let Some(tr) = Trigger::parse(&e.rel) else {
                continue;
            };
            if !seen_tr.insert(tr) {
                return Err(CompileErr::DuplicateTransition {
                    state: row.id.clone(),
                    trigger: tr,
                });
            }
            if !e.enabled {
                continue;
            }
            let resolved = self.resolve_target(&row.id, tr, &e.target, active_ids)?;
            match tr {
                Trigger::OnPass => transitions.on_pass = resolved,
                Trigger::OnFail => transitions.on_fail = resolved,
                Trigger::OnLoop => transitions.on_loop = resolved,
                Trigger::OnExhausted => transitions.on_exhausted = resolved,
            }
        }
        Ok(State {
            id: StateId(idx as u16),
            name: row.id.clone(),
            action: (!row.op.is_empty()).then(|| row.op.clone()),
            read_only: row.read_only,
            max_loops: row.max_loops,
            guards: g_start..g_end,
            transitions,
        })
    }

    fn resolve_target(
        &self,
        from: &str,
        trigger: Trigger,
        initial: &str,
        active_ids: &BTreeMap<String, StateId>,
    ) -> Result<Option<StateId>, CompileErr> {
        let (mut cursor, mut seen) = (initial, BTreeSet::new());
        loop {
            if let Some(&id) = active_ids.get(cursor) {
                return Ok(Some(id));
            }
            let Some(st) = self.get_node(cursor).filter(|r| r.kind == NodeKind::State) else {
                return Err(CompileErr::UndeclaredTarget {
                    from: String::from(from),
                    trigger,
                    target: String::from(cursor),
                });
            };
            if !seen.insert(cursor) {
                return Err(CompileErr::DisabledCycle {
                    state: String::from(cursor),
                });
            }
            match st.edges.iter().find(|e| e.enabled && e.rel == "on_pass") {
                Some(next) => cursor = &next.target,
                None => return Ok(None),
            }
        }
    }
}
