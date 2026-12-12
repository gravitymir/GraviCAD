//! Проверка модели для печати словами (идея Sculta: inspect / lint). Не числа
//! состояния, а замечания: что помешает печати, где это и насколько плохо.
//! Ответ — готовый JSON строкой: один и тот же код считает во вкладке (wasm)
//! и в документе на сервере, поэтому ответы совпадают.
//!
//! Что проверяется:
//! - дыры и лишние стенки сетки (открытые, немногообразные, загнутые рёбра);
//! - части, висящие в воздухе, закрытые полости, сколько отдельных тел;
//! - тонкие стенки: луч из середины треугольника внутрь тела (против
//!   нормали) до выхода — толщина; луч не длиннее `min_wall`, поэтому
//!   быстро; соседи по вершине не считаются (стык граней — не стенка);
//! - нависания: грани, смотрящие вниз круче `max_overhang_deg` от вертикали,
//!   не лежащие на столе;
//! - опора на столе: площадь граней на самом низу;
//! - размер под стол принтера (если `bed` задан).

use crate::cracks::{corner_ids, ek2};
use crate::jsmath::{js_asin, js_sin};
use crate::{folded_edge_count, js_hypot3, non_manifold_edge_count, open_edge_count, FxMap};

type V3 = [f64; 3];

pub struct InspectOpts {
    pub min_wall: f64,
    pub max_overhang_deg: f64,
    pub bed: Option<V3>,
}

/// на столе: не выше самого низа на столько, мм
const ON_BED: f64 = 0.05;
/// пятна меньше этого (мм²) не называем — шум фасок и стыков
const MIN_PATCH: f64 = 1.0;
/// сколько замечаний одного сорта показывать
const MAX_LIST: usize = 10;

fn sub(a: V3, b: V3) -> V3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn cross(a: V3, b: V3) -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
fn dot(a: V3, b: V3) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }

fn tri(pos: &[f32], t: usize) -> [V3; 3] {
    let p = |i: usize| -> V3 { [pos[t * 9 + i * 3] as f64, pos[t * 9 + i * 3 + 1] as f64, pos[t * 9 + i * 3 + 2] as f64] };
    [p(0), p(1), p(2)]
}

/// число для ответа: три знака, без -0
fn num(x: f64) -> String {
    let r = (x * 1000.0).round() / 1000.0;
    if r == 0.0 || !r.is_finite() { "0".into() } else { format!("{r}") }
}
fn pt(p: V3) -> String { format!("[{},{},{}]", num(p[0]), num(p[1]), num(p[2])) }
fn plural(n: usize, w: &str) -> String { if n == 1 { format!("1 {w}") } else { format!("{n} {w}s") } }
fn esc(s: &str) -> String { s.replace('\\', "\\\\").replace('"', "\\\"") }

struct Uf(Vec<u32>);
impl Uf {
    fn new(n: usize) -> Self { Uf((0..n as u32).collect()) }
    fn find(&mut self, mut a: u32) -> u32 {
        while self.0[a as usize] != a {
            let p = self.0[self.0[a as usize] as usize];
            self.0[a as usize] = p;
            a = p;
        }
        a
    }
    fn join(&mut self, a: u32, b: u32) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            // меньший номер — корень: порядок не зависит от порядка слияний
            let (lo, hi) = if a < b { (a, b) } else { (b, a) };
            self.0[hi as usize] = lo;
        }
    }
}

// ---------- BVH для лучей ----------
struct Node { lo: V3, hi: V3, a: u32, n: u32, left: u32, right: u32 } // n > 0 — лист [a, a+n)
struct Bvh { nodes: Vec<Node>, idx: Vec<u32> }

