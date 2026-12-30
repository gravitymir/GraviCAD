//! Грани и выдавливание для документа без вкладки (doc.rs), бит в бит с
//! app.js: область грани (`facePatchAt` — заливка по смежности до линий и
//! рёбер, добор через Т-стыки, уточнение плоскости), её площадь, лист
//! (`patchIsSheet`, `sheetTrisOf`), контур (`patchOutlineLoop`), призма над
//! областью (`buildPatchPrismRange`), замкнутые части (`splitClosedParts`),
//! точная булева с проверками (`exactBool`), проверки чистоты
//! (`countBoundaryEdges`, `meshHealthOf`) и «точка внутри тела» лучом
//! (`exPointInside` — `Mesh.raycast` three.js, повторён до мелочей).

use crate::sketch::Guide;
use crate::solids::{adds, cross, dot, length, normalize, sub, V3};
use std::collections::{HashMap, HashSet};
use zc_core::{js_hypot2, js_hypot3, key_of};

pub type K = (i64, i64, i64);

#[inline]
fn at(pos: &[f32], o: usize) -> V3 {
    [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64]
}
#[inline]
fn key_at(pos: &[f32], o: usize) -> K {
    key_of(pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64)
}
#[inline]
fn ek(a: K, b: K) -> (K, K) {
    if a <= b { (a, b) } else { (b, a) }
}
fn mn(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a < b { a } else { b }
}
fn mx(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a > b { a } else { b }
}

/// segCross2: 2D-отрезки ab и cd пересекаются (строго)
fn seg_cross2(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let o = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    let (o1, o2, o3, o4) = (o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b));
    ((o1 > 0.0) != (o2 > 0.0)) && ((o3 > 0.0) != (o4 > 0.0))
}

/// ребро (по ключам) → треугольники
pub type EdgeAdj = HashMap<(K, K), Vec<usize>>;

/// edgeAdjacency: ребро (по ключам) → треугольники
pub fn edge_adjacency(pos: &[f32]) -> EdgeAdj {
    let mut m: HashMap<(K, K), Vec<usize>> = HashMap::new();
    for t in 0..pos.len() / 9 {
        for e in 0..3 {
            m.entry(ek(key_at(pos, t * 9 + e * 3), key_at(pos, t * 9 + ((e + 1) % 3) * 3))).or_default().push(t);
        }
    }
    m
}

/// упорядоченное множество (Set JS: порядок добавления)
struct OSet {
    has: HashSet<usize>,
    list: Vec<usize>,
}
impl OSet {
    fn add(&mut self, t: usize) {
        if self.has.insert(t) {
            self.list.push(t);
        }
    }
}

pub struct Patch {
    pub tris: Vec<usize>,
    pub normal: V3,
}

struct Cut {
    a: [f64; 2],
    b: [f64; 2],
    no_ext: bool,
}

/// facePatchAt(tri): связная копланарная область вокруг треугольника
pub fn face_patch_at(pos: &[f32], guides: &[Guide], tri: usize) -> Patch {
    face_patch_with(pos, guides, &edge_adjacency(pos), tri)
}

/// То же по готовой карте рёбер этой сетки. Карта — вся сетка, и дороже
/// самой заливки: кто ищет много граней подряд (краски), строит её один раз
pub fn face_patch_with(pos: &[f32], guides: &[Guide], eadj: &EdgeAdj, tri: usize) -> Patch {
    patch_rec(pos, guides, eadj, tri, false, None)
}

