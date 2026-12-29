//! Оболочка (Shell) для документа без вкладки (doc.rs), бит в бит с app.js:
//! плоские грани (`planarPatches`), их контуры (`patchLoops`), многоугольник с
//! дырами в треугольники (`polygonWithHolesTris`) и внутреннее тело оболочки
//! (`shellInnerTris`: каждая грань сдвигается внутрь на толщину, вершина —
//! наименьшими квадратами по плоскостям вокруг, рёбра, развернувшиеся назад,
//! и самопересечения контура схлопываются).

use crate::solids::{cross, dot, length, normalize, sub, V3};
use std::collections::{HashMap, HashSet};
use zc_core::key_of;

type K = (i64, i64, i64);
type Tri = [V3; 3];

fn at(pos: &[f32], o: usize) -> V3 {
    [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64]
}
fn kp(pos: &[f32], o: usize) -> K {
    key_of(pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64)
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn mn(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a < b { a } else { b }
}
fn mx(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a > b { a } else { b }
}
fn basis(n: V3) -> (V3, V3) {
    let u = normalize(cross(if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] }, n));
    (u, cross(n, u))
}

pub struct Patch {
    pub tris: Vec<usize>,
    pub n: V3,
}

/// planarPatches(pos, tris): плоские грани; затравки — по убыванию площади
pub fn planar_patches(pos: &[f32], list: &[usize]) -> (HashMap<usize, usize>, Vec<Patch>) {
    let nrm = |t: usize| {
        let o = t * 9;
        let f = |k: usize| pos[o + k] as f64;
        cross([f(3) - f(0), f(4) - f(1), f(5) - f(2)], [f(6) - f(0), f(7) - f(1), f(8) - f(2)])
    };
    let ek = |t: usize, e: usize| {
        let (k1, k2) = (kp(pos, t * 9 + e * 3), kp(pos, t * 9 + ((e + 1) % 3) * 3));
        if k1 < k2 { (k1, k2) } else { (k2, k1) }
    };
    let mut edges: HashMap<(K, K), Vec<usize>> = HashMap::new();
    for &t in list {
        for e in 0..3 {
            edges.entry(ek(t, e)).or_default().push(t);
        }
    }
    let area: HashMap<usize, f64> = list.iter().map(|&t| (t, length(nrm(t)))).collect();
    let mut order = list.to_vec();
    order.sort_by(|a, b| area[b].partial_cmp(&area[a]).unwrap_or(std::cmp::Ordering::Equal));
    let mut patch_of: HashMap<usize, usize> = HashMap::new();
    let mut patches: Vec<Patch> = Vec::new();
    for seed in order {
        if patch_of.contains_key(&seed) {
            continue;
        }
        let n0 = nrm(seed);
        let id = patches.len();
        patches.push(Patch { tris: vec![seed], n: [0.0; 3] });
        patch_of.insert(seed, id);
        if length(n0) < 1e-9 {
            patches[id].n = [0.0, 0.0, 1.0];
            continue;
        }
        let n0 = normalize(n0);
        let d0 = n0[0] * pos[seed * 9] as f64 + n0[1] * pos[seed * 9 + 1] as f64 + n0[2] * pos[seed * 9 + 2] as f64;
        let on = |t: usize| {
            let n = nrm(t);
            let l = length(n);
            if l >= 1e-9 && dot(n, n0) / l < 0.9999 {
                return false;
            }
            for j in 0..3 {
                let o = t * 9 + j * 3;
                if (n0[0] * pos[o] as f64 + n0[1] * pos[o + 1] as f64 + n0[2] * pos[o + 2] as f64 - d0).abs() > 0.02 {
                    return false;
                }
            }
            true
        };
        let mut stack = vec![seed];
        while let Some(t) = stack.pop() {
            for e in 0..3 {
                for &u in &edges[&ek(t, e)] {
                    if !patch_of.contains_key(&u) && on(u) {
                        patch_of.insert(u, id);
                        patches[id].tris.push(u);
                        stack.push(u);
                    }
                }
            }
        }
        patches[id].n = n0;
    }
    (patch_of, patches)
}