fn build(tris: &[[V3; 3]]) -> Bvh {
    let mut idx: Vec<u32> = (0..tris.len() as u32).collect();
    let cen: Vec<V3> = tris.iter().map(|t| [(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0, (t[0][2] + t[1][2] + t[2][2]) / 3.0]).collect();
    let mut nodes = Vec::new();
    fn rec(tris: &[[V3; 3]], cen: &[V3], idx: &mut [u32], off: u32, nodes: &mut Vec<Node>) -> u32 {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for &i in idx.iter() {
            for p in &tris[i as usize] {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
        }
        let me = nodes.len() as u32;
        nodes.push(Node { lo, hi, a: off, n: idx.len() as u32, left: 0, right: 0 });
        if idx.len() <= 4 {
            return me;
        }
        let e = sub(hi, lo);
        let ax = if e[0] >= e[1] && e[0] >= e[2] { 0 } else if e[1] >= e[2] { 1 } else { 2 };
        idx.sort_by(|&a, &b| cen[a as usize][ax].partial_cmp(&cen[b as usize][ax]).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
        let mid = idx.len() / 2;
        let (l, r) = idx.split_at_mut(mid);
        let left = rec(tris, cen, l, off, nodes);
        let right = rec(tris, cen, r, off + mid as u32, nodes);
        nodes[me as usize].n = 0;
        nodes[me as usize].left = left;
        nodes[me as usize].right = right;
        me
    }
    if !tris.is_empty() {
        rec(tris, &cen, &mut idx, 0, &mut nodes);
    }
    Bvh { nodes, idx }
}

fn ray_box(o: V3, inv: V3, lo: V3, hi: V3, tmax: f64) -> bool {
    let mut t0 = 0.0f64;
    let mut t1 = tmax;
    for k in 0..3 {
        let a = (lo[k] - o[k]) * inv[k];
        let b = (hi[k] - o[k]) * inv[k];
        let (a, b) = if a.is_nan() || b.is_nan() { (f64::NEG_INFINITY, f64::INFINITY) } else if a < b { (a, b) } else { (b, a) };
        t0 = t0.max(a);
        t1 = t1.min(b);
        if t0 > t1 {
            return false;
        }
    }
    true
}

/// Möller–Trumbore: расстояние до треугольника по лучу (> 1e-9) или None
fn ray_tri(o: V3, d: V3, t: &[V3; 3]) -> Option<f64> {
    let e1 = sub(t[1], t[0]);
    let e2 = sub(t[2], t[0]);
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-14 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(o, t[0]);
    let u = dot(s, p) * inv;
    if !(-1e-9..=1.0 + 1e-9).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(d, q) * inv;
    if v < -1e-9 || u + v > 1.0 + 1e-9 {
        return None;
    }
    let tt = dot(e2, q) * inv;
    if tt > 1e-9 { Some(tt) } else { None }
}

/// ближайшее пересечение луча на (0, tmax], кроме треугольников из `skip`
fn cast(b: &Bvh, tris: &[[V3; 3]], o: V3, d: V3, tmax: f64, skip: &dyn Fn(u32) -> bool) -> Option<(f64, u32)> {
    if b.nodes.is_empty() {
        return None;
    }
    let inv = [1.0 / d[0], 1.0 / d[1], 1.0 / d[2]];
    let mut best: Option<(f64, u32)> = None;
    let mut stack = vec![0u32];
    while let Some(ni) = stack.pop() {
        let nd = &b.nodes[ni as usize];
        let lim = best.map_or(tmax, |x| x.0);
        if !ray_box(o, inv, nd.lo, nd.hi, lim) {
            continue;
        }
        if nd.n > 0 {
            for &i in &b.idx[nd.a as usize..(nd.a + nd.n) as usize] {
                if skip(i) {
                    continue;
                }
                if let Some(t) = ray_tri(o, d, &tris[i as usize]) {
                    let lim = best.map_or(tmax, |x| x.0);
                    if t <= lim && best.is_none_or(|x| t < x.0 || (t == x.0 && i < x.1)) {
                        best = Some((t, i));
                    }
                }
            }
        } else {
            stack.push(nd.right);
            stack.push(nd.left);
        }
    }
    best
}

struct Finding { sev: &'static str, kind: &'static str, msg: String, extra: String }

pub fn inspect(pos: &[f32], o: &InspectOpts) -> String {
    let nt = pos.len() / 9;
    let tris: Vec<[V3; 3]> = (0..nt).map(|t| tri(pos, t)).collect();
    let mut out: Vec<Finding> = Vec::new();
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for t in &tris {
        for p in t {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    if nt == 0 {
        return r#"{"printable":false,"errors":1,"warnings":0,"findings":[{"severity":"error","kind":"empty","message":"the model is empty"}]}"#.into();
    }
    let zmin = lo[2];
    // нормали и площади
    let mut nrm = vec![[0.0; 3]; nt];
    let mut area = vec![0.0; nt];
    for (t, tr) in tris.iter().enumerate() {
        let c = cross(sub(tr[1], tr[0]), sub(tr[2], tr[0]));
        let l = js_hypot3(c[0], c[1], c[2]);
        area[t] = l / 2.0;
        if l > 1e-12 {
            nrm[t] = [c[0] / l, c[1] / l, c[2] / l];
        }
    }
    let cen = |t: usize| -> V3 {
        let tr = &tris[t];
        [(tr[0][0] + tr[1][0] + tr[2][0]) / 3.0, (tr[0][1] + tr[1][1] + tr[2][1]) / 3.0, (tr[0][2] + tr[1][2] + tr[2][2]) / 3.0]
    };

    // 1. сетка
    let (open, nonman, folded) = (open_edge_count(pos), non_manifold_edge_count(pos), folded_edge_count(pos));
    if open > 0 {
        out.push(Finding { sev: "error", kind: "open_edges", msg: format!("{open} open edges: the mesh has holes, it is not a closed solid — slicers may refuse it or guess"), extra: format!(",\"count\":{open}") });
    }
    if nonman > 0 {
        out.push(Finding { sev: "error", kind: "nonmanifold_edges", msg: format!("{nonman} edges are shared by three or more faces — the slicer can not tell inside from outside there"), extra: format!(",\"count\":{nonman}") });
    }
    if folded > 0 {
        out.push(Finding { sev: "warning", kind: "folded_edges", msg: format!("{folded} folded edges (a triangle lying back on its neighbour) — usually harmless in print, a defect of the mesh"), extra: format!(",\"count\":{folded}") });
    }

    // 2. тела: связность по рёбрам
    let (cid, _) = corner_ids(pos);
    let mut uf = Uf::new(nt);
    let mut first: FxMap<u64, u32> = FxMap::default();
    for t in 0..nt {
        for e in 0..3 {
            let k = ek2(cid[t * 3 + e], cid[t * 3 + (e + 1) % 3]);
            match first.get(&k) {
                Some(&u) => uf.join(u, t as u32),
                None => { first.insert(k, t as u32); }
            }
        }
    }
    // корень → (объём, низ z, точка низа, площадь)
    let mut comps: Vec<(u32, f64, f64, V3)> = Vec::new();
    let mut at: FxMap<u32, usize> = FxMap::default();
    for t in 0..nt {
        let r = uf.find(t as u32);
        let i = *at.entry(r).or_insert_with(|| { comps.push((r, 0.0, f64::INFINITY, [0.0; 3])); comps.len() - 1 });
        let tr = &tris[t];
        comps[i].1 += dot(tr[0], cross(tr[1], tr[2])) / 6.0;
        for p in tr {
            if p[2] < comps[i].2 {
                comps[i].2 = p[2];
                comps[i].3 = *p;
            }
        }
    }
    let bodies = comps.iter().filter(|c| c.1 > 0.0).count();
    let mut n_float = 0;
    for c in &comps {
        if c.1 < 0.0 {
            out.push(Finding { sev: "info", kind: "cavity", msg: format!("a closed cavity inside the body ({} mm³) — it prints as a hollow with no way out (resin or powder stays inside)", num(-c.1)), extra: format!(",\"volume_mm3\":{},\"point\":{}", num(-c.1), pt(c.3)) });
        } else if c.2 > zmin + ON_BED {
            n_float += 1;
            if n_float <= MAX_LIST {
                out.push(Finding { sev: "error", kind: "floating_part", msg: format!("a part ({} mm³) starts in the air, {} mm above the bed — it needs support under it, or join it to the body", num(c.1), num(c.2 - zmin)), extra: format!(",\"volume_mm3\":{},\"gap_mm\":{},\"point\":{}", num(c.1), num(c.2 - zmin), pt(c.3)) });
            }
        }
    }
    if bodies > 1 {
        out.push(Finding { sev: "info", kind: "bodies", msg: format!("{bodies} separate bodies — they print as separate parts"), extra: format!(",\"count\":{bodies}") });
    }

    // 3. тонкие стенки
    let bvh = build(&tris);
    let mut thin: Vec<Option<(f64, u32)>> = vec![None; nt];
    if o.min_wall > 0.0 {
        for t in 0..nt {
            if area[t] < 1e-9 {
                continue;
            }
            let n = nrm[t];
            let d = [-n[0], -n[1], -n[2]];
            let c = cen(t);
            let me = [cid[t * 3], cid[t * 3 + 1], cid[t * 3 + 2]];
            let skip = |i: u32| {
                let i = i as usize;
                i == t || (0..3).any(|k| me.contains(&cid[i * 3 + k]))
            };
            if let Some((dist, h)) = cast(&bvh, &tris, c, d, o.min_wall, &skip) {
                // выход из тела: нормаль встречной грани — по лучу
                if dot(nrm[h as usize], d) > 0.0 {
                    thin[t] = Some((dist, h));
                }
            }
        }
    }
    let patches = |pick: &dyn Fn(usize) -> bool, extra_join: &dyn Fn(usize) -> Option<usize>| -> Vec<Vec<usize>> {
        let mut uf = Uf::new(nt);
        for t in 0..nt {
            if let Some(h) = extra_join(t) {
                if pick(t) && pick(h) {
                    uf.join(t as u32, h as u32);
                }
            }
        }
        // соседи по ребру
        let mut owners: FxMap<u64, Vec<u32>> = FxMap::default();
        for t in 0..nt {
            if pick(t) {
                for e in 0..3 {
                    owners.entry(ek2(cid[t * 3 + e], cid[t * 3 + (e + 1) % 3])).or_default().push(t as u32);
                }
            }
        }
        let mut keys: Vec<&u64> = owners.keys().collect();
        keys.sort();
        for k in keys {
            let v = &owners[k];
            for w in v.windows(2) {
                uf.join(w[0], w[1]);
            }
        }
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let mut gi: FxMap<u32, usize> = FxMap::default();
        for t in 0..nt {
            if pick(t) {
                let r = uf.find(t as u32);
                let i = *gi.entry(r).or_insert_with(|| { groups.push(Vec::new()); groups.len() - 1 });
                groups[i].push(t);
            }
        }
        groups
    };
    {
        let groups = patches(&|t| thin[t].is_some(), &|t| thin[t].map(|x| x.1 as usize));
        let mut list: Vec<(f64, f64, V3)> = Vec::new(); // площадь одной стороны, толщина, точка
        for g in &groups {
            let mut a = 0.0;
            let mut best = (f64::INFINITY, 0usize);
            for &t in g {
                let (d, h) = thin[t].unwrap();
                a += if thin[h as usize].is_some() { area[t] / 2.0 } else { area[t] };
                if d < best.0 {
                    best = (d, t);
                }
            }
            if a >= MIN_PATCH / 4.0 {
                list.push((a, best.0, cen(best.1)));
            }
        }
        list.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal).then(x.1.partial_cmp(&y.1).unwrap_or(std::cmp::Ordering::Equal)));
        for (a, d, p) in list.iter().take(MAX_LIST) {
            out.push(Finding { sev: "warning", kind: "thin_wall", msg: format!("a wall only {} mm thick (min_wall {}) over {} mm² — it may print with gaps or not at all", num(*d), num(o.min_wall), num(*a)), extra: format!(",\"thickness_mm\":{},\"area_mm2\":{},\"point\":{}", num(*d), num(*a), pt(*p)) });
        }
        if list.len() > MAX_LIST {
            out.push(Finding { sev: "warning", kind: "thin_wall", msg: format!("and {} more thin spots", list.len() - MAX_LIST), extra: String::new() });
        }
    }

    // 4. нависания и опора
    let lim = js_sin(o.max_overhang_deg * std::f64::consts::PI / 180.0);
    let on_bed = |t: usize| tris[t].iter().all(|p| p[2] <= zmin + ON_BED);
    let foot: f64 = (0..nt).filter(|&t| on_bed(t) && nrm[t][2] < -0.999).map(|t| area[t]).sum();
    {
        let over = |t: usize| area[t] > 0.0 && -nrm[t][2] > lim && !on_bed(t);
        let groups = patches(&over, &|_| None);
        let mut list: Vec<(f64, f64, f64, V3)> = Vec::new(); // площадь, угол, низ, точка
        for g in &groups {
            let a: f64 = g.iter().map(|&t| area[t]).sum();
            if a < MIN_PATCH {
                continue;
            }
            let worst = g.iter().copied().fold(g[0], |b, t| if nrm[t][2] < nrm[b][2] || (nrm[t][2] == nrm[b][2] && area[t] > area[b]) { t } else { b });
            let ang = js_asin((-nrm[worst][2]).min(1.0)) * 180.0 / std::f64::consts::PI;
            let z = g.iter().map(|&t| tris[t].iter().map(|p| p[2]).fold(f64::INFINITY, f64::min)).fold(f64::INFINITY, f64::min);
            list.push((a, ang, z - zmin, cen(worst)));
        }
        list.sort_by(|x, y| y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal));
        for (a, ang, z, p) in list.iter().take(MAX_LIST) {
            let what = if *ang > 89.5 { "a flat ceiling facing straight down".to_string() } else { format!("faces leaning {}° from vertical", num((*ang * 10.0).round() / 10.0)) };
            out.push(Finding { sev: "warning", kind: "overhang", msg: format!("{what} (limit {}°), {} mm² at {} mm above the bed — needs support, unless it is a short bridge between two walls", num(o.max_overhang_deg), num(*a), num(*z)), extra: format!(",\"angle_deg\":{},\"area_mm2\":{},\"height_mm\":{},\"point\":{}", num((*ang * 10.0).round() / 10.0), num(*a), num(*z), pt(*p)) });
        }
        if list.len() > MAX_LIST {
            out.push(Finding { sev: "warning", kind: "overhang", msg: format!("and {} more overhangs", list.len() - MAX_LIST), extra: String::new() });
        }
    }
    let height = hi[2] - zmin;
    if foot <= 0.0 {
        out.push(Finding { sev: "warning", kind: "footprint", msg: "nothing flat lies on the bed — the model touches it at a point or an edge; lay_flat on a flat face, or print with support".into(), extra: ",\"footprint_mm2\":0".into() });
    } else if height > 10.0 * foot.sqrt() {
        out.push(Finding { sev: "warning", kind: "footprint", msg: format!("tall and narrow: {} mm high on {} mm² of bed — it may wobble or tip; add a brim or lay it down", num(height), num(foot)), extra: format!(",\"footprint_mm2\":{},\"height_mm\":{}", num(foot), num(height)) });
    }

    // 5. стол принтера
    if let Some(b) = o.bed {
        let s = sub(hi, lo);
        if s[0] > b[0] || s[1] > b[1] || s[2] > b[2] {
            out.push(Finding { sev: "error", kind: "too_big", msg: format!("the model is {} × {} × {} mm, the bed is {} × {} × {} mm", num(s[0]), num(s[1]), num(s[2]), num(b[0]), num(b[1]), num(b[2])), extra: String::new() });
        }
    }
    if zmin.abs() > 0.01 {
        out.push(Finding { sev: "info", kind: "not_on_bed", msg: format!("the bottom of the model is at z = {} — slicers drop it onto the bed", num(zmin)), extra: String::new() });
    }

    let errors = out.iter().filter(|f| f.sev == "error").count();
    let warnings = out.iter().filter(|f| f.sev == "warning").count();
    let summary = if out.is_empty() {
        "nothing to worry about for printing".to_string()
    } else {
        let mut kinds: Vec<&str> = Vec::new();
        for f in &out {
            if f.sev != "info" && !kinds.contains(&f.kind) {
                kinds.push(f.kind);
            }
        }
        if kinds.is_empty() { "only notes, nothing that stops printing".into() } else { format!("{}, {}: {}", plural(errors, "error"), plural(warnings, "warning"), kinds.join(", ")) }
    };
    let mut s = format!(
        "{{\"printable\":{},\"errors\":{errors},\"warnings\":{warnings},\"summary\":\"{}\",\"findings\":[",
        errors == 0,
        esc(&summary)
    );
    for (i, f) in out.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{{\"severity\":\"{}\",\"kind\":\"{}\",\"message\":\"{}\"{}}}", f.sev, f.kind, esc(&f.msg), f.extra));
    }
    s.push_str(&format!(
        "],\"checked\":{{\"min_wall_mm\":{},\"max_overhang_deg\":{},\"bodies\":{bodies},\"footprint_mm2\":{},\"height_mm\":{}}}}}",
        num(o.min_wall),
        num(o.max_overhang_deg),
        num(foot),
        num(height)
    ));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// коробка lo..hi, 12 треугольников наружу
    fn bx(lo: V3, hi: V3, out: &mut Vec<f32>) {
        let c = |i: usize| -> V3 { [if i & 1 > 0 { hi[0] } else { lo[0] }, if i & 2 > 0 { hi[1] } else { lo[1] }, if i & 4 > 0 { hi[2] } else { lo[2] }] };
        let q = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        for f in q {
            for t in [[f[0], f[1], f[2]], [f[0], f[2], f[3]]] {
                for i in t {
                    out.extend(c(i).iter().map(|&x| x as f32));
                }
            }
        }
    }
    fn run(pos: &[f32]) -> String {
        inspect(pos, &InspectOpts { min_wall: 0.8, max_overhang_deg: 45.0, bed: None })
    }

    #[test]
    fn cube_is_clean() {
        let mut p = Vec::new();
        bx([0.0; 3], [20.0; 3], &mut p);
        assert_eq!(crate::open_edge_count(&p), 0);
        let s = run(&p);
        assert!(s.contains("\"findings\":[]") && s.contains("\"footprint_mm2\":400"), "{s}");
    }

    #[test]
    fn thin_plate_floating_box_and_bridge() {
        let mut p = Vec::new();
        bx([0.0; 3], [20.0, 20.0, 0.5], &mut p); // пластина 0.5 мм
        let s = run(&p);
        assert!(s.contains("\"kind\":\"thin_wall\"") && s.contains("\"thickness_mm\":0.5"), "{s}");
        assert!(s.contains("\"area_mm2\":400,"), "площадь одной стороны: {s}");
        let mut p = Vec::new();
        bx([0.0; 3], [20.0; 3], &mut p);
        bx([5.0, 5.0, 25.0], [10.0, 10.0, 30.0], &mut p); // в воздухе
        let s = run(&p);
        assert!(s.contains("\"kind\":\"floating_part\"") && s.contains("\"gap_mm\":25"), "{s}");
        assert!(s.contains("\"kind\":\"overhang\"") && s.contains("flat ceiling"), "{s}");
        assert!(s.contains("\"printable\":false") && s.contains("1 error, 1 warning"), "{s}");
    }
}
