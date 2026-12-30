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
pub(crate) fn degenerate(pos: &[f32], o: usize) -> bool {
    let p = |i: usize| pos[o + i] as f64;
    let (ux, uy, uz) = (p(3) - p(0), p(4) - p(1), p(5) - p(2));
    let (vx, vy, vz) = (p(6) - p(0), p(7) - p(1), p(8) - p(2));
    let n = [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx];
    // длина не меньше любой из составляющих — точный счёт только у щепок
    !n.iter().any(|x| x.abs() > 2e-6) && js_hypot3(n[0], n[1], n[2]) < 1e-6
}

/// Номер вершины у каждого угла (по ключу 0.001), число вершин. Номера — в
/// порядке первой встречи; дальше рёбра — одно число `ek2`, а не пара ключей
/// из шести i64 в хеш-карте
pub(crate) fn corner_ids(pos: &[f32]) -> (Vec<u32>, usize) {
    // своя таблица вместо HashMap: подсчёты рёбер и загибов зовут это сотни
    // раз за команду
    let nc = pos.len() / 9 * 3;
    let mut bits = (nc / 2).max(16).next_power_of_two().trailing_zeros();
    let mut tab = vec![u32::MAX; 1 << bits];
    let mut keys: Vec<K> = Vec::with_capacity(nc / 5);
    let slot = |k: &K, bits: u32| {
        let h = (k.0 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .wrapping_add((k.1 as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f))
            .wrapping_add((k.2 as u64).wrapping_mul(0x1656_67b1_9e37_79f9));
        ((h ^ h >> 29).wrapping_mul(0xbf58_476d_1ce4_e5b9) >> (64 - bits)) as usize
    };
    let mut cid: Vec<u32> = Vec::with_capacity(nc);
    for c in 0..nc {
        let k = key_at(pos, c * 3);
        // чаще всего вершина уже была у соседней грани
        if let Some(&n) = cid[c.saturating_sub(5)..].iter().rev().find(|&&n| keys[n as usize] == k) {
            cid.push(n);
            continue;
        }
        let mut i = slot(&k, bits);
        let id = loop {
            let t = tab[i];
            if t == u32::MAX {
                let n = keys.len() as u32;
                tab[i] = n;
                keys.push(k);
                break n;
            }
            if keys[t as usize] == k {
                break t;
            }
            i = (i + 1) & (tab.len() - 1);
        };
        cid.push(id);
        if keys.len() * 2 > tab.len() {
            bits += 1;
            tab = vec![u32::MAX; 1 << bits];
            for (n, k) in keys.iter().enumerate() {
                let mut i = slot(k, bits);
                while tab[i] != u32::MAX {
                    i = (i + 1) & (tab.len() - 1);
                }
                tab[i] = n as u32;
            }
        }
    }
    (cid, keys.len())
}

/// Полурёбра a→b по начальной вершине: то же, что карта «полуребро → его
/// последний треугольник», без хеша
pub(crate) struct Half {
    off: Vec<u32>,
    to: Vec<(u32, u32)>,
}
impl Half {
    /// `v(c)` — вершина угла `c`, `nc` — число углов
    pub(crate) fn new(nc: usize, nv: usize, v: impl Fn(usize) -> usize) -> Half {
        let mut off = vec![0u32; nv + 1];
        for c in 0..nc {
            off[v(c)] += 1;
        }
        let mut sum = 0;
        for x in off.iter_mut() {
            sum += *x;
            *x = sum;
        }
        let mut to = vec![(0, 0); nc];
        for c in (0..nc).rev() {
            let i = &mut off[v(c)];
            *i -= 1;
            to[*i as usize] = (v(if c % 3 == 2 { c - 2 } else { c + 1 }) as u32, (c / 3) as u32);
        }
        Half { off, to }
    }
    /// полурёбра из вершины: (конец, треугольник) по возрастанию треугольника
    #[inline]
    pub(crate) fn from(&self, a: usize) -> &[(u32, u32)] {
        &self.to[self.off[a] as usize..self.off[a + 1] as usize]
    }
    #[inline]
    pub(crate) fn get(&self, a: usize, b: usize) -> Option<usize> {
        self.from(a).iter().rev().find(|x| x.0 as usize == b).map(|x| x.1 as usize)
    }
}

/// Обойти рёбра: `f` получает стороны одного ребра — (вершина с большим
/// номером, номер стороны `t * 3 + e`), по возрастанию сторон. Стороны
/// раскладываются по меньшей вершине, без хеш-карты: у вершины их единицы
pub(crate) fn each_edge(cid: &[u32], nv: usize, mut f: impl FnMut(&[(u32, u32)])) {
    let next = |c: usize| if c % 3 == 2 { c - 2 } else { c + 1 };
    let mut at = vec![0u32; nv + 1];
    for c in 0..cid.len() {
        let (a, b) = (cid[c], cid[next(c)]);
        if a != b {
            at[a.min(b) as usize] += 1;
        }
    }
    let mut sum = 0;
    for x in at.iter_mut() {
        sum += *x;
        *x = sum;
    }
    let mut el = vec![(0u32, 0u32); sum as usize];
    // с конца: at[v] становится началом, стороны — по возрастанию
    for c in (0..cid.len()).rev() {
        let (a, b) = (cid[c], cid[next(c)]);
        if a != b {
            let i = &mut at[a.min(b) as usize];
            *i -= 1;
            el[*i as usize] = (a.max(b), c as u32);
        }
    }
    for v in 0..nv {
        let l = &mut el[at[v] as usize..at[v + 1] as usize];
        if l.len() > 24 {
            l.sort_unstable();
        } else {
            for i in 1..l.len() {
                let mut j = i;
                while j > 0 && l[j - 1].0 > l[j].0 {
                    l.swap(j - 1, j);
                    j -= 1;
                }
            }
        }
        let mut i = 0;
        while i < l.len() {
            let mut j = i + 1;
            while j < l.len() && l[j].0 == l[i].0 {
                j += 1;
            }
            f(&l[i..j]);
            i = j;
        }
    }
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

/// (открытые рёбра — без вырожденных треугольников, немногообразные — по всем)
pub fn edge_defects(pos: &[f32]) -> (usize, usize) {
    let f = crate::afterbool::facts(pos);
    (f.open, f.over)
}

/// `openEdgeCount()`.
pub fn open_edge_count(pos: &[f32]) -> usize {
    edge_defects(pos).0
}

/// `nonManifoldEdgeCount()`: рёбра на трёх и больше треугольниках
/// (вырожденные треугольники здесь считаются, в отличие от открытых рёбер).
pub fn non_manifold_edge_count(pos: &[f32]) -> usize {
    edge_defects(pos).1
}

/// `turnedEdgeCount(pos)`: рёбра ровно на двух треугольниках, которые обходят
/// его в одну сторону: один из них вывернут. Счёт граней такого не видит, а
/// boolmesh тело не берёт, и запасной движок рвёт его
pub fn turned_edge_count(pos: &[f32]) -> usize {
    crate::afterbool::facts(pos).turned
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

#[cfg(test)]
mod edge_tests {
    use super::*;
    use std::collections::HashMap;

    /// псевдослучайная сетка на редкой решётке: много общих рёбер, рёбра на
    /// трёх и больше гранях, вырожденные и встречные треугольники
    fn soup(seed: u64, nt: usize, side: u64, step: f32) -> Vec<f32> {
        let mut x = seed | 1;
        (0..nt * 9).map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 20) % side) as f32 * step - side as f32 * step / 3.0
        }).collect()
    }

    /// прежний счёт: рёбра в HashMap по ключам вершин
    fn slow(pos: &[f32]) -> [usize; 5] {
        let mut m: HashMap<(K, K), Vec<(usize, bool)>> = HashMap::new();
        for t in 0..pos.len() / 9 {
            let k = [0, 3, 6].map(|o| key_at(pos, t * 9 + o));
            for e in 0..3 {
                let (a, b) = (k[e], k[(e + 1) % 3]);
                if a != b {
                    m.entry((a.min(b), a.max(b))).or_default().push((t, a < b));
                }
            }
        }
        let nn = |t: usize| {
            let p = [0, 3, 6].map(|o| at(pos, t * 9 + o));
            let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            let l2 = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
            let s = 1.0 / l2.sqrt();
            if l2 > 1e-18 { Some([n[0] * s, n[1] * s, n[2] * s]) } else { None }
        };
        let mut r = [0; 5];
        for l in m.values() {
            r[0] += (l.iter().filter(|x| !degenerate(pos, x.0 * 9)).count() == 1) as usize;
            r[1] += (l.len() > 2) as usize;
            if l.len() == 2 {
                r[2] += (l[0].1 == l[1].1) as usize;
                if let (Some(a), Some(b)) = (nn(l[0].0), nn(l[1].0)) {
                    let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                    r[3] += (d < -0.98) as usize;
                }
            }
        }
        r[4] = r[3];
        r
    }

    #[test]
    fn edge_counts_match_the_hash_map_ones() {
        for (i, (nt, side, step)) in [(0, 3, 1.0), (1, 3, 1.0), (40, 3, 1.0), (300, 5, 0.0004), (2000, 6, 0.7), (6000, 14, 13.37), (3000, 60, 0.0305)].into_iter().enumerate() {
            for seed in 1..6u64 {
                let pos = soup(seed * 7919 + i as u64, nt, side, step);
                let (folds, wedges) = crate::fold_kinds(&pos);
                assert_eq!([open_edge_count(&pos), non_manifold_edge_count(&pos), turned_edge_count(&pos), crate::folded_edge_count(&pos), folds + wedges], slow(&pos), "{nt} {side} {step} {seed}");
            }
        }
    }

    #[test]
    fn corners_are_numbered_by_first_meeting() {
        let pos = soup(5, 4000, 40, 0.01);
        let (cid, nv) = corner_ids(&pos);
        let mut id: HashMap<K, u32> = HashMap::new();
        for (c, &g) in cid.iter().enumerate() {
            let n = id.len() as u32;
            assert_eq!(*id.entry(key_at(&pos, c * 3)).or_insert(n), g);
        }
        assert_eq!(id.len(), nv);
    }

    #[test]
    fn keys_round_like_js() {
        let slow = |v: f64| (v * 1000.0 + 0.0).floor() + if v * 1000.0 - (v * 1000.0).floor() >= 0.5 { 1.0 } else { 0.0 };
        for i in -4000..4000 {
            let v = i as f64 * 0.000125;
            for v in [v, f64::from_bits(v.to_bits() + 1), (v as f32 * 37.3) as f64, v * 1e15] {
                assert_eq!(key_of(v, 0.0, -v).0, slow(v) as i64, "{v}");
            }
        }
        assert_eq!(key_of(f64::NAN, f64::INFINITY, -0.0004), (0, i64::MAX, 0));
    }
}