/// patchLoops: контуры грани (ключ вершины, точка); None — контур касается себя
fn patch_loops(pos: &[f32], tris: &[usize]) -> Option<Vec<Vec<(K, V3)>>> {
    // Map с удалением: место ключа — по последней вставке
    struct D {
        a: K,
        b: K,
        o: usize,
        n: i64,
    }
    let mut slots: Vec<Option<D>> = Vec::new();
    let mut idx: HashMap<(K, K), usize> = HashMap::new();
    for &t in tris {
        for e in 0..3 {
            let (o1, o2) = (t * 9 + e * 3, t * 9 + ((e + 1) % 3) * 3);
            let (a, b) = (kp(pos, o1), kp(pos, o2));
            if a == b {
                continue;
            }
            if let Some(&i) = idx.get(&(b, a)) {
                let l = slots[i].as_mut().unwrap();
                l.n -= 1;
                if l.n == 0 {
                    slots[i] = None;
                    idx.remove(&(b, a));
                }
            } else if let Some(&i) = idx.get(&(a, b)) {
                slots[i].as_mut().unwrap().n += 1;
            } else {
                idx.insert((a, b), slots.len());
                slots.push(Some(D { a, b, o: o1, n: 1 }));
            }
        }
    }
    let mut order: Vec<K> = Vec::new();
    let mut next: HashMap<K, usize> = HashMap::new();
    for (i, s) in slots.iter().enumerate() {
        let Some(e) = s else { continue };
        if e.n != 1 || next.contains_key(&e.a) {
            return None;
        }
        next.insert(e.a, i);
        order.push(e.a);
    }
    let mut loops = Vec::new();
    let mut used: HashSet<K> = HashSet::new();
    for k0 in order {
        if used.contains(&k0) {
            continue;
        }
        let mut l = Vec::new();
        let mut k = k0;
        while !used.contains(&k) {
            let i = *next.get(&k)?;
            let e = slots[i].as_ref().unwrap();
            used.insert(k);
            l.push((k, at(pos, e.o)));
            k = e.b;
        }
        if k != k0 {
            return None;
        }
        loops.push(l);
    }
    Some(loops)
}

