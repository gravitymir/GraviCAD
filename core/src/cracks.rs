//! Хвост ремонта из geom.js, бит в бит: `weldOpenVertices`, `dropFlapSlivers`,
//! `boundaryLoops` + `closeSliverHoles`, `openEdgeCount`, `healCracks`,
//! `removeInvertedShells` и весь `healAll` одним вызовом.

use crate::{cleanup_mesh, heal_coplanar_overlaps, heal_tj_loop, js_hypot3, key_of, weld_vertices, FxMap};

type V3 = [f64; 3];
type K = (i64, i64, i64);

#[inline]
fn at(pos: &[f32], o: usize) -> V3 {
    [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64]
}
#[inline]
fn key_at(pos: &[f32], o: usize) -> K {
    key_of(pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64)
}
#[inline]
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
#[inline]
fn len(a: V3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
#[inline]
fn fl(x: f64) -> i64 {
    x.floor() as i64
}

// площадь 0 по Math.hypot — не грань (как в openEdgeCount и extractEdges)
#[inline]
fn degenerate(pos: &[f32], o: usize) -> bool {
    let p = |i: usize| pos[o + i] as f64;
    let (ux, uy, uz) = (p(3) - p(0), p(4) - p(1), p(5) - p(2));
    let (vx, vy, vz) = (p(6) - p(0), p(7) - p(1), p(8) - p(2));
    js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx) < 1e-6
}

/// Номер вершины у каждого угла (по ключу 0.001), число вершин. Номера — в
/// порядке первой встречи; дальше рёбра — одно число `ek2`, а не пара ключей
/// из шести i64 в хеш-карте
pub(crate) fn corner_ids(pos: &[f32]) -> (Vec<u32>, usize) {
    let nc = pos.len() / 9 * 3;
    let mut id: FxMap<K, u32> = FxMap::default();
    id.reserve(nc / 5);
    let mut cid = Vec::with_capacity(nc);
    for c in 0..nc {
        let nx = id.len() as u32;
        cid.push(*id.entry(key_at(pos, c * 3)).or_insert(nx));
    }
    (cid, id.len())
}
#[inline]
pub(crate) fn ek2(a: u32, b: u32) -> u64 {
    if a < b { (a as u64) << 32 | b as u64 } else { (b as u64) << 32 | a as u64 }
}
/// Порядок строк `kstr(a) < kstr(b)` без строк (как сравнение String в JS):
/// "x,y,z" по байтам
pub(crate) fn kstr_lt(a: &K, b: &K) -> bool {
    let mut ba = [0u8; 64];
    let mut bb = [0u8; 64];
    let la = kbytes(a, &mut ba);
    let lb = kbytes(b, &mut bb);
    ba[..la] < bb[..lb]
}
fn kbytes(k: &K, out: &mut [u8; 64]) -> usize {
    let mut n = 0;
    for (i, v) in [k.0, k.1, k.2].into_iter().enumerate() {
        if i > 0 {
            out[n] = b',';
            n += 1;
        }
        if v < 0 {
            out[n] = b'-';
            n += 1;
        }
        let mut u = v.unsigned_abs();
        let start = n;
        loop {
            out[n] = b'0' + (u % 10) as u8;
            n += 1;
            u /= 10;
            if u == 0 {
                break;
            }
        }
        out[start..n].reverse();
    }
    n
}

/// Счёт рёбер: (на невырожденных треугольниках, на всех). Вершины —
/// номерами по ключу, ребро — одно число, одна карта: прежде у каждого
/// подсчёта была своя карта с ключом из шести i64 (на 200 тыс. треугольников
/// — по 0.2 с, а зовут их после каждого шага чистки)
pub(crate) fn edge_counts(pos: &[f32]) -> FxMap<u64, (u32, u32)> {
    let n = pos.len() / 9;
    let mut id: FxMap<K, u32> = FxMap::default();
    id.reserve(n / 2);
    let mut cnt: FxMap<u64, (u32, u32)> = FxMap::default();
    cnt.reserve(n * 3 / 2);
    for t in 0..n {
        let o = t * 9;
        let dg = degenerate(pos, o);
        let k: [u32; 3] = std::array::from_fn(|j| {
            let nx = id.len() as u32;
            *id.entry(key_at(pos, o + j * 3)).or_insert(nx)
        });
        for e in 0..3 {
            let (k1, k2) = (k[e], k[(e + 1) % 3]);
            if k1 == k2 {
                continue;
            }
            let ek = if k1 < k2 { (k1 as u64) << 32 | k2 as u64 } else { (k2 as u64) << 32 | k1 as u64 };
            let c = cnt.entry(ek).or_insert((0, 0));
            c.1 += 1;
            if !dg {
                c.0 += 1;
            }
        }
    }
    cnt
}