fn patch_rec(pos: &[f32], guides: &[Guide], eadj: &EdgeAdj, tri: usize, reseeded: bool, plane: Option<(V3, f64, u32)>) -> Patch {
    if !reseeded {
        let o = tri * 9;
        let (a, b, c) = (at(pos, o), at(pos, o + 3), at(pos, o + 6));
        let lmax = mx(mx(length(sub(a, b)), length(sub(b, c))), length(sub(c, a)));
        let alt = length(cross(sub(b, a), sub(c, a))) / mx(lmax, 1e-9);
        if alt < 0.1 {
            let first = patch_rec(pos, guides, eadj, tri, true, None);
            let (mut big, mut big_a) = (None, 0.0);
            for &t in &first.tris {
                let q = t * 9;
                let ar = length(cross(
                    [pos[q + 3] as f64 - pos[q] as f64, pos[q + 4] as f64 - pos[q + 1] as f64, pos[q + 5] as f64 - pos[q + 2] as f64],
                    [pos[q + 6] as f64 - pos[q] as f64, pos[q + 7] as f64 - pos[q + 1] as f64, pos[q + 8] as f64 - pos[q + 2] as f64],
                ));
                if ar > big_a {
                    big_a = ar;
                    big = Some(t);
                }
            }
            let Some(big) = big.filter(|&b| b != tri) else { return first };
            let again = patch_rec(pos, guides, eadj, big, true, None);
            return if again.tris.contains(&tri) { again } else { first };
        }
    }
    let tn = |t: usize| crate::solids::tri_normal(pos, t);
    let (n0, d0) = match plane {
        Some((n, d, _)) => (n, d),
        None => {
            let n = tn(tri);
            (n, n[0] * pos[tri * 9] as f64 + n[1] * pos[tri * 9 + 1] as f64 + n[2] * pos[tri * 9 + 2] as f64)
        }
    };
    let u = normalize(cross(if n0[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }, n0));
    let v = cross(n0, u);
    let to2 = |x: f64, y: f64, z: f64| [x * u[0] + y * u[1] + z * u[2], x * v[0] + y * v[1] + z * v[2]];
    let in_plane = |p: V3| (p[0] * n0[0] + p[1] * n0[1] + p[2] * n0[2] - d0).abs() < 0.1;
    let cuts: Vec<Cut> = guides
        .iter()
        .filter(|g| in_plane(g.a) && in_plane(g.b))
        .map(|g| {
            let a = to2(g.a[0], g.a[1], g.a[2]);
            let b = to2(g.b[0], g.b[1], g.b[2]);
            if g.no_ext || g.curve != 0.0 {
                return Cut { a, b, no_ext: true };
            }
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l = js_hypot2(dx, dy);
            let l = if l == 0.0 || l.is_nan() { 1.0 } else { l };
            let (ex, ey) = (dx / l, dy / l);
            Cut { a: [a[0] - ex, a[1] - ey], b: [b[0] + ex, b[1] + ey], no_ext: false }
        })
        .collect();
    let mid_on_cut = |a2: [f64; 2], b2: [f64; 2], cut: &Cut| -> bool {
        let (ax, ay) = (cut.a[0], cut.a[1]);
        let (dx, dy) = (cut.b[0] - ax, cut.b[1] - ay);
        let l = js_hypot2(dx, dy);
        if l < 1e-9 {
            return false;
        }
        let (ux, uy) = (dx / l, dy / l);
        if ((a2[0] - ax) * uy - (a2[1] - ay) * ux).abs() > 0.01 {
            return false;
        }
        if ((b2[0] - ax) * uy - (b2[1] - ay) * ux).abs() > 0.01 {
            return false;
        }
        let mut ta = (a2[0] - ax) * ux + (a2[1] - ay) * uy;
        let mut tb = (b2[0] - ax) * ux + (b2[1] - ay) * uy;
        if ta > tb {
            std::mem::swap(&mut ta, &mut tb);
        }
        let e_len = tb - ta;
        mn(tb, l) - mx(ta, 0.0) > mn(0.04, e_len * 0.45)
    };
    let tri_count = pos.len() / 9;
    let cent2 = |t: usize| {
        let o = t * 9;
        let f = |i: usize| pos[o + i] as f64;
        to2((f(0) + f(3) + f(6)) / 3.0, (f(1) + f(4) + f(7)) / 3.0, (f(2) + f(5) + f(8)) / 3.0)
    };
    let plane_d = |o: usize| n0[0] * pos[o] as f64 + n0[1] * pos[o + 1] as f64 + n0[2] * pos[o + 2] as f64;
    let sliver_in_plane = |t: usize| {
        let o = t * 9;
        for j in 0..3 {
            if (plane_d(o + j * 3) - d0).abs() > 0.02 {
                return false;
            }
        }
        let f = |i: usize| pos[o + i] as f64;
        let (ux, uy, uz) = (f(3) - f(0), f(4) - f(1), f(5) - f(2));
        let (vx, vy, vz) = (f(6) - f(0), f(7) - f(1), f(8) - f(2));
        let (wx, wy, wz) = (f(6) - f(3), f(7) - f(4), f(8) - f(5));
        let lmax = mx(mx(js_hypot3(ux, uy, uz), js_hypot3(vx, vy, vz)), js_hypot3(wx, wy, wz));
        js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx) / mx(lmax, 1e-9) < 0.1
    };
    let off_plane = |t2: usize| dot(tn(t2), n0) < 0.999 && !sliver_in_plane(t2);
    let crosses_cut = |a2: [f64; 2], b2: [f64; 2], ct: [f64; 2], c2: [f64; 2]| {
        cuts.iter().any(|cut| if cut.no_ext { mid_on_cut(a2, b2, cut) } else { seg_cross2(ct, c2, cut.a, cut.b) })
    };
    let mut set = OSet { has: HashSet::new(), list: Vec::new() };
    set.add(tri);
    let mut queue = vec![tri];
    let flood = |set: &mut OSet, queue: &mut Vec<usize>| {
        while let Some(t) = queue.pop() {
            let ct = cent2(t);
            for e in 0..3 {
                let (o1, o2) = (t * 9 + e * 3, t * 9 + ((e + 1) % 3) * 3);
                let key = ek(key_at(pos, o1), key_at(pos, o2));
                let empty = Vec::new();
                let adj = eadj.get(&key).unwrap_or(&empty);
                if adj.len() > 2 && adj.iter().any(|&t2| off_plane(t2)) {
                    continue;
                }
                for &t2 in adj {
                    if set.has.contains(&t2) {
                        continue;
                    }
                    if off_plane(t2) {
                        continue;
                    }
                    if (plane_d(t2 * 9) - d0).abs() > 0.02 {
                        continue;
                    }
                    if !cuts.is_empty() {
                        let a2 = to2(pos[o1] as f64, pos[o1 + 1] as f64, pos[o1 + 2] as f64);
                        let b2 = to2(pos[o2] as f64, pos[o2 + 1] as f64, pos[o2 + 2] as f64);
                        let c2 = cent2(t2);
                        if crosses_cut(a2, b2, ct, c2) {
                            continue;
                        }
                    }
                    set.add(t2);
                    queue.push(t2);
                }
            }
        }
    };
    flood(&mut set, &mut queue);
    // Т-стыки: добор треугольников плоскости, чья сторона лежит на стороне области
    struct Ed {
        a: [f64; 2],
        b: [f64; 2],
        x0: f64,
        x1: f64,
        y0: f64,
        y1: f64,
    }
    let mut plane_tris: Option<Vec<(usize, Vec<Ed>)>> = None;
    for _pass in 0..40 {
        if plane_tris.is_none() {
            let mut list = Vec::new();
            for t in 0..tri_count {
                if set.has.contains(&t) {
                    continue;
                }
                let o = t * 9;
                if (plane_d(o) - d0).abs() > 0.02 || (plane_d(o + 3) - d0).abs() > 0.02 || (plane_d(o + 6) - d0).abs() > 0.02 {
                    continue;
                }
                if off_plane(t) {
                    continue;
                }
                let es = (0..3)
                    .map(|e| {
                        let p = o + e * 3;
                        let q = o + ((e + 1) % 3) * 3;
                        let a = to2(pos[p] as f64, pos[p + 1] as f64, pos[p + 2] as f64);
                        let b = to2(pos[q] as f64, pos[q + 1] as f64, pos[q + 2] as f64);
                        Ed { a, b, x0: mn(a[0], b[0]), x1: mx(a[0], b[0]), y0: mn(a[1], b[1]), y1: mx(a[1], b[1]) }
                    })
                    .collect();
                list.push((t, es));
            }
            let stop = list.is_empty() || list.len() > 20000;
            plane_tris = Some(list);
            if stop {
                break;
            }
        }
        struct Bnd {
            t: usize,
            a: [f64; 2],
            l: f64,
            ux: f64,
            uy: f64,
            b: [f64; 2],
            x0: f64,
            x1: f64,
            y0: f64,
            y1: f64,
        }
        let mut bnd: Vec<Bnd> = Vec::new();
        for &t in &set.list {
            let o = t * 9;
            for e in 0..3 {
                let (o1, o2) = (o + e * 3, o + ((e + 1) % 3) * 3);
                let key = ek(key_at(pos, o1), key_at(pos, o2));
                if eadj.get(&key).is_some_and(|adj| adj.iter().any(|&t2| t2 != t && set.has.contains(&t2))) {
                    continue;
                }
                let a = to2(pos[o1] as f64, pos[o1 + 1] as f64, pos[o1 + 2] as f64);
                let b = to2(pos[o2] as f64, pos[o2 + 1] as f64, pos[o2 + 2] as f64);
                let l = js_hypot2(b[0] - a[0], b[1] - a[1]);
                if l < 1e-6 {
                    continue;
                }
                bnd.push(Bnd {
                    t,
                    a,
                    b,
                    l,
                    ux: (b[0] - a[0]) / l,
                    uy: (b[1] - a[1]) / l,
                    x0: mn(a[0], b[0]) - 0.003,
                    x1: mx(a[0], b[0]) + 0.003,
                    y0: mn(a[1], b[1]) - 0.003,
                    y1: mx(a[1], b[1]) + 0.003,
                });
            }
        }
        let mut added = false;
        for (pt, es) in plane_tris.as_ref().unwrap() {
            if set.has.contains(pt) {
                continue;
            }
            let mut link = false;
            'e: for e in es {
                for s in &bnd {
                    if e.x1 < s.x0 || e.x0 > s.x1 || e.y1 < s.y0 || e.y0 > s.y1 {
                        continue;
                    }
                    let da = ((e.a[0] - s.a[0]) * s.uy - (e.a[1] - s.a[1]) * s.ux).abs();
                    let db = ((e.b[0] - s.a[0]) * s.uy - (e.b[1] - s.a[1]) * s.ux).abs();
                    if da > 0.002 || db > 0.002 {
                        continue;
                    }
                    let mut ta = (e.a[0] - s.a[0]) * s.ux + (e.a[1] - s.a[1]) * s.uy;
                    let mut tb = (e.b[0] - s.a[0]) * s.ux + (e.b[1] - s.a[1]) * s.uy;
                    if ta > tb {
                        std::mem::swap(&mut ta, &mut tb);
                    }
                    if mn(tb, s.l) - mx(ta, 0.0) < 0.01 {
                        continue;
                    }
                    if !cuts.is_empty() && crosses_cut(s.a, s.b, cent2(s.t), cent2(*pt)) {
                        continue;
                    }
                    let _ = s.b;
                    link = true;
                    break 'e;
                }
            }
            if link {
                set.add(*pt);
                queue.push(*pt);
                added = true;
            }
        }
        if !added {
            break;
        }
        flood(&mut set, &mut queue);
    }
    // уточнить плоскость по найденной области (раз в три прохода не больше)
    if plane.is_none_or(|p| p.2 < 3) && set.list.len() > 1 {
        let (mut nn, mut cc, mut aw) = ([0.0f64; 3], [0.0f64; 3], 0.0f64);
        for &t in &set.list {
            let o = t * 9;
            let f = |i: usize| pos[o + i] as f64;
            let mut cx = cross([f(3) - f(0), f(4) - f(1), f(5) - f(2)], [f(6) - f(0), f(7) - f(1), f(8) - f(2)]);
            let ar = length(cx);
            if ar < 1e-9 {
                continue;
            }
            // щепка, принятая в область как плоская, но повёрнутая поперёк
            // (куб с конусом: щепка дна у кольца в грани x = 40) — наклоняла
            // плоскость, дно кармана вставало на 0.001 и складывалось загибом
            if dot(cx, n0).abs() < 0.999 * ar {
                continue;
            }
            if dot(cx, n0) < 0.0 {
                cx = [-cx[0], -cx[1], -cx[2]];
            }
            nn = [nn[0] + cx[0], nn[1] + cx[1], nn[2] + cx[2]];
            cc[0] += ar * (f(0) + f(3) + f(6)) / 3.0;
            cc[1] += ar * (f(1) + f(4) + f(7)) / 3.0;
            cc[2] += ar * (f(2) + f(5) + f(8)) / 3.0;
            aw += ar;
        }
        if aw > 0.0 && dot(nn, nn) > 0.0 {
            let nn = normalize(nn);
            let s = 1.0 / aw;
            let cc = [cc[0] * s, cc[1] * s, cc[2] * s];
            let dn = dot(nn, cc);
            if dot(nn, n0) < 0.9999999 || (dn - d0).abs() > 0.001 {
                return patch_rec(pos, guides, eadj, tri, true, Some((nn, dn, plane.map_or(1, |p| p.2 + 1))));
            }
        }
    }
    Patch { tris: set.list, normal: n0 }
}

