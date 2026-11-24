//! SERVER-01 (`--groups`, observation only): per cgroup v2 leaf, what its sched_ext tasks did.
//!
//! The BPF side (`grp_stats`, `grp_edges` in aegis.bpf.c) keys rows by the cgroup id, which on
//! cgroup v2 is the inode number of the cgroup's directory under /sys/fs/cgroup. This module
//! reads both maps, names each id by walking that tree (cached, rescanned when an id is
//! unknown, at most once per call), and returns the rows for `stats.json`.
use anyhow::Result;
use libbpf_rs::{MapCore, MapFlags};
use serde::Serialize;
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// One cgroup row, cumulative since the scheduler was loaded.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Group {
    pub id: u64,
    /// Path relative to the cgroup v2 root ("/" for the root), absent if not found (removed).
    pub path: Option<String>,
    pub cpu_ns: u64,
    pub wait_ns: u64,
    pub wakeups: u64,
    pub runs: u64,
    /// bpf_ktime_get_ns() of the last update (CLOCK_MONOTONIC).
    pub last_ns: u64,
}

/// Wakeups from a task of group `from` to a task of group `to`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Edge {
    pub from: u64,
    pub to: u64,
    pub from_path: Option<String>,
    pub to_path: Option<String>,
    pub wakeups: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Status {
    /// Rows by CPU time, largest first, at most `MAX_ROWS`.
    pub groups: Vec<Group>,
    /// Edges by count, largest first, at most `MAX_ROWS`.
    pub edges: Vec<Edge>,
    /// Rows in the maps (LRU, 4096 each), before the cut.
    pub group_rows: usize,
    pub edge_rows: usize,
}

pub const MAX_ROWS: usize = 64;

/// `struct grp_stat`: five u64 in declaration order.
pub fn parse_stat(id: u64, v: &[u8]) -> Option<Group> {
    if v.len() < 40 {
        return None;
    }
    let f = |i: usize| u64::from_ne_bytes(v[i * 8..i * 8 + 8].try_into().unwrap());
    Some(Group {
        id,
        path: None,
        cpu_ns: f(0),
        wait_ns: f(1),
        wakeups: f(2),
        runs: f(3),
        last_ns: f(4),
    })
}

/// cgroup id -> path, from the inode numbers of the cgroup v2 tree.
pub struct Paths {
    root: PathBuf,
    map: HashMap<u64, String>,
}

impl Paths {
    pub fn new(root: &Path) -> Self {
        Paths {
            root: root.to_path_buf(),
            map: HashMap::new(),
        }
    }

    fn scan(&mut self) {
        self.map.clear();
        let mut stack = vec![self.root.clone()];
        while let Some(d) = stack.pop() {
            if let Ok(md) = std::fs::metadata(&d) {
                let rel = d
                    .strip_prefix(&self.root)
                    .map(|r| format!("/{}", r.display()))
                    .unwrap_or_else(|_| "/".into());
                self.map.insert(md.ino(), rel);
            }
            if let Ok(rd) = std::fs::read_dir(&d) {
                for e in rd.flatten() {
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        stack.push(e.path());
                    }
                }
            }
        }
    }

    /// Names every id in `ids`; rescans the tree once if one is unknown.
    pub fn resolve(&mut self, ids: &[u64]) -> HashMap<u64, String> {
        if ids.iter().any(|i| !self.map.contains_key(i)) {
            self.scan();
        }
        ids.iter()
            .filter_map(|i| self.map.get(i).map(|p| (*i, p.clone())))
            .collect()
    }
}

/// Sorts, cuts and names the rows.
pub fn build(mut groups: Vec<Group>, mut edges: Vec<Edge>, paths: &mut Paths) -> Status {
    let (group_rows, edge_rows) = (groups.len(), edges.len());
    groups.sort_by(|a, b| b.cpu_ns.cmp(&a.cpu_ns).then(a.id.cmp(&b.id)));
    groups.truncate(MAX_ROWS);
    edges.sort_by(|a, b| {
        b.wakeups
            .cmp(&a.wakeups)
            .then((a.from, a.to).cmp(&(b.from, b.to)))
    });
    edges.truncate(MAX_ROWS);
    let mut ids: Vec<u64> = groups.iter().map(|g| g.id).collect();
    ids.extend(edges.iter().flat_map(|e| [e.from, e.to]));
    ids.sort_unstable();
    ids.dedup();
    let names = paths.resolve(&ids);
    for g in &mut groups {
        g.path = names.get(&g.id).cloned();
    }
    for e in &mut edges {
        e.from_path = names.get(&e.from).cloned();
        e.to_path = names.get(&e.to).cloned();
    }
    Status {
        groups,
        edges,
        group_rows,
        edge_rows,
    }
}

/// Reads both maps. Rows can disappear between keys() and lookup() (LRU eviction): skipped.
pub fn read<M: MapCore>(stats: &M, edges: &M, paths: &mut Paths) -> Result<Status> {
    let mut g = Vec::new();
    for k in stats.keys() {
        if k.len() != 8 {
            continue;
        }
        let id = u64::from_ne_bytes(k[..8].try_into().unwrap());
        if let Some(v) = stats.lookup(&k, MapFlags::ANY)?
            && let Some(row) = parse_stat(id, &v)
        {
            g.push(row);
        }
    }
    let mut e = Vec::new();
    for k in edges.keys() {
        if k.len() != 16 {
            continue;
        }
        if let Some(v) = edges.lookup(&k, MapFlags::ANY)?
            && v.len() >= 8
        {
            e.push(Edge {
                from: u64::from_ne_bytes(k[..8].try_into().unwrap()),
                to: u64::from_ne_bytes(k[8..16].try_into().unwrap()),
                from_path: None,
                to_path: None,
                wakeups: u64::from_ne_bytes(v[..8].try_into().unwrap()),
            });
        }
    }
    Ok(build(g, e, paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(v: &[u64]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_ne_bytes()).collect()
    }

    #[test]
    fn parses_a_row() {
        let g = parse_stat(7, &bytes(&[1, 2, 3, 4, 5])).unwrap();
        assert_eq!(
            (g.cpu_ns, g.wait_ns, g.wakeups, g.runs, g.last_ns),
            (1, 2, 3, 4, 5)
        );
        assert!(parse_stat(7, &[0u8; 39]).is_none());
    }

    #[test]
    fn names_ids_from_inodes_and_sorts() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        let ino = |p: &Path| std::fs::metadata(p).unwrap().ino();
        let (ia, ib) = (ino(&d.path().join("a")), ino(&d.path().join("a/b")));
        let mut paths = Paths::new(d.path());
        let mk = |id, cpu| Group {
            id,
            path: None,
            cpu_ns: cpu,
            wait_ns: 0,
            wakeups: 0,
            runs: 1,
            last_ns: 0,
        };
        let edges = vec![Edge {
            from: ia,
            to: ib,
            from_path: None,
            to_path: None,
            wakeups: 9,
        }];
        let s = build(vec![mk(ia, 10), mk(ib, 30), mk(1, 20)], edges, &mut paths);
        assert_eq!(s.groups[0].id, ib);
        assert_eq!(s.groups[0].path.as_deref(), Some("/a/b"));
        assert_eq!(s.groups[1].path, None); // id 1: not in the tree
        assert_eq!(s.edges[0].from_path.as_deref(), Some("/a"));
        assert_eq!((s.group_rows, s.edge_rows), (3, 1));
    }
}