/// `openEdgeCount()`.
pub fn open_edge_count(pos: &[f32]) -> usize {
    edge_counts(pos).values().filter(|c| c.0 == 1).count()
}

/// `nonManifoldEdgeCount()`: рёбра на трёх и больше треугольниках
/// (вырожденные треугольники здесь считаются, в отличие от открытых рёбер).
pub fn non_manifold_edge_count(pos: &[f32]) -> usize {
    edge_counts(pos).values().filter(|c| c.1 > 2).count()
}

/// `turnedEdgeCount(pos)`: рёбра ровно на двух треугольниках, которые обходят
/// его в одну сторону: один из них вывернут. Счёт граней такого не видит, а
/// boolmesh тело не берёт, и запасной движок рвёт его
pub fn turned_edge_count(pos: &[f32]) -> usize {
    let mut id: FxMap<K, u32> = FxMap::default();
    let mut cnt: FxMap<u64, (u32, i32)> = FxMap::default();
    cnt.reserve(pos.len() / 6);
    for o in (0..pos.len() / 9 * 9).step_by(9) {
        let k: [u32; 3] = std::array::from_fn(|j| {
            let nx = id.len() as u32;
            *id.entry(key_at(pos, o + j * 3)).or_insert(nx)
        });
        for e in 0..3 {
            let (a, b) = (k[e], k[(e + 1) % 3]);
            if a == b {
                continue;
            }
            let c = cnt.entry(ek2(a, b)).or_insert((0, 0));
            c.0 += 1;
            c.1 += if a < b { 1 } else { -1 };
        }
    }
    cnt.values().filter(|c| c.0 == 2 && c.1 != 0).count()
}

/// `weldOpenVertices(eps)`: (сетка или `None`, число сведённых вершин).
pub fn weld_open_vertices(pos: &[f32], eps: f64) -> (Option<Vec<f32>>, usize) {
    // рёбра в порядке первой встречи: (концы как встретились, счёт); порядок
    // концов по строке ключа нужен только открытым рёбрам — считаем для них
    let (cid, nv) = corner_ids(pos);
    let mut eidx: FxMap<u64, u32> = FxMap::default();
    eidx.reserve(pos.len() / 6);
    let mut edges: Vec<(u32, u32, u32)> = Vec::new();
    // концы: координата последней записи (вершина -> угол)
    let mut ends: Vec<u32> = vec![u32::MAX; nv];
    for o in (0..pos.len() / 9 * 9).step_by(9) {
        if degenerate(pos, o) {
            continue;
        }
        let c0 = o / 3;
        for e in 0..3 {
            let (c1, c2) = (c0 + e, c0 + (e + 1) % 3);
            let (k1, k2) = (cid[c1], cid[c2]);
            if k1 == k2 {
                continue;
            }
            let i = *eidx.entry(ek2(k1, k2)).or_insert_with(|| {
                edges.push((k1, k2, 0));
                edges.len() as u32 - 1
            });
            edges[i as usize].2 += 1;
            ends[k1 as usize] = c1 as u32;
            ends[k2 as usize] = c2 as u32;
        }
    }
    drop(eidx);
    let kk = |v: u32| key_at(pos, ends[v as usize] as usize * 3);
    let mut oseen = vec![false; nv];
    let mut open: Vec<(u32, V3)> = Vec::new();
    for &(k1, k2, c) in &edges {
        if c != 1 {
            continue;
        }
        let (a, b) = if kstr_lt(&kk(k1), &kk(k2)) { (k1, k2) } else { (k2, k1) };
        for k in [a, b] {
            if !oseen[k as usize] {
                oseen[k as usize] = true;
                open.push((k, at(pos, ends[k as usize] as usize * 3)));
            }
        }
    }
    if open.len() < 2 {
        return (None, 0);
    }
    let mut grid: FxMap<K, Vec<V3>> = FxMap::default();
    let mut target: FxMap<u32, V3> = FxMap::default();
    for &(k, p) in &open {
        let (ci, cj, ck) = (fl(p[0] / eps), fl(p[1] / eps), fl(p[2] / eps));
        let mut hit: Option<V3> = None;
        's: for a in -1..=1 {
            for b in -1..=1 {
                for c in -1..=1 {
                    if let Some(arr) = grid.get(&(ci + a, cj + b, ck + c)) {
                        for r in arr {
                            if (r[0] - p[0]).abs() <= eps && (r[1] - p[1]).abs() <= eps && (r[2] - p[2]).abs() <= eps {
                                hit = Some(*r);
                                break 's;
                            }
                        }
                    }
                }
            }
        }
        match hit {
            Some(h) => {
                target.insert(k, h);
            }
            None => grid.entry((ci, cj, ck)).or_default().push(p),
        }
    }
    if target.is_empty() {
        return (None, 0);
    }
    let mut tg: Vec<Option<V3>> = vec![None; nv];
    for (&k, &t) in &target {
        tg[k as usize] = Some(t);
    }
    let mut out = pos.to_vec();
    for (c, &v) in cid.iter().enumerate() {
        if let Some(t) = tg[v as usize] {
            let i = c * 3;
            out[i] = t[0] as f32;
            out[i + 1] = t[1] as f32;
            out[i + 2] = t[2] as f32;
        }
    }
    (Some(out), target.len())
}