/// площадь области (facePatchCached)
pub fn patch_area(pos: &[f32], tris: &[usize]) -> f64 {
    let mut a = 0.0;
    for &t in tris {
        let o = t * 9;
        let f = |i: usize| pos[o + i] as f64;
        let (ux, uy, uz) = (f(3) - f(0), f(4) - f(1), f(5) - f(2));
        let (vx, vy, vz) = (f(6) - f(0), f(7) - f(1), f(8) - f(2));
        a += js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx) / 2.0;
    }
    a
}

/// patchIsSheet: у области есть ребро без второго треугольника во всей сетке
pub fn patch_is_sheet(pos: &[f32], tris: &[usize]) -> bool {
    let mut cnt: HashMap<(K, K), u32> = HashMap::new();
    for t in 0..pos.len() / 9 {
        for e in 0..3 {
            *cnt.entry(ek(key_at(pos, t * 9 + e * 3), key_at(pos, t * 9 + ((e + 1) % 3) * 3))).or_insert(0) += 1;
        }
    }
    tris.iter().any(|&t| (0..3).any(|e| cnt.get(&ek(key_at(pos, t * 9 + e * 3), key_at(pos, t * 9 + ((e + 1) % 3) * 3))) == Some(&1)))
}

/// граничные рёбра области в порядке первой встречи: (ключ a, ключ b, a, b)
fn boundary(pos: &[f32], tris: &[usize]) -> Vec<(K, K, V3, V3)> {
    let mut idx: HashMap<(K, K), usize> = HashMap::new();
    let mut recs: Vec<(u32, K, K, V3, V3)> = Vec::new();
    for &t in tris {
        for e in 0..3 {
            let (o1, o2) = (t * 9 + e * 3, t * 9 + ((e + 1) % 3) * 3);
            let (k1, k2) = (key_at(pos, o1), key_at(pos, o2));
            match idx.get(&ek(k1, k2)) {
                Some(&i) => recs[i].0 += 1,
                None => {
                    idx.insert(ek(k1, k2), recs.len());
                    recs.push((1, k1, k2, at(pos, o1), at(pos, o2)));
                }
            }
        }
    }
    recs.into_iter().filter(|r| r.0 == 1).map(|r| (r.1, r.2, r.3, r.4)).collect()
}