/// polygonWithHolesTris(outer, holes, n): (треугольники, want, got)
fn polygon_with_holes(outer: &[V3], holes: &[Vec<V3>], n: V3) -> Result<(Vec<Tri>, f64, f64), ()> {
    let (u, v) = basis(n);
    // точки — в общем списке; одинаковый номер = тот же объект во вкладке
    let mut pts: Vec<(V3, f64, f64)> = Vec::new();
    let mut p2 = |p: V3| {
        pts.push((p, dot(p, u), dot(p, v)));
        pts.len() - 1
    };
    let mut poly: Vec<usize> = outer.iter().map(|&p| p2(p)).collect();
    let mut hs: Vec<Vec<usize>> = holes.iter().map(|h| h.iter().map(|&p| p2(p)).collect()).collect();
    let maxx = |h: &Vec<usize>| h.iter().fold(f64::NEG_INFINITY, |m, &i| mx(m, pts[i].1));
    hs.sort_by(|a, b| maxx(b).partial_cmp(&maxx(a)).unwrap_or(std::cmp::Ordering::Equal));
    let x = |i: usize| pts[i].1;
    let y = |i: usize| pts[i].2;
    let o = |p: usize, q: usize, r: usize| (x(q) - x(p)) * (y(r) - y(p)) - (y(q) - y(p)) * (x(r) - x(p));
    let same = |p: usize, q: usize| (x(p) - x(q)).abs() < 1e-9 && (y(p) - y(q)).abs() < 1e-9;
    let cross_seg = |a: usize, b: usize, c: usize, d: usize| {
        if same(a, c) || same(a, d) || same(b, c) || same(b, d) {
            return false;
        }
        let (d1, d2, d3, d4) = (o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b));
        ((d1 > 1e-12 && d2 < -1e-12) || (d1 < -1e-12 && d2 > 1e-12)) && ((d3 > 1e-12 && d4 < -1e-12) || (d3 < -1e-12 && d4 > 1e-12))
    };
    for hi in 0..hs.len() {
        let h = hs[hi].clone();
        let mut mi = 0;
        for (i, &q) in h.iter().enumerate() {
            if x(q) > x(h[mi]) {
                mi = i;
            }
        }
        let m = h[mi];
        let mut cand: Vec<(usize, f64)> = poly.iter().enumerate().map(|(i, &q)| (i, (x(q) - x(m)) * (x(q) - x(m)) + (y(q) - y(m)) * (y(q) - y(m)))).collect();
        cand.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let mut segs: Vec<(usize, usize)> = (0..poly.len()).map(|i| (poly[i], poly[(i + 1) % poly.len()])).collect();
        for hj in &hs[hi..] {
            for i in 0..hj.len() {
                segs.push((hj[i], hj[(i + 1) % hj.len()]));
            }
        }
        let mut pick = None;
        for &(ci, _) in &cand {
            let q = poly[ci];
            if !segs.iter().any(|&(a, b)| cross_seg(m, q, a, b)) {
                pick = Some(ci);
                break;
            }
        }
        let pick = pick.ok_or(())?;
        let mut ring: Vec<usize> = h[mi..].iter().chain(h[..mi].iter()).copied().collect();
        ring.push(h[mi]);
        let mut np: Vec<usize> = poly[..=pick].to_vec();
        np.extend(ring);
        np.push(poly[pick]);
        np.extend_from_slice(&poly[pick + 1..]);
        poly = np;
    }
    let cr = |a: usize, b: usize, c: usize| (x(b) - x(a)) * (y(c) - y(a)) - (y(b) - y(a)) * (x(c) - x(a));
    let mut idx: Vec<usize> = (0..poly.len()).collect();
    let mut out: Vec<Tri> = Vec::new();
    for strict in [false, true] {
        let mut guard = (idx.len() * idx.len() + 10) as i64;
        while idx.len() > 3 {
            let go = guard > 0;
            guard -= 1;
            if !go {
                break;
            }
            let mut cut = false;
            let l = idx.len();
            for i in 0..l {
                let (a, b, c) = (poly[idx[(i + l - 1) % l]], poly[idx[i]], poly[idx[(i + 1) % l]]);
                if cr(a, b, c) <= 1e-12 {
                    continue;
                }
                let mut ok = true;
                for &j in &idx {
                    let q = poly[j];
                    if q == a || q == b || q == c || same(q, a) || same(q, b) || same(q, c) {
                        continue;
                    }
                    let e = if strict { 1e-12 } else { -1e-12 };
                    if cr(a, b, q) > e && cr(b, c, q) > e && cr(c, a, q) > e {
                        ok = false;
                        break;
                    }
                }
                if !ok {
                    continue;
                }
                out.push([pts[a].0, pts[b].0, pts[c].0]);
                idx.remove(i);
                cut = true;
                break;
            }
            if !cut {
                break;
            }
        }
        if idx.len() <= 3 {
            break;
        }
    }
    if idx.len() == 3 && cr(poly[idx[0]], poly[idx[1]], poly[idx[2]]) > 1e-12 {
        out.push([pts[poly[idx[0]]].0, pts[poly[idx[1]]].0, pts[poly[idx[2]]].0]);
    } else if idx.len() > 3 {
        return Err(());
    }
    let area2 = |l: &[V3]| {
        let mut s = 0.0;
        for i in 0..l.len() {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            let (ax, ay, bx, by) = (dot(a, u), dot(a, v), dot(b, u), dot(b, v));
            s += ax * by - bx * ay;
        }
        s
    };
    let want = holes.iter().fold(area2(outer), |s, h| s + area2(h));
    let got = out.iter().fold(0.0, |s, t| s + area2(t));
    Ok((out, want, got))
}

