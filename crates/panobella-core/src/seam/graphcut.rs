use std::collections::VecDeque;

const NONE: usize = usize::MAX;

#[derive(Debug, Clone)]
pub struct GridGraph {
    w: u32,
    h: u32,
    data: Vec<i64>,
    edge_h: Vec<i64>,
    edge_v: Vec<i64>,
}

struct FlowBuilder {
    to: Vec<usize>,
    cap: Vec<i64>,
    next: Vec<usize>,
    head: Vec<usize>,
}

impl FlowBuilder {
    fn new(nodes: usize) -> Self {
        Self {
            to: Vec::new(),
            cap: Vec::new(),
            next: Vec::new(),
            head: vec![NONE; nodes],
        }
    }

    fn push_edge(&mut self, a: usize, b: usize, fwd: i64, rev: i64) {
        let e = self.to.len();
        self.to.push(b);
        self.cap.push(fwd);
        self.next.push(self.head[a]);
        self.head[a] = e;
        self.to.push(a);
        self.cap.push(rev);
        self.next.push(self.head[b]);
        self.head[b] = e + 1;
    }

    #[inline]
    fn from(&self, e: usize) -> usize {
        self.to[e ^ 1]
    }
}

/// Tree membership for the Boykov-Kolmogorov search.
const TREE_FREE: u8 = 0;
const TREE_SOURCE: u8 = 1;
const TREE_SINK: u8 = 2;

impl GridGraph {
    pub fn new(w: u32, h: u32) -> Self {
        let n = w as usize * h as usize;
        Self {
            w,
            h,
            data: vec![0; n],
            edge_h: vec![0; n],
            edge_v: vec![0; n],
        }
    }

    pub fn set_terminal(&mut self, px: u32, py: u32, capacity: i64) {
        let idx = self.index(px, py);
        self.data[idx] = capacity;
    }

    pub fn set_edge_h(&mut self, px: u32, py: u32, cap: i64) {
        debug_assert!(cap >= 0);
        debug_assert!(px + 1 < self.w);
        let idx = self.index(px, py);
        self.edge_h[idx] = cap;
    }

    pub fn set_edge_v(&mut self, px: u32, py: u32, cap: i64) {
        debug_assert!(cap >= 0);
        debug_assert!(py + 1 < self.h);
        let idx = self.index(px, py);
        self.edge_v[idx] = cap;
    }

    fn index(&self, px: u32, py: u32) -> usize {
        debug_assert!(px < self.w);
        debug_assert!(py < self.h);
        (py as usize) * (self.w as usize) + (px as usize)
    }