/// patchOutlineLoop: один контур области (дыры — None)
pub fn patch_outline_loop(pos: &[f32], tris: &[usize]) -> Option<Vec<V3>> {
    let b = boundary(pos, tris);
    let mut nxt: HashMap<K, usize> = HashMap::new();
    for (i, r) in b.iter().enumerate() {
        nxt.insert(r.0, i); // повтор ключа — значение заменяется (Map.set)
    }
    let edges = b.len();
    let first = b.first()?;
    // nxt.values().next() — значение по первому ВСТАВЛЕННОМУ ключу
    let first_i = nxt[&first.0];
    let mut cur = first_i;
    let start_k = b[cur].0;
    let mut lp = Vec::new();
    let mut guard = edges as i64 + 2;
    loop {
        let go = guard > 0;
        guard -= 1;
        if !go {
            return None;
        }
        lp.push(b[cur].2);
        if b[cur].1 == start_k {
            return if lp.len() >= 3 && lp.len() == edges { Some(lp) } else { None };
        }
        cur = *nxt.get(&b[cur].1)?;
    }
}

/// sheetTrisOf: треугольники области, чья связная часть (по рёбрам) — лист
pub fn sheet_tris_of(pos: &[f32], tris: &[usize]) -> Vec<usize> {
    let nt = pos.len() / 9;
    let mut edges: HashMap<(K, K), Vec<usize>> = HashMap::new();
    let mut order: Vec<(K, K)> = Vec::new();
    for t in 0..nt {
        for e in 0..3 {
            let (k1, k2) = (key_at(pos, t * 9 + e * 3), key_at(pos, t * 9 + ((e + 1) % 3) * 3));
            if k1 == k2 {
                continue;
            }
            let key = ek(k1, k2);
            let l = edges.entry(key).or_default();
            if l.is_empty() {
                order.push(key);
            }
            l.push(t);
        }
    }
    let mut par: Vec<usize> = (0..nt).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for key in &order {
        let l = &edges[key];
        if l.len() == 2 {
            let (a, b) = (find(&mut par, l[0]), find(&mut par, l[1]));
            if a != b {
                par[a] = b;
            }
        }
    }
    let mut open = HashSet::new();
    for key in &order {
        let l = &edges[key];
        if l.len() == 1 {
            open.insert(find(&mut par, l[0]));
        }
    }
    tris.iter().copied().filter(|&t| open.contains(&find(&mut par, t))).collect()
}

/// buildPatchPrismRange(pos, tris, n, hLow, hHigh)
pub fn prism_range(pos: &[f32], tris: &[usize], n: V3, lo: f64, hi: f64) -> Vec<[V3; 3]> {
    prism_range_moved(pos, tris, n, lo, hi, &HashMap::new())
}

/// buildPatchPrismRange(pos, tris, n, lo, hi, moved): вершины контура
/// сдвинуты на `moved` (ключ вершины → сдвиг)
pub fn prism_range_moved(pos: &[f32], tris: &[usize], n: V3, lo: f64, hi: f64, moved: &HashMap<K, V3>) -> Vec<[V3; 3]> {
    prism_levels(pos, tris, n, Lv::Off(lo), Lv::Off(hi), moved)
}

/// Высота низа или верха призмы: отступ по n от каждой вершины или
/// плоскость dot(p, n) = L (граница ступеней у неплоского дна кармана)
#[derive(Clone, Copy)]
pub enum Lv {
    Off(f64),
    At(f64),
}

pub fn prism_levels(pos: &[f32], tris: &[usize], n: V3, lo: Lv, hi: Lv, moved: &HashMap<K, V3>) -> Vec<[V3; 3]> {
    let mv = |o: usize| -> V3 {
        let p = at(pos, o);
        match moved.get(&key_at(pos, o)) {
            Some(d) => [p[0] + d[0], p[1] + d[1], p[2] + d[2]],
            None => p,
        }
    };
    let lv = |p: V3, h: Lv| match h {
        Lv::Off(x) => adds(p, n, x),
        Lv::At(x) => adds(p, n, x - dot(p, n)),
    };
    let l = |p: V3| lv(p, lo);
    let u = |p: V3| lv(p, hi);
    let mut out = Vec::new();
    for &t in tris {
        let (a, b, c) = (mv(t * 9), mv(t * 9 + 3), mv(t * 9 + 6));
        out.push([l(a), l(c), l(b)]);
        out.push([u(a), u(b), u(c)]);
    }
    for (k1, k2, a, b) in boundary(pos, tris) {
        let sh = |k: K, p: V3| match moved.get(&k) {
            Some(d) => [p[0] + d[0], p[1] + d[1], p[2] + d[2]],
            None => p,
        };
        let (a, b) = (sh(k1, a), sh(k2, b));
        out.push([l(a), l(b), u(b)]);
        out.push([l(a), u(b), u(a)]);
    }
    out
}

fn unit(v: V3) -> V3 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 0.0 { [v[0] / l, v[1] / l, v[2] / l] } else { [0.0, 0.0, 0.0] }
}

