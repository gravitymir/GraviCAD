//! Фаска и скругление рёбер для документа без вкладки (doc.rs), бит в бит с
//! app.js: разбор ребра (`analyzeBevelEdge`), склейка кусков по прямой
//! (`mergeEdgeRun`), рёбра у вершин (`ballCornerEdges`), углы шариком и тором
//! (`bevelCorners`, `cornerBallTris`, `cornerTorusTris`), профили
//! (`bevelProfile*`), продление за концы (`bevelExt`, `concaveEndExt`),
//! призма выреза (`bevelPrism`), предел размера (`bevelFitMax`), дотяжка
//! косых торцов (`bevelFlushCaps`), булевы по порядкам (`bevelRoundCore`).

use crate::edges::{corner_edge_chains, Chain};
use crate::face::Probe;
use crate::solids::{cross, dot, ear_clip, length, normalize, sub, V3};
use std::collections::HashMap;
use std::rc::Rc;
use zc_core::jsmath::{js_acos, js_cos, js_sin, js_tan};
use zc_core::key_of;

type Tri = [V3; 3];
const PI: f64 = std::f64::consts::PI;

fn at(pos: &[f32], o: usize) -> V3 {
    [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64]
}
fn adds(a: V3, v: V3, s: f64) -> V3 {
    [a[0] + v[0] * s, a[1] + v[1] * s, a[2] + v[2] * s]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn neg(a: V3) -> V3 {
    [-a[0], -a[1], -a[2]]
}
fn dist(a: V3, b: V3) -> f64 {
    length(sub(a, b))
}
fn tri_normal_at(pos: &[f32], t: usize) -> V3 {
    let (a, b, c) = (at(pos, t * 9), at(pos, t * 9 + 3), at(pos, t * 9 + 6));
    normalize(cross(sub(b, a), sub(c, a)))
}
fn kv(p: V3) -> (i64, i64, i64) {
    key_of(p[0], p[1], p[2])
}

#[derive(Clone)]
pub struct Plane {
    pub n: V3,
    pub p: V3,
}

#[derive(Clone)]
pub struct Ed {
    pub a: V3,
    pub b: V3,
    pub e: V3,
    pub l: f64,
    pub t1: V3,
    pub n1: V3,
    pub t2: V3,
    pub n2: V3,
    pub alpha: f64,
    pub concave: bool,
    pub probe: Option<Rc<Probe>>,
    pub planes_a: Vec<Plane>,
    pub planes_b: Vec<Plane>,
    pub open_a: bool,
    pub open_b: bool,
    pub corner_a: bool,
    pub corner_b: bool,
    pub ext: HashMap<(bool, u64), f64>,
}

/// analyzeBevelEdge(pts) по сетке pos и её vertTris
pub fn analyze(pts: &[V3], pos: &[f32], vert_tris: &HashMap<(i64, i64, i64), Vec<usize>>) -> Result<Ed, String> {
    let (a, b) = (pts[0], *pts.last().unwrap());
    let e0 = sub(b, a);
    let l = length(e0);
    if l < 0.2 {
        return Err("Edge is too short".into());
    }
    let e = scale(e0, 1.0 / l);
    for &p in pts {
        let off = sub(p, a);
        if length(adds(off, e, -dot(off, e))) > 0.02 {
            return Err("Only straight edges can be beveled".into());
        }
    }
    let (ka, kb) = (kv(pts[0]), kv(pts[1]));
    // trisOnEdge
    let mut tr: Vec<(usize, [(i64, i64, i64); 3])> = Vec::new();
    for i in (0..pos.len() / 9 * 9).step_by(9) {
        // ключ — округление до 0.001: дальше 0.01 мм совпасть не может
        if crate::solids::box_apart(&pos[i..i + 9], pts[0], 0.01) {
            continue;
        }
        let k = [kv(at(pos, i)), kv(at(pos, i + 3)), kv(at(pos, i + 6))];
        if k.contains(&ka) && k.contains(&kb) {
            tr.push((i, k));
        }
    }
    if tr.len() != 2 {
        return Err("Edge must join exactly two faces".into());
    }
    let side = |rec: &(usize, [(i64, i64, i64); 3])| -> (V3, V3) {
        let i = rec.0;
        let n = normalize(cross(sub(at(pos, i + 3), at(pos, i)), sub(at(pos, i + 6), at(pos, i))));
        let mut t = normalize(cross(n, e));
        for j in 0..3 {
            if rec.1[j] != ka && rec.1[j] != kb {
                let c = at(pos, i + j * 3);
                if dot(t, sub(c, a)) < 0.0 {
                    t = neg(t);
                }
            }
        }
        (n, t)
    };
    let ((n1, t1), (n2, t2)) = (side(&tr[0]), side(&tr[1]));
    let alpha = js_acos((-1f64).max(1f64.min(dot(t1, t2))));
    if alpha < 5.0 * PI / 180.0 || alpha > 175.0 * PI / 180.0 {
        return Err("Faces are almost flat — nothing to bevel".into());
    }
    let concave = dot(t1, n2) > -1e-6;
    let empty = Vec::new();
    let open_end = |p: V3, out: V3| {
        for &ti in vert_tris.get(&kv(p)).unwrap_or(&empty) {
            if dot(tri_normal_at(pos, ti), out) < -0.3 {
                return false;
            }
        }
        true
    };
    let probe = if concave { Some(Rc::new(Probe::new(pos))) } else { None };
    let end_planes = |p: V3, out: V3| {
        let mut res: Vec<Plane> = Vec::new();
        for &ti in vert_tris.get(&kv(p)).unwrap_or(&empty) {
            let n = tri_normal_at(pos, ti);
            if (if concave { dot(n, out) < 0.3 } else { dot(n, out) > -0.3 }) || res.iter().any(|r| dot(r.n, n) > 0.9999) {
                continue;
            }
            res.push(Plane { n, p });
        }
        res
    };
    Ok(Ed {
        a,
        b,
        e,
        l,
        t1,
        n1,
        t2,
        n2,
        alpha,
        concave,
        probe,
        planes_a: end_planes(a, neg(e)),
        planes_b: end_planes(b, e),
        open_a: open_end(a, neg(e)),
        open_b: open_end(b, e),
        corner_a: false,
        corner_b: false,
        ext: HashMap::new(),
    })
}

/// mergeEdgeRun(ch, P): цепочка от P и куски, продолжающие её по прямой
fn merge_edge_run(chains: &[Chain], ci: usize, p: V3, pos: &[f32], vt: &HashMap<(i64, i64, i64), Vec<usize>>) -> Vec<V3> {
    let ch = &chains[ci];
    let mut pts: Vec<V3> = if dist(ch.pts[0], p) < 1e-3 { ch.pts.clone() } else { ch.pts.iter().rev().copied().collect() };
    let Ok(base) = analyze(&ch.pts, pos, vt) else { return pts };
    let mut used = vec![ci];
    let same = |ed: &Ed| [ed.n1, ed.n2].iter().all(|&n| dot(n, base.n1) > 0.999 || dot(n, base.n2) > 0.999);
    for _ in 0..64 {
        let e = *pts.last().unwrap();
        let dir = normalize(sub(e, pts[pts.len() - 2]));
        let mut next: Option<(Vec<V3>, usize)> = None;
        for (cj, c) in chains.iter().enumerate() {
            if used.contains(&cj) || c.guide || c.closed || c.pts.len() < 2 {
                continue;
            }
            let fwd = dist(c.pts[0], e) < 1e-3;
            let back = dist(*c.pts.last().unwrap(), e) < 1e-3;
            if !fwd && !back {
                continue;
            }
            let q: Vec<V3> = if fwd { c.pts.clone() } else { c.pts.iter().rev().copied().collect() };
            if dot(normalize(sub(q[1], q[0])), dir) < 0.9999 {
                continue;
            }
            match analyze(&c.pts, pos, vt) {
                Ok(ed2) if same(&ed2) => {}
                _ => continue,
            }
            next = Some((q, cj));
            break;
        }
        let Some((q, cj)) = next else { break };
        used.push(cj);
        pts.extend_from_slice(&q[1..]);
    }
    pts
}

/// ballCornerEdges(points, tol): все рёбра в вершинах, куски по прямой склеены
pub fn ball_corner_edges(points: &[V3], tol: f64, chains: &[Chain], pos: &[f32], vt: &HashMap<(i64, i64, i64), Vec<usize>>) -> Result<Vec<Ed>, String> {
    let mut runs: Vec<Vec<V3>> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let k = |v: V3| {
        let r = |x: f64| crate::jsnum::js_round(x * 200.0) as i64;
        format!("{},{},{}", r(v[0]), r(v[1]), r(v[2]))
    };
    for &p in points {
        let list = corner_edge_chains(chains, p, tol);
        if list.is_empty() {
            return Err("No edges of the body at a selected point".into());
        }
        for ci in list {
            let ch = &chains[ci];
            let from = if dist(ch.pts[0], p) < tol { ch.pts[0] } else { *ch.pts.last().unwrap() };
            let pts = merge_edge_run(chains, ci, from, pos, vt);
            let (a, b) = (k(pts[0]), k(*pts.last().unwrap()));
            let key = if a < b { format!("{a}|{b}") } else { format!("{b}|{a}") };
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            runs.push(pts);
        }
    }
    let mut eds = Vec::new();
    let mut first_err = String::new();
    for pts in runs {
        match analyze(&pts, pos, vt) {
            Ok(ed) => eds.push(ed),
            Err(e) => {
                if first_err.is_empty() {
                    first_err = e;
                }
            }
        }
    }
    if eds.is_empty() {
        return Err(if first_err.is_empty() { "Nothing to round at these points".into() } else { first_err });
    }
    Ok(eds)
}

pub enum Corner {
    Ball { v: V3, d: [V3; 3] },
    Mixed { v: V3, dc: V3, d1: V3, d2: V3 },
}
impl Corner {
    /// угол добавляет материал (вогнутый шарик или тор у стойки)
    pub fn union(&self, concave: bool) -> bool {
        matches!(self, Corner::Mixed { .. }) || concave
    }
}

/// bevelCorners(edges): углы, где сошлись три ребра; ставит corner_a/b
pub fn corners(edges: &mut [Ed]) -> Vec<(Corner, bool)> {
    for ed in edges.iter_mut() {
        ed.corner_a = false;
        ed.corner_b = false;
    }
    let key = |p: V3| {
        let r = |x: f64| crate::jsnum::js_round(x * 200.0) as i64;
        (r(p[0]), r(p[1]), r(p[2]))
    };
    let mut order: Vec<(i64, i64, i64)> = Vec::new();
    let mut groups: HashMap<(i64, i64, i64), Vec<(usize, bool)>> = HashMap::new();
    for (i, ed) in edges.iter().enumerate() {
        for end_a in [true, false] {
            let kk = key(if end_a { ed.a } else { ed.b });
            groups.entry(kk).or_insert_with(|| {
                order.push(kk);
                Vec::new()
            }).push((i, end_a));
        }
    }
    let mut out = Vec::new();
    for kk in order {
        let g = groups[&kk].clone();
        if g.len() != 3 {
            continue;
        }
        let d: Vec<V3> = g.iter().map(|&(i, ea)| if ea { edges[i].e } else { neg(edges[i].e) }).collect();
        if dot(d[0], d[1]).abs() > 0.035 || dot(d[0], d[2]).abs() > 0.035 || dot(d[1], d[2]).abs() > 0.035 {
            continue;
        }
        let v0 = { let (i, ea) = g[0]; if ea { edges[i].a } else { edges[i].b } };
        let c0 = edges[g[0].0].concave;
        if g.iter().all(|&(i, _)| edges[i].concave == c0) {
            for &(i, ea) in &g {
                if ea { edges[i].corner_a = true } else { edges[i].corner_b = true }
            }
            out.push((Corner::Ball { v: v0, d: [d[0], d[1], d[2]] }, c0));
            continue;
        }
        let cv: Vec<usize> = (0..3).filter(|&j| !edges[g[j].0].concave).collect();
        let cc: Vec<usize> = (0..3).filter(|&j| edges[g[j].0].concave).collect();
        if cv.len() != 1 || cc.len() != 2 {
            continue;
        }
        let (dc, d1, d2) = (d[cv[0]], d[cc[0]], d[cc[1]]);
        let has = |ed: &Ed, a: V3, b: V3| {
            let ns = [ed.n1, ed.n2];
            ns.iter().any(|&n| dot(n, a) > 0.999) && ns.iter().any(|&n| dot(n, b) > 0.999)
        };
        if !has(&edges[g[cc[0]].0], dc, neg(d2)) || !has(&edges[g[cc[1]].0], dc, neg(d1)) {
            continue;
        }
        for &j in &cc {
            let (i, ea) = g[j];
            if ea { edges[i].corner_a = true } else { edges[i].corner_b = true }
        }
        out.push((Corner::Mixed { v: v0, dc, d1, d2 }, false));
    }
    out
}

/// bevelProfile(ed, P, size, segs): дуга и замкнутый контур выреза/добавки
pub fn profile(ed: &Ed, p: V3, size: f64, segs: usize) -> (Vec<V3>, Vec<V3>) {
    let t1 = adds(p, ed.t1, size);
    let t2 = adds(p, ed.t2, size);
    let mut arc = vec![t1];
    let phi_of = || js_acos((-1f64).max(1f64.min(dot(ed.n1, ed.n2))));
    if ed.concave {
        let eps = 0.05;
        let r = size * js_tan(ed.alpha / 2.0);
        if segs >= 2 {
            let c = adds(t1, ed.n1, r);
            let phi = phi_of();
            for k in 1..segs {
                let f = k as f64 / segs as f64;
                let s1 = -js_sin((1.0 - f) * phi);
                let s2 = -js_sin(f * phi);
                let dir = scale(adds(scale(ed.n1, s1), ed.n2, s2), 1.0 / js_sin(phi));
                arc.push(adds(c, dir, r));
            }
        }
        arc.push(t2);
        let mut lp = vec![adds(t1, ed.n1, -eps)];
        lp.extend_from_slice(&arc);
        lp.push(adds(t2, ed.n2, -eps));
        lp.push(adds(adds(p, ed.n1, -eps), ed.n2, -eps));
        return (arc, lp);
    }
    let eps = 0.5;
    if segs >= 2 {
        let r = size * js_tan(ed.alpha / 2.0);
        let c = adds(t1, ed.n1, -r);
        let phi = phi_of();
        for k in 1..segs {
            let f = k as f64 / segs as f64;
            let dir = scale(adds(scale(ed.n1, js_sin((1.0 - f) * phi)), ed.n2, js_sin(f * phi)), 1.0 / js_sin(phi));
            arc.push(adds(c, dir, r));
        }
    }
    arc.push(t2);
    let mut lp = vec![adds(t1, ed.n1, eps)];
    lp.extend_from_slice(&arc);
    lp.push(adds(t2, ed.n2, eps));
    lp.push(adds(adds(p, ed.n1, eps), ed.n2, eps));
    (arc, lp)
}

/// concaveEndExt: выкружка идёт до дальней стенки за концом (лучи по телу)
fn concave_end_ext(ed: &mut Ed, size: f64, end_a: bool) -> f64 {
    let key = (end_a, size.to_bits());
    if let Some(&x) = ed.ext.get(&key) {
        return x;
    }
    let mut ext = 0.05;
    if let Some(probe) = ed.probe.clone() {
        let p = if end_a { ed.a } else { ed.b };
        let dir = if end_a { neg(ed.e) } else { ed.e };
        let r = size * js_tan(ed.alpha / 2.0);
        let c = adds(adds(p, ed.t1, size), ed.n1, r);
        let arc = profile(ed, p, size, 6).0;
        let cap = 3.0 * size + 2.0;
        let (mut far, mut hits) = (-1.0f64, 0);
        for q in arc {
            let s = adds(adds(q, normalize(sub(c, q)), 0.03), dir, -0.01);
            if let Some(h) = probe.hits(s, dir, cap, false).into_iter().find(|h| h.0 > 1e-4) {
                hits += 1;
                if h.0 > far {
                    far = h.0;
                }
            }
        }
        ext = if hits > 0 { far + 0.05 } else { 0.0 };
    }
    ed.ext.insert(key, ext);
    ext
}

/// bevelExt(ed, size, end): запас выреза за концом ребра
pub fn ext(ed: &mut Ed, size: f64, end_a: bool) -> f64 {
    if if end_a { ed.corner_a } else { ed.corner_b } {
        return -(size - 0.05);
    }
    if ed.concave {
        return concave_end_ext(ed, size, end_a);
    }
    if if end_a { ed.open_a } else { ed.open_b } { 2.0 * size + 1.0 } else { 0.02 }
}

/// buildPrismTris(loop, n, above, below)
fn build_prism(lp: &[V3], n: V3, above: f64, below: f64) -> Vec<Tri> {
    let top: Vec<V3> = lp.iter().map(|&p| adds(p, n, above)).collect();
    let bot: Vec<V3> = lp.iter().map(|&p| adds(p, n, -below)).collect();
    let mut out = ear_clip(&top);
    let rb: Vec<V3> = bot.iter().rev().copied().collect();
    out.extend(ear_clip(&rb));
    for i in 0..lp.len() {
        let j = (i + 1) % lp.len();
        out.push([bot[i], bot[j], top[j]]);
        out.push([bot[i], top[j], top[i]]);
    }
    out
}

/// capFan(cap, inner, e): торец веером от точки, лежащей на линии inner вдоль e;
/// None, если какой-то треугольник веера вывернут
fn cap_fan(cap: &[V3], inner: V3, e: V3) -> Option<Vec<Tri>> {
    let flat = |p: V3| { let d = sub(p, inner); length(adds(d, e, -dot(d, e))) };
    let s = (0..cap.len()).find(|&i| flat(cap[i]) < 1e-9)?;
    let n = cap.len();
    let mut out: Vec<Tri> = Vec::new();
    let mut sign = 0.0f64;
    for k in 1..n - 1 {
        let t = [cap[s], cap[(s + k) % n], cap[(s + k + 1) % n]];
        let a = dot(cross(sub(t[1], t[0]), sub(t[2], t[0])), e);
        if a.abs() < 1e-9 || a * sign < 0.0 {
            return None;
        }
        sign = a;
        out.push(t);
    }
    Some(out)
}

/// bevelPrism(ed, size, segs): тело выреза (или добавки) вдоль ребра
pub fn prism(ed: &mut Ed, size: f64, segs: usize) -> Result<Vec<Tri>, String> {
    let ma = ext(ed, size, true);
    let mb = ext(ed, size, false);
    let p0 = adds(ed.a, ed.e, -ma);
    let mut lp = profile(ed, p0, size, segs).1;
    let mut nw = [0.0f64; 3];
    for i in 0..lp.len() {
        let (a, b) = (lp[i], lp[(i + 1) % lp.len()]);
        nw[0] += (a[1] - b[1]) * (a[2] + b[2]);
        nw[1] += (a[2] - b[2]) * (a[0] + b[0]);
        nw[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let inner = *lp.last().unwrap();
    if dot(nw, ed.e) < 0.0 {
        lp.reverse();
    }
    if ed.l + ma + mb < 0.1 {
        return Err("size is too big for a ball corner on this edge".into());
    }
    let l = ed.l + ma + mb;
    let pla: Vec<Plane> = if !ed.corner_a && (ed.concave || !ed.open_a) { ed.planes_a.clone() } else { Vec::new() };
    let plb: Vec<Plane> = if !ed.corner_b && (ed.concave || !ed.open_b) { ed.planes_b.clone() } else { Vec::new() };
    if pla.is_empty() && plb.is_empty() {
        return Ok(build_prism(&lp, ed.e, l, 0.0));
    }
    let e = ed.e;
    let t_at = |q: V3, pl: &Plane| {
        let en = dot(e, pl.n);
        let inset = if en.abs() < 0.999 { 0.1 } else { 0.0 };
        (dot(sub(pl.p, q), pl.n) - inset) / en
    };
    let t_at_in = |q: V3, pl: &Plane| {
        let en = dot(e, pl.n);
        let inset = if en.abs() < 0.999 { -0.02 } else { 0.0 };
        (dot(sub(pl.p, q), pl.n) - inset) / en
    };
    let fmax = |a: f64, b: f64| if a.is_nan() || b.is_nan() { f64::NAN } else if a > b { a } else { b };
    let fmin = |a: f64, b: f64| if a.is_nan() || b.is_nan() { f64::NAN } else if a < b { a } else { b };
    let (mut bot, mut top) = (Vec::new(), Vec::new());
    for &q in &lp {
        let (mut t0, mut t1) = (0.0f64, l);
        if ed.concave {
            for pl in &pla {
                if dot(e, pl.n) < -1e-6 {
                    t0 = fmax(t0, t_at(q, pl));
                }
            }
            for pl in &plb {
                if dot(e, pl.n) > 1e-6 {
                    t1 = fmin(t1, t_at(q, pl));
                }
            }
        } else {
            let (mut a, mut b) = (f64::NEG_INFINITY, f64::INFINITY);
            for pl in &pla {
                if dot(e, pl.n) > 1e-6 {
                    a = fmax(a, t_at_in(q, pl));
                }
            }
            for pl in &plb {
                if dot(e, pl.n) < -1e-6 {
                    b = fmin(b, t_at_in(q, pl));
                }
            }
            if a > f64::NEG_INFINITY {
                t0 = a;
            }
            if b < f64::INFINITY {
                t1 = b;
            }
        }
        if t1 < t0 + 0.01 {
            t1 = t0 + 0.01;
        }
        bot.push(adds(q, e, t0));
        top.push(adds(q, e, t1));
    }
    // торец, срезанный двумя гранями, не плоский: веер от внутреннего угла,
    // иначе диагональ поперёк излома оставляет тонкий рог
    let mut out = Vec::new();
    let rb: Vec<V3> = bot.iter().rev().copied().collect();
    for (cap, planes) in [(&top, &plb), (&rb, &pla)] {
        let k = if ed.concave && planes.len() > 1 { cap_fan(cap, inner, e) } else { None };
        out.extend(k.unwrap_or_else(|| ear_clip(cap)));
    }
    for i in 0..lp.len() {
        let j = (i + 1) % lp.len();
        out.push([bot[i], bot[j], top[j]]);
        out.push([bot[i], top[j], top[i]]);
    }
    Ok(out)
}

fn push_oriented(tris: &mut Vec<Tri>, a: V3, b: V3, q: V3, out: V3) {
    let nn = cross(sub(b, a), sub(q, a));
    if dot(nn, nn) < 1e-14 {
        return;
    }
    tris.push(if dot(nn, out) >= 0.0 { [a, b, q] } else { [a, q, b] });
}

/// cornerBallTris: куб [−e, size]³ без шара радиуса size в углу
pub fn ball_tris(v: V3, d: [V3; 3], size: f64, segs: usize) -> Vec<Tri> {
    let n = segs.max(1);
    let (r, e) = (size, 0.05);
    let at3 = |s: [f64; 3]| adds(adds(adds(v, d[0], s[0]), d[1], s[1]), d[2], s[2]);
    let c = at3([r, r, r]);
    let mut tris = Vec::new();
    let sfn = |t: f64| js_sin(t * PI / (2.0 * n as f64));
    let g = |i0: usize, i1: usize| {
        let vv = [sfn(i0 as f64), sfn(i1 as f64), sfn((n - i0 - i1) as f64)];
        let l = zc_core::js_hypot3(vv[0], vv[1], vv[2]);
        at3([r - r * vv[0] / l, r - r * vv[1] / l, r - r * vv[2] / l])
    };
    let ball = |tris: &mut Vec<Tri>, a: V3, b: V3, q: V3| {
        let m = scale(add(add(a, b), q), 1.0 / 3.0);
        push_oriented(tris, a, b, q, sub(c, m));
    };
    for i in 0..n {
        let mut j = 0;
        while i + j < n {
            ball(&mut tris, g(i, j), g(i + 1, j), g(i, j + 1));
            if i + j < n - 1 {
                ball(&mut tris, g(i + 1, j), g(i + 1, j + 1), g(i, j + 1));
            }
            j += 1;
        }
    }
    for a in 0..3 {
        let (b, c2) = ((a + 1) % 3, (a + 2) % 3);
        let idx = |va: usize, vb: usize, vc: usize| {
            let mut t = [0usize; 3];
            t[a] = va;
            t[b] = vb;
            t[c2] = vc;
            g(t[0], t[1])
        };
        let pt = |sa: f64, sb: f64, sc: f64| {
            let mut t = [0.0f64; 3];
            t[a] = sa;
            t[b] = sb;
            t[c2] = sc;
            at3(t)
        };
        let mut ring = vec![pt(r, r, -e)];
        for m in 0..=n {
            ring.push(idx(0, m, n - m));
        }
        ring.push(pt(r, -e, r));
        let p0 = pt(r, -e, -e);
        for k in 0..ring.len() - 1 {
            push_oriented(&mut tris, p0, ring[k], ring[k + 1], d[a]);
        }
        let (q0, q1, q2, q3) = (pt(-e, -e, -e), pt(-e, r, -e), pt(-e, r, r), pt(-e, -e, r));
        let out = neg(d[a]);
        push_oriented(&mut tris, q0, q1, q2, out);
        push_oriented(&mut tris, q0, q2, q3, out);
    }
    tris
}

/// cornerTorusTris: кусок тора у стойки на полу
pub fn torus_tris(v0: V3, dc: V3, d1: V3, d2: V3, size: f64, segs: usize) -> Vec<Tri> {
    let n = segs.max(1);
    let (rc, r, e) = (size, size, 0.05);
    let a0 = adds(adds(v0, d1, rc), d2, rc);
    let (u, v, up) = (neg(d2), neg(d1), dc);
    let mut lp: Vec<[f64; 2]> = vec![[rc + r, -e]];
    for k in 0..=n {
        let f = k as f64 / n as f64 * PI / 2.0;
        lp.push([rc + r - r * js_sin(f), r - r * js_cos(f)]);
    }
    lp.push([rc - e, r]);
    lp.push([rc - e, -e]);
    let mut area2 = 0.0;
    for i in 0..lp.len() {
        let (a, b) = (lp[i], lp[(i + 1) % lp.len()]);
        area2 += a[0] * b[1] - b[0] * a[1];
    }
    if area2 < 0.0 {
        lp.reverse();
    }
    let radial = |th: f64| adds(scale(u, js_cos(th)), v, js_sin(th));
    let at3 = |rho: f64, h: f64, th: f64| adds(adds(a0, up, h), radial(th), rho);
    let mut tris = Vec::new();
    let rings: Vec<Vec<V3>> = (0..=n).map(|k| lp.iter().map(|&[rho, h]| at3(rho, h, k as f64 / n as f64 * PI / 2.0)).collect()).collect();
    for k in 0..n {
        let thm = (k as f64 + 0.5) / n as f64 * PI / 2.0;
        let (a, b) = (&rings[k], &rings[k + 1]);
        for i in 0..lp.len() {
            let j = (i + 1) % lp.len();
            let dr = lp[j][0] - lp[i][0];
            let dh = lp[j][1] - lp[i][1];
            let out = adds(scale(radial(thm), dh), up, -dr);
            push_oriented(&mut tris, a[i], a[j], b[j], out);
            push_oriented(&mut tris, a[i], b[j], b[i], out);
        }
    }
    for t in ear_clip(&rings[0]) {
        push_oriented(&mut tris, t[0], t[1], t[2], neg(v));
    }
    for t in ear_clip(&rings[n]) {
        push_oriented(&mut tris, t[0], t[1], t[2], neg(u));
    }
    tris
}

/// bevelFitMax(edges): сколько помещается на гранях (лучи по сетке pos)
pub fn fit_max(edges: &mut [Ed], pos: &[f32]) -> f64 {
    if edges.is_empty() {
        return f64::INFINITY;
    }
    corners(edges);
    let probe = Probe::new(pos);
    let on_face = |list: &[usize], p: V3, n: V3| -> bool {
        let o = adds(p, n, 0.02);
        match probe.hits_among(&mut list.iter().copied(), o, neg(n), 0.05, true).first() {
            Some(&(_, fi)) => dot(tri_normal_at(pos, fi), n) > 0.99,
            None => false,
        }
    };
    let mut max = f64::INFINITY;
    for ed in edges.iter() {
        let ends = (if ed.corner_a { 1 } else { 0 }) + (if ed.corner_b { 1 } else { 0 });
        if ends > 0 {
            max = max.min((ed.l - 0.1) / ends as f64 + 0.05);
        }
        for f in [0.2, 0.5, 0.8] {
            let m = adds(ed.a, ed.e, ed.l * f);
            // все пробы — не дальше max от точки; 2 мм — запас самого луча
            let list = probe.near(m, max.min(100.0).max(0.0) + 2.0);
            for (t, n) in [(ed.t1, ed.n1), (ed.t2, ed.n2)] {
                let (mut lo, mut hi) = (0.0f64, max.min(100.0));
                if on_face(&list, adds(m, t, hi), n) {
                    continue;
                }
                for _ in 0..16 {
                    let mid = (lo + hi) / 2.0;
                    if on_face(&list, adds(m, t, mid), n) {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                max = max.min(lo);
            }
        }
    }
    (max * 10.0 + 1e-6).floor() / 10.0
}

/// unturnCaps(pos, out, moved): треугольник, который сдвиг вершины вывернул,
/// меняет диагональ с соседом напротив этой вершины: (a b m) + (b a r) →
/// (a r m) + (r b m). Берётся, только если оба новых смотрят как сосед
fn unturn(pos: &[f32], out: &mut [f32], moved: &[usize]) {
    let nrm = |a: V3, b: V3, c: V3| cross(sub(b, a), sub(c, a));
    let of = |m: &[f32], o: usize| nrm(at(m, o), at(m, o + 3), at(m, o + 6));
    for &i in moved {
        let o = i - i % 9;
        let (n0, n1) = (of(pos, o), of(out, o));
        if dot(n0, n0) < 1e-18 || dot(n0, n1) >= 0.0 {
            continue;
        }
        let j = (i - o) / 3;
        let (a, b, m) = (at(out, o + (j + 1) % 3 * 3), at(out, o + (j + 2) % 3 * 3), at(out, i));
        'find: for u in (0..out.len()).step_by(9) {
            if u == o {
                continue;
            }
            for k in 0..3 {
                if at(out, u + k * 3) != b || at(out, u + (k + 1) % 3 * 3) != a {
                    continue;
                }
                let r = at(out, u + (k + 2) % 3 * 3);
                let nu = of(out, u);
                if dot(nrm(a, r, m), nu) > 0.0 && dot(nrm(r, b, m), nu) > 0.0 {
                    for (t, tri) in [(o, [a, r, m]), (u, [r, b, m])] {
                        for (c, p) in tri.iter().enumerate() {
                            for x in 0..3 {
                                out[t + c * 3 + x] = p[x] as f32;
                            }
                        }
                    }
                }
                break 'find;
            }
        }
    }
}

/// bevelFlushCaps: вершины косого торца вогнутой добавки — на саму плоскость
///
/// Сдвинутая вершина может перейти через диагональ соседней грани
/// (`unturn`): треугольник выворачивается, а загиб по `fold_kinds` не виден —
/// дальний угол большого соседа стоит от плоскости тонкого дальше 0.01 мм
/// (stress --wide pyramid 7600000000000, фаска 1.05 на шейке)
pub fn flush_caps(edges: &[Ed], size: f64, mesh: &[f32]) -> Option<Vec<f32>> {
    let pos = mesh.to_vec();
    let mut out = pos.clone();
    let mut moved: Vec<usize> = Vec::new();
    let mut moved_set = std::collections::HashSet::new();
    let mut planes: Vec<Plane> = Vec::new();
    for ed in edges {
        if !ed.concave {
            continue;
        }
        for end_a in [true, false] {
            if if end_a { ed.corner_a } else { ed.corner_b } {
                continue;
            }
            let ee = if end_a { ed.a } else { ed.b };
            for pl in if end_a { &ed.planes_a } else { &ed.planes_b } {
                let en = dot(ed.e, pl.n);
                if en.abs() >= 0.999 || en.abs() < 1e-3 {
                    continue;
                }
                if if end_a { en > -1e-6 } else { en < 1e-6 } {
                    continue;
                }
                planes.push(pl.clone());
                for i in (0..out.len()).step_by(3) {
                    if moved_set.contains(&i) {
                        continue;
                    }
                    let x = at(&out, i);
                    let sd = dot(sub(x, pl.p), pl.n);
                    if sd > -0.09 || sd < -0.115 {
                        continue;
                    }
                    let w = sub(x, ee);
                    let along = dot(w, ed.e);
                    if along.abs() > size * 3.0 + 1.0 {
                        continue;
                    }
                    if length(adds(w, ed.e, -along)) > size * 1.6 + 0.1 {
                        continue;
                    }
                    let t = -sd / en;
                    out[i] = (out[i] as f64 + ed.e[0] * t) as f32;
                    out[i + 1] = (out[i + 1] as f64 + ed.e[1] * t) as f32;
                    out[i + 2] = (out[i + 2] as f64 + ed.e[2] * t) as f32;
                    moved.push(i);
                    moved_set.insert(i);
                }
            }
        }
    }
    if moved.is_empty() {
        return None;
    }
    let mut anchors: Vec<V3> = Vec::new();
    for i in (0..pos.len()).step_by(3) {
        if moved_set.contains(&i) {
            continue;
        }
        let x = at(&pos, i);
        if planes.iter().any(|pl| dot(sub(x, pl.p), pl.n).abs() < 0.02) {
            anchors.push(x);
        }
    }
    for &i in &moved {
        let x = at(&out, i);
        let (mut best, mut bd) = (None, 0.03);
        for &a in &anchors {
            let d = dist(a, x);
            if d < bd {
                bd = d;
                best = Some(a);
            }
        }
        if let Some(b) = best {
            out[i] = b[0] as f32;
            out[i + 1] = b[1] as f32;
            out[i + 2] = b[2] as f32;
        }
    }
    unturn(&pos, &mut out, &moved);
    let h0 = crate::face::mesh_health(&pos);
    let mut m = out;
    let step = |m: &mut Vec<f32>, f: fn(&[f32]) -> Option<Vec<f32>>| {
        if let Some(x) = f(m) {
            *m = x;
        }
    };
    step(&mut m, zc_core::cleanup_mesh);
    step(&mut m, zc_core::heal_t_junctions);
    step(&mut m, zc_core::cleanup_mesh);
    let h1 = crate::face::mesh_health(&m);
    if h1.0 > h0.0 || h1.1 > h0.1 {
        return None;
    }
    Some(m)
}

/// с какого числа рёбер фаска идёт пачками, а не по одному ребру
const BATCH_FROM: usize = 32;

/// bevelBatches: ряд инструментов — пачками, пачка — одна булева. Габариты
/// в пачке не касаются; в более раннюю пачку ребро уходит, если не задевает
/// по пути пачек с другой операцией. На плите 850 рёбер, по одному каждый порядок шёл больше минуты
fn batches<'a>(list: &[&'a (Vec<Tri>, bool)]) -> Vec<Vec<&'a (Vec<Tri>, bool)>> {
    if list.len() < BATCH_FROM {
        return list.iter().map(|&t| vec![t]).collect();
    }
    let bb = |t: &[Tri]| {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for v in t.iter().flatten() {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k] - 0.01);
                hi[k] = hi[k].max(v[k] + 0.01);
            }
        }
        (lo, hi)
    };
    let mut out: Vec<Vec<&(Vec<Tri>, bool)>> = Vec::new();
    let mut boxes: Vec<Vec<(V3, V3)>> = Vec::new();
    for &t in list {
        let b = bb(&t.0);
        let apart = |x: &(V3, V3)| (0..3).any(|k| x.0[k] > b.1[k] || b.0[k] > x.1[k]);
        let mut to = None;
        for g in (0..out.len()).rev() {
            let free = boxes[g].iter().all(apart);
            if out[g][0].1 == t.1 {
                if free {
                    to = Some(g);
                }
            } else if !free {
                break;
            }
        }
        match to {
            Some(g) => {
                out[g].push(t);
                boxes[g].push(b);
            }
            None => {
                out.push(vec![t]);
                boxes.push(vec![b]);
            }
        }
    }
    out
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    /// ящик: для раскладки важен только габарит
    fn tool(x: f64, union: bool) -> (Vec<Tri>, bool) {
        (vec![[[x, 0.0, 0.0], [x + 1.0, 1.0, 0.0], [x, 0.0, 1.0]]], union)
    }
    #[test]
    fn touching_edges_go_to_different_batches_and_order_is_kept() {
        // 40 рёбер цепочкой (соседи касаются), за ними союз поверх первого
        // и вычитание поверх союза — оно обязано остаться после него
        let mut l: Vec<_> = (0..40).map(|i| tool(i as f64, false)).collect();
        l.push(tool(0.5, true));
        l.push(tool(0.2, false));
        l.push(tool(90.0, false));
        let out = batches(&l.iter().collect::<Vec<_>>());
        let at = |i: usize| out.iter().position(|p| p.iter().any(|t| std::ptr::eq(*t, &l[i]))).unwrap();
        assert_eq!(out.iter().map(|p| p.len()).sum::<usize>(), l.len());
        assert_eq!((at(0), at(1), at(2)), (0, 1, 0));
        assert_eq!((at(40), at(41), at(42)), (2, 3, 0));
        assert_eq!(batches(&l.iter().take(31).collect::<Vec<_>>()).len(), 31);
    }
}

