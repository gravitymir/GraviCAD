//! Рёбра модели для документа без вкладки (doc.rs), бит в бит с app.js:
//! видимые рёбра и их цепочки (`extractEdgesCore`), пологие углы
//! (`markShallowCorners`), жёсткие рёбра (`onHardEdge`), разрез цепочек
//! концами, точками и перекрёстками линий (`splitChainsByAnchors`), рёбра у
//! вершины (`cornerEdgeChains`).

use crate::solids::{cross, dot, length, normalize, sub, V3};
use std::collections::{HashMap, HashSet};
use zc_core::key_of;

pub type K = (i64, i64, i64);

pub const FEATURE_COS: f64 = 0.81915204428899180; // Math.cos(35°)
pub const FOLD_MIN_COS: f64 = 0.99756405025982420; // Math.cos(4°)
const MICRO_COS: f64 = 0.50000000000000011; // Math.cos(60°)
const CHAIN_COS: f64 = 0.90630778703664994; // Math.cos(25°)

#[inline]
fn at(pos: &[f32], o: usize) -> V3 {
    [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64]
}
fn adds(a: V3, v: V3, s: f64) -> V3 {
    [a[0] + v[0] * s, a[1] + v[1] * s, a[2] + v[2] * s]
}
fn dist(a: V3, b: V3) -> f64 {
    length(sub(a, b))
}
fn mx(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a > b { a } else { b }
}

#[derive(Clone)]
pub struct Chain {
    pub pts: Vec<V3>,
    pub cum: Vec<f64>,
    pub total: f64,
    pub closed: bool,
    pub guide: bool,
}

pub struct Edges {
    pub chains: Vec<Chain>,
    /// ключ вершины → треугольники (vertTris)
    pub vert_tris: HashMap<K, Vec<usize>>,
}

struct E {
    ka: K,
    kb: K,
    t: usize,
    e: usize,
    tris: Vec<usize>,
    feat: bool,
    corner: bool,
    dt: f64,
    faces: Vec<usize>,
}