/// patchAirWiden: сдвиг вершин контура области наружу на `eps` там, где за
/// ребром контура — воздух (выпуклое ребро тела, соседняя грань уходит вниз).
/// Тогда стенки призмы сквозного выреза не лежат в стенках тела — булева на
/// совпадающих стенках оставляет плёнку нулевой толщины (загибы). Там, где за
/// контуром стенка вверх или та же плоскость (линия), контур не двигается.
/// Пусто — двигать нечего или сдвиг вывернул бы треугольник области.
pub fn patch_air_widen(pos: &[f32], tris: &[usize], n: V3, eps: f64) -> HashMap<K, V3> {
    patch_widen(pos, tris, n, eps, false)
}

/// patchWallWiden: то же, но сдвиг туда, где за ребром контура стенка вверх
/// (дно кармана): призма выдавливания заходит в стенки на `eps`, а не ложится
/// на них плёнкой
pub fn patch_wall_widen(pos: &[f32], tris: &[usize], n: V3, eps: f64) -> HashMap<K, V3> {
    patch_widen(pos, tris, n, eps, true)
}

/// patchWallTop: докуда по n поднимаются стенки за контуром (дно кармана):
/// луч из стенки чуть за серединой каждого ребра контура со стенкой вверх,
/// наименьший уровень выхода из тела (dot(p, n)). `None` — таких рёбер нет
pub fn patch_wall_top(pos: &[f32], tris: &[usize], n: V3) -> Option<f64> {
    let (b, eo) = widen_edges(pos, tris, n, true);
    let mut top: Option<f64> = None;
    for (i, (_, _, a, q)) in b.iter().enumerate() {
        let (o, w) = eo[i];
        if !w {
            continue;
        }
        let m = [(a[0] + q[0]) * 0.5 + o[0] * 0.005 + n[0] * 1e-4,
                 (a[1] + q[1]) * 0.5 + o[1] * 0.005 + n[1] * 1e-4,
                 (a[2] + q[2]) * 0.5 + o[2] * 0.005 + n[2] * 1e-4];
        let mut hit: Option<f64> = None;
        for t in 0..pos.len() / 9 {
            if let Some(d) = ray_tri(m, n, at(pos, t * 9), at(pos, t * 9 + 3), at(pos, t * 9 + 6)) {
                if d > 0.0 && hit.map_or(true, |h| d < h) {
                    hit = Some(d);
                }
            }
        }
        if let Some(h) = hit {
            let h = dot(m, n) + h;
            top = Some(top.map_or(h, |t| t.min(h)));
        }
    }
    top
}

/// рёбра контура области, наружу от каждого и «за ним воздух» (или стенка вверх)
fn widen_edges(pos: &[f32], tris: &[usize], n: V3, wall: bool) -> (Vec<(K, K, V3, V3)>, Vec<(V3, bool)>) {
    let inpatch: HashSet<usize> = tris.iter().copied().collect();
    let mut dir: HashMap<(K, K), usize> = HashMap::new();
    for t in 0..pos.len() / 9 {
        if inpatch.contains(&t) {
            continue;
        }
        for e in 0..3 {
            dir.insert((key_at(pos, t * 9 + e * 3), key_at(pos, t * 9 + ((e + 1) % 3) * 3)), t);
        }
    }
    let b = boundary(pos, tris);
    let mut eo: Vec<(V3, bool)> = Vec::with_capacity(b.len());
    for (k1, k2, a, q) in &b {
        let o = unit(cross(sub(*q, *a), n));
        let air = match dir.get(&(*k2, *k1)) {
            Some(&t) => {
                let (p0, p1, p2) = (at(pos, t * 9), at(pos, t * 9 + 3), at(pos, t * 9 + 6));
                let m = unit(cross(sub(p1, p0), sub(p2, p0)));
                if wall { dot(m, o) < -0.3 } else { dot(m, o) > 0.3 }
            }
            None => false,
        };
        eo.push((o, air));
    }
    (b, eo)
}

/// patchWallsLean: сдвинутая на `d` вдоль n грань вылезет сквозь соседние
/// стенки. Вырез: стенка за выпуклым ребром уходит под грань (дно
/// пирамиды) — опущенная грань шире тела и торчит наружу, а сетка при этом
/// замкнута и объём сходится с «площадь × глубина» (pyramid --wide
/// --seed 119: 14933 мм³ вместо 15552). Поднятие: стенка кармана нависает
/// над дном. Увод вбок меньше 0.02 мм не считаем: это округление вершин
pub fn patch_walls_lean(pos: &[f32], tris: &[usize], n: V3, d: f64) -> bool {
    let inpatch: HashSet<usize> = tris.iter().copied().collect();
    let mut dir: HashMap<(K, K), usize> = HashMap::new();
    for t in 0..pos.len() / 9 {
        if inpatch.contains(&t) {
            continue;
        }
        for e in 0..3 {
            dir.insert((key_at(pos, t * 9 + e * 3), key_at(pos, t * 9 + ((e + 1) % 3) * 3)), t);
        }
    }
    let n = unit(n);
    boundary(pos, tris).iter().any(|(k1, k2, a, q)| {
        let Some(&t) = dir.get(&(*k2, *k1)) else { return false };
        let o = unit(cross(sub(*q, *a), n));
        let (p0, p1, p2) = (at(pos, t * 9), at(pos, t * 9 + 3), at(pos, t * 9 + 6));
        let m = unit(cross(sub(p1, p0), sub(p2, p0)));
        let (mo, mn) = (dot(m, o), dot(m, n));
        let side = if d < 0.0 { mo } else { -mo };
        side > 1e-3 && -mn * d.abs() > 0.02 * side
    })
}