/// `dropFlapSlivers()`: лоскут-игла на ребре с тремя треугольниками.
pub fn drop_flap_slivers(pos: &[f32]) -> Option<Vec<f32>> {
    let n_t = pos.len() / 9;
    let (cid, _) = corner_ids(pos);
    let mut cnt: FxMap<u64, u32> = FxMap::default();
    cnt.reserve(n_t * 3 / 2);
    for t in 0..n_t {
        for e in 0..3 {
            *cnt.entry(ek2(cid[t * 3 + e], cid[t * 3 + (e + 1) % 3])).or_insert(0) += 1;
        }
    }
    let mut keep = Vec::with_capacity(pos.len());
    let mut dropped = 0usize;
    for t in 0..n_t {
        let o = t * 9;
        let p = |j: usize| at(pos, o + j * 3);
        let (mut e0, mut lm) = (0usize, -1.0f64);
        for e in 0..3 {
            let l = len(sub(p(e), p((e + 1) % 3)));
            if l > lm {
                lm = l;
                e0 = e;
            }
        }
        let h = if lm > 1e-9 { len(cross(sub(p(1), p(0)), sub(p(2), p(0)))) / lm } else { 0.0 };
        let ka = cid[t * 3 + e0];
        let kb = cid[t * 3 + (e0 + 1) % 3];
        let kc = cid[t * 3 + (e0 + 2) % 3];
        let c = |a: u32, b: u32| cnt.get(&ek2(a, b)).copied().unwrap_or(0);
        if h < 0.02 && c(ka, kb) >= 3 && c(kb, kc) == 1 && c(kc, ka) == 1 {
            dropped += 1;
            continue;
        }
        keep.extend_from_slice(&pos[o..o + 9]);
    }
    if dropped > 0 { Some(keep) } else { None }
}

/// `boundaryLoops()`: контуры дыр, развёрнутые задом наперёд.
pub fn boundary_loops(pos: &[f32]) -> Vec<Vec<V3>> {
    struct Seen {
        n: u32,
        a: u32,
        b: u32,
        ob: u32, // угол конца b — его координата
    }
    let (cid, nv) = corner_ids(pos);
    let mut sidx: FxMap<u64, u32> = FxMap::default();
    sidx.reserve(pos.len() / 6);
    let mut seen: Vec<Seen> = Vec::new();
    for t in 0..pos.len() / 9 {
        for e in 0..3 {
            let (c1, c2) = (t * 3 + e, t * 3 + (e + 1) % 3);
            let (k1, k2) = (cid[c1], cid[c2]);
            match sidx.entry(ek2(k1, k2)) {
                std::collections::hash_map::Entry::Occupied(o) => seen[*o.get() as usize].n += 1,
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(seen.len() as u32);
                    seen.push(Seen { n: 1, a: k1, b: k2, ob: c2 as u32 });
                }
            }
        }
    }
    drop(sidx);
    // nxt: ключ -> (откуда, куда); повтор ключа меняет значение, не место
    const NO: u32 = u32::MAX;
    let mut nidx: Vec<u32> = vec![NO; nv];
    let mut nxt: Vec<(u32, V3, u32)> = Vec::new();
    for r in &seen {
        if r.n != 1 {
            continue;
        }
        let rec = (r.b, at(pos, r.ob as usize * 3), r.a);
        match nidx[r.b as usize] {
            NO => {
                nidx[r.b as usize] = nxt.len() as u32;
                nxt.push(rec);
            }
            i => nxt[i as usize] = rec,
        }
    }
    let mut loops = Vec::new();
    let mut used = vec![false; nv];
    for &(k0, _, _) in &nxt {
        if used[k0 as usize] {
            continue;
        }
        let mut lp: Vec<V3> = Vec::new();
        let mut k = k0;
        loop {
            let i = nidx[k as usize];
            if i == NO {
                break;
            }
            let i = i as usize;
            if used[k as usize] {
                break;
            }
            used[k as usize] = true;
            lp.push(nxt[i].1);
            k = nxt[i].2;
            if k == k0 {
                if lp.len() >= 3 {
                    loops.push(lp);
                }
                break;
            }
        }
    }
    loops
}

