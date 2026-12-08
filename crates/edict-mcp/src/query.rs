use crate::canon::EdictStore;
use crate::engine::{CanonBook, CanonMeta, CanonRule};
use edict::{Edge, GraphStore, IntVec, NodeRow};
use serde_json::{Value, json};

fn hash_dim(seed: u32, bytes: &[u8]) -> u16 {
    let mut h = seed ^ 0x811c_9dc5;
    for &b in bytes {
        h ^= u32::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(0x0100_0193);
    }
    (h as u16) & 0x0fff
}

pub fn synth_sparse_vec(head: &str, body: &str) -> IntVec {
    let mut pairs = Vec::new();
    for (text, tok_w, tri_w) in [(head, 40_i16, 10_i16), (body, 16_i16, 4_i16)] {
        for tok in text
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '-' && c != '_')
            .filter(|t| t.len() >= 2)
        {
            pairs.push((hash_dim(0x11, tok.as_bytes()), tok_w));
            for sub in tok.split(['/', '-', '_']).filter(|s| s.len() >= 2) {
                pairs.push((hash_dim(0x22, sub.as_bytes()), tok_w / 2));
            }
            let bytes = tok.as_bytes();
            if bytes.len() >= 3 {
                for win in bytes.windows(3) {
                    pairs.push((hash_dim(0x33, win), tri_w));
                }
            }
        }
    }
    IntVec::from_sparse(pairs)
}

pub fn build_refs_edges(
    self_id: &str,
    source_file: &str,
    text: &str,
    known_ids: &[(String, String)],
    file_to_shard: &[(String, String)],
) -> Vec<Edge> {
    let norm_src = source_file.replace('\\', "/");
    let mut edges = vec![Edge {
        rel: String::from("defined_in"),
        target: format!("file:{norm_src}"),
        enabled: true,
    }];
    for (shard_file, shard_node) in file_to_shard {
        if *shard_file == norm_src {
            edges.push(Edge {
                rel: String::from("in_shard"),
                target: shard_node.clone(),
                enabled: true,
            });
        }
    }
    let hay = text.to_ascii_lowercase();
    for (node_id, needle) in known_ids {
        if node_id != self_id && needle.len() >= 3 && hay.contains(needle) {
            edges.push(Edge {
                rel: String::from("refs"),
                target: node_id.clone(),
                enabled: true,
            });
        }
    }
    edges
}

pub fn edict_query_tool_schema() -> Value {
    json!({
        "name": "edict_query",
        "description": "Hybrid sparse-vector recall and multi-hop governance graph traversal over active edict laws, gates, ratchets, and shards.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Keywords or phrase for deterministic integer sparse-vector recall." },
                "root_id": { "type": "string", "description": "Optional starting node ID for k-hop subgraph traversal." },
                "rel": { "type": "string", "description": "Optional edge relation filter ('refs', 'defined_in', 'in_shard', 'tracks_file')." },
                "target": { "type": "string", "description": "Optional edge target filter for vector search." },
                "depth": { "type": "integer", "minimum": 0, "maximum": 4, "description": "Graph hops to expand (default: 1)." },
                "top_k": { "type": "integer", "minimum": 1, "maximum": 25, "description": "Maximum matches to return (default: 5)." }
            },
            "additionalProperties": false
        }
    })
}

fn node_to_json(row: &NodeRow<CanonRule>, meta: &CanonMeta, score: Option<i64>) -> Value {
    let edges: Vec<Value> = row
        .edges
        .iter()
        .filter(|e| e.enabled)
        .map(|e| json!({ "rel": e.rel, "target": e.target }))
        .collect();
    json!({
        "id": row.id,
        "kind": meta.kind,
        "op": row.op,
        "score": score,
        "title": meta.title,
        "spec": meta.spec,
        "source": meta.source_file,
        "edges": edges,
    })
}

fn query_vector_hits(
    canon: &CanonBook,
    query_str: &str,
    rel_opt: Option<&str>,
    target_opt: Option<&str>,
    depth: u8,
    top_k: usize,
) -> Result<Vec<Value>, String> {
    let qvec = synth_sparse_vec(query_str, query_str);
    let filter =
        (rel_opt.is_some() || target_opt.is_some()).then(|| (rel_opt.unwrap_or(""), target_opt));
    let hits = canon
        .store
        .top_k(&qvec, filter, top_k)
        .map_err(ToOwned::to_owned)?;
    let mut results = Vec::new();
    for (id, score) in hits.into_iter().filter(|(_, s)| *s > 0) {
        if let (Some(row), Some(meta)) = (canon.store.get_node(&id), canon.meta.get(&id)) {
            let neighbors: Vec<String> = if depth > 0 {
                canon
                    .store
                    .walk_ids(&id, rel_opt, depth)
                    .into_iter()
                    .filter(|n| n != &id)
                    .collect()
            } else {
                Vec::new()
            };
            let mut item = node_to_json(row, meta, Some(score));
            item["neighbors"] = json!(neighbors);
            results.push(item);
        }
    }
    Ok(results)
}

pub fn execute_edict_query(store: &EdictStore, args: &Value) -> Result<Value, String> {
    let query_str = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let root_id = args
        .get("root_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let rel_opt = args
        .get("rel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target_opt = args
        .get("target")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let depth = args
        .get("depth")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .min(4) as u8;
    let top_k = args
        .get("top_k")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 25) as usize;

    let canon = store.build_canon_book()?;
    if !root_id.is_empty() && query_str.is_empty() {
        let nodes: Vec<Value> = canon
            .store
            .walk_ids(root_id, rel_opt, depth)
            .into_iter()
            .filter_map(|id| {
                Some(node_to_json(
                    canon.store.get_node(&id)?,
                    canon.meta.get(&id)?,
                    None,
                ))
            })
            .collect();
        return Ok(
            json!({ "mode": "subgraph", "root_id": root_id, "depth": depth, "count": nodes.len(), "nodes": nodes }),
        );
    }
    if !query_str.is_empty() {
        let results = query_vector_hits(&canon, query_str, rel_opt, target_opt, depth, top_k)?;
        return Ok(
            json!({ "mode": "vector_graph", "query": query_str, "count": results.len(), "hits": results }),
        );
    }
    let active_total = canon.store.nodes().iter().filter(|n| n.enabled).count();
    let active_gates = canon
        .store
        .nodes()
        .iter()
        .filter(|n| n.enabled && n.id.starts_with("gate:"))
        .count();
    Ok(
        json!({ "mode": "summary", "active_nodes": active_total, "core_gates_loaded": active_gates }),
    )
}