fn patch_widen(pos: &[f32], tris: &[usize], n: V3, eps: f64, wall: bool) -> HashMap<K, V3> {
    let none = HashMap::new();
    let (b, eo) = widen_edges(pos, tris, n, wall);
    if !eo.iter().any(|e| e.1) {
        return none;
    }
    // вершина: входящее и выходящее ребро контура
    let mut inc: HashMap<K, (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, r) in b.iter().enumerate() {
        inc.entry(r.1).or_default().0.push(i);
        inc.entry(r.0).or_default().1.push(i);
    }
    let mut moved: HashMap<K, V3> = HashMap::new();
    for (k, (ins, outs)) in &inc {
        if ins.len() != 1 || outs.len() != 1 {
            continue;
        }
        let (ei, eo2) = (ins[0], outs[0]);
        let (oi, ai) = eo[ei];
        let (oo, ao) = eo[eo2];
        let d = if ai && ao {
            let s = 1.0 + dot(oi, oo);
            if s < 0.3 {
                continue;
            }
            let f = eps / s;
            [(oi[0] + oo[0]) * f, (oi[1] + oo[1]) * f, (oi[2] + oo[2]) * f]
        } else if ai || ao {
            // двигаем вдоль неподвижного ребра
            let (o, fdir) = if ai { (oi, unit(sub(b[eo2].3, b[eo2].2))) } else { (oo, unit(sub(b[ei].2, b[ei].3))) };
            let c = dot(fdir, o);
            if c.abs() < 0.3 {
                continue;
            }
            let f = eps / c;
            [fdir[0] * f, fdir[1] * f, fdir[2] * f]
        } else {
            continue;
        };
        moved.insert(*k, d);
    }
    // проверка: треугольники области не вывернулись
    let mv = |o: usize| -> V3 {
        let p = at(pos, o);
        match moved.get(&key_at(pos, o)) {
            Some(d) => [p[0] + d[0], p[1] + d[1], p[2] + d[2]],
            None => p,
        }
    };
    for &t in tris {
        // щепка поперёк грани (лежит в соседней плоскости — куб с конусом:
        // дно z = 0 у кольца) и до сдвига не смотрит по n — её не судим
        let (p0, p1, p2) = (at(pos, t * 9), at(pos, t * 9 + 3), at(pos, t * 9 + 6));
        let c0 = cross(sub(p1, p0), sub(p2, p0));
        if !(dot(c0, n) > 0.1 * (c0[0] * c0[0] + c0[1] * c0[1] + c0[2] * c0[2]).sqrt()) {
            continue;
        }
        let (a, b2, c) = (mv(t * 9), mv(t * 9 + 3), mv(t * 9 + 6));
        if !(dot(cross(sub(b2, a), sub(c, a)), n) > 0.0) {
            return none;
        }
    }
    moved
}

/// splitClosedParts: (замкнутые части, листы)
pub fn split_closed_parts(pos: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let nt = pos.len() / 9;
    let mut edges: HashMap<(K, K), Vec<usize>> = HashMap::new();
    let mut order = Vec::new();
    for t in 0..nt {
        for e in 0..3 {
            let key = ek(key_at(pos, t * 9 + e * 3), key_at(pos, t * 9 + ((e + 1) % 3) * 3));
            let l = edges.entry(key).or_default();
            if l.is_empty() {
                order.push(key);
            }
            l.push(t);
        }
    }
    let mut par: Vec<usize> = (0..nt).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for key in &order {
        let a = &edges[key];
        if a.len() == 2 {
            let (r1, r2) = (root(&mut par, a[0]), root(&mut par, a[1]));
            if r1 != r2 {
                par[r1] = r2;
            }
        }
    }
    let mut open = HashSet::new();
    for key in &order {
        let a = &edges[key];
        if a.len() == 1 {
            open.insert(root(&mut par, a[0]));
        }
    }
    let (mut closed, mut aside) = (Vec::new(), Vec::new());
    for t in 0..nt {
        let dst = if open.contains(&root(&mut par, t)) { &mut aside } else { &mut closed };
        dst.extend_from_slice(&pos[t * 9..t * 9 + 9]);
    }
    (closed, aside)
}

/// openEdgesOfTris: открытые рёбра (вырожденные по ключу треугольники — мимо)
pub fn open_edges_of(tris: &[[V3; 3]]) -> usize {
    let mut c: HashMap<(K, K), u32> = HashMap::new();
    for t in tris {
        let k = [key_of(t[0][0], t[0][1], t[0][2]), key_of(t[1][0], t[1][1], t[1][2]), key_of(t[2][0], t[2][1], t[2][2])];
        if k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
            continue;
        }
        for e in 0..3 {
            *c.entry(ek(k[e], k[(e + 1) % 3])).or_insert(0) += 1;
        }
    }
    c.values().filter(|&&n| n == 1).count()
}

/// exactBool(a, b, op) выбранным движком (boolmesh, запасной exact): None — точный путь не годится (во
/// вкладке тогда считает запасной BSP)
pub fn exact_bool(a: &[[V3; 3]], b: &[[V3; 3]], op: zc_core::Op) -> Option<Vec<[V3; 3]>> {
    if a.is_empty() || b.is_empty() || open_edges_of(a) > 0 || open_edges_of(b) > 0 {
        return None;
    }
    let fa: Vec<f64> = a.iter().flat_map(|t| t.iter().flat_map(|v| v.iter().copied())).collect();
    let fb: Vec<f64> = b.iter().flat_map(|t| t.iter().flat_map(|v| v.iter().copied())).collect();
    let (arr, _) = zc_core::bool_auto(&fa, &fb, op).ok()?;
    let tris: Vec<[V3; 3]> = arr.chunks_exact(9).map(|c| [at(c, 0), at(c, 3), at(c, 6)]).collect();
    if open_edges_of(&tris) > 0 {
        return None;
    }
    Some(tris)
}

/// результат булевой — в сетку: до 0.001 мм, без вырожденных
pub fn q_tris(res: &[[V3; 3]], out: &mut Vec<f32>) {
    let q = |x: f64| crate::jsnum::js_round(x * 1000.0) / 1000.0;
    for t in res {
        if length(cross(sub(t[1], t[0]), sub(t[2], t[0]))) < 1e-6 {
            continue;
        }
        for v in t {
            out.extend_from_slice(&[q(v[0]) as f32, q(v[1]) as f32, q(v[2]) as f32]);
        }
    }
}

pub fn tris_of(pos: &[f32]) -> Vec<[V3; 3]> {
    pos.chunks_exact(9).map(|c| [at(c, 0), at(c, 3), at(c, 6)]).collect()
}