fn perimeter(l: &[V3]) -> f64 {
    let mut per = 0.0;
    for i in 0..l.len() {
        per += len(sub(l[i], l[(i + 1) % l.len()]));
    }
    per
}

/// `closeSliverHoles()`: (сетка или `None`, число закрытых петель).
pub fn close_sliver_holes(pos: &[f32]) -> (Option<Vec<f32>>, usize) {
    let loops: Vec<Vec<V3>> = boundary_loops(pos)
        .into_iter()
        .filter(|l| {
            if l.len() > 8 {
                return false;
            }
            let mut ar = [0.0f64; 3];
            for i in 1..l.len() - 1 {
                let c = cross(sub(l[i], l[0]), sub(l[i + 1], l[0]));
                ar = [ar[0] + c[0], ar[1] + c[1], ar[2] + c[2]];
            }
            len(ar) / 2.0 < 0.05 && perimeter(l) < 2.0
        })
        .collect();
    if loops.is_empty() {
        return (None, 0);
    }
    let mut add: Vec<f32> = Vec::new();
    let mut merge: FxMap<K, V3> = FxMap::default();
    for l in &loops {
        if perimeter(l) < 0.05 {
            for p in l {
                merge.insert(key_of(p[0], p[1], p[2]), l[0]);
            }
            continue;
        }
        for i in 1..l.len() - 1 {
            for p in [l[0], l[i], l[i + 1]] {
                add.extend_from_slice(&[p[0] as f32, p[1] as f32, p[2] as f32]);
            }
        }
    }
    let mut out = Vec::with_capacity(pos.len() + add.len());
    out.extend_from_slice(pos);
    if !merge.is_empty() {
        for i in (0..pos.len() / 3 * 3).step_by(3) {
            if let Some(t) = merge.get(&key_at(pos, i)) {
                out[i] = t[0] as f32;
                out[i + 1] = t[1] as f32;
                out[i + 2] = t[2] as f32;
            }
        }
    }
    out.extend_from_slice(&add);
    (Some(out), loops.len())
}

// шаг ремонта поверх текущей сетки: Some — заменить
#[inline]
fn step(cur: &mut Option<Vec<f32>>, base: &[f32], f: impl FnOnce(&[f32]) -> Option<Vec<f32>>) -> bool {
    let r = f(cur.as_deref().unwrap_or(base));
    match r {
        Some(v) => {
            *cur = Some(v);
            true
        }
        None => false,
    }
}

/// `healCracks()`.
pub fn heal_cracks(before: &[f32]) -> Option<Vec<f32>> {
    let mut cur: Option<Vec<f32>> = None;
    if open_edge_count(before) > 0 {
        let (w, n) = weld_open_vertices(before, 0.012);
        if n > 0 {
            cur = w;
            step(&mut cur, before, |p| heal_tj_loop(p, 250));
        }
    }
    if step(&mut cur, before, drop_flap_slivers) {
        step(&mut cur, before, cleanup_mesh);
    }
    for _ in 0..4 {
        let (o, n) = close_sliver_holes(cur.as_deref().unwrap_or(before));
        if n == 0 {
            break;
        }
        cur = o;
        step(&mut cur, before, cleanup_mesh);
    }
    cur
}