    pub fn cut_energy(&self, labels: &[bool]) -> i64 {
        let w = self.w as usize;
        let h = self.h as usize;
        debug_assert_eq!(labels.len(), w * h);
        let mut energy: i64 = self
            .data
            .iter()
            .zip(labels.iter())
            .filter(|(_, label)| **label)
            .map(|(d, _)| *d)
            .sum();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if x + 1 < w && labels[i] != labels[i + 1] {
                    energy += self.edge_h[i];
                }
                if y + 1 < h && labels[i] != labels[i + w] {
                    energy += self.edge_v[i];
                }
            }
        }
        energy
    }

    /// Build the s-t flow network. Arc insertion order is fixed and deterministic:
    /// pixels in row-major order; per pixel the terminal arc first, then the
    /// horizontal edge, then the vertical edge. `FlowBuilder` stores adjacency as
    /// head-inserted linked lists, so per-node arc iteration visits arcs in
    /// reverse insertion order — deterministic for a given graph.
    ///
    /// Arcs with zero capacity in both directions are left out, and so are
    /// pixels with no other arc (2026-12-08 seam-speed work: a component's
    /// bounding box is mostly such pixels, ~95% on real seams). Both are
    /// inert: an arc pair's capacities always sum to their initial total, so
    /// a zero pair never carries residual capacity, and every step of the
    /// solver (growth, adoption, freeing, the final BFS) skips arcs without
    /// residual capacity. Dropping them keeps the relative order of every
    /// other arc. The returned cut would not depend on that order anyway: the
    /// set reachable from the source in the residual graph of ANY maximum
    /// flow is the same (the unique minimal minimum cut), so the cut is a
    /// function of the capacities alone. Omitted pixels are never reachable
    /// from the source.
    ///
    /// Returns the network, the node of each pixel (`NONE` = omitted), and
    /// the source/sink nodes.
    fn build_flow(&self) -> (FlowBuilder, Vec<usize>, usize, usize) {
        let w = self.w as usize;
        let h = self.h as usize;
        let n = w * h;
        let mut node_of = vec![NONE; n];
        let mut nodes = 0usize;
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let live = self.data[i] != 0
                    || (x + 1 < w && self.edge_h[i] != 0)
                    || (y + 1 < h && self.edge_v[i] != 0)
                    || (x > 0 && self.edge_h[i - 1] != 0)
                    || (y > 0 && self.edge_v[i - w] != 0);
                if live {
                    node_of[i] = nodes;
                    nodes += 1;
                }
            }
        }
        let s = nodes;
        let t = nodes + 1;
        let mut flow = FlowBuilder::new(nodes + 2);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let ni = node_of[i];
                if ni == NONE {
                    continue;
                }
                if self.data[i] > 0 {
                    flow.push_edge(ni, t, self.data[i], 0);
                } else if self.data[i] < 0 {
                    flow.push_edge(s, ni, -self.data[i], 0);
                }
                if x + 1 < w && self.edge_h[i] != 0 {
                    let c = self.edge_h[i];
                    flow.push_edge(ni, node_of[i + 1], c, c);
                }
                if y + 1 < h && self.edge_v[i] != 0 {
                    let c = self.edge_v[i];
                    flow.push_edge(ni, node_of[i + w], c, c);
                }
            }
        }
        (flow, node_of, s, t)
    }

    /// Canonical source side after max-flow: BFS over positive-residual arcs
    /// from `s`, mapped back to pixels.
    fn source_side(flow: &FlowBuilder, node_of: &[usize], s: usize, t: usize) -> Vec<bool> {
        let mut reachable = vec![false; t + 1];
        reachable[s] = true;
        let mut queue = VecDeque::new();
        queue.push_back(s);
        while let Some(u) = queue.pop_front() {
            let mut e = flow.head[u];
            while e != NONE {
                if flow.cap[e] > 0 {
                    let v = flow.to[e];
                    if !reachable[v] {
                        reachable[v] = true;
                        queue.push_back(v);
                    }
                }
                e = flow.next[e];
            }
        }
        debug_assert!(!reachable[t], "max-flow left an augmenting path");
        node_of
            .iter()
            .map(|&node| node != NONE && reachable[node])
            .collect()
    }

    /// Minimum cut via Boykov-Kolmogorov max-flow.
    ///
    /// Returns one bool per pixel: `true` = source side of the minimum cut
    /// (flip to label `b` at the `refine_label_pair` call site).
    ///
    /// Determinism (pinned choices — BK has freedom in tree growth/adoption
    /// that could otherwise make tie-breaking platform- or run-dependent):
    /// - Arc layout: fixed insertion order (see `build_flow`); per-node scans
    ///   visit arcs in the linked-list order, which is a deterministic function
    ///   of that insertion order.
    /// - Growth: a single FIFO active queue. The first arc that can grow a
    ///   free node into the scanning node's tree wins and is never overwritten
    ///   during growth; the first arc that reaches the opposite tree is
    ///   augmented immediately (first-connection-wins).
    /// - Augmentation: the exact integer bottleneck along the found path; the
    ///   path itself is uniquely determined by the pinned parent pointers.
    /// - Adoption: orphans are processed FIFO; among the same-tree neighbours
    ///   whose parent chain reaches the terminal without passing an orphan
    ///   (BK's origin check), the closest wins, the first in scan order on
    ///   ties.
    /// - The cut does not depend on these choices: the source side of the
    ///   residual graph is the same for every maximum flow (the unique
    ///   minimal minimum cut), so any change that keeps the flow maximal
    ///   keeps the output.
    /// - Output: after max-flow the source side is recomputed canonically with
    ///   a BFS over positive-residual arcs from s, identical to the previous
    ///   Edmonds-Karp post-processing, so the return convention does not depend
    ///   on BK's internal tree bookkeeping.
    pub fn min_cut(&self) -> Vec<bool> {
        let n = self.w as usize * self.h as usize;
        if n == 0 {
            return Vec::new();
        }
        let (mut flow, node_of, s, t) = self.build_flow();
        boykov_kolmogorov_max_flow(&mut flow, t + 1, s, t);
        // Canonical source-side marking: BFS over the final residual graph.
        Self::source_side(&flow, &node_of, s, t)
    }

    /// Historical Edmonds-Karp (BFS augmenting paths) solver, kept as a
    /// test-only reference for the energy-equality gates in the seam tests.
    #[cfg(test)]
    pub(crate) fn min_cut_edmonds_karp(&self) -> Vec<bool> {
        let (mut flow, node_of, s, t) = self.build_flow();
        if node_of.is_empty() {
            return Vec::new();
        }
        let mut parent = vec![NONE; t + 1];
        loop {
            parent.fill(NONE);
            let mut queue = VecDeque::with_capacity(t + 1);
            parent[s] = s;
            queue.push_back(s);
            while let Some(u) = queue.pop_front() {
                let mut e = flow.head[u];
                while e != NONE {
                    if flow.cap[e] > 0 {
                        let v = flow.to[e];
                        if parent[v] == NONE {
                            parent[v] = e;
                            queue.push_back(v);
                        }
                    }
                    e = flow.next[e];
                }
            }
            if parent[t] == NONE {
                break;
            }
            let mut bottleneck = i64::MAX;
            let mut v = t;
            while v != s {
                let e = parent[v];
                bottleneck = bottleneck.min(flow.cap[e]);
                v = flow.from(e);
            }
            v = t;
            while v != s {
                let e = parent[v];
                flow.cap[e] -= bottleneck;
                flow.cap[e ^ 1] += bottleneck;
                v = flow.from(e);
            }
        }
        Self::source_side(&flow, &node_of, s, t)
    }
}