/// countBoundaryEdges: ключи — toFixed(3) строками
pub fn count_boundary_edges(pos: &[f32]) -> usize {
    let k = |o: usize| {
        let f = |x: f32| crate::jsnum::to_fixed(x as f64, 3);
        format!("{},{},{}", f(pos[o]), f(pos[o + 1]), f(pos[o + 2]))
    };
    let mut em: HashMap<(String, String), u32> = HashMap::new();
    for i in (0..pos.len() / 9 * 9).step_by(9) {
        for e in 0..3 {
            let (k1, k2) = (k(i + e * 3), k(i + ((e + 1) % 3) * 3));
            let key = if k1 < k2 { (k1, k2) } else { (k2, k1) };
            *em.entry(key).or_insert(0) += 1;
        }
    }
    em.values().filter(|&&c| c == 1).count()
}

/// meshHealthOf: (открытые, на трёх и больше гранях), вырожденные — мимо
pub fn mesh_health(pos: &[f32]) -> (usize, usize) {
    let mut cnt: HashMap<(K, K), u32> = HashMap::new();
    for o in (0..pos.len() / 9 * 9).step_by(9) {
        let f = |i: usize| pos[o + i] as f64;
        let (ux, uy, uz) = (f(3) - f(0), f(4) - f(1), f(5) - f(2));
        let (vx, vy, vz) = (f(6) - f(0), f(7) - f(1), f(8) - f(2));
        if js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx) < 1e-6 {
            continue;
        }
        for e in 0..3 {
            let (k1, k2) = (key_at(pos, o + e * 3), key_at(pos, o + ((e + 1) % 3) * 3));
            if k1 == k2 {
                continue;
            }
            *cnt.entry(ek(k1, k2)).or_insert(0) += 1;
        }
    }
    (cnt.values().filter(|&&c| c == 1).count(), cnt.values().filter(|&&c| c > 2).count())
}

/// Сетка-«зонд» (probe) для лучей: Mesh три с BufferGeometry из снимка тела
pub struct Probe {
    pos: Vec<f32>,
    center: V3,
    radius: f64,
}
impl Probe {
    pub fn new(pos: &[f32]) -> Probe {
        // computeBoundingSphere: центр коробки, радиус — до дальней вершины
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for v in pos.chunks_exact(3) {
            for k in 0..3 {
                let x = v[k] as f64;
                if x < lo[k] {
                    lo[k] = x;
                }
                if x > hi[k] {
                    hi[k] = x;
                }
            }
        }
        let center = if hi[0] < lo[0] { [0.0; 3] } else { [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5] };
        let mut max_sq = 0.0f64;
        for v in pos.chunks_exact(3) {
            let d = sub(center, [v[0] as f64, v[1] as f64, v[2] as f64]);
            max_sq = mx(max_sq, dot(d, d));
        }
        Probe { pos: pos.to_vec(), center, radius: max_sq.sqrt() }
    }
    /// raycaster.intersectObject(mesh) из origin вдоль dir (до far):
    /// (расстояние, номер треугольника) по возрастанию расстояния; cull —
    /// материал FrontSide (задние грани мимо), иначе DoubleSide
    pub fn hits(&self, origin: V3, dir: V3, far: f64, cull: bool) -> Vec<(f64, usize)> {
        self.hits_among(&mut (0..self.pos.len() / 9), origin, dir, far, cull)
    }
    /// номера треугольников, чей габарит не дальше r от точки, по возрастанию
    pub fn near(&self, p: V3, r: f64) -> Vec<usize> {
        self.pos.chunks_exact(9).enumerate().filter(|(_, t)| !crate::solids::box_apart(t, p, r)).map(|(i, _)| i).collect()
    }
    /// hits среди данных треугольников (номера по возрастанию)
    pub fn hits_among(&self, tris: &mut dyn Iterator<Item = usize>, origin: V3, dir: V3, far: f64, cull: bool) -> Vec<(f64, usize)> {
        let dd = dot(sub(self.center, origin), dir);
        let dsq = if dd < 0.0 {
            dot(sub(origin, self.center), sub(origin, self.center))
        } else {
            let q = adds(origin, dir, dd);
            dot(sub(q, self.center), sub(q, self.center))
        };
        if !(dsq <= self.radius * self.radius) {
            return Vec::new();
        }
        let ldir = normalize(dir);
        let mut out: Vec<(f64, usize)> = Vec::new();
        // короткий луч: треугольник дальше far (с запасом 1 мм) не задеть
        let near = far + 1.0;
        for i in tris {
            let t = &self.pos[i * 9..i * 9 + 9];
            if crate::solids::box_apart(t, origin, near) {
                continue;
            }
            let (a, b, c) = (at(t, 0), at(t, 3), at(t, 6));
            if let Some(tt) = ray_tri_c(origin, ldir, a, b, c, cull) {
                let hit = adds(origin, ldir, tt);
                let dist = length(sub(origin, hit));
                if dist < 0.0 || dist > far {
                    continue;
                }
                out.push((dist, i));
            }
        }
        out.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
        out
    }
    /// exPointInside(P): луч (0.5773, 0.5774, 0.5775) — нечётное число
    /// пересечений (совпавшие ближе 1e-5 — одно)
    pub fn inside(&self, p: V3) -> bool {
        let dir = normalize([0.5773, 0.5774, 0.5775]);
        // ray.intersectsSphere(boundingSphere)
        let dd = dot(sub(self.center, p), dir);
        let dsq = if dd < 0.0 {
            dot(sub(p, self.center), sub(p, self.center))
        } else {
            let q = adds(p, dir, dd);
            dot(sub(q, self.center), sub(q, self.center))
        };
        if !(dsq <= self.radius * self.radius) {
            return false;
        }
        // луч в локальных координатах: transformDirection ещё раз нормирует
        let ldir = normalize(dir);
        let mut dists: Vec<f64> = Vec::new();
        for t in self.pos.chunks_exact(9) {
            let (a, b, c) = (at(t, 0), at(t, 3), at(t, 6));
            if let Some(tt) = ray_tri(p, ldir, a, b, c) {
                let hit = adds(p, ldir, tt);
                dists.push(length(sub(p, hit)));
            }
        }
        // intersects.sort((a, b) => a.distance - b.distance)
        dists.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
        let (mut n, mut last) = (0, -1.0f64);
        for d in dists {
            if d - last > 1e-5 {
                n += 1;
                last = d;
            }
        }
        n % 2 == 1
    }
}