/// `removeInvertedShells()`: вывернутые замкнутые оболочки (объём < -0.1).
pub fn remove_inverted_shells(pos: &[f32]) -> Option<Vec<f32>> {
    let n_t = pos.len() / 9;
    if n_t < 4 {
        return None;
    }
    let mut parent: Vec<usize> = (0..n_t).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let (cid, _) = corner_ids(pos);
    let mut emap: FxMap<u64, usize> = FxMap::default();
    emap.reserve(n_t * 3 / 2);
    for t in 0..n_t {
        for e in 0..3 {
            let k = ek2(cid[t * 3 + e], cid[t * 3 + (e + 1) % 3]);
            match emap.get(&k) {
                Some(&prev) => {
                    let a = find(&mut parent, prev);
                    let b = find(&mut parent, t);
                    if a != b {
                        parent[a] = b;
                    }
                }
                None => {
                    emap.insert(k, t);
                }
            }
        }
    }
    let mut vol = vec![0.0f64; n_t];
    let mut root = vec![0usize; n_t];
    for t in 0..n_t {
        let o = t * 9;
        let r = find(&mut parent, t);
        root[t] = r;
        let p = |i: usize| pos[o + i] as f64;
        let v = (p(0) * (p(4) * p(8) - p(5) * p(7)) - p(1) * (p(3) * p(8) - p(5) * p(6))
            + p(2) * (p(3) * p(7) - p(4) * p(6)))
            / 6.0;
        // (vol.get(r)||0) + v: NaN и -0 в JS сбрасываются в 0
        let prev = if vol[r].is_nan() { 0.0 } else { vol[r] };
        vol[r] = prev + v;
    }
    if !vol.iter().any(|&v| v < -0.1) {
        return None;
    }
    let mut keep = Vec::with_capacity(pos.len());
    for t in 0..n_t {
        if !(vol[root[t]] < -0.1) {
            keep.extend_from_slice(&pos[t * 9..t * 9 + 9]);
        }
    }
    Some(keep)
}

/// `healAll()` целиком.
pub fn heal_all(before: &[f32]) -> Option<Vec<f32>> {
    let mut cur: Option<Vec<f32>> = None;
    step(&mut cur, before, |p| weld_vertices(p, 0.0015));
    step(&mut cur, before, cleanup_mesh);
    step(&mut cur, before, heal_coplanar_overlaps);
    step(&mut cur, before, |p| heal_tj_loop(p, 250));
    step(&mut cur, before, heal_cracks);
    step(&mut cur, before, remove_inverted_shells);
    cur
}

/// `heal_all` без `heal_coplanar_overlaps`. Встречные грани в одной
/// плоскости бывают не стенкой, легшей в материал, а законной частью
/// замкнутого тела: поворот FINAL на 30° после среза (final --seed 103
/// --first 18) — у стенки встречный треугольник в той же плоскости до
/// микрона, они взаимно уничтожались, и оставалась дыра 1.3 мм²
/// (12 открытых → 25, после Т-стыков 4 и одно немногообразное). Без этого
/// шага Т-стыки закрывают все 12
pub fn heal_all_keep_coplanar(before: &[f32]) -> Option<Vec<f32>> {
    let mut cur: Option<Vec<f32>> = None;
    step(&mut cur, before, |p| weld_vertices(p, 0.0015));
    step(&mut cur, before, cleanup_mesh);
    step(&mut cur, before, |p| heal_tj_loop(p, 250));
    step(&mut cur, before, heal_cracks);
    step(&mut cur, before, remove_inverted_shells);
    cur
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tetra() -> Vec<f32> {
        let p = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let f = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        f.iter().flat_map(|t| t.iter().flat_map(|&i| p[i])).map(|x: f64| x as f32).collect()
    }

    #[test]
    fn closed_tetra_is_clean() {
        let t = tetra();
        assert_eq!(open_edge_count(&t), 0);
        assert!(heal_all(&t).is_none());
        assert!(boundary_loops(&t).is_empty());
    }

    #[test]
    fn inverted_tetra_is_removed() {
        let mut t = tetra();
        for tri in t.chunks_exact_mut(9) {
            for j in 0..3 {
                tri.swap(3 + j, 6 + j);
            }
        }
        assert_eq!(remove_inverted_shells(&t).map(|v| v.len()), Some(0), "объём -1/6 < -0.1 — уходит");
        let small: Vec<f32> = t.iter().map(|x| x * 0.5).collect();
        assert_eq!(remove_inverted_shells(&small), None, "объём -1/48 — малый не трогаем");
    }

    #[test]
    fn missing_face_gives_one_loop() {
        let t = tetra();
        let l = boundary_loops(&t[9..]);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].len(), 3);
        assert_eq!(open_edge_count(&t[9..]), 3);
    }
}