/// Насколько ребро должно уйти за чужую грань, чтобы это считалось
/// столкновением стенок, мм
const COLLIDE: f64 = 1e-3;

/// selfCross(tris): поверхность проходит сквозь себя — ребро, концы которого
/// лежат по разные стороны треугольника дальше `COLLIDE`, идёт через него.
/// Контуры граней полости проверены каждый в своей плоскости, а дно кармана
/// могло уйти за чужую стенку (stress --wide pyramid 16500000: на 1.2 мм).
pub fn self_cross(tris: &[Tri]) -> bool {
    let bx: Vec<[f64; 6]> = tris
        .iter()
        .map(|t| {
            let lo = |i: usize| mn(mn(t[0][i], t[1][i]), t[2][i]);
            let hi = |i: usize| mx(mx(t[0][i], t[1][i]), t[2][i]);
            [lo(0), hi(0), lo(1), hi(1), lo(2), hi(2)]
        })
        .collect();
    let through = |e: &Tri, t: &Tri| {
        let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        let l = length(n);
        if l < 1e-9 {
            return false;
        }
        let d = [dot(sub(e[0], t[0]), n) / l, dot(sub(e[1], t[0]), n) / l, dot(sub(e[2], t[0]), n) / l];
        (0..3).any(|i| {
            let (a, b, da, db) = (e[i], e[(i + 1) % 3], d[i], d[(i + 1) % 3]);
            if !((da > COLLIDE && db < -COLLIDE) || (da < -COLLIDE && db > COLLIDE)) {
                return false;
            }
            let x = add(a, scale(sub(b, a), da / (da - db)));
            (0..3).all(|j| dot(cross(sub(t[(j + 1) % 3], t[j]), sub(x, t[j])), n) >= 0.0)
        })
    };
    let mut ord: Vec<usize> = (0..tris.len()).collect();
    ord.sort_by(|&a, &b| bx[a][0].partial_cmp(&bx[b][0]).unwrap_or(std::cmp::Ordering::Equal));
    for (i, &a) in ord.iter().enumerate() {
        for &b in &ord[i + 1..] {
            let (p, q) = (&bx[a], &bx[b]);
            if q[0] > p[1] {
                break;
            }
            if p[3] < q[2] || q[3] < p[2] || p[5] < q[4] || q[5] < p[4] {
                continue;
            }
            if through(&tris[a], &tris[b]) || through(&tris[b], &tris[a]) {
                return true;
            }
        }
    }
    false
}