/// Ray.intersectTriangle без отсечения задних граней: параметр t или None
pub fn ray_tri(o: V3, dir: V3, a: V3, b: V3, c: V3) -> Option<f64> {
    ray_tri_c(o, dir, a, b, c, false)
}
/// Ray.intersectTriangle(a, b, c, backfaceCulling)
pub fn ray_tri_c(o: V3, dir: V3, a: V3, b: V3, c: V3, cull: bool) -> Option<f64> {
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let nrm = cross(e1, e2);
    let mut ddn = dot(dir, nrm);
    let s;
    if ddn > 0.0 {
        if cull {
            return None;
        }
        s = 1.0;
    } else if ddn < 0.0 {
        s = -1.0;
        ddn = -ddn;
    } else {
        return None;
    }
    let diff = sub(o, a);
    let q = s * dot(dir, cross(diff, e2));
    if q < 0.0 {
        return None;
    }
    let l = s * dot(dir, cross(e1, diff));
    if l < 0.0 {
        return None;
    }
    if q + l > ddn {
        return None;
    }
    let qdn = -s * dot(diff, nrm);
    if qdn < 0.0 {
        return None;
    }
    Some(qdn / ddn)
}

/// beginPatchExtrude: стенки-веера на граничных рёбрах области. Ответ —
/// новая сетка, индексы подвижных координат и их доли сдвига (1, 0.5)
pub fn begin_patch_extrude(pos: &[f32], tris: &[usize]) -> (Vec<f32>, Vec<usize>, Vec<f64>) {
    let walls = boundary(pos, tris);
    let mut arr = Vec::with_capacity(pos.len() + walls.len() * 36);
    arr.extend_from_slice(pos);
    let (mut idx, mut fac) = (Vec::new(), Vec::new());
    for &t in tris {
        for k in (0..9).step_by(3) {
            idx.push(t * 9 + k);
            fac.push(1.0);
        }
    }
    let mut put = |arr: &mut Vec<f32>, p: [f32; 3], f: f64| {
        if f != 0.0 {
            idx.push(arr.len());
            fac.push(f);
        }
        arr.extend_from_slice(&p);
    };
    for (_, _, a, b) in walls {
        let (pa, pb) = ([a[0] as f32, a[1] as f32, a[2] as f32], [b[0] as f32, b[1] as f32, b[2] as f32]);
        let m = [((a[0] + b[0]) / 2.0) as f32, ((a[1] + b[1]) / 2.0) as f32, ((a[2] + b[2]) / 2.0) as f32];
        put(&mut arr, pa, 0.0); put(&mut arr, pb, 0.0); put(&mut arr, m, 0.5);
        put(&mut arr, pb, 0.0); put(&mut arr, pb, 1.0); put(&mut arr, m, 0.5);
        put(&mut arr, pb, 1.0); put(&mut arr, pa, 1.0); put(&mut arr, m, 0.5);
        put(&mut arr, pa, 1.0); put(&mut arr, pa, 0.0); put(&mut arr, m, 0.5);
    }
    (arr, idx, fac)
}

/// markNewFoldEdges(prevPos, allNew): пологие изломы, появившиеся от
/// операции (одна грань на старой поверхности, другая новая), — в жёсткие
/// рёбра. Ответ — отрезки в порядке, в каком их добавит вкладка
pub fn new_fold_edges(prev: &[f32], pos: &[f32], all_new: bool) -> Vec<(V3, V3)> {
    const FEATURE_COS: f64 = 0.81915204428899180; // Math.cos(35°) в V8
    const FOLD_MIN_COS: f64 = 0.99756405025982420; // Math.cos(4°)
    if prev.is_empty() {
        return Vec::new();
    }
    let on_old = crate::xform::FaceTester::new(prev);
    let mut old_edges: HashSet<(K, K)> = HashSet::new();
    for o in (0..prev.len() / 9 * 9).step_by(9) {
        for e in 0..3 {
            old_edges.insert(ek(key_at(prev, o + e * 3), key_at(prev, o + ((e + 1) % 3) * 3)));
        }
    }
    struct L {
        key: (K, K),
        n: Vec<V3>,
        old: Vec<bool>,
        h: Vec<f64>,
        a: V3,
        b: V3,
    }
    let mut idx: HashMap<(K, K), usize> = HashMap::new();
    let mut list: Vec<L> = Vec::new();
    for o in (0..pos.len() / 9 * 9).step_by(9) {
        let f = |i: usize| pos[o + i] as f64;
        let nr = cross([f(3) - f(0), f(4) - f(1), f(5) - f(2)], [f(6) - f(0), f(7) - f(1), f(8) - f(2)]);
        let area2 = length(nr);
        if area2 < 1e-9 {
            continue;
        }
        let n = normalize(nr);
        let c = [(f(0) + f(3) + f(6)) / 3.0, (f(1) + f(4) + f(7)) / 3.0, (f(2) + f(5) + f(8)) / 3.0];
        let old = on_old.test(c);
        for e in 0..3 {
            let (o1, o2) = (o + e * 3, o + ((e + 1) % 3) * 3);
            let k = ek(key_at(pos, o1), key_at(pos, o2));
            let i = *idx.entry(k).or_insert_with(|| {
                list.push(L { key: k, n: Vec::new(), old: Vec::new(), h: Vec::new(), a: at(pos, o1), b: at(pos, o2) });
                list.len() - 1
            });
            list[i].n.push(n);
            list[i].old.push(old);
            list[i].h.push(area2);
        }
    }
    let mut out = Vec::new();
    for l in &list {
        if l.n.len() != 2 || (old_edges.contains(&l.key) && l.old[0] == l.old[1]) {
            continue;
        }
        let dt = dot(l.n[0], l.n[1]);
        if dt < FEATURE_COS || dt > FOLD_MIN_COS {
            continue;
        }
        let len = length(sub(l.a, l.b));
        if !(len > 0.2) || l.h.iter().any(|a2| a2 / len < 0.05) {
            continue;
        }
        if l.old[0] == l.old[1] && !(all_new && !l.old[0] && !l.old[1]) {
            continue;
        }
        out.push((l.a, l.b));
    }
    out
}