fn e_a(pos: &[f32], x: &E) -> V3 {
    at(pos, x.t * 9 + x.e * 3)
}
fn e_b(pos: &[f32], x: &E) -> V3 {
    at(pos, x.t * 9 + ((x.e + 1) % 3) * 3)
}
fn e_len(pos: &[f32], x: &E) -> f64 {
    let (o, q) = (x.t * 9 + x.e * 3, x.t * 9 + ((x.e + 1) % 3) * 3);
    let (dx, dy, dz) = (pos[q] as f64 - pos[o] as f64, pos[q + 1] as f64 - pos[o + 1] as f64, pos[q + 2] as f64 - pos[o + 2] as f64);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn on_hard_edge(hard: &[(V3, V3)], p: V3, q: V3) -> bool {
    for &(ha, hb) in hard {
        let d = sub(hb, ha);
        let l2 = dot(d, d);
        if l2 < 1e-12 {
            continue;
        }
        let mut ok = true;
        for x in [p, q] {
            let t = dot(sub(x, ha), d) / l2;
            if !(-1e-4..=1.0 + 1e-4).contains(&t) {
                ok = false;
                break;
            }
            let f = adds(ha, d, t);
            let w = sub(f, x);
            if dot(w, w) > 0.01 * 0.01 {
                ok = false;
                break;
            }
        }
        if ok {
            return true;
        }
    }
    false
}

/// markShallowCorners: пологий излом без «соседа» того же угла — угол модели
fn mark_shallow_corners(pos: &[f32], el: &mut [E], ck: &[K], edge_of: &dyn Fn(K, K) -> Option<usize>) {
    let nt = pos.len() / 9;
    let mut par: Vec<usize> = (0..nt).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut nn = vec![[0.0f64; 3]; nt];
    let mut cc = vec![[0.0f64; 3]; nt];
    let mut needle = vec![false; nt];
    let mut hh = vec![0.0f64; nt];
    for t in 0..nt {
        let p = [at(pos, t * 9), at(pos, t * 9 + 3), at(pos, t * 9 + 6)];
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let a2 = length(n);
        let l = mx(mx(dist(p[0], p[1]), dist(p[1], p[2])), dist(p[2], p[0]));
        needle[t] = !(a2 > 1e-9) || a2 / l < 0.05;
        hh[t] = if l > 0.0 { a2 / l } else { 0.0 };
        nn[t] = if a2 > 1e-12 {
            let s = 1.0 / a2;
            [n[0] * s, n[1] * s, n[2] * s]
        } else {
            n
        };
        let s = [p[0][0] + p[1][0] + p[2][0], p[0][1] + p[1][1] + p[2][1], p[0][2] + p[1][2] + p[2][2]];
        cc[t] = [s[0] * (1.0 / 3.0), s[1] * (1.0 / 3.0), s[2] * (1.0 / 3.0)];
    }
    let keys = |t: usize| [ck[t * 3], ck[t * 3 + 1], ck[t * 3 + 2]];
    let behind = |el: &[E], t: usize, ent: Option<usize>| -> Option<usize> {
        let (mut best, mut bl) = (None, -1.0f64);
        let k = keys(t);
        for j in 0..3 {
            let Some(e) = edge_of(k[j], k[(j + 1) % 3]) else { continue };
            if Some(e) == ent || el[e].tris.len() != 2 {
                continue;
            }
            let l = e_len(pos, &el[e]);
            if l > bl {
                bl = l;
                best = Some(if el[e].tris[0] == t { el[e].tris[1] } else { el[e].tris[0] });
            }
        }
        best.filter(|&b| !needle[b])
    };
    let mut eff_n: Vec<Option<V3>> = vec![None; nt];
    let mut eff_h = vec![0.0f64; nt];
    for t in 0..nt {
        if !needle[t] {
            eff_n[t] = Some(nn[t]);
            eff_h[t] = hh[t];
            continue;
        }
        let b = behind(el, t, None);
        eff_n[t] = match b {
            Some(b) => Some(nn[b]),
            None => if hh[t] > 0.002 { Some(nn[t]) } else { None },
        };
        eff_h[t] = match b {
            Some(b) => hh[b],
            None => hh[t],
        };
    }
    let fold_cos = |t0: usize, t1: usize| {
        if !needle[t0] && !needle[t1] {
            return FOLD_MIN_COS;
        }
        let noise = 1e-3 / mx(eff_h[t0], 1e-4) + 1e-3 / mx(eff_h[t1], 1e-4);
        zc_core::jsmath::js_cos((12.0 * std::f64::consts::PI / 180.0).min(4.0 * std::f64::consts::PI / 180.0 + noise))
    };
    let mut cand = Vec::new();
    for (ei, ent) in el.iter().enumerate() {
        if ent.tris.len() != 2 {
            continue;
        }
        let (t0, t1) = (ent.tris[0], ent.tris[1]);
        if let (Some(n0), Some(n1)) = (eff_n[t0], eff_n[t1]) {
            if dot(n0, n1) > fold_cos(t0, t1) {
                let (r1, r2) = (root(&mut par, t0), root(&mut par, t1));
                if r1 != r2 {
                    par[r1] = r2;
                }
                continue;
            }
        }
        cand.push(ei);
    }
    struct Rec {
        ent: usize,
        sense: i32,
        ang: f64,
        dir: V3,
        p: usize,
        q: usize,
        a: V3,
    }
    let mut info: Vec<Rec> = Vec::new();
    let mut by_patch: HashMap<usize, Vec<usize>> = HashMap::new();
    for &ei in &cand {
        let l = e_len(pos, &el[ei]);
        if !(l > 0.2) {
            continue;
        }
        let (mut t0, mut t1) = (el[ei].tris[0] as i64, el[ei].tris[1] as i64);
        let longest = |t: usize| {
            let k = keys(t);
            let mut bl = 0.0f64;
            for j in 0..3 {
                if let Some(e) = edge_of(k[j], k[(j + 1) % 3]) {
                    bl = mx(bl, e_len(pos, &el[e]));
                }
            }
            l >= bl - 1e-6
        };
        if (needle[t0 as usize] && !longest(t0 as usize)) || (needle[t1 as usize] && !longest(t1 as usize)) {
            continue;
        }
        if needle[t0 as usize] {
            t0 = behind(el, t0 as usize, Some(ei)).map_or(-1, |x| x as i64);
        }
        if t1 >= 0 && needle[t1 as usize] {
            t1 = behind(el, t1 as usize, Some(ei)).map_or(-1, |x| x as i64);
        }
        if t0 < 0 || t1 < 0 || t0 == t1 {
            continue;
        }
        let (t0, t1) = (t0 as usize, t1 as usize);
        let dt = dot(nn[t0], nn[t1]);
        if dt > FOLD_MIN_COS || dt < FEATURE_COS {
            continue;
        }
        let a = e_a(pos, &el[ei]);
        let b = e_b(pos, &el[ei]);
        let sense = if dot(nn[t0], sub(cc[t1], a)) < 0.0 { 1 } else { -1 };
        let (p, q) = (root(&mut par, t0), root(&mut par, t1));
        let rec = Rec { ent: ei, sense, ang: zc_core::jsmath::js_acos(dt.min(1.0)), dir: normalize(sub(b, a)), p, q, a };
        if rec.p == rec.q {
            continue;
        }
        let ri = info.len();
        for pp in [rec.p, rec.q] {
            by_patch.entry(pp).or_default().push(ri);
        }
        info.push(rec);
    }
    let sibling = |ri: usize, p: usize| -> bool {
        let rec = &info[ri];
        let empty = Vec::new();
        let list = by_patch.get(&p).unwrap_or(&empty);
        let mut i = 0;
        while i < list.len() && i < 64 {
            let oi = list[i];
            i += 1;
            let o = &info[oi];
            if oi == ri || o.sense != rec.sense {
                continue;
            }
            let r = o.ang / rec.ang;
            let lim = if rec.ang < 10.0 * std::f64::consts::PI / 180.0 { 3.0 } else { 2.0 };
            if r < 1.0 / lim || r > lim {
                continue;
            }
            let tmp = sub(o.a, rec.a);
            let k = dot(tmp, rec.dir);
            let off = length(sub(tmp, [rec.dir[0] * k, rec.dir[1] * k, rec.dir[2] * k]));
            if dot(o.dir, rec.dir).abs() > 0.9999 && off < 0.05 {
                continue;
            }
            return true;
        }
        false
    };
    let mut mark = Vec::new();
    for ri in 0..info.len() {
        if !(sibling(ri, info[ri].p) && sibling(ri, info[ri].q)) {
            mark.push(info[ri].ent);
        }
    }
    for e in mark {
        el[e].corner = true;
    }
}

/// extractEdgesCore → цепочки рёбер (и линии-псевдорёбра), vertTris
pub fn extract(pos: &[f32], guides: &[(V3, V3)], anchors: &[V3], hard: &[(V3, V3)]) -> Edges {
    let nt = pos.len() / 9;
    let mut ck: Vec<K> = Vec::with_capacity(nt * 3);
    let mut cv: Vec<usize> = Vec::with_capacity(nt * 3);
    let mut vid: HashMap<K, usize> = HashMap::new();
    for c in 0..nt * 3 {
        let k = key_of(pos[c * 3] as f64, pos[c * 3 + 1] as f64, pos[c * 3 + 2] as f64);
        let n = vid.len();
        let id = *vid.entry(k).or_insert(n);
        ck.push(k);
        cv.push(id);
    }
    let mut tri_n = vec![0.0f64; nt * 3];
    let mut eidx: HashMap<(usize, usize), usize> = HashMap::new();
    let mut el: Vec<E> = Vec::new();
    let mut vert_tris: HashMap<K, Vec<usize>> = HashMap::new();
    for t in 0..nt {
        let i = t * 9;
        let f = |k: usize| pos[i + k] as f64;
        let (abx, aby, abz) = (f(3) - f(0), f(4) - f(1), f(5) - f(2));
        let (acx, acy, acz) = (f(6) - f(0), f(7) - f(1), f(8) - f(2));
        let (nx, ny, nz) = (aby * acz - abz * acy, abz * acx - abx * acz, abx * acy - aby * acx);
        let nl = (nx * nx + ny * ny + nz * nz).sqrt();
        if nl < 1e-6 {
            continue;
        }
        tri_n[t * 3] = nx / nl;
        tri_n[t * 3 + 1] = ny / nl;
        tri_n[t * 3 + 2] = nz / nl;
        for e in 0..3 {
            let (cp, cq) = (t * 3 + e, t * 3 + (e + 1) % 3);
            vert_tris.entry(ck[cp]).or_default().push(t);
            let (ip, iq) = (cv[cp], cv[cq]);
            if ip == iq {
                continue;
            }
            let ek = if ip < iq { (ip, iq) } else { (iq, ip) };
            let ix = *eidx.entry(ek).or_insert_with(|| {
                el.push(E { ka: ck[cp], kb: ck[cq], t, e, tris: Vec::new(), feat: false, corner: false, dt: 0.0, faces: Vec::new() });
                el.len() - 1
            });
            el[ix].tris.push(t);
        }
    }
    let ndot = |t0: usize, t1: usize| tri_n[t0 * 3] * tri_n[t1 * 3] + tri_n[t0 * 3 + 1] * tri_n[t1 * 3 + 1] + tri_n[t0 * 3 + 2] * tri_n[t1 * 3 + 2];
    {
        let edge_of = |k1: K, k2: K| -> Option<usize> {
            let (a, b) = (*vid.get(&k1)?, *vid.get(&k2)?);
            eidx.get(&if a < b { (a, b) } else { (b, a) }).copied()
        };
        mark_shallow_corners(pos, &mut el, &ck, &edge_of);
    }
    let mut feats: Vec<usize> = Vec::new();
    let mut micro_skipped: Vec<usize> = Vec::new();
    for ei in 0..el.len() {
        let tr = el[ei].tris.clone();
        let n = tr.len();
        let mut dt = if n == 2 { ndot(tr[0], tr[1]) } else { -1.0 };
        if n >= 3 && tr.iter().all(|&t| ndot(t, tr[0]) > 0.9999) {
            dt = 1.0;
        }
        let coplanar_many = n >= 3 && dt == 1.0;
        let micro = n == 2 && dt > MICRO_COS && e_len(pos, &el[ei]) < 0.75;
        let corner = el[ei].corner;
        if (n != 2 && !coplanar_many)
            || (dt < FEATURE_COS && !micro)
            || (corner && !micro)
            || (!hard.is_empty() && dt < 0.99999 && on_hard_edge(hard, e_a(pos, &el[ei]), e_b(pos, &el[ei])))
        {
            el[ei].feat = true;
            feats.push(ei);
        } else if micro && (dt < FEATURE_COS || corner) {
            micro_skipped.push(ei);
        }
        el[ei].dt = dt;
    }
    if !micro_skipped.is_empty() {
        let mut by_v: HashMap<K, Vec<usize>> = HashMap::new();
        let add_v = |by_v: &mut HashMap<K, Vec<usize>>, el: &[E], f: usize| {
            for k in [el[f].ka, el[f].kb] {
                by_v.entry(k).or_default().push(f);
            }
        };
        let dir_of = |el: &[E], f: usize| normalize(sub(e_b(pos, &el[f]), e_a(pos, &el[f])));
        for &f in &feats {
            add_v(&mut by_v, &el, f);
        }
        let mut changed = true;
        while changed {
            changed = false;
            for &ei in &micro_skipped {
                if el[ei].feat {
                    continue;
                }
                let d = dir_of(&el, ei);
                let ok = [el[ei].ka, el[ei].kb].iter().any(|k| {
                    by_v.get(k).is_some_and(|l| {
                        l.iter().any(|&f| el[f].tris.len() == 2 && (el[f].dt - el[ei].dt).abs() < 0.02 && dot(dir_of(&el, f), d).abs() > 0.9995)
                    })
                });
                if ok {
                    el[ei].feat = true;
                    feats.push(ei);
                    add_v(&mut by_v, &el, ei);
                    changed = true;
                }
            }
        }
    }
    // поверхности: треугольники, связанные невидимыми рёбрами
    let mut surf: Vec<usize> = (0..nt).collect();
    fn root(s: &mut [usize], mut i: usize) -> usize {
        while s[i] != i {
            s[i] = s[s[i]];
            i = s[i];
        }
        i
    }
    for ent in &el {
        if ent.feat || ent.tris.len() != 2 {
            continue;
        }
        let (r1, r2) = (root(&mut surf, ent.tris[0]), root(&mut surf, ent.tris[1]));
        if r1 != r2 {
            surf[r1] = r2;
        }
    }
    for &f in &feats {
        let mut fs: Vec<usize> = el[f].tris.iter().map(|&t| root(&mut surf, t)).collect();
        // sort((x, y) => x - y) по числам; join(',') сравнивается строкой
        fs.sort();
        el[f].faces = fs;
    }
    let mut vmap: HashMap<K, Vec<usize>> = HashMap::new();
    for &f in &feats {
        for k in [el[f].ka, el[f].kb] {
            vmap.entry(k).or_default().push(f);
        }
    }
    let mut chains: Vec<Chain> = Vec::new();
    let mut used: HashSet<usize> = HashSet::new();
    let dirv = |p: V3, q: V3| normalize(sub(q, p));
    for &f0 in &feats {
        if !used.insert(f0) {
            continue;
        }
        let mut keys = std::collections::VecDeque::from(vec![el[f0].ka, el[f0].kb]);
        let mut pts = std::collections::VecDeque::from(vec![e_a(pos, &el[f0]), e_b(pos, &el[f0])]);
        let mut closed = false;
        for side in [1, 0] {
            loop {
                let end_k = if side == 1 { *keys.back().unwrap() } else { keys[0] };
                let empty = Vec::new();
                let adj = vmap.get(&end_k).unwrap_or(&empty);
                if adj.len() != 2 {
                    break;
                }
                let Some(&nxt) = adj.iter().find(|x| !used.contains(x)) else { break };
                if el[nxt].faces != el[f0].faces {
                    break;
                }
                let (ok, ov) = if el[nxt].ka == end_k { (el[nxt].kb, e_b(pos, &el[nxt])) } else { (el[nxt].ka, e_a(pos, &el[nxt])) };
                let n = pts.len();
                let (end_p, prev_p) = if side == 1 { (pts[n - 1], pts[n - 2]) } else { (pts[0], pts[1]) };
                if dot(dirv(prev_p, end_p), dirv(end_p, ov)) < CHAIN_COS {
                    break;
                }
                used.insert(nxt);
                if side == 1 {
                    keys.push_back(ok);
                    pts.push_back(ov);
                } else {
                    keys.push_front(ok);
                    pts.push_front(ov);
                }
                if ok == (if side == 1 { keys[0] } else { *keys.back().unwrap() }) {
                    closed = true;
                    break;
                }
            }
            if closed {
                break;
            }
        }
        let pts: Vec<V3> = pts.into_iter().collect();
        let mut cum = vec![0.0];
        for i in 1..pts.len() {
            cum.push(cum[i - 1] + dist(pts[i], pts[i - 1]));
        }
        let total = *cum.last().unwrap();
        chains.push(Chain { pts, cum, total, closed, guide: false });
    }
    for &(a, b) in guides {
        let l = dist(a, b);
        if l < 1e-6 {
            continue;
        }
        chains.push(Chain { pts: vec![a, b], cum: vec![0.0, l], total: l, closed: false, guide: true });
    }
    let chains = split_chains(chains, guides, anchors);
    Edges { chains, vert_tris }
}

fn guide_cross_point(g1: (V3, V3), g2: (V3, V3)) -> Option<V3> {
    let d1 = sub(g1.1, g1.0);
    let d2 = sub(g2.1, g2.0);
    let r = sub(g2.0, g1.0);
    let (a, b, c, d, e) = (dot(d1, d1), dot(d1, d2), dot(d2, d2), dot(d1, r), dot(d2, r));
    let den = a * c - b * b;
    if den.abs() < 1e-9 {
        return None;
    }
    let t = (d * c - b * e) / den;
    let s = (d * b - a * e) / den;
    let (l1, l2) = (a.sqrt(), c.sqrt());
    if t * l1 < 0.05 || t * l1 > l1 - 0.05 || s * l2 < 0.05 || s * l2 > l2 - 0.05 {
        return None;
    }
    let p1 = adds(g1.0, d1, t);
    let p2 = adds(g2.0, d2, s);
    if dist(p1, p2) < 0.01 { Some(p1) } else { None }
}

fn chain_param_of(ch: &Chain, p: V3) -> Option<f64> {
    for i in 1..ch.pts.len() {
        let (a, b) = (ch.pts[i - 1], ch.pts[i]);
        let ab = sub(b, a);
        let l2 = dot(ab, ab);
        if l2 < 1e-12 {
            continue;
        }
        let t = 0f64.max(1f64.min(dot(sub(p, a), ab) / l2));
        let q = adds(a, ab, t);
        if dist(q, p) < 0.02 {
            return Some(ch.cum[i - 1] + l2.sqrt() * t);
        }
    }
    None
}

pub fn chain_point_at(ch: &Chain, s: f64) -> V3 {
    let s = 0f64.max(ch.total.min(s));
    let mut i = 1;
    while i < ch.cum.len() - 1 && ch.cum[i] < s {
        i += 1;
    }
    let t = (s - ch.cum[i - 1]) / 1e-9f64.max(ch.cum[i] - ch.cum[i - 1]);
    let (a, b) = (ch.pts[i - 1], ch.pts[i]);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn sub_chain(ch: &Chain, s0: f64, s1: f64) -> Chain {
    let mut pts = vec![chain_point_at(ch, s0)];
    for i in 0..ch.pts.len() {
        if ch.cum[i] > s0 + 1e-6 && ch.cum[i] < s1 - 1e-6 {
            pts.push(ch.pts[i]);
        }
    }
    pts.push(chain_point_at(ch, s1));
    let mut cum = vec![0.0];
    for i in 1..pts.len() {
        cum.push(cum[i - 1] + dist(pts[i], pts[i - 1]));
    }
    let total = *cum.last().unwrap();
    Chain { pts, cum, total, closed: false, guide: ch.guide }
}

/// splitChainsByAnchors: точки, концы цепочек и перекрёстки линий режут цепочки
fn split_chains(chains: Vec<Chain>, guides: &[(V3, V3)], anchors: &[V3]) -> Vec<Chain> {
    let mut cuts: Vec<V3> = anchors.to_vec();
    for ch in &chains {
        if !ch.closed {
            cuts.push(ch.pts[0]);
            cuts.push(*ch.pts.last().unwrap());
        }
    }
    for i in 0..guides.len() {
        for j in i + 1..guides.len() {
            if let Some(p) = guide_cross_point(guides[i], guides[j]) {
                cuts.push(p);
            }
        }
    }
    if cuts.is_empty() {
        return chains;
    }
    // корзины 2 мм, как во вкладке (порядок резаков после сортировки не важен)
    const CB: f64 = 2.0;
    let cell = |x: f64| (x / CB).floor() as i64;
    let mut bins: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    for (i, c) in cuts.iter().enumerate() {
        bins.entry((cell(c[0]), cell(c[1]), cell(c[2]))).or_default().push(i);
    }
    let near = |ch: &Chain| -> Vec<usize> {
        let mut ids: Vec<usize> = Vec::new();
        let mut seen: HashSet<usize> = HashSet::new();
        for i in 1..ch.pts.len() {
            let (a, b, t) = (ch.pts[i - 1], ch.pts[i], 0.03);
            let lo = |k: usize| ((a[k].min(b[k]) - t) / CB).floor() as i64;
            let hi = |k: usize| ((a[k].max(b[k]) + t) / CB).floor() as i64;
            let (x0, x1, y0, y1, z0, z1) = (lo(0), hi(0), lo(1), hi(1), lo(2), hi(2));
            if (x1 - x0 + 1) * (y1 - y0 + 1) * (z1 - z0 + 1) > 4096 {
                return (0..cuts.len()).collect();
            }
            for x in x0..=x1 {
                for y in y0..=y1 {
                    for z in z0..=z1 {
                        if let Some(l) = bins.get(&(x, y, z)) {
                            for &j in l {
                                if seen.insert(j) {
                                    ids.push(j);
                                }
                            }
                        }
                    }
                }
            }
        }
        ids
    };
    let mut out = Vec::new();
    for ch in chains {
        if ch.closed {
            out.push(ch);
            continue;
        }
        let mut ss: Vec<f64> = Vec::new();
        for j in near(&ch) {
            if let Some(s) = chain_param_of(&ch, cuts[j]) {
                if s > 0.05 && s < ch.total - 0.05 {
                    ss.push(s);
                }
            }
        }
        if ss.is_empty() {
            out.push(ch);
            continue;
        }
        ss.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let mut prev = 0.0;
        ss.push(ch.total);
        for s in ss {
            if s - prev < 0.05 {
                prev = s;
                continue;
            }
            out.push(sub_chain(&ch, prev, s));
            prev = s;
        }
    }
    out
}

/// cornerEdgeChains(P, tol): рёбра тела, сходящиеся в вершине P
pub fn corner_edge_chains(chains: &[Chain], p: V3, tol: f64) -> Vec<usize> {
    (0..chains.len())
        .filter(|&i| {
            let ch = &chains[i];
            !ch.guide && !ch.closed && ch.pts.len() > 1 && (dist(ch.pts[0], p) < tol || dist(*ch.pts.last().unwrap(), p) < tol)
        })
        .collect()
}