/// shellInnerTris(pos, tris, open, t, ext): внутреннее тело оболочки
pub fn inner_tris(pos: &[f32], tris: &[usize], open: &[usize], t: f64, ext: f64) -> Result<Vec<Tri>, String> {
    let open_set: HashSet<usize> = open.iter().copied().collect();
    let (patch_of, patches) = planar_patches(pos, tris);
    let goal: Vec<f64> = patches.iter().map(|p| if p.tris.iter().any(|x| open_set.contains(x)) { ext } else { -t }).collect();
    let mut vidx: HashMap<K, usize> = HashMap::new();
    let mut vp: Vec<V3> = Vec::new();
    // плоскости вокруг вершины с весом по углу (Map: порядок добавления)
    let mut vpl: Vec<Vec<(usize, f64)>> = Vec::new();
    for &tr in tris {
        let o = tr * 9;
        let p = [at(pos, o), at(pos, o + 3), at(pos, o + 6)];
        let id = patch_of[&tr];
        for j in 0..3 {
            let k = kp(pos, o + j * 3);
            let vi = *vidx.entry(k).or_insert_with(|| {
                vp.push(p[j]);
                vpl.push(Vec::new());
                vp.len() - 1
            });
            // angleTo
            let (a, b) = (sub(p[(j + 1) % 3], p[j]), sub(p[(j + 2) % 3], p[j]));
            let den = (dot(a, a) * dot(b, b)).sqrt();
            let w = if den == 0.0 { std::f64::consts::PI / 2.0 } else { zc_core::jsmath::js_acos((-1f64).max(1f64.min(dot(a, b) / den))) };
            if w > 1e-6 {
                match vpl[vi].iter_mut().find(|e| e.0 == id) {
                    Some(e) => e.1 += w,
                    None => vpl[vi].push((id, w)),
                }
            }
        }
    }
    let plane_d: Vec<f64> = patches
        .iter()
        .map(|p| {
            let o = p.tris[0] * 9;
            p.n[0] * pos[o] as f64 + p.n[1] * pos[o + 1] as f64 + p.n[2] * pos[o + 2] as f64
        })
        .collect();
    let mut parent: Vec<usize> = (0..vp.len()).collect();
    fn find(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let loops_of: Vec<Option<Vec<Vec<usize>>>> =
        patches.iter().map(|p| patch_loops(pos, &p.tris).map(|ls| ls.iter().map(|l| l.iter().map(|x| vidx[&x.0]).collect()).collect())).collect();
    let mut gone = vec![false; patches.len()];
    let loop_area = |l: &[V3], n: V3| {
        let mut c = [0.0f64; 3];
        for i in 0..l.len() {
            c = add(c, cross(l[i], l[(i + 1) % l.len()]));
        }
        dot(c, n) / 2.0
    };
    let outer_of: Vec<i64> = patches
        .iter()
        .enumerate()
        .map(|(id, p)| {
            let Some(ls) = &loops_of[id] else { return -1 };
            let (mut best, mut ba) = (0i64, f64::NEG_INFINITY);
            for (i, l) in ls.iter().enumerate() {
                let a = loop_area(&l.iter().map(|&vi| vp[vi]).collect::<Vec<_>>(), p.n);
                if a > ba {
                    ba = a;
                    best = i as i64;
                }
            }
            best
        })
        .collect();
    let ts = crate::agent::Json::Num(t).dump();
    let too_thick = || format!("the wall of {ts} mm does not fit here — a thin part or a sharp inner corner (a narrow V needs up to 10 walls of room) collides with another wall");
    let group_loop = |parent: &mut [usize], l: &[usize]| {
        let mut out: Vec<usize> = Vec::new();
        for &vi in l {
            let g = find(parent, vi);
            if out.last() != Some(&g) {
                out.push(g);
            }
        }
        while out.len() > 1 && out[0] == *out.last().unwrap() {
            out.pop();
        }
        out
    };
    let mut xs: HashMap<usize, V3> = HashMap::new();
    let mut iter = 0;
    loop {
        if iter > 400 {
            return Err(too_thick());
        }
        iter += 1;
        // updateGone
        for id in 0..patches.len() {
            if !gone[id] {
                if let Some(ls) = &loops_of[id] {
                    if group_loop(&mut parent, &ls[outer_of[id] as usize]).len() < 3 {
                        gone[id] = true;
                    }
                }
            }
        }
        // solve
        {
            let mut acc_order: Vec<usize> = Vec::new();
            let mut acc: HashMap<usize, (V3, usize, Vec<(usize, f64)>)> = HashMap::new();
            for i in 0..vp.len() {
                let g = find(&mut parent, i);
                let a = acc.entry(g).or_insert_with(|| {
                    acc_order.push(g);
                    ([0.0; 3], 0, Vec::new())
                });
                a.0 = add(a.0, vp[i]);
                a.1 += 1;
                for &(id, w) in &vpl[i] {
                    if !gone[id] {
                        match a.2.iter_mut().find(|e| e.0 == id) {
                            Some(e) => e.1 += w,
                            None => a.2.push((id, w)),
                        }
                    }
                }
            }
            xs.clear();
            for g in acc_order {
                let a = &acc[&g];
                let x0 = scale(a.0, 1.0 / a.1 as f64);
                let (mut a00, mut a01, mut a02, mut a11, mut a12, mut a22, mut r0, mut r1, mut r2, mut tw) = (0.0f64, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
                for &(id, w) in &a.2 {
                    let n = patches[id].n;
                    let b = plane_d[id] + goal[id] - dot(n, x0);
                    a00 += w * n[0] * n[0];
                    a01 += w * n[0] * n[1];
                    a02 += w * n[0] * n[2];
                    a11 += w * n[1] * n[1];
                    a12 += w * n[1] * n[2];
                    a22 += w * n[2] * n[2];
                    r0 += w * b * n[0];
                    r1 += w * b * n[1];
                    r2 += w * b * n[2];
                    tw += w;
                }
                if !(tw > 0.0) {
                    xs.insert(g, x0);
                    continue;
                }
                let lam = 1e-9 * tw;
                // Matrix3.set(…) — по строкам; элементы по столбцам (симметрична)
                let te = [a00 + lam, a01, a02, a01, a11 + lam, a12, a02, a12, a22 + lam];
                let det = {
                    let (e, n_, i, r, s, a_, o, l, c) = (te[0], te[1], te[2], te[3], te[4], te[5], te[6], te[7], te[8]);
                    e * s * c - e * a_ * l - n_ * r * c + n_ * a_ * o + i * r * l - i * s * o
                };
                if det.abs() < 1e-30 {
                    return Err("cannot offset a vertex".into());
                }
                let inv = {
                    let (e, n_, i, r, s, a_, o, l, c) = (te[0], te[1], te[2], te[3], te[4], te[5], te[6], te[7], te[8]);
                    let h = c * s - a_ * l;
                    let u = a_ * o - c * r;
                    let d = l * r - s * o;
                    let p = e * h + n_ * u + i * d;
                    if p == 0.0 {
                        [0.0; 9]
                    } else {
                        let m = 1.0 / p;
                        [h * m, (i * l - c * n_) * m, (a_ * n_ - i * s) * m, u * m, (c * e - i * o) * m, (i * r - a_ * e) * m, d * m, (n_ * o - l * e) * m, (s * e - n_ * r) * m]
                    }
                };
                let d = [inv[0] * r0 + inv[3] * r1 + inv[6] * r2, inv[1] * r0 + inv[4] * r1 + inv[7] * r2, inv[2] * r0 + inv[5] * r1 + inv[8] * r2];
                if length(d) > 60.0 * mx(t, ext) {
                    return Err(format!("the wall of {ts} mm does not fit into a sharp corner here"));
                }
                xs.insert(g, add(x0, d));
            }
        }
        let mut changed = false;
        for id in 0..patches.len() {
            if gone[id] {
                continue;
            }
            let Some(ls) = loops_of[id].clone() else { continue };
            for (li, lp) in ls.iter().enumerate() {
                let gl = group_loop(&mut parent, lp);
                if gl.len() < 3 {
                    if li as i64 == outer_of[id] {
                        gone[id] = true;
                        changed = true;
                        break;
                    }
                    continue;
                }
                let mut orig_order: Vec<usize> = Vec::new();
                let mut orig: HashMap<usize, (V3, usize)> = HashMap::new();
                for &vi in lp {
                    let g = find(&mut parent, vi);
                    match orig.get_mut(&g) {
                        Some(e) => {
                            e.0 = add(e.0, vp[vi]);
                            e.1 += 1;
                        }
                        None => {
                            orig.insert(g, (vp[vi], 1));
                            orig_order.push(g);
                        }
                    }
                }
                let mut merged = false;
                for i in 0..gl.len() {
                    let (a, b) = (gl[i], gl[(i + 1) % gl.len()]);
                    let oa = scale(orig[&a].0, 1.0 / orig[&a].1 as f64);
                    let ob = scale(orig[&b].0, 1.0 / orig[&b].1 as f64);
                    let e0 = sub(ob, oa);
                    let e1 = sub(xs[&b], xs[&a]);
                    if dot(e0, e1) < 0.0 {
                        let (fa, fb) = (find(&mut parent, a), find(&mut parent, b));
                        parent[fa] = fb;
                        changed = true;
                        merged = true;
                    }
                }
                if merged {
                    continue;
                }
                let n = patches[id].n;
                let (u, v) = basis(n);
                let q: Vec<[f64; 2]> = gl.iter().map(|g| [dot(xs[g], u), dot(xs[g], v)]).collect();
                let m = gl.len();
                let o = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
                let bx: Vec<[f64; 4]> = (0..m)
                    .map(|i| {
                        let (p, qq) = (q[i], q[(i + 1) % m]);
                        [mn(p[0], qq[0]), mx(p[0], qq[0]), mn(p[1], qq[1]), mx(p[1], qq[1])]
                    })
                    .collect();
                let reach = 8.0 * mx(t, ext);
                let chain_of = |i: usize, j: usize| -> Vec<usize> {
                    if (j - i) <= m - (j - i) {
                        gl[i + 1..j + 1].to_vec()
                    } else {
                        gl[j + 1..].iter().chain(gl[..i + 1].iter()).copied().collect()
                    }
                };
                let mut hit = None;
                'outer: for i in 0..m {
                    for j in i + 2..m {
                        if i == 0 && j == m - 1 {
                            continue;
                        }
                        if bx[i][1] < bx[j][0] || bx[j][1] < bx[i][0] || bx[i][3] < bx[j][2] || bx[j][3] < bx[i][2] {
                            continue;
                        }
                        let (a, b, c, dd) = (q[i], q[(i + 1) % m], q[j], q[(j + 1) % m]);
                        let (d1, d2, d3, d4, e) = (o(a, b, c), o(a, b, dd), o(c, dd, a), o(c, dd, b), 1e-12);
                        if ((d1 > e && d2 < -e) || (d1 < -e && d2 > e)) && ((d3 > e && d4 < -e) || (d3 < -e && d4 > e)) {
                            let ch = chain_of(i, j);
                            // small(ch)
                            let small = {
                                if ch.len() as f64 > 3f64.max(m as f64 / 3.0) {
                                    false
                                } else {
                                    let mut pts = Vec::new();
                                    for &vi in lp {
                                        if ch.contains(&find(&mut parent, vi)) {
                                            pts.push(vp[vi]);
                                        }
                                    }
                                    pts.iter().all(|a| pts.iter().all(|b| !(length(sub(*a, *b)) > reach)))
                                }
                            };
                            if small {
                                hit = Some((i, j));
                                break 'outer;
                            }
                        }
                    }
                }
                if let Some((i, j)) = hit {
                    let ch = chain_of(i, j);
                    for &g in &ch {
                        let (fg, f0) = (find(&mut parent, g), find(&mut parent, ch[0]));
                        parent[fg] = f0;
                    }
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let mut out: Vec<Tri> = Vec::new();
    for id in 0..patches.len() {
        if gone[id] {
            continue;
        }
        let p = &patches[id];
        let n = p.n;
        let Some(ls) = &loops_of[id] else {
            for &tr in &p.tris {
                let o = tr * 9;
                let q: Vec<V3> = (0..3).map(|j| {
                    let g = find(&mut parent, vidx[&kp(pos, o + j * 3)]);
                    xs[&g]
                }).collect();
                let m = cross(sub(q[1], q[0]), sub(q[2], q[0]));
                if length(m) < 1e-9 {
                    continue;
                }
                if dot(m, n) < 0.0 {
                    return Err(too_thick());
                }
                out.push([q[0], q[1], q[2]]);
            }
            continue;
        };
        let orig: Vec<f64> = ls.iter().map(|l| loop_area(&l.iter().map(|&vi| vp[vi]).collect::<Vec<_>>(), n)).collect();
        let gls: Vec<Vec<usize>> = ls.iter().map(|l| group_loop(&mut parent, l)).collect();
        let shifted: Vec<Vec<V3>> = gls.iter().map(|gl| gl.iter().map(|g| xs[g]).collect()).collect();
        let oi = outer_of[id] as usize;
        let mut holes: Vec<usize> = Vec::new();
        let mut skip = false;
        for i in 0..gls.len() {
            let sa = if gls[i].len() >= 3 { loop_area(&shifted[i], n) } else { 0.0 };
            if i == oi {
                if gls[i].len() < 3 || sa.abs() < 1e-9 {
                    skip = true;
                    break;
                }
                if sa < 0.0 {
                    return Err(too_thick());
                }
            } else {
                if orig[i] > 0.0 {
                    return Err("a face has two outer outlines".into());
                }
                if gls[i].len() < 3 || sa.abs() < 1e-9 {
                    continue;
                }
                if sa > 0.0 {
                    return Err(too_thick());
                }
                holes.push(i);
            }
        }
        if skip {
            continue;
        }
        {
            let (u, v) = basis(n);
            struct Ed2 {
                a2: [f64; 2],
                b2: [f64; 2],
                ga: usize,
                gb: usize,
                x0: f64,
                x1: f64,
                y0: f64,
                y1: f64,
            }
            let mut es: Vec<Ed2> = Vec::new();
            for &li in std::iter::once(&oi).chain(holes.iter()) {
                let gl = &gls[li];
                for i in 0..gl.len() {
                    let (ga, gb) = (gl[i], gl[(i + 1) % gl.len()]);
                    let (a, b) = (xs[&ga], xs[&gb]);
                    let (a2, b2) = ([dot(a, u), dot(a, v)], [dot(b, u), dot(b, v)]);
                    es.push(Ed2 { a2, b2, ga, gb, x0: mn(a2[0], b2[0]), x1: mx(a2[0], b2[0]), y0: mn(a2[1], b2[1]), y1: mx(a2[1], b2[1]) });
                }
            }
            es.sort_by(|p, q| p.x0.partial_cmp(&q.x0).unwrap_or(std::cmp::Ordering::Equal));
            let o = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
            let e = 1e-12;
            for i in 0..es.len() {
                let mut j = i + 1;
                while j < es.len() && es[j].x0 <= es[i].x1 {
                    let (pp, qq) = (&es[i], &es[j]);
                    j += 1;
                    if pp.y1 < qq.y0 || qq.y1 < pp.y0 {
                        continue;
                    }
                    if pp.ga == qq.ga || pp.ga == qq.gb || pp.gb == qq.ga || pp.gb == qq.gb {
                        continue;
                    }
                    let (d1, d2, d3, d4) = (o(pp.a2, pp.b2, qq.a2), o(pp.a2, pp.b2, qq.b2), o(qq.a2, qq.b2, pp.a2), o(qq.a2, qq.b2, pp.b2));
                    if ((d1 > e && d2 < -e) || (d1 < -e && d2 > e)) && ((d3 > e && d4 < -e) || (d3 < -e && d4 > e)) {
                        return Err(too_thick());
                    }
                }
            }
        }
        let hl: Vec<Vec<V3>> = holes.iter().map(|&i| shifted[i].clone()).collect();
        let (tris2, want, got) = polygon_with_holes(&shifted[oi], &hl, n).map_err(|_| too_thick())?;
        if (got - want).abs() > 1e-6f64.max(want.abs() * 0.002) {
            return Err(too_thick());
        }
        out.extend(tris2);
    }
    let mut vol = 0.0;
    for [p, q, r] in &out {
        vol += dot(*p, cross(*q, *r)) / 6.0;
    }
    if !(vol > 1e-3) {
        return Err(format!("the wall of {ts} mm is thicker than half of the body — no room inside"));
    }
    if self_cross(&out) {
        return Err(too_thick());
    }
    Ok(out)
}