/// Boykov-Kolmogorov max-flow over the FlowBuilder network.
///
/// Deterministic tie-breaking is documented on [`GridGraph::min_cut`]; the
/// short version: fixed arc order + FIFO active/orphan queues + first-eligible
/// wins, so the flow (and therefore the residual graph, and therefore the
/// canonically-derived cut) is a pure function of the input graph.
fn boykov_kolmogorov_max_flow(flow: &mut FlowBuilder, nodes: usize, s: usize, t: usize) {
    let mut tree = vec![TREE_FREE; nodes];
    tree[s] = TREE_SOURCE;
    tree[t] = TREE_SINK;
    // Connecting arc to the tree parent. Orientation convention:
    // - source-tree node v: `parent[v]` is the arc (parent -> v).
    // - sink-tree node v:   `parent[v]` is the arc (v -> parent) (points toward t).
    let mut parent = vec![NONE; nodes];
    // Distance-to-root labels (BK's `dist`; exact for chains verified in the
    // current adoption round, a heuristic otherwise). Parent chains stay
    // acyclic because an orphan only adopts a parent whose chain was walked
    // to the terminal without meeting an orphan (so it cannot run through
    // the orphan itself or its subtree). Without that check two adjacent
    // orphans can adopt each other and the augmenting-path walk below cycles
    // forever — an unbounded-memory hang, not merely a wrong answer.
    const DIST_FREE: u32 = u32::MAX;
    let mut dist = vec![DIST_FREE; nodes];
    dist[s] = 0;
    dist[t] = 0;
    // BK's origin timestamps: `ts[v] == time` marks `dist[v]` as verified
    // (v's parent chain reaches its terminal) in the current adoption round.
    let mut ts = vec![0u32; nodes];
    let mut time = 0u32;
    let mut active: VecDeque<usize> = VecDeque::new();
    active.push_back(s);
    active.push_back(t);
    let mut orphans: VecDeque<usize> = VecDeque::new();
    // Where the interrupted scan of the front node resumes (2026-12-08
    // seam-speed work): the arcs before the connecting arc were already
    // scanned, and any later change that could let them grow re-activates the
    // node through the normal paths (path reactivation, orphan freeing), which
    // scan from the head again. Restarting from the head was O(degree) per
    // augmentation for the terminals, whose arc lists span the whole band.
    // The flow stays maximal, so the canonical cut is unchanged.
    let mut resume: Option<(usize, usize)> = None;
    let mut path: Vec<usize> = Vec::new();
    let mut path_nodes: Vec<usize> = Vec::new();

    loop {
        // Growth: scan the FIFO active queue until a connecting arc between the
        // trees is found or the queue is exhausted. Scanned nodes leave the
        // queue (classic BK); nothing can be missed by that: augmentation opens
        // no new growth or connection (see the note after it), and every node
        // freed in adoption re-activates the neighbours that can grow into
        // it. Popping (instead of re-indexing
        // from 0) keeps the queue free of stale entries that would otherwise
        // be rescanned on every augmentation.
        let mut connection: Option<usize> = None;
        while let Some(p) = active.pop_front() {
            let resume_at = match resume.take() {
                Some((rp, re)) if rp == p => Some(re),
                _ => None,
            };
            let tp = tree[p];
            if tp == TREE_FREE {
                continue;
            }
            let mut e = resume_at.unwrap_or(flow.head[p]);
            while e != NONE {
                // Source nodes scan forward residual capacity; sink nodes scan
                // the reverse direction (residual capacity pointing from the
                // neighbor toward this node, i.e. toward t).
                let residual = if tp == TREE_SOURCE { e } else { e ^ 1 };
                if flow.cap[residual] > 0 {
                    let q = flow.to[e];
                    let tq = tree[q];
                    if tq == TREE_FREE {
                        tree[q] = tp;
                        parent[q] = if tp == TREE_SOURCE { e } else { e ^ 1 };
                        dist[q] = dist[p] + 1;
                        ts[q] = ts[p];
                        active.push_back(q);
                    } else if tq != tp {
                        // q is a live tree node of the opposite tree; both
                        // halves have valid parent chains (adoption completed
                        // before growth resumed), so this is a full path.
                        connection = Some(residual);
                        // The scan stopped at the first connection. Resume it
                        // at this arc after augmentation, including when p is
                        // a terminal (terminals are excluded from path
                        // reactivation).
                        active.push_front(p);
                        resume = Some((p, e));
                        break;
                    }
                }
                e = flow.next[e];
            }
            if connection.is_some() {
                break;
            }
        }
        let Some(conn) = connection else {
            break; // actives exhausted: trees are separated, flow is maximal
        };

        // Augmentation along s -> ... -> p -> q -> ... -> t.
        let (p_side, q_side) = (flow.from(conn), flow.to[conn]);
        path.clear();
        path_nodes.clear();
        // Source half: p back to s. parent arcs point parent -> child.
        // The step bound is the walk-cycle safety net: origin-verified
        // adoption keeps chains acyclic, so a chain can never exceed `nodes`
        // steps. If a future edit breaks that invariant this fails loudly
        // instead of growing memory without bound.
        let mut v = p_side;
        let mut steps = 0usize;
        while v != s {
            let e = parent[v];
            path.push(e);
            path_nodes.push(v);
            v = flow.from(e);
            steps += 1;
            assert!(
                steps <= nodes,
                "bk parent chain exceeds node count (cycle in source tree)"
            );
        }
        path.reverse();
        path_nodes.reverse();
        let src_len = path.len();
        path_nodes.push(p_side);
        path.push(conn);
        path_nodes.push(q_side);
        // Sink half: q down to t. parent arcs point child -> parent.
        let mut v = q_side;
        steps = 0usize;
        while v != t {
            let e = parent[v];
            path.push(e);
            path_nodes.push(v);
            v = flow.to[e];
            steps += 1;
            assert!(
                steps <= nodes,
                "bk parent chain exceeds node count (cycle in sink tree)"
            );
        }

        let mut bottleneck = i64::MAX;
        for &e in &path {
            bottleneck = bottleneck.min(flow.cap[e]);
        }
        for &e in &path {
            flow.cap[e] -= bottleneck;
            flow.cap[e ^ 1] += bottleneck;
        }

        // Orphan the children whose tree arcs were saturated by the push:
        // - source-half arc e (parent -> child), k < src_len: child = flow.to[e].
        // - connection arc (k == src_len): no parent chains pass through it;
        //   nothing to orphan.
        // - sink-half arc e (child -> parent), k > src_len: child = flow.from(e).
        for (k, &e) in path.iter().enumerate() {
            if flow.cap[e] != 0 || k == src_len {
                continue;
            }
            let child = if k < src_len {
                flow.to[e]
            } else {
                flow.from(e)
            };
            if child != s && child != t {
                // Mark it an orphan (the origin walk stops at `NONE`).
                parent[child] = NONE;
                orphans.push_back(child);
            }
        }

        // No reactivation of the path nodes (2026-12-08 seam-speed work, as
        // in classic BK): augmentation only adds residual capacity to the
        // reverse of path arcs, whose endpoints share a tree (the connection
        // arc's reverse points from the sink tree to the source tree, which
        // neither tree grows along), so no new growth or connection opens.
        // Freed orphans re-activate the neighbours that can grow into them.

        // Adoption: restore valid parent chains for every orphan, FIFO.
        time = time.wrapping_add(1);
        if time == 0 {
            // Wrapped: stale marks could alias the new round.
            ts.fill(0);
            time = 1;
        }
        ts[s] = time;
        ts[t] = time;
        while let Some(p) = orphans.pop_front() {
            let tp = tree[p];
            if tp == TREE_FREE {
                // Duplicate queue entry: the node was already freed while
                // processing an earlier orphan (it can be pushed once as a
                // saturated path arc's child and again in a freed-node
                // cascade). Its cascade ran with the first free; nothing is
                // lost by skipping the stale entry.
                continue;
            }
            // Origin-verified adoption (Boykov-Kolmogorov): a candidate
            // parent qualifies only if its chain reaches the terminal without
            // passing an orphan (so no cycle can form, p being an orphan),
            // and the closest such candidate wins (first in scan order on
            // ties). Verified chains are stamped with this round's `time`.
            let node_parent = |v: usize, parent: &[usize]| -> usize {
                if tp == TREE_SOURCE {
                    flow.from(parent[v])
                } else {
                    flow.to[parent[v]]
                }
            };
            let mut new_parent: Option<usize> = None;
            let mut best_dist = u32::MAX;
            let mut e = flow.head[p];
            while e != NONE {
                let residual = if tp == TREE_SOURCE { e ^ 1 } else { e };
                let w = flow.to[e];
                if flow.cap[residual] > 0 && tree[w] == tp {
                    let mut j = w;
                    let mut d = 0u32;
                    let valid = loop {
                        if ts[j] == time {
                            d += dist[j];
                            break true;
                        }
                        if parent[j] == NONE {
                            break false;
                        }
                        d += 1;
                        j = node_parent(j, &parent);
                    };
                    if valid {
                        if d < best_dist {
                            best_dist = d;
                            new_parent = Some(residual);
                        }
                        let mut j = w;
                        while ts[j] != time {
                            ts[j] = time;
                            dist[j] = d;
                            d -= 1;
                            j = node_parent(j, &parent);
                        }
                    }
                }
                e = flow.next[e];
            }
            if let Some(pa) = new_parent {
                // Recompute the orphan's distance from its actual new parent:
                // a stale dist[p] may have satisfied the strict-less check,
                // but the chain invariant only needs parent-dist < child-dist,
                // which this assignment restores exactly.
                parent[p] = pa;
                dist[p] = best_dist + 1;
                ts[p] = time;
            } else {
                // Free the orphan; every tree child of p loses its chain and
                // becomes an orphan in turn.
                tree[p] = TREE_FREE;
                parent[p] = NONE;
                dist[p] = DIST_FREE;
                let mut e = flow.head[p];
                while e != NONE {
                    let w = flow.to[e];
                    if tree[w] == tp {
                        let parent_arc = if tp == TREE_SOURCE { e } else { e ^ 1 };
                        if parent[w] == parent_arc {
                            parent[w] = NONE;
                            orphans.push_back(w);
                        }
                    }
                    // A previously scanned neighbor can now grow into p.
                    // Orphan adoption may have opened this route far from
                    // the path nodes that were just reactivated.
                    let can_grow = match tree[w] {
                        TREE_SOURCE => flow.cap[e ^ 1] > 0,
                        TREE_SINK => flow.cap[e] > 0,
                        _ => false,
                    };
                    if can_grow {
                        active.push_back(w);
                    }
                    e = flow.next[e];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumes_interrupted_growth_including_terminal_arcs() {
        let mut g = GridGraph::new(3, 2);
        for (i, capacity) in [-3, -6, 3, -7, 7, 6].into_iter().enumerate() {
            g.set_terminal((i % 3) as u32, (i / 3) as u32, capacity);
        }
        for (y, edges) in [[1, 4], [3, 5]].into_iter().enumerate() {
            for (x, capacity) in edges.into_iter().enumerate() {
                g.set_edge_h(x as u32, y as u32, capacity);
            }
        }
        for (x, capacity) in [4, 3, 5].into_iter().enumerate() {
            g.set_edge_v(x as u32, 0, capacity);
        }
        let cut = g.min_cut();
        assert_eq!(cut, g.min_cut_edmonds_karp());
        assert_eq!(g.cut_energy(&cut), brute_force_min(&g));
    }

    struct Lcg(u64);

    impl Lcg {
        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0
        }

        fn below(&mut self, bound: i64) -> i64 {
            ((self.next_u64() >> 11) as i64) % bound
        }
    }

    fn brute_force_min(g: &GridGraph) -> i64 {
        let n = (g.w * g.h) as usize;
        let mut labels = vec![false; n];
        let mut best = i64::MAX;
        for mask in 0u64..(1u64 << n) {
            labels.iter_mut().enumerate().for_each(|(i, l)| {
                *l = (mask >> i) & 1 == 1;
            });
            best = best.min(g.cut_energy(&labels));
        }
        best
    }

    fn random_grid(w: u32, h: u32, rng: &mut Lcg, terminal_span: i64, edge_span: i64) -> GridGraph {
        let mut g = GridGraph::new(w, h);
        for y in 0..h {
            for x in 0..w {
                g.set_terminal(x, y, rng.below(2 * terminal_span + 1) - terminal_span);
            }
        }
        for y in 0..h {
            for x in 0..w {
                if x + 1 < w {
                    g.set_edge_h(x, y, rng.below(edge_span + 1));
                }
                if y + 1 < h {
                    g.set_edge_v(x, y, rng.below(edge_span + 1));
                }
            }
        }
        g
    }

    /// The pre-compaction network: every pixel is a node and every arc is
    /// inserted, zero pairs included (the historical `build_flow`).
    fn min_cut_full_network(g: &GridGraph) -> Vec<bool> {
        let w = g.w as usize;
        let h = g.h as usize;
        let n = w * h;
        let (s, t) = (n, n + 1);
        let mut flow = FlowBuilder::new(n + 2);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if g.data[i] >= 0 {
                    flow.push_edge(i, t, g.data[i], 0);
                } else {
                    flow.push_edge(s, i, -g.data[i], 0);
                }
                if x + 1 < w {
                    flow.push_edge(i, i + 1, g.edge_h[i], g.edge_h[i]);
                }
                if y + 1 < h {
                    flow.push_edge(i, i + w, g.edge_v[i], g.edge_v[i]);
                }
            }
        }
        boykov_kolmogorov_max_flow(&mut flow, n + 2, s, t);
        let identity: Vec<usize> = (0..n).collect();
        GridGraph::source_side(&flow, &identity, s, t)
    }

    /// A band-like graph: only pixels in a random sparse mask carry arcs
    /// (some of them zero), as in a seam component's bounding box.
    fn random_sparse_grid(w: u32, h: u32, rng: &mut Lcg, density: i64) -> GridGraph {
        let mut g = GridGraph::new(w, h);
        let live: Vec<bool> = (0..w * h).map(|_| rng.below(100) < density).collect();
        let at = |x: u32, y: u32| live[(y * w + x) as usize];
        for y in 0..h {
            for x in 0..w {
                if !at(x, y) {
                    continue;
                }
                // One in five live terminals is exactly zero.
                let t = if rng.below(5) == 0 {
                    0
                } else {
                    rng.below(121) - 60
                };
                g.set_terminal(x, y, t);
                if x + 1 < w && at(x + 1, y) {
                    g.set_edge_h(x, y, rng.below(40));
                }
                if y + 1 < h && at(x, y + 1) {
                    g.set_edge_v(x, y, rng.below(40));
                }
            }
        }
        g
    }

    #[test]
    fn compact_network_cut_matches_the_full_network() {
        let mut rng = Lcg(0x5eed_cafe_f00d_0001);
        for &(w, h) in &[(5u32, 4u32), (17, 9), (40, 30), (64, 48)] {
            for density in [10i64, 35, 60, 100] {
                for _ in 0..6 {
                    let g = random_sparse_grid(w, h, &mut rng, density);
                    assert_eq!(
                        g.min_cut(),
                        min_cut_full_network(&g),
                        "w={w} h={h} density={density}"
                    );
                }
            }
            // Dense random grids (no omitted pixels) too.
            for _ in 0..4 {
                let g = random_grid(w, h, &mut rng, 50, 49);
                assert_eq!(g.min_cut(), min_cut_full_network(&g), "dense w={w} h={h}");
            }
        }
    }

    #[test]
    fn brute_force_agreement_tiny_grids() {
        let sizes = [(2u32, 2u32), (3, 2), (3, 3), (4, 3)];
        let mut rng = Lcg(0x1234_5678_9abc_def0);
        for &(w, h) in &sizes {
            for trial in 0..8u32 {
                let g = random_grid(w, h, &mut rng, 50, 49);
                let cut = g.min_cut();
                assert_eq!(cut.len(), (w * h) as usize);
                let energy = g.cut_energy(&cut);
                let brute = brute_force_min(&g);
                assert_eq!(energy, brute, "w={w} h={h} trial={trial}");
            }
        }
    }

    #[test]
    fn empty_terminals_all_zero() {
        let g = GridGraph::new(4, 3);
        let cut = g.min_cut();
        assert_eq!(cut, vec![false; 12]);
        assert_eq!(g.cut_energy(&cut), 0);
    }

    #[test]
    fn strong_terminal_split() {
        let mut g = GridGraph::new(4, 3);
        for y in 0..3 {
            for x in 0..4 {
                let terminal = if x < 2 { -100 } else { 100 };
                g.set_terminal(x, y, terminal);
            }
        }
        let cut = g.min_cut();
        for y in 0..3 {
            for x in 0..4 {
                assert_eq!(cut[(y * 4 + x) as usize], x < 2, "x={x} y={y}");
            }
        }
        assert_eq!(g.cut_energy(&cut), -600);
    }

    #[test]
    fn edge_barrier_route() {
        let mut g = GridGraph::new(3, 2);
        g.set_terminal(0, 0, -1000);
        g.set_terminal(2, 1, 1000);
        g.set_edge_h(0, 0, 60);
        g.set_edge_h(1, 0, 60);
        g.set_edge_h(0, 1, 60);
        g.set_edge_h(1, 1, 60);
        g.set_edge_v(0, 0, 3);
        g.set_edge_v(1, 0, 60);
        g.set_edge_v(2, 0, 60);
        let cut = g.min_cut();
        assert_eq!(cut, vec![true, false, false, false, false, false]);
        assert_eq!(g.cut_energy(&cut), -937);
        assert_eq!(g.cut_energy(&cut), brute_force_min(&g));
    }

    #[test]
    fn min_cut_deterministic_repeat() {
        let mut rng = Lcg(0xdead_beef_cafe_1111);
        let g = random_grid(6, 4, &mut rng, 50, 49);
        let first = g.min_cut();
        let second = g.min_cut();
        assert_eq!(first, second);
        assert_eq!(g.cut_energy(&first), g.cut_energy(&second));
    }

    #[test]
    fn bk_matches_edmonds_karp_random_medium_grids() {
        // Energy equality between the BK solver and the historical
        // Edmonds-Karp reference across randomized medium grids, including
        // zero-capacity edges, large capacities, and disconnected structures.
        let sizes = [(8u32, 5u32), (10, 8), (16, 12), (24, 16), (32, 24)];
        let mut rng = Lcg(0x0b5e_eb07_1a7c_0ffe);
        for &(w, h) in &sizes {
            for trial in 0..12u32 {
                let terminal_span = match trial % 4 {
                    0 => 0,    // all terminals zero
                    1 => 5,    // tiny terminals, ties everywhere
                    2 => 5000, // large integers
                    _ => 120,
                };
                let edge_span = match trial % 3 {
                    0 => 0, // no smoothing at all: every pixel independent
                    1 => 3, // mostly zero edges
                    _ => 400,
                };
                let g = random_grid(w, h, &mut rng, terminal_span, edge_span);
                let bk = g.min_cut();
                let ek = g.min_cut_edmonds_karp();
                let bk_energy = g.cut_energy(&bk);
                let ek_energy = g.cut_energy(&ek);
                assert_eq!(
                    bk_energy, ek_energy,
                    "BK/EK energy mismatch w={w} h={h} trial={trial}"
                );
                assert_eq!(g.cut_energy(&bk), g.cut_energy(&g.min_cut()));
            }
        }
    }

    /// A seam-band-shaped network: a wavy band `half` px either side of a
    /// curve through a `w x h` box, source-leaning terminals on one side,
    /// sink-leaning on the other (with noise and zero runs), and strong
    /// smoothing — the long thin shape that drives BK's long paths and
    /// orphan adoption in real min-cut refines.
    fn random_band(w: u32, h: u32, half: i64, rng: &mut Lcg) -> GridGraph {
        let mut g = GridGraph::new(w, h);
        let phase = rng.below(1000) as f64 / 159.0;
        let centre = |x: u32| {
            let t = x as f64 / w.max(2) as f64;
            (h as f64 * 0.5 + (t * 9.0 + phase).sin() * h as f64 * 0.3) as i64
        };
        let inside = |x: u32, y: u32| (y as i64 - centre(x)).abs() <= half;
        for x in 0..w {
            for y in 0..h {
                if !inside(x, y) {
                    continue;
                }
                let side = (y as i64 - centre(x)).signum();
                let lean = side * (rng.below(30) + 1);
                let noise = rng.below(61) - 30;
                let t = if rng.below(7) == 0 {
                    0
                } else {
                    lean * 20 + noise
                };
                g.set_terminal(x, y, t);
                if x + 1 < w && inside(x + 1, y) {
                    g.set_edge_h(x, y, rng.below(400) + 1);
                }
                if y + 1 < h && inside(x, y + 1) {
                    g.set_edge_v(x, y, rng.below(400) + 1);
                }
            }
        }
        g
    }

    /// The minimal minimum cut is unique, so BK must return EXACTLY the
    /// Edmonds-Karp cut (not just the same energy) — on random grids, sparse
    /// grids and band-shaped networks. This pins every BK scheduling change
    /// (scan resumption, no path reactivation, origin-verified adoption) to
    /// an independent max-flow.
    #[test]
    fn bk_cut_equals_edmonds_karp_cut_exactly() {
        let mut rng = Lcg(0xb4ad_5eed_0dd5_2026);
        for &(w, h) in &[(9u32, 7u32), (31, 13), (48, 40)] {
            for _ in 0..6 {
                let g = random_grid(w, h, &mut rng, 200, 150);
                assert_eq!(g.min_cut(), g.min_cut_edmonds_karp(), "grid {w}x{h}");
                let g = random_sparse_grid(w, h, &mut rng, 55);
                assert_eq!(g.min_cut(), g.min_cut_edmonds_karp(), "sparse {w}x{h}");
            }
        }
        for &(w, h, half) in &[(120u32, 40u32, 3i64), (260, 70, 8), (400, 90, 6)] {
            for _ in 0..4 {
                let g = random_band(w, h, half, &mut rng);
                assert_eq!(g.min_cut(), g.min_cut_edmonds_karp(), "band {w}x{h}±{half}");
            }
        }
    }

    #[test]
    fn bk_handles_one_sided_terminals_and_saturation() {
        // Every pixel hard-prefers one side: forces bulk saturation paths
        // through BK's augmentation phase.
        let mut g = GridGraph::new(9, 7);
        for y in 0..7 {
            for x in 0..9 {
                g.set_terminal(x, y, if x < 5 { -10_000 } else { 10_000 });
            }
        }
        let cut = g.min_cut();
        let ek = g.min_cut_edmonds_karp();
        assert_eq!(g.cut_energy(&cut), g.cut_energy(&ek));
        for y in 0..7 {
            for x in 0..9 {
                assert_eq!(cut[(y * 9 + x) as usize], x < 5);
            }
        }
    }
}