/// bevelRoundCore: булевы инструментов в порядках orders; первый целый.
/// Ответ: (сетка, broken, номер порядка); Err — точная булева отказала
/// (во вкладке тогда считает BSP на странице). Рёбер от BATCH_FROM — отказ
/// бракует только этот порядок: запасной путь по одному ребру шёл бы часами
pub fn round_core(base: &[f32], tools: &[(Vec<Tri>, bool)], ctools: &[(Vec<Tri>, bool)], orders: &[Vec<usize>],
                  prot: &zc_core::Protect, lock: &zc_core::Lock) -> Result<(Vec<f32>, String, usize), ()> {
    let h0 = crate::face::mesh_health(base);
    let big = |t: &Tri| length(cross(sub(t[1], t[0]), sub(t[2], t[0]))) > 1e-6;
    let mut broken = String::new();
    let mut last = Vec::new();
    let many = tools.len() >= BATCH_FROM;
    // чистка крошек не вправе открыть тело: следующая булева его не примет
    let sift = |r: Vec<Tri>| {
        let f: Vec<Tri> = r.iter().filter(|t| big(t)).copied().collect();
        if many && f.len() < r.len() && crate::face::open_edges_of(&f) > 0 { r } else { f }
    };
    'order: for (oi, ord) in orders.iter().enumerate() {
        let mut body = crate::face::tris_of(base);
        let row: Vec<_> = ord.iter().map(|&i| &tools[i]).collect();
        for pack in batches(&row).into_iter().chain(batches(&ctools.iter().collect::<Vec<_>>())) {
            let op = if pack[0].1 { zc_core::Op::Union } else { zc_core::Op::Subtract };
            if pack.len() > 1 {
                let all: Vec<Tri> = pack.iter().flat_map(|t| t.0.iter().copied()).collect();
                if let Some(r) = crate::face::exact_bool(&body, &all, op) {
                    body = sift(r);
                    continue;
                }
            }
            for t in pack {
                match crate::face::exact_bool(&body, &t.0, op) {
                    Some(r) => body = sift(r),
                    None if many => {
                        broken = "the boolean refused".into();
                        last = base.to_vec();
                        continue 'order;
                    }
                    None => return Err(()),
                }
            }
        }
        let q = |x: f64| (crate::jsnum::js_round(x * 1000.0) / 1000.0) as f32;
        let mut arr = Vec::with_capacity(body.len() * 9);
        for t in &body {
            for v in t {
                arr.extend_from_slice(&[q(v[0]), q(v[1]), q(v[2])]);
            }
        }
        let m = zc_core::bevel_finish(&arr, prot, lock);
        let h1 = crate::face::mesh_health(&m);
        broken = if h1.0 > h0.0 || h1.1 > h0.1 {
            let mut w = Vec::new();
            if h1.0 > h0.0 {
                w.push(format!("{} open edges", h1.0 - h0.0));
            }
            if h1.1 > h0.1 {
                w.push(format!("{} edges on three faces", h1.1 - h0.1));
            }
            w.join(", ")
        } else {
            String::new()
        };
        if broken.is_empty() {
            return Ok((m, broken, oi));
        }
        last = m;
    }
    Ok((last, broken, orders.len() - 1))
}
