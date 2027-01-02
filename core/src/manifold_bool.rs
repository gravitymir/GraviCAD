//! Булевы через boolmesh — Manifold (elalish/manifold), переписанный на чистом
//! Rust (крейт boolmesh, MPL-2.0). По построению выдаёт замкнутое
//! многообразное тело: без щелей и рёбер на трёх гранях, которые оставляет
//! `mesh_boolean` и потом лечит ремонт.
//!
//! Один и тот же код считает во вкладке (zc_core.wasm, `zc_manifold_boolean`)
//! и на сервере (нативно, `bool_auto`) — бит в бит, как остальное ядро.
//!
//! Вход — наши треугольники: вершины склеиваются по `key_of` (0.001 мм, как
//! во всём ядре), вырожденные выбрасываются, вывернутые треугольники
//! (все три ребра встречают соседа в том же направлении) переворачиваются.
//! Тело после этого не замкнуто или ребро у четырёх граней (тела касаются
//! ребром — Manifold такое принимал и терял объём) — `None`, считает
//! `mesh_boolean`.

use crate::boolean::{mesh_boolean, NeedJs, Op};
use crate::{key_of, FxMap};
use boolmesh::prelude::{compute_boolean, Manifold, OpType};
use std::sync::atomic::{AtomicU8, Ordering};

type K = (i64, i64, i64);

/// Треугольники → вершины (первая встреченная точка ключа) и номера.
fn index(tris: &[f64]) -> (Vec<f64>, Vec<usize>) {
    let mut ids: FxMap<K, usize> = FxMap::default();
    let mut pos: Vec<f64> = Vec::new();
    let mut idx: Vec<usize> = Vec::with_capacity(tris.len() / 3);
    for t in tris.chunks_exact(9) {
        let mut c = [0usize; 3];
        for j in 0..3 {
            let (x, y, z) = (t[j * 3], t[j * 3 + 1], t[j * 3 + 2]);
            let n = pos.len() / 3;
            let id = *ids.entry(key_of(x, y, z)).or_insert_with(|| {
                pos.extend_from_slice(&[x, y, z]);
                n
            });
            c[j] = id;
        }
        if c[0] == c[1] || c[1] == c[2] || c[2] == c[0] {
            continue;
        }
        idx.extend_from_slice(&c);
    }
    (pos, idx)
}

/// Вывернутый треугольник: каждое его направленное ребро уже есть у соседа,
/// а встречного нет — переворачиваем (почти вырожденные треугольники после
/// прошлых операций, их не ловит folded_edge_count). До четырёх проходов.
fn fix_orientation(idx: &mut [usize]) {
    for _ in 0..4 {
        let mut d: FxMap<(usize, usize), u32> = FxMap::default();
        for t in idx.chunks_exact(3) {
            for e in 0..3 {
                *d.entry((t[e], t[(e + 1) % 3])).or_insert(0) += 1;
            }
        }
        let mut flips = Vec::new();
        for (i, t) in idx.chunks_exact(3).enumerate() {
            let bad = (0..3).all(|e| {
                let (a, b) = (t[e], t[(e + 1) % 3]);
                d.get(&(a, b)).copied().unwrap_or(0) > 1 && !d.contains_key(&(b, a))
            });
            if bad {
                flips.push(i);
            }
        }
        if flips.is_empty() {
            return;
        }
        for i in flips {
            idx.swap(i * 3 + 1, i * 3 + 2);
        }
    }
}

/// Участки, вывернутые целиком: `fix_orientation` видит только одиночный
/// треугольник, у которого неверны все три ребра. Замкнутая сетка (каждое
/// ребро ровно у двух треугольников) обходится по соседям, и в каждой
/// оболочке все треугольники смотрят согласно. Сторона: оболочка, которая не
/// лежит внутри другой, — наружу; полость — как было у большей части площади.
/// Без этого тело с вывернутыми стенками уходило в запасной движок, и
/// вывернутое оставалось в результате (magnet: 165 и 251 ребро).
/// Возвращает число повёрнутых треугольников; None — сетка не замкнута или
/// не ориентируется, номера не тронуты.
fn align_shells(pos: &[f64], idx: &mut [usize]) -> Option<usize> {
    let n = idx.len() / 3;
    // ребро → (треугольник, обходит ли от меньшей вершины к большей)
    let mut on: FxMap<(usize, usize), [(usize, bool); 2]> = FxMap::default();
    let mut cnt: FxMap<(usize, usize), u32> = FxMap::default();
    for t in 0..n {
        for e in 0..3 {
            let (a, b) = (idx[t * 3 + e], idx[t * 3 + (e + 1) % 3]);
            let k = (a.min(b), a.max(b));
            let c = cnt.entry(k).or_insert(0);
            if *c == 2 {
                return None;
            }
            on.entry(k).or_insert([(usize::MAX, false); 2])[*c as usize] = (t, a < b);
            *c += 1;
        }
    }
    if cnt.values().any(|&c| c != 2) {
        return None;
    }
    let p = |v: usize| [pos[v * 3], pos[v * 3 + 1], pos[v * 3 + 2]];
    let mut turn: Vec<Option<bool>> = vec![None; n];
    // оболочки: треугольники, габарит
    let mut shells: Vec<(Vec<usize>, [f64; 3], [f64; 3])> = Vec::new();
    for s in 0..n {
        if turn[s].is_some() {
            continue;
        }
        turn[s] = Some(false);
        let (mut list, mut lo, mut hi) = (vec![s], [f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        let mut i = 0;
        while i < list.len() {
            let t = list[i];
            i += 1;
            for e in 0..3 {
                let (a, b) = (idx[t * 3 + e], idx[t * 3 + (e + 1) % 3]);
                let q = p(a);
                for k in 0..3 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
                let two = on[&(a.min(b), a.max(b))];
                let (u, dir) = if two[0].0 == t { two[1] } else { two[0] };
                // оба обходят ребро в одну сторону — один из них вывернут
                let want = turn[t].unwrap() ^ (dir == (a < b));
                match turn[u] {
                    None => {
                        turn[u] = Some(want);
                        list.push(u);
                    }
                    Some(w) if w != want => return None,
                    _ => {}
                }
            }
        }
        shells.push((list, lo, hi));
    }
    let mut flips = 0;
    for (k, (list, lo, hi)) in shells.iter().enumerate() {
        // согласная оболочка остаётся как есть, даже если это полость
        if list.iter().all(|&t| turn[t] == Some(false)) {
            continue;
        }
        let (mut vol, mut kept, mut turned) = (0.0, 0.0, 0.0);
        for &t in list {
            let (a, b, c) = (p(idx[t * 3]), p(idx[t * 3 + 1]), p(idx[t * 3 + 2]));
            // от угла габарита: далеко от нуля объём терял бы знаки
            let d = |q: [f64; 3]| [q[0] - lo[0], q[1] - lo[1], q[2] - lo[2]];
            let (a, b, c) = (d(a), d(b), d(c));
            let v = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0]);
            let (u, w) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
            let x = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
            let area = (x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt();
            if turn[t] == Some(true) {
                vol -= v;
                turned += area;
            } else {
                vol += v;
                kept += area;
            }
        }
        let inside = shells.iter().enumerate().any(|(j, o)| j != k && (0..3).all(|i| o.1[i] < lo[i] && o.2[i] > hi[i]));
        let other = if inside { turned > kept } else { vol < 0.0 };
        for &t in list {
            if (turn[t] == Some(true)) != other {
                idx.swap(t * 3 + 1, t * 3 + 2);
                flips += 1;
            }
        }
    }
    Some(flips)
}

/// `align_shells` для сетки: треугольники, вывернутые относительно соседей,
/// повёрнуты; координаты и порядок треугольников те же. None — нечего
/// поворачивать или сетка не замкнута.
pub fn align_mesh(pos: &[f32]) -> Option<(Vec<f32>, usize)> {
    let p64: Vec<f64> = pos.iter().map(|&x| x as f64).collect();
    let mut ids: FxMap<K, usize> = FxMap::default();
    let mut v = Vec::new();
    // без вырожденных: у них нет стороны, и в обход они не идут
    let (mut idx, mut from) = (Vec::new(), Vec::new());
    for (t, c) in p64.chunks_exact(9).enumerate() {
        let k = [0, 3, 6].map(|j| {
            let n = v.len() / 3;
            *ids.entry(key_of(c[j], c[j + 1], c[j + 2])).or_insert_with(|| {
                v.extend_from_slice(&c[j..j + 3]);
                n
            })
        });
        if k[0] != k[1] && k[1] != k[2] && k[2] != k[0] {
            idx.extend_from_slice(&k);
            from.push(t);
        }
    }
    let was = idx.clone();
    let flips = align_shells(&v, &mut idx).filter(|&n| n > 0)?;
    let mut out = pos.to_vec();
    for (i, &t) in from.iter().enumerate() {
        if idx[i * 3 + 1] != was[i * 3 + 1] {
            for k in 0..3 {
                out.swap(t * 9 + 3 + k, t * 9 + 6 + k);
            }
        }
    }
    Some((out, flips))
}

/// Каждое ребро — ровно у двух треугольников, обходящих его навстречу
/// (как manifoldOf в geom.js).
fn closed_two_manifold(idx: &[usize]) -> bool {
    let mut uses: FxMap<(usize, usize), u32> = FxMap::default();
    for t in idx.chunks_exact(3) {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            let k = if a < b { (a, b) } else { (b, a) };
            *uses.entry(k).or_insert(0) += if a < b { 1 } else { 1000 };
        }
    }
    !uses.is_empty() && uses.values().all(|&u| u == 1001)
}

fn solid(tris: &[f64]) -> Option<Manifold> {
    solid_by(tris, |p| p)
}

/// То же, но вершины узнаются по исходным координатам, а стоят там, куда
/// их переносит `at`. Узнавать их после переноса нельзя: у тела без сетки
/// 0.001 есть вершины ближе микрона, отражение сводило их ключи в один, и
/// boolmesh отказывал (shelf --wide 23900003: запасной движок, 12 тысяч
/// разрывов, 400 с)
fn solid_by(tris: &[f64], at: impl Fn([f64; 3]) -> [f64; 3]) -> Option<Manifold> {
    let (mut pos, mut idx) = index(tris);
    for p in pos.chunks_exact_mut(3) {
        let q = at([p[0], p[1], p[2]]);
        p.copy_from_slice(&q);
    }
    fix_orientation(&mut idx);
    if !closed_two_manifold(&idx) && (align_shells(&pos, &mut idx).is_none() || !closed_two_manifold(&idx)) {
        return None;
    }
    Manifold::new(&pos, &idx).ok()
}

/// Ключ склейки точки результата: по координатам f32, как их увидит модель.
fn key32(p: [f64; 3]) -> K {
    key_of(p[0] as f32 as f64, p[1] as f32 as f64, p[2] as f32 as f64)
}

/// Результат boolmesh переводится во float32 и склеивается по `key_of`
/// (0.001 мм): точки с одним ключом сливаются. Если такие точки соединены
/// ребром, это ребро схлопывается здесь же, в топологии: оба треугольника
/// у ребра уходят, а вторая точка заменяется первой. Схлопывание делается
/// только при условии связи: общие соседи концов ребра — ровно две вершины
/// напротив него. Иначе слияние дало бы ребро на трёх гранях; такое ребро
/// оставляем как есть. Короткие рёбра идут от коротких к длинным, поэтому
/// группы из трёх и больше точек схлопываются цепочкой.
/// Возвращает число схлопнутых рёбер.
fn collapse_same_key(ps: &[[f64; 3]], tris: &mut Vec<[usize; 3]>) -> usize {
    let keys: Vec<K> = ps.iter().map(|&p| key32(p)).collect();
    let mut cand: Vec<(usize, usize)> = Vec::new();
    for t in tris.iter() {
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            if a < b && keys[a] == keys[b] {
                cand.push((a, b));
            }
        }
    }
    collapse_edges(ps, tris, cand, false)
}

/// Иглы — треугольники нулевой площади (по `cross32`) с ребром короче
/// 0.05 мм: это ребро схлопываем, если ни один треугольник веера
/// сдвигаемой точки не перевернётся и не станет плоским.
fn collapse_needles(ps: &[[f64; 3]], tris: &mut Vec<[usize; 3]>) -> usize {
    let len = |a: usize, b: usize| (0..3).map(|k| (ps[a][k] - ps[b][k]).powi(2)).sum::<f64>();
    let mut cand: Vec<(usize, usize)> = Vec::new();
    for t in tris.iter() {
        if cross32(ps, t).1 >= 1e-6 {
            continue;
        }
        let e = (0..3).min_by(|&x, &y| len(t[x], t[(x + 1) % 3]).total_cmp(&len(t[y], t[(y + 1) % 3]))).unwrap();
        let (a, b) = (t[e], t[(e + 1) % 3]);
        if len(a, b) < 2.5e-3 {
            cand.push((a.min(b), a.max(b)));
        }
    }
    collapse_edges(ps, tris, cand, true)
}

/// Схлопывает рёбра-кандидаты от коротких к длинным: оба треугольника у
/// ребра уходят, вторая точка заменяется первой. Только при условии связи —
/// общие соседи концов ребра ровно две вершины напротив него, иначе вышло бы
/// ребро на трёх гранях. Возвращает число схлопнутых рёбер.
fn collapse_edges(ps: &[[f64; 3]], tris: &mut Vec<[usize; 3]>, pairs: Vec<(usize, usize)>, guard: bool) -> usize {
    let nv = ps.len();
    let mut cand: Vec<(f64, usize, usize)> = pairs
        .into_iter()
        .map(|(a, b)| ((0..3).map(|i| (ps[a][i] - ps[b][i]).powi(2)).sum::<f64>(), a, b))
        .collect();
    if cand.is_empty() {
        return 0;
    }
    cand.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    cand.dedup_by(|x, y| x.1 == y.1 && x.2 == y.2);
    let mut vt: Vec<Vec<usize>> = vec![Vec::new(); nv];
    for (i, t) in tris.iter().enumerate() {
        for &v in t {
            vt[v].push(i);
        }
    }
    let mut alive = vec![true; tris.len()];
    let mut rep: Vec<usize> = (0..nv).collect();
    let find = |rep: &Vec<usize>, mut v: usize| {
        while rep[v] != v {
            v = rep[v];
        }
        v
    };
    let mut done = 0;
    for &(_, a0, b0) in &cand {
        let (a, b) = (find(&rep, a0), find(&rep, b0));
        if a == b {
            continue;
        }
        let (a, b) = (a.min(b), a.max(b));
        let ta: Vec<usize> = vt[a].iter().copied().filter(|&i| alive[i]).collect();
        let tb: Vec<usize> = vt[b].iter().copied().filter(|&i| alive[i]).collect();
        let shared: Vec<usize> = ta.iter().copied().filter(|i| tb.contains(i)).collect();
        if shared.len() != 2 {
            continue;
        }
        let apex: Vec<usize> = shared
            .iter()
            .map(|&i| tris[i].iter().copied().find(|&v| v != a && v != b).unwrap())
            .collect();
        if apex[0] == apex[1] {
            continue;
        }
        let nb = |ts: &[usize], me: usize| {
            let mut n: Vec<usize> = ts.iter().flat_map(|&i| tris[i]).filter(|&v| v != me).collect();
            n.sort_unstable();
            n.dedup();
            n
        };
        let (na, nbb) = (nb(&ta, a), nb(&tb, b));
        let common = na.iter().filter(|v| **v != b && nbb.contains(v)).count();
        if common != 2 {
            continue;
        }
        // С защитой: какую точку двигать — первую, где веер не
        // переворачивается и не становится плоским.
        let (a, b, tb) = if !guard {
            (a, b, tb)
        } else {
            let ok = |keep: usize, go: usize, ts: &[usize]| {
                ts.iter().filter(|i| !shared.contains(i)).all(|&i| {
                    let (n0, l0) = cross32(ps, &tris[i]);
                    let t2 = tris[i].map(|v| if v == go { keep } else { v });
                    let (n1, l1) = cross32(ps, &t2);
                    n0[0] * n1[0] + n0[1] * n1[1] + n0[2] * n1[2] > 0.0 && l1 >= l0.min(1e-6)
                })
            };
            if ok(a, b, &tb) {
                (a, b, tb)
            } else if ok(b, a, &ta) {
                (b, a, ta)
            } else {
                continue;
            }
        };
        for &i in &shared {
            alive[i] = false;
        }
        for &i in &tb {
            if alive[i] {
                for v in tris[i].iter_mut() {
                    if *v == b {
                        *v = a;
                    }
                }
                vt[a].push(i);
            }
        }
        vt[b].clear();
        rep[b] = a;
        done += 1;
    }
    let mut k = 0;
    for i in 0..tris.len() {
        if alive[i] {
            tris[k] = tris[i];
            k += 1;
        }
    }
    tris.truncate(k);
    done
}

/// Тела касаются точкой или ребром (зеркальная копия встаёт вплотную к
/// оригиналу): Manifold держит там две вершины в одном месте, а склейка по
/// ключу слила бы их в ребро на трёх-четырёх гранях. Каждую такую вершину
/// сдвигаем на 1 мкм прочь от общей середины вееров группы, вдоль своего
/// листа, — ключи становятся разными. Сдвиг только туда, где ни один
/// треугольник веера не переворачивается. Возвращает число раздвинутых
/// вершин.
fn split_pinches(ps: &mut [[f64; 3]], tris: &[[usize; 3]]) -> usize {
    let mut used = vec![false; ps.len()];
    for t in tris {
        for &v in t {
            used[v] = true;
        }
    }
    let mut g: FxMap<K, Vec<usize>> = FxMap::default();
    for (i, &p) in ps.iter().enumerate() {
        if used[i] {
            g.entry(key32(p)).or_default().push(i);
        }
    }
    let mut groups: Vec<Vec<usize>> = g.into_values().filter(|v| v.len() > 1).collect();
    if groups.is_empty() {
        return 0;
    }
    groups.sort_unstable();
    let mut want = vec![false; ps.len()];
    for v in groups.iter().flatten() {
        want[*v] = true;
    }
    // Направление — к середине соседей по вееру: вдоль своего листа, прочь
    // от точки касания.
    let mut c = vec![[0.0f64; 4]; ps.len()];
    for t in tris {
        for e in 0..3 {
            let v = t[e];
            if want[v] {
                for o in [t[(e + 1) % 3], t[(e + 2) % 3]] {
                    for i in 0..3 {
                        c[v][i] += ps[o][i];
                    }
                    c[v][3] += 1.0;
                }
            }
        }
    }
    // 1 мкм на сторону: две точки расходятся на 2 мкм, ключи по 0.001 мм
    // становятся разными по какой-то оси (2/√3 > 1).
    let step = 0.001;
    let mut fan: FxMap<usize, Vec<usize>> = FxMap::default();
    for (i, t) in tris.iter().enumerate() {
        for &v in t {
            if want[v] {
                fan.entry(v).or_default().push(i);
            }
        }
    }
    let nrm = |ps: &[[f64; 3]], t: &[usize; 3]| {
        let (a, b, c) = (ps[t[0]], ps[t[1]], ps[t[2]]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]]
    };
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let mut moved = 0;
    for gr in &groups {
        let cen = |v: usize| [c[v][0] / c[v][3], c[v][1] / c[v][3], c[v][2] / c[v][3]];
        let live: Vec<usize> = gr.iter().copied().filter(|&v| c[v][3] > 0.0).collect();
        if live.len() < 2 {
            continue;
        }
        let mut m = [0.0f64; 3];
        for &v in &live {
            let q = cen(v);
            for i in 0..3 {
                m[i] += q[i] / live.len() as f64;
            }
        }
        for &v in &live {
            let q = cen(v);
            let d = [q[0] - m[0], q[1] - m[1], q[2] - m[2]];
            // Кандидаты: от общей середины, затем к каждому соседу по вееру
            // (ближе к первому — раньше). Берём первый, где ни один
            // треугольник веера не переворачивается.
            let mut cands: Vec<[f64; 3]> = vec![d];
            let ft = fan.get(&v).cloned().unwrap_or_default();
            let mut nbr: Vec<usize> = ft.iter().flat_map(|&i| tris[i]).filter(|&o| o != v).collect();
            nbr.sort_unstable();
            nbr.dedup();
            let mut dirs: Vec<(f64, [f64; 3])> = nbr
                .iter()
                .map(|&o| [ps[o][0] - ps[v][0], ps[o][1] - ps[v][1], ps[o][2] - ps[v][2]])
                .filter(|e| dot(*e, *e) > 0.0)
                .map(|e| {
                    let l = dot(e, e).sqrt();
                    let e = [e[0] / l, e[1] / l, e[2] / l];
                    let dl = dot(d, d).sqrt().max(1e-300);
                    (-dot(e, d) / dl, e)
                })
                .collect();
            dirs.sort_by(|a, b| a.0.total_cmp(&b.0));
            cands.extend(dirs.into_iter().filter(|x| x.0 < 0.0).map(|x| x.1));
            let p0 = ps[v];
            let n0: Vec<[f64; 3]> = ft.iter().map(|&i| nrm(ps, &tris[i])).collect();
            let mut ok = false;
            for e in cands {
                let l = dot(e, e).sqrt();
                if l == 0.0 {
                    continue;
                }
                for i in 0..3 {
                    ps[v][i] = p0[i] + e[i] / l * step;
                }
                if ft.iter().zip(&n0).all(|(&i, &a)| dot(nrm(ps, &tris[i]), a) > 0.0) {
                    ok = true;
                    break;
                }
            }
            if ok {
                moved += 1;
            } else {
                ps[v] = p0;
            }
        }
    }
    moved
}

/// Треугольники при вершине по возрастанию номера (повтор — на каждый угол):
/// смещения и плоский массив, а не `Vec` на вершину в хеш-карте
struct VertTris {
    off: Vec<u32>,
    buf: Vec<u32>,
}
impl VertTris {
    fn new(nv: usize, tris: &[[usize; 3]]) -> VertTris {
        let mut off = vec![0u32; nv + 1];
        for t in tris {
            for &v in t {
                off[v + 1] += 1;
            }
        }
        for v in 0..nv {
            off[v + 1] += off[v];
        }
        let mut fill: Vec<u32> = off[..nv].to_vec();
        let mut buf = vec![0u32; off[nv] as usize];
        for (i, t) in tris.iter().enumerate() {
            for &v in t {
                buf[fill[v] as usize] = i as u32;
                fill[v] += 1;
            }
        }
        VertTris { off, buf }
    }
    fn of(&self, v: usize) -> &[u32] {
        &self.buf[self.off[v] as usize..self.off[v + 1] as usize]
    }
}

/// Направленное ребро a→b → треугольник (последний с ним, как `insert` в
/// хеш-карту): исходящие рёбра по вершинам, поиск — с конца списка
struct HalfEdges {
    off: Vec<u32>,
    buf: Vec<(u32, u32)>,
}
impl HalfEdges {
    fn new(nv: usize, tris: &[[usize; 3]]) -> HalfEdges {
        let mut off = vec![0u32; nv + 1];
        for t in tris {
            for &v in t {
                off[v + 1] += 1;
            }
        }
        for v in 0..nv {
            off[v + 1] += off[v];
        }
        let mut fill: Vec<u32> = off[..nv].to_vec();
        let mut buf = vec![(0u32, 0u32); off[nv] as usize];
        for (i, t) in tris.iter().enumerate() {
            for e in 0..3 {
                let a = t[e];
                buf[fill[a] as usize] = (t[(e + 1) % 3] as u32, i as u32);
                fill[a] += 1;
            }
        }
        HalfEdges { off, buf }
    }
    fn get(&self, a: usize, b: usize) -> Option<usize> {
        self.buf[self.off[a] as usize..self.off[a + 1] as usize].iter().rev().find(|x| x.0 as usize == b).map(|x| x.1 as usize)
    }
}

/// Удвоенная площадь треугольника по координатам f32, как `degenerate` в
/// cracks.rs: меньше 1e-6 — ядро считает треугольник вырожденным и его
/// рёбра открытыми.
fn cross32(ps: &[[f64; 3]], t: &[usize; 3]) -> ([f64; 3], f64) {
    let q = |v: usize| ps[v].map(|x| x as f32 as f64);
    let (a, b, c) = (q(t[0]), q(t[1]), q(t[2]));
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let n = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
    (n, crate::js_hypot3(n[0], n[1], n[2]))
}

/// Колпачки — треугольники нулевой площади, у которых вершина лежит на
/// противоположном ребре (Т-стык, разрешённый плоским треугольником).
/// Переворачиваем их длинное ребро: колпачок и сосед за этим ребром
/// становятся двумя треугольниками соседа, разрезанного в точке колпачка.
/// Переворот только если новое ребро ещё не занято, оба новых треугольника
/// не вырождены и смотрят туда же, куда сосед. Возвращает число переворотов.
fn flip_caps(ps: &[[f64; 3]], tris: &mut Vec<[usize; 3]>) -> usize {
    let mut flips = 0;
    for _ in 0..8 {
        let mut he: FxMap<(usize, usize), usize> = FxMap::default();
        for (i, t) in tris.iter().enumerate() {
            for e in 0..3 {
                he.insert((t[e], t[(e + 1) % 3]), i);
            }
        }
        let mut busy = vec![false; tris.len()];
        let mut n = 0;
        for i in 0..tris.len() {
            if busy[i] || cross32(ps, &tris[i]).1 >= 1e-6 {
                continue;
            }
            let t = tris[i];
            let len = |a: usize, b: usize| (0..3).map(|k| (ps[a][k] - ps[b][k]).powi(2)).sum::<f64>();
            let mut es = [0usize, 1, 2];
            es.sort_by(|&x, &y| len(t[y], t[(y + 1) % 3]).total_cmp(&len(t[x], t[(x + 1) % 3])));
            'edge: for e in es {
                let (a, b, c) = (t[e], t[(e + 1) % 3], t[(e + 2) % 3]);
                let Some(&j) = he.get(&(b, a)) else { continue };
                if busy[j] || j == i {
                    continue 'edge;
                }
                let u = tris[j];
                let Some(&d) = u.iter().find(|&&v| v != a && v != b) else { continue };
                if d == c || he.contains_key(&(c, d)) || he.contains_key(&(d, c)) {
                    continue 'edge;
                }
                let (nu, lu) = cross32(ps, &u);
                if lu < 1e-6 {
                    continue 'edge;
                }
                let t1 = [a, d, c];
                let t2 = [d, b, c];
                let (n1, l1) = cross32(ps, &t1);
                let (n2, l2) = cross32(ps, &t2);
                let dot = |x: [f64; 3], y: [f64; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
                let lt = cross32(ps, &t).1;
                if l1.min(l2) <= lt || dot(n1, nu) <= 0.0 || dot(n2, nu) <= 0.0 {
                    continue 'edge;
                }
                tris[i] = t1;
                tris[j] = t2;
                busy[i] = true;
                busy[j] = true;
                for k in 0..3 {
                    he.remove(&(t[k], t[(k + 1) % 3]));
                    he.remove(&(u[k], u[(k + 1) % 3]));
                }
                for (x, tt) in [(i, t1), (j, t2)] {
                    for k in 0..3 {
                        he.insert((tt[k], tt[(k + 1) % 3]), x);
                    }
                }
    n += 1;
                break;
            }
        }
        flips += n;
        if n == 0 {
            break;
        }
    }
    flips
}

/// Плавники — два плоских треугольника спина к спине у общего ребра
/// (линия касания тела и его копии): (a,b,c) и (b,a,d), где c и d — одна
/// точка (ближе 0.001 мм). Удаляем оба и сливаем d в c: соседи по рёбрам
/// b-c/c-a и a-d/d-b встают друг против друга. Только если у c и d нет
/// общих соседей, кроме a и b, (иначе вышло бы ребро на трёх гранях). Возвращает
/// число застёгнутых пар.
fn zip_fins(ps: &[[f64; 3]], tris: &mut Vec<[usize; 3]>) -> usize {
    let mut zips = 0;
    for _ in 0..8 {
        let he = HalfEdges::new(ps.len(), tris);
        let vt = VertTris::new(ps.len(), tris);
        let mut dead = vec![false; tris.len()];
        let mut touched = vec![false; tris.len()];
        let mut ren: FxMap<usize, usize> = FxMap::default();
        let mut n = 0;
        for i in 0..tris.len() {
            if touched[i] || cross32(ps, &tris[i]).1 >= 1e-6 {
                continue;
            }
            let t = tris[i];
            for e in 0..3 {
                let (a, b, c) = (t[e], t[(e + 1) % 3], t[(e + 2) % 3]);
                let Some(j) = he.get(b, a) else { continue };
                if j == i || touched[j] || cross32(ps, &tris[j]).1 >= 1e-6 {
                    continue;
                }
                let u = tris[j];
                let Some(&d) = u.iter().find(|&&v| v != a && v != b) else { continue };
                let dist = (0..3).map(|k| (ps[c][k] - ps[d][k]).powi(2)).sum::<f64>().sqrt();
                if dist >= 1e-3 {
                    continue;
                }
                // все треугольники вокруг c и d не тронуты в этом проходе
                let around: Vec<usize> = vt.of(c).iter().chain(vt.of(d).iter()).map(|&x| x as usize).collect();
                if around.iter().any(|&x| touched[x]) {
                    continue;
                }
                if c != d {
                    let nb = |v: usize| {
                        let mut s: Vec<usize> = vt
                            .of(v)
                            .iter()
                            .map(|&x| x as usize)
                            .filter(|&x| x != i && x != j)
                            .flat_map(|x| tris[x])
                            .filter(|&w| w != v)
                            .collect();
                        s.sort_unstable();
                        s.dedup();
                        s
                    };
                    let (nc, nd) = (nb(c), nb(d));
                    if nc.iter().any(|w| *w != a && *w != b && nd.contains(w)) || nc.contains(&d) {
                        continue;
                    }
                    ren.insert(d, c);
                }
                dead[i] = true;
                dead[j] = true;
                for &x in &around {
                    touched[x] = true;
                }
                touched[i] = true;
                touched[j] = true;
                n += 1;
                break;
            }
        }
        if n == 0 {
            break;
        }
        let mut k = 0;
        for i in 0..tris.len() {
            if !dead[i] {
                let mut t = tris[i];
                for v in t.iter_mut() {
                    if let Some(&w) = ren.get(v) {
                        *v = w;
                    }
                }
                tris[k] = t;
                k += 1;
            }
        }
        tris.truncate(k);
        zips += n;
    }
    zips
}

/// Точка с тремя соседями, у которой один из трёх треугольников плоский:
/// три треугольника заменяем одним по соседям (точка уходит). Только если
/// она ближе 0.001 мм к плоскости нового треугольника, а он сам не плоский
/// и смотрит туда же, куда её веер. Возвращает число убранных точек.
fn drop_valence3(ps: &[[f64; 3]], tris: &mut Vec<[usize; 3]>) -> usize {
    let vt = VertTris::new(ps.len(), tris);
    let mut dead = vec![false; tris.len()];
    let mut add: Vec<[usize; 3]> = Vec::new();
    let mut n = 0;
    for i in 0..tris.len() {
        if dead[i] || cross32(ps, &tris[i]).1 >= 1e-6 {
            continue;
        }
        for &v in &tris[i] {
            let fan: Vec<usize> = vt.of(v).iter().map(|&x| x as usize).collect();
            if fan.len() != 3 || fan.iter().any(|&x| dead[x]) {
                continue;
            }
            // край веера: у каждого треугольника ребро напротив v
            let rim: Vec<(usize, usize)> = fan
                .iter()
                .map(|&x| {
                    let t = tris[x];
                    let k = t.iter().position(|&w| w == v).unwrap();
                    (t[(k + 1) % 3], t[(k + 2) % 3])
                })
                .collect();
            let (p, q) = rim[0];
            let Some(&(_, r)) = rim.iter().find(|e| e.0 == q) else { continue };
            if !rim.iter().any(|e| *e == (r, p)) || r == p {
                continue;
            }
            let nt = [p, q, r];
            let (nn, ln) = cross32(ps, &nt);
            if ln < 1e-6 {
                continue;
            }
            let mut sum = [0.0; 3];
            for &x in &fan {
                let (m, _) = cross32(ps, &tris[x]);
                for k in 0..3 {
                    sum[k] += m[k];
                }
            }
            if sum[0] * nn[0] + sum[1] * nn[1] + sum[2] * nn[2] <= 0.0 {
                continue;
            }
            let a = ps[p];
            let h = ((ps[v][0] - a[0]) * nn[0] + (ps[v][1] - a[1]) * nn[1] + (ps[v][2] - a[2]) * nn[2]).abs() / ln;
            if h >= 1e-3 {
                continue;
            }
            for &x in &fan {
                dead[x] = true;
            }
            add.push(nt);
            n += 1;
            break;
        }
    }
    if n > 0 {
        let mut k = 0;
        for i in 0..tris.len() {
            if !dead[i] {
                tris[k] = tris[i];
                k += 1;
            }
        }
        tris.truncate(k);
        tris.extend(add);
    }
    n
}

/// Плоская область — связный кусок треугольников нулевой площади, лежащих
/// на одной прямой (линия, где тело касается своей копии). Её граница —
/// две цепочки точек вдоль прямой, туда и обратно. Область убираем, точки
/// двух цепочек в одном месте (ближе 0.001 мм) сливаем, а треугольник
/// снаружи, ребро которого перекрывает точки другой цепочки, режем в них
/// веером. Геометрия не меняется. Каждая область проверяется: сетка должна
/// остаться замкнутой (каждое ребро у двух треугольников навстречу), иначе
/// откат. Возвращает число застёгнутых областей.
fn zip_flat_regions(ps: &[[f64; 3]], tris: &mut Vec<[usize; 3]>) -> usize {
    let deg: Vec<bool> = tris.iter().map(|t| cross32(ps, t).1 < 1e-6).collect();
    if !deg.iter().any(|&d| d) {
        return 0;
    }
    let he = HalfEdges::new(ps.len(), tris);
    // связные куски плоских треугольников
    let mut comp = vec![usize::MAX; tris.len()];
    let mut regions: Vec<Vec<usize>> = Vec::new();
    for s0 in 0..tris.len() {
        if !deg[s0] || comp[s0] != usize::MAX {
            continue;
        }
        let id = regions.len();
        let mut st = vec![s0];
        let mut reg = Vec::new();
        comp[s0] = id;
        while let Some(i) = st.pop() {
            reg.push(i);
            let t = tris[i];
            for e in 0..3 {
                if let Some(j) = he.get(t[(e + 1) % 3], t[e]) {
                    if deg[j] && comp[j] == usize::MAX {
                        comp[j] = id;
                        st.push(j);
                    }
                }
            }
        }
        regions.push(reg);
    }
    let mut done = 0;
    for reg in &regions {
        let mut trial = tris.clone();
        if zip_one_region(ps, &mut trial, reg, &he) && closed_two_manifold(&trial.concat()) {
            *tris = trial;
            done += 1;
            // номера треугольников сдвинулись — остальные области в следующий раз
            break;
        }
    }
    done
}

fn zip_one_region(ps: &[[f64; 3]], tris: &mut Vec<[usize; 3]>, reg: &[usize], he: &HalfEdges) -> bool {
    let inreg: std::collections::HashSet<usize> = reg.iter().copied().collect();
    // граница: направленные рёбра куска, у которых сосед снаружи
    let mut next: FxMap<usize, usize> = FxMap::default();
    let mut outside: FxMap<(usize, usize), usize> = FxMap::default();
    for &i in reg {
        let t = tris[i];
        for e in 0..3 {
            let (a, b) = (t[e], t[(e + 1) % 3]);
            match he.get(b, a) {
                Some(j) if inreg.contains(&j) => {}
                Some(j) => {
                    if next.insert(a, b).is_some() {
                        return false;
                    }
                    outside.insert((a, b), j);
                }
                None => return false,
            }
        }
    }
    if next.len() < 3 {
        return false;
    }
    // одна петля
    let start = *next.keys().min().unwrap();
    let mut lp = vec![start];
    let mut v = next[&start];
    while v != start {
        if lp.len() > next.len() {
            return false;
        }
        lp.push(v);
        let Some(&w) = next.get(&v) else { return false };
        v = w;
    }
    if lp.len() != next.len() {
        return false;
    }
    // прямая: от первой точки к самой дальней
    let p0 = ps[lp[0]];
    let far = *lp
        .iter()
        .max_by(|&&x, &&y| {
            let d = |v: usize| (0..3).map(|k| (ps[v][k] - p0[k]).powi(2)).sum::<f64>();
            d(x).total_cmp(&d(y))
        })
        .unwrap();
    let dir = [ps[far][0] - p0[0], ps[far][1] - p0[1], ps[far][2] - p0[2]];
    let dl = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
    if dl < 1e-3 {
        return false;
    }
    let dir = dir.map(|x| x / dl);
    let sv = |v: usize| (0..3).map(|k| (ps[v][k] - p0[k]) * dir[k]).sum::<f64>();
    for &v in &lp {
        let s = sv(v);
        let off = (0..3).map(|k| (ps[v][k] - p0[k] - s * dir[k]).powi(2)).sum::<f64>().sqrt();
        if off > 1e-3 {
            return false;
        }
    }
    // две монотонные цепочки: от минимума к максимуму и обратно
    let n = lp.len();
    let imin = (0..n).min_by(|&x, &y| sv(lp[x]).total_cmp(&sv(lp[y]))).unwrap();
    let rot: Vec<usize> = (0..n).map(|k| lp[(imin + k) % n]).collect();
    let imax = (0..n).max_by(|&x, &y| sv(rot[x]).total_cmp(&sv(rot[y]))).unwrap();
    let up = &rot[..=imax];
    let mut down: Vec<usize> = rot[imax..].to_vec();
    down.push(rot[0]);
    if !up.windows(2).all(|w| sv(w[1]) > sv(w[0])) || !down.windows(2).all(|w| sv(w[1]) < sv(w[0])) {
        return false;
    }
    // станции: точки обеих цепочек, слитые по 0.001 мм
    let mut all: Vec<usize> = rot.clone();
    all.sort_by(|&x, &y| sv(x).total_cmp(&sv(y)));
    let mut rep: FxMap<usize, usize> = FxMap::default();
    let mut stations: Vec<(f64, usize)> = Vec::new();
    for &v in &all {
        let s = sv(v);
        match stations.last() {
            Some(&(s0, r)) if s - s0 < 1e-3 => {
                rep.insert(v, r);
            }
            _ => {
                stations.push((s, v));
                rep.insert(v, v);
            }
        }
    }
    // в одной цепочке две точки на одной станции — не застёгиваем
    for ch in [up, &down[..]] {
        if ch.windows(2).any(|w| rep[&w[0]] == rep[&w[1]]) {
            return false;
        }
    }
    let mut dead: std::collections::HashSet<usize> = inreg.clone();
    let mut add: Vec<[usize; 3]> = Vec::new();
    let mut outside: Vec<((usize, usize), usize)> = outside.into_iter().collect();
    outside.sort_unstable();
    for &((a, b), j) in &outside {
        // треугольник снаружи с ребром b->a: веер по станциям между b и a
        let t = tris[j];
        let k = (0..3).find(|&k| t[k] == b && t[(k + 1) % 3] == a).unwrap();
        let o = t[(k + 2) % 3];
        let (sb, sa) = (sv(b), sv(a));
        let mut mids: Vec<(f64, usize)> = stations
            .iter()
            .filter(|&&(s, _)| (s - sb) * (s - sa) < 0.0 && (s - sb).abs() >= 1e-3 && (s - sa).abs() >= 1e-3)
            .copied()
            .collect();
        if sb < sa {
            mids.sort_by(|x, y| x.0.total_cmp(&y.0));
        } else {
            mids.sort_by(|x, y| y.0.total_cmp(&x.0));
        }
        let mut chain = vec![rep[&b]];
        chain.extend(mids.iter().map(|m| m.1));
        chain.push(rep[&a]);
        dead.insert(j);
        for w in chain.windows(2) {
            let nt = [w[0], w[1], rep.get(&o).copied().unwrap_or(o)];
            if cross32(ps, &nt).1 < 1e-6 {
                return false;
            }
            add.push(nt);
        }
    }
    let mut out: Vec<[usize; 3]> = Vec::with_capacity(tris.len() + add.len());
    for (i, t) in tris.iter().enumerate() {
        if !dead.contains(&i) {
            out.push(t.map(|v| rep.get(&v).copied().unwrap_or(v)));
        }
    }
    out.extend(add);
    *tris = out;
    true
}

/// Доводка результата boolmesh до сетки, которую примет склейка по ключу
/// (0.001 мм, f32): рёбра с одним ключом схлопываются, треугольники нулевой
/// площади (колпачки, иглы, плавники, плоские области на линии касания)
/// убираются топологически, точки касания раздвигаются на 1 мкм. Без этого
/// плоские треугольники считаются вырожденными, их рёбра — открытыми, и
/// ремонт после булевой сшивает их в рёбра на трёх гранях (зеркало FINAL
/// с объединением).
fn tidy_flat(ps: &mut [[f64; 3]], tris: &mut Vec<[usize; 3]>) {
    collapse_same_key(ps, tris);
    for _ in 0..3 {
        if !tris.iter().any(|t| cross32(ps, t).1 < 1e-6) {
            break;
        }
        let mut n = flip_caps(ps, tris);
        n += collapse_needles(ps, tris);
        n += zip_fins(ps, tris);
        n += drop_valence3(ps, tris);
        for _ in 0..16 {
            let z = zip_flat_regions(ps, tris);
            n += z;
            if z == 0 {
                break;
            }
        }
        // круг ничего не поменял — следующий повторил бы его же вхолостую
        if n == 0 {
            break;
        }
    }
    split_pinches(ps, tris);
}

/// boolmesh; сбой внутри него — отказ, как и негодный вход: считает другая
/// попытка или точный движок. В wasm паника — ловушка, её ловит вкладка
/// (geomCoreTrap в geom.js) с тем же итогом
fn engine(a: &Manifold, b: &Manifold, op: OpType) -> Option<Manifold> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compute_boolean(a, b, op))).ok()?.ok()
}

/// Булева boolmesh над двумя телами (треугольники по 9 чисел). `None` —
/// вход не годится или boolmesh отказал; тогда считает `mesh_boolean`.
/// Пустой результат (вычли всё) — `Some(пусто)`.
pub fn manifold_boolean(a: &[f64], b: &[f64], op: Op) -> Option<Vec<f32>> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let ma = solid(a)?;
    let mb = solid(b)?;
    let ot = match op {
        Op::Union => OpType::Add,
        Op::Subtract => OpType::Subtract,
        Op::Intersect => OpType::Intersect,
    };
    let r = engine(&ma, &mb, ot)?;
    let mut ps: Vec<[f64; 3]> = r.ps.iter().map(|p| [p.x, p.y, p.z]).collect();
    let mut tris: Vec<[usize; 3]> = r.hs.chunks_exact(3).map(|h| [h[0].tail, h[1].tail, h[2].tail]).collect();
    tidy_flat(&mut ps, &mut tris);
    let mut out = Vec::with_capacity(tris.len() * 9);
    for t in &tris {
        for &v in t {
            let p = ps[v];
            out.extend_from_slice(&[p[0] as f32, p[1] as f32, p[2] as f32]);
        }
    }
    Some(out)
}

/// Независимая проверка объединения: сквозь тела пускаются RAYS² лучей вдоль
/// z, и длина материала на каждом сравнивается у входов (внутри хоть одного)
/// и у итога. Ответ — на скольких лучах они разошлись больше RAY_TOL.
/// Вдоль почти отвесной стенки луч расходится на десятки мм и от сдвига
/// копии на микрон (shelf --wide 1300002: «1235 мм³» при отклонении меньше
/// 0.01 мм), поэтому середина расхождения должна ещё и отстоять от
/// поверхности входов или итога дальше RAY_TOL.
/// Объёму самого итога верить нельзя: boolmesh изредка отдаёт замкнутое тело
/// без дыр и загибов, но без куска (plate --wide 10900004: 384 мм³)
const RAY_TOL: f64 = 0.05;
pub fn union_ray_misses(parts: &[f64], out: &[f64]) -> usize {
    const RAYS: usize = 96;
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in parts.chunks_exact(3) {
        for i in 0..2 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    let st = [(hi[0] - lo[0]) / RAYS as f64, (hi[1] - lo[1]) / RAYS as f64];
    if !(st[0] > 0.0 && st[1] > 0.0) {
        return 0;
    }
    // луч — внутри своей клетки, в стороне от середины и у каждого по-своему:
    // ровная решётка попадала бы на рёбра и вертикальные стенки
    let at = |i: usize, j: usize| {
        let h = |k: usize| (k as f64 * 0.6180339887498949).fract() * 0.8 + 0.1;
        [lo[0] + (i as f64 + h(i * 131 + j * 17 + 3)) * st[0], lo[1] + (j as f64 + h(i * 29 + j * 211 + 7)) * st[1]]
    };
    let cell = |x: f64, i: usize| (((x - lo[i]) / st[i]).floor().max(0.0) as usize).min(RAYS - 1);
    let spans = |m: &[f64]| -> Vec<Vec<[f64; 2]>> {
        let mut hits: Vec<Vec<(f64, i32)>> = vec![Vec::new(); RAYS * RAYS];
        for t in m.chunks_exact(9) {
            let area = (t[3] - t[0]) * (t[7] - t[1]) - (t[4] - t[1]) * (t[6] - t[0]);
            if area == 0.0 {
                continue;
            }
            let (x0, x1) = (t[0].min(t[3]).min(t[6]), t[0].max(t[3]).max(t[6]));
            let (y0, y1) = (t[1].min(t[4]).min(t[7]), t[1].max(t[4]).max(t[7]));
            for i in cell(x0, 0)..=cell(x1, 0) {
                for j in cell(y0, 1)..=cell(y1, 1) {
                    let [x, y] = at(i, j);
                    let e = |a: usize, b: usize| ((t[b] - t[a]) * (y - t[a + 1]) - (t[b + 1] - t[a + 1]) * (x - t[a])) / area;
                    let (u, v, w) = (e(3, 6), e(6, 0), e(0, 3));
                    if u > 0.0 && v > 0.0 && w > 0.0 {
                        hits[i * RAYS + j].push((u * t[2] + v * t[5] + w * t[8], if area < 0.0 { 1 } else { -1 }));
                    }
                }
            }
        }
        hits.iter_mut().map(|h| {
            h.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut w, mut from, mut out) = (0, 0.0, Vec::new());
            for &(z, d) in h.iter() {
                if w <= 0 && w + d > 0 {
                    from = z;
                } else if w > 0 && w + d <= 0 {
                    out.push([from, z]);
                }
                w += d;
            }
            out
        }).collect()
    };
    let len = |s: &[[f64; 2]]| s.iter().map(|s| s[1] - s[0]).sum::<f64>();
    let minus = |u: &[[f64; 2]], s: &[[f64; 2]], to: &mut Vec<f64>| {
        for &[a, b] in u {
            let mut x = a;
            for &[c, d] in s.iter().chain(&[[b, b]]) {
                if c.min(b) - x > RAY_TOL {
                    to.push((x + c.min(b)) / 2.0);
                }
                x = x.max(d);
            }
        }
    };
    let mut apart: Vec<(usize, [f64; 3], [bool; 2])> = Vec::new();
    let mut of: Vec<Vec<usize>> = vec![Vec::new(); RAYS * RAYS];
    for (k, (a, b)) in spans(parts).iter().zip(spans(out)).enumerate() {
        if (len(a) - len(&b)).abs() > RAY_TOL {
            let mut zs = Vec::new();
            minus(a, &b, &mut zs);
            minus(&b, a, &mut zs);
            let [x, y] = at(k / RAYS, k % RAYS);
            for z in zs {
                of[k].push(apart.len());
                apart.push((k, [x, y, z], [false; 2]));
            }
        }
    }
    if apart.is_empty() {
        return 0;
    }
    for (side, m) in [parts, out].into_iter().enumerate() {
        for t in m.chunks_exact(9) {
            let t = [[t[0], t[1], t[2]], [t[3], t[4], t[5]], [t[6], t[7], t[8]]];
            let r = [0, 1, 2].map(|i| [t[0][i].min(t[1][i]).min(t[2][i]) - RAY_TOL, t[0][i].max(t[1][i]).max(t[2][i]) + RAY_TOL]);
            for i in cell(r[0][0], 0)..=cell(r[0][1], 0) {
                for j in cell(r[1][0], 1)..=cell(r[1][1], 1) {
                    for &n in &of[i * RAYS + j] {
                        let (_, p, near) = &mut apart[n];
                        if !near[side] && (0..3).all(|i| p[i] >= r[i][0] && p[i] <= r[i][1]) {
                            near[side] = tri_dist2(*p, &t) <= RAY_TOL * RAY_TOL;
                        }
                    }
                }
            }
        }
    }
    of.iter().filter(|l| l.iter().any(|&n| apart[n].2 != [true; 2])).count()
}

/// квадрат расстояния от точки до треугольника
fn tri_dist2(p: [f64; 3], t: &[[f64; 3]; 3]) -> f64 {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let seg = |a: [f64; 3], b: [f64; 3]| {
        let (d, w) = (sub(b, a), sub(p, a));
        let l = dot(d, d);
        let k = if l > 0.0 { (dot(w, d) / l).clamp(0.0, 1.0) } else { 0.0 };
        let e = [w[0] - d[0] * k, w[1] - d[1] * k, w[2] - d[2] * k];
        dot(e, e)
    };
    let edge = seg(t[0], t[1]).min(seg(t[1], t[2])).min(seg(t[2], t[0]));
    let (u, v, w) = (sub(t[1], t[0]), sub(t[2], t[0]), sub(p, t[0]));
    let (uu, uv, vv, wu, wv) = (dot(u, u), dot(u, v), dot(v, v), dot(w, u), dot(w, v));
    let den = uu * vv - uv * uv;
    if !(den > 0.0) {
        return edge;
    }
    let (a, b) = ((vv * wu - uv * wv) / den, (uu * wv - uv * wu) / den);
    if a < 0.0 || b < 0.0 || a + b > 1.0 {
        return edge;
    }
    let e = [w[0] - u[0] * a - v[0] * b, w[1] - u[1] * a - v[1] * b, w[2] - u[2] * a - v[2] * b];
    edge.min(dot(e, e))
}

thread_local! {
    /// вход последнего join_copies: тело и копии подряд
    /// и сколько лучей разошлось уже у голой булевой (самопересечённый вход)
    static PARTS: std::cell::RefCell<(Vec<f64>, usize)> = const { std::cell::RefCell::new((Vec::new(), 0)) };
}

pub const JOIN_RAY_MISSES: usize = 2;

/// union_ray_misses для тела, собранного последним join_copies и уже
/// починенного: лечилки тоже умеют терять куски. Только новые расхождения —
/// сверх тех, что были до доводки и починки. Один-два луча у самой кромки
/// расходятся и у хорошего тела (shelf --wide 18000002), потерянный кусок
/// задевает десятки: предел — JOIN_RAY_MISSES
pub fn joined_ray_misses(out: &[f32]) -> usize {
    PARTS.with(|p| {
        let p = p.borrow();
        union_ray_misses(&p.0, &out.iter().map(|&x| x as f64).collect::<Vec<f64>>()).saturating_sub(p.1)
    })
}

/// сколько попыток у join_copies
pub const JOIN_ATTEMPTS: u32 = 4;

/// Объединение тела с копиями одной его части без промежуточного
/// округления: копии (`body` через `mats`, по 16 чисел, столбцами)
/// соединяются по одной в f64 и топологией, а не склейкой по 0.001 мм, и до
/// f32 доходит только итог. Прежний путь округлял тело после каждой копии:
/// вершины съезжали с общих плоскостей на микрон, следующая копия резала их
/// заново, и щепки копились (plate --wide --seed 29 --first 2: 2 загиба,
/// 98 с). Вход из f32 — до 1e-4, копии — до 1e-7: шум f32 (4e-6 на 100 мм)
/// иначе разводит совпавшие плоскости. `None` — вход не замкнут, boolmesh
/// отказал или объём невозможен; тогда копии соединяет вызывающий.
///
/// `attempt` — попытка, их JOIN_ATTEMPTS: 0 — допуск boolmesh 1e-5 мм (почти
/// совпавшие вершины сливаются, а не оставляют щепку мельче f32), 1 — без
/// допуска, 2 — без допуска, и копии сдвинуты на единицы микрон (каждая по-своему).
/// 3 — без допуска, копии округлены до 1 мкм, как в самой модели.
/// 4…19 — без допуска, сдвиг по восьми октантам: 4…11 те же единицы микрон,
/// 12…19 втрое дальше (см. JOIN_EXTRA в doc.rs), 20…27 и 28…35 — в 10 и 20 раз
/// (JOIN_FAR там же).
/// Доводка сдвинутых иногда теряет объём (grid --wide 17200002: 102842 мм³ вместо
/// 119726), поэтому итог сверяют с объёмом первой попытки
pub fn join_copies(base: &[f64], body: &[f64], mats: &[f64], attempt: u32) -> Option<Vec<f32>> {
    let eps = if attempt == 0 { 1e-5 } else { 0.0 };
    let r = |x: f64, k: f64| (x * k).round() / k + 0.0;
    let vol = |m: &Manifold| m.hs.chunks_exact(3).map(|h| {
        let (a, b, c) = (m.ps[h[0].tail], m.ps[h[1].tail], m.ps[h[2].tail]);
        a.x * (b.y * c.z - b.z * c.y) - a.y * (b.x * c.z - b.z * c.x) + a.z * (b.x * c.y - b.y * c.x)
    }).sum::<f64>() / 6.0;
    let mut all: Vec<f64> = base.to_vec();
    let mut cur = solid_by(base, |p| p.map(|x| r(x, 1e4)))?;
    cur.eps = cur.eps.max(eps);
    let (mut lo, mut hi) = (vol(&cur), vol(&cur));
    for (n, m) in mats.chunks_exact(16).enumerate() {
        let shift = |i: usize| if attempt >= 4 {
            let o = attempt as usize - 4;
            let k = [1.0, 3.0, 10.0, 20.0][(o / 8).min(3)];
            (if o >> i & 1 == 1 { -k } else { k }) * [0.0021, 0.00135, 0.0027][(i + n) % 3] * (n % 3 + 1) as f64
        } else if attempt == 2 { [0.0021, -0.00135, 0.0027][(i + n) % 3] * (n % 3 + 1) as f64 } else { 0.0 };
        let det = m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2]) + m[8] * (m[1] * m[6] - m[5] * m[2]);
        let at = |p: [f64; 3]| {
            let [x, y, z] = p.map(|x| r(x, 1e4));
            let s = 1.0 / (m[3] * x + m[7] * y + m[11] * z + m[15]);
            [0, 1, 2].map(|i| r((m[i] * x + m[i + 4] * y + m[i + 8] * z + m[i + 12]) * s + shift(i), if attempt == 3 { 1e3 } else { 1e7 }))
        };
        let mut src = Vec::with_capacity(body.len());
        for t in body.chunks_exact(9) {
            for k in if det < 0.0 { [0, 2, 1] } else { [0, 1, 2] } {
                src.extend_from_slice(&t[k * 3..k * 3 + 3]);
            }
        }
        all.extend(src.chunks_exact(3).flat_map(|p| at([p[0], p[1], p[2]])));
        let mut p = solid_by(&src, at)?;
        p.eps = p.eps.max(eps);
        let v = vol(&p);
        (lo, hi) = (lo.max(v), hi + v);
        cur = engine(&cur, &p, OpType::Add)?;
    }
    let raw: Vec<f64> = cur.hs.iter().flat_map(|h| { let p = cur.ps[h.tail]; [p.x, p.y, p.z] }).collect();
    let miss = union_ray_misses(&all, &raw);
    PARTS.with(|p| *p.borrow_mut() = (all, miss));
    let (v, tol) = (vol(&cur), 0.01f64.max(hi.abs() * 1e-6));
    if !(v >= lo - tol && v <= hi + tol) {
        return None;
    }
    let mut ps: Vec<[f64; 3]> = cur.ps.iter().map(|p| [p.x, p.y, p.z]).collect();
    let mut tris: Vec<[usize; 3]> = cur.hs.chunks_exact(3).map(|h| [h[0].tail, h[1].tail, h[2].tail]).collect();
    tidy_flat(&mut ps, &mut tris);
    Some(tris.iter().flatten().flat_map(|&v| ps[v].map(|x| x as f32 + 0.0)).collect())
}

/// Модель из нескольких тел, утопленных друг в друга (накладки на торце
/// полки: 12 тел на 0.5 мм в стенке), — одним телом. Копия такой модели
/// соединялась с ней, хотя та пересекает сама себя: загибы и минуты счёта
/// (shelf --wide 41300009, 49800011, 53700018). `None` — тело одно, тела не
/// заходят друг в друга (объём объединения равен сумме), есть полость или
/// вышло не безупречно: модель остаётся какой была
pub fn unite_shells(pos: &[f32]) -> Option<Vec<f32>> {
    let tris: Vec<f64> = pos.iter().map(|&x| x as f64).collect();
    let n = tris.len() / 9;
    let mut ids: FxMap<K, usize> = FxMap::default();
    let mut up: Vec<usize> = Vec::new();
    fn root(up: &mut [usize], mut a: usize) -> usize {
        while up[a] != a {
            up[a] = up[up[a]];
            a = up[a];
        }
        a
    }
    let mut at = Vec::with_capacity(n);
    for t in tris.chunks_exact(9) {
        let v = [0, 3, 6].map(|j| *ids.entry(key_of(t[j], t[j + 1], t[j + 2])).or_insert_with(|| { up.push(up.len()); up.len() - 1 }));
        for j in 1..3 {
            let (a, b) = (root(&mut up, v[0]), root(&mut up, v[j]));
            up[a.max(b)] = a.min(b);
        }
        at.push(v[0]);
    }
    // тела — в порядке первого треугольника
    let mut num: FxMap<usize, usize> = FxMap::default();
    let mut shells: Vec<Vec<f64>> = Vec::new();
    for (t, &v) in at.iter().enumerate() {
        let r = root(&mut up, v);
        let k = *num.entry(r).or_insert_with(|| { shells.push(Vec::new()); shells.len() - 1 });
        shells[k].extend_from_slice(&tris[t * 9..t * 9 + 9]);
    }
    if shells.len() < 2 {
        return None;
    }
    let bx: Vec<[f64; 6]> = shells.iter().map(|s| {
        let mut b = [f64::MAX, f64::MAX, f64::MAX, f64::MIN, f64::MIN, f64::MIN];
        for p in s.chunks_exact(3) {
            for i in 0..3 {
                b[i] = b[i].min(p[i]);
                b[i + 3] = b[i + 3].max(p[i]);
            }
        }
        b
    }).collect();
    let hit = |a: &[f64; 6], b: &[f64; 6]| (0..3).all(|i| a[i] < b[i + 3] && b[i] < a[i + 3]);
    if !(0..bx.len()).any(|i| (0..i).any(|j| hit(&bx[i], &bx[j]))) {
        return None;
    }
    let vol = |s: &[f64]| s.chunks_exact(9).map(|t| {
        t[0] * (t[4] * t[8] - t[5] * t[7]) - t[1] * (t[3] * t[8] - t[5] * t[6]) + t[2] * (t[3] * t[7] - t[4] * t[6])
    }).sum::<f64>() / 6.0;
    let vols: Vec<f64> = shells.iter().map(|s| vol(s)).collect();
    if vols.iter().any(|&v| v <= 0.0) {
        return None;
    }
    let (sum, big) = (vols.iter().sum::<f64>(), vols.iter().fold(0.0, |a: f64, &b| a.max(b)));
    let r = |p: [f64; 3]| p.map(|x| (x * 1e4).round() / 1e4 + 0.0);
    let mut cur = solid_by(&shells[0], r)?;
    cur.eps = cur.eps.max(1e-5);
    for s in &shells[1..] {
        let mut p = solid_by(s, r)?;
        p.eps = p.eps.max(1e-5);
        cur = engine(&cur, &p, OpType::Add)?;
    }
    let mut ps: Vec<[f64; 3]> = cur.ps.iter().map(|p| [p.x, p.y, p.z]).collect();
    let mut idx: Vec<[usize; 3]> = cur.hs.chunks_exact(3).map(|h| [h[0].tail, h[1].tail, h[2].tail]).collect();
    tidy_flat(&mut ps, &mut idx);
    let raw: Vec<f64> = idx.iter().flatten().flat_map(|&v| ps[v]).collect();
    let (v, tol) = (vol(&raw), 0.01f64.max(sum * 1e-6));
    if !(v >= big - tol && v < sum - tol) || union_ray_misses(&tris, &raw) > JOIN_RAY_MISSES {
        return None;
    }
    let good = |u: &Vec<f32>| crate::open_edge_count(u) == 0 && crate::non_manifold_edge_count(u) == 0 && crate::fold_kinds(u).0 == 0;
    // на сетке 0.001, как сама модель; рвётся — без сетки
    let grid: Vec<f32> = raw.iter().map(|&x| ((x * 1e3).round() / 1e3) as f32 + 0.0).collect();
    Some(grid).filter(good).or_else(|| Some(raw.iter().map(|&x| x as f32 + 0.0).collect()).filter(good))
}

/// Движок булевых на сервере: 0 — exact (`mesh_boolean`), 1 — boolmesh с
/// запасным exact. Во вкладке движок выбирает geom.js (GEOM_BOOL_ENGINE).
static ENGINE: AtomicU8 = AtomicU8::new(1);

pub fn set_bool_engine(name: &str) -> bool {
    match name {
        "exact" => ENGINE.store(0, Ordering::Relaxed),
        "boolmesh" => ENGINE.store(1, Ordering::Relaxed),
        _ => return false,
    }
    true
}

pub fn bool_engine() -> &'static str {
    if ENGINE.load(Ordering::Relaxed) == 1 { "boolmesh" } else { "exact" }
}

thread_local! {
    /// Чем посчитана последняя булева `bool_auto` (как geomLastEngine во
    /// вкладке): 1 — exact, 2 — boolmesh.
    /// У каждого потока своя: стороны зеркала считаются параллельно
    static LAST: std::cell::Cell<u8> = const { std::cell::Cell::new(1) };
}

pub fn last_bool_engine() -> &'static str {
    if LAST.get() == 2 { "boolmesh" } else { "exact" }
}

/// последнее тело собрал join_copies — для last_bool_engine
pub fn note_boolmesh() {
    LAST.set(2);
}

fn vol32(p: &[f32]) -> f64 {
    p.chunks_exact(9)
        .map(|t| {
            let f = |i: usize| t[i] as f64;
            f(0) * (f(4) * f(8) - f(5) * f(7)) - f(1) * (f(3) * f(8) - f(5) * f(6)) + f(2) * (f(3) * f(7) - f(4) * f(6))
        })
        .sum::<f64>()
        / 6.0
}

/// Больше треугольников у меньшего операнда — точный движок не пробуем
pub const EXACT_RETRY_MAX_TRIS: usize = 20_000;

/// boolmesh, а если он добавил загибов — точный движок. Грани, совпавшие
/// встык (блок, вставленный ровно в свой карман: протяжки полки), boolmesh
/// оставляет двумя телами, касающимися гранью, а `split_pinches` разводит
/// точки касания на 1 мкм — выходит плёнка: 8 загибов на блок, и ни одна
/// лечилка её не берёт. Точный движок по правилу совпавших граней
/// («встречные при объединении исчезают») даёт чистое тело — и верный
/// объём (полка: 134607.080 + 2268 = 136875.080, boolmesh 136875.012).
/// Его результат берём, только если он замкнут, загибов в нём меньше, а
/// объём почти тот же. Загибы входа не в счёт: их булева не добавляла.
/// `None` — boolmesh вход не взял (считает `mesh_boolean`). Второе —
/// чем посчитано: "boolmesh" или "exact".
pub fn boolmesh_or_exact(a: &[f64], b: &[f64], op: Op) -> Option<(Vec<f32>, &'static str)> {
    let r = manifold_boolean(a, b, op)?;
    let fr = crate::fold_kinds(&r).0;
    // Точный движок — только «инструмент против тела»: плёнка встык (блок в
    // свой карман) — его случай, а два больших тела он считает долго и
    // впустую. Зеркало FINAL с копией (по 110 тыс. треугольников): 56 с в
    // отладке, 733 тыс. треугольников, 2053 открытых ребра — отброшено, а
    // команда во вкладке не укладывалась в 120 с
    if fr == 0 || a.len().min(b.len()) / 9 > EXACT_RETRY_MAX_TRIS {
        return Some((r, "boolmesh"));
    }
    let f32s = |x: &[f64]| x.iter().map(|&v| v as f32).collect::<Vec<f32>>();
    let fin = crate::fold_kinds(&f32s(a)).0 + crate::fold_kinds(&f32s(b)).0;
    if fr <= fin {
        return Some((r, "boolmesh"));
    }
    if let Ok(e) = mesh_boolean(a, b, op) {
        let (vr, ve) = (vol32(&r), vol32(&e));
        if !e.is_empty()
            && crate::open_edge_count(&e) == 0
            && crate::non_manifold_edge_count(&e) == 0
            && crate::fold_kinds(&e).0 < fr
            && (ve - vr).abs() <= 0.05f64.max(vr.abs() * 1e-5)
        {
            return Some((e, "exact"));
        }
    }
    Some((r, "boolmesh"))
}

/// Булева выбранным движком (как exactBool / meshBooleanAuto / solidBoolMesh
/// во вкладке): boolmesh (с точным движком, если boolmesh добавил загибов),
/// отказал — mesh_boolean. Второе — чем посчитано.
pub fn bool_auto(a: &[f64], b: &[f64], op: Op) -> Result<(Vec<f32>, &'static str), NeedJs> {
    LAST.set(1);
    if ENGINE.load(Ordering::Relaxed) == 1 {
        if let Some((v, used)) = boolmesh_or_exact(a, b, op) {
            if used == "boolmesh" {
                LAST.set(2);
            }
            return Ok((v, used));
        }
    }
    mesh_boolean(a, b, op).map(|v| (v, "exact"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(x0: f64, y0: f64, z0: f64, s: f64) -> Vec<f64> {
        let v = |i: usize| [x0 + if i & 1 != 0 { s } else { 0.0 }, y0 + if i & 2 != 0 { s } else { 0.0 }, z0 + if i & 4 != 0 { s } else { 0.0 }];
        let f = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let mut out = Vec::new();
        for q in f {
            for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                for i in t {
                    out.extend_from_slice(&v(i));
                }
            }
        }
        out
    }
    fn vol(p: &[f32]) -> f64 {
        p.chunks_exact(9)
            .map(|t| {
                let (a, b, c) = ([t[0] as f64, t[1] as f64, t[2] as f64], [t[3] as f64, t[4] as f64, t[5] as f64], [t[6] as f64, t[7] as f64, t[8] as f64]);
                a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])
            })
            .sum::<f64>()
            / 6.0
    }

    /// вершины ближе микрона: у тела ключи 0.001 разные, у сдвинутой копии
    /// совпали бы — связи берутся с тела, и boolmesh не отказывает
    // почти отвесная стенка: луч вдоль неё расходится на миллиметры и от
    // сдвига на микрон, а кусок толщиной 0.2 мм — настоящая потеря
    #[test]
    fn a_shift_by_microns_is_not_a_lost_piece() {
        let slab = |dx: f64, cut: f64| -> Vec<f64> {
            let p = |i: usize| {
                let (x, y, z) = ((i & 1) as f64, (i >> 1 & 1) as f64, (i >> 2 & 1) as f64);
                [x * (20.0 - cut) + z * 0.5 + dx, y * 30.0, z * 50.0]
            };
            [[0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4], [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5]]
                .iter().flatten().flat_map(|&i| p(i)).collect()
        };
        assert_eq!(union_ray_misses(&slab(0.0, 0.0), &slab(0.005, 0.0)), 0);
        assert!(union_ray_misses(&slab(0.0, 0.0), &slab(0.0, 0.2)) > 20);
    }

    #[test]
    fn a_copy_keeps_the_topology_of_its_body() {
        let slab: Vec<f64> = cube(0.0, 0.0, 0.0, 10.0).chunks_exact(3).flat_map(|p| [if p[0] > 0.0 { 0.0009 } else { 0.0004 }, p[1], p[2]]).collect();
        let mut m = [0.0; 16];
        (m[0], m[5], m[10], m[15], m[12], m[13]) = (1.0, 1.0, 1.0, 1.0, 0.0003, 20.0);
        let moved: Vec<f64> = slab.chunks_exact(3).flat_map(|p| [p[0] + 0.0003, p[1] + 20.0, p[2]]).collect();
        assert!(solid(&slab).is_some());
        assert!(solid(&moved).is_none());
        assert!(join_copies(&slab, &slab, &m, 1).is_some());
    }

    /// утопленные друг в друга тела — одним; порознь или встык — не трогаем
    #[test]
    fn sunken_shells_become_one_body() {
        let f = |v: &[f64]| v.iter().map(|&x| x as f32).collect::<Vec<f32>>();
        let two = |x: f64| f(&[cube(0.0, 0.0, 0.0, 10.0), cube(x, 2.0, 3.0, 5.0)].concat());
        let u = unite_shells(&two(7.0)).unwrap();
        assert!((vol(&u) - 1050.0).abs() < 0.01, "{}", vol(&u));
        assert_eq!(crate::open_edge_count(&u) + crate::non_manifold_edge_count(&u) + crate::fold_kinds(&u).0, 0);
        assert!(unite_shells(&two(20.0)).is_none());
        assert!(unite_shells(&two(10.0)).is_none());
        assert!(unite_shells(&f(&cube(0.0, 0.0, 0.0, 10.0))).is_none());
    }

    /// лучи: целое объединение сходится, потерянный куб — нет
    #[test]
    fn rays_see_a_lost_copy() {
        let a = cube(0.0, 0.0, 0.0, 10.0);
        let mut m = [0.0; 16];
        (m[0], m[5], m[10], m[15], m[12]) = (1.0, 1.0, 1.0, 1.0, 5.0);
        for k in 0..JOIN_ATTEMPTS {
            let u = join_copies(&a, &a, &m, k).unwrap();
            assert!((vol(&u) - 1500.0).abs() < 1.5, "{k}: {}", vol(&u));
            assert_eq!(joined_ray_misses(&u), 0, "{k}");
            let one: Vec<f32> = a.iter().map(|&x| x as f32).collect();
            assert!(joined_ray_misses(&one) > 100, "{k}");
        }
    }

    /// Тетраэдр A(0) B(1) C(2) D(3), нормали наружу. Ребро AB разбито
    /// точками `mids` со стороны грани ABC; со стороны ABD (0,1,3) — плоские
    /// треугольники `flat` на прямой AB.
    fn tet_with_split_edge(mids: &[f64], flat: &[[usize; 3]]) -> (Vec<[f64; 3]>, Vec<[usize; 3]>) {
        let mut ps = vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 10.0]];
        let mut side: Vec<usize> = vec![0];
        for &m in mids {
            side.push(ps.len());
            ps.push([m, 0.0, 0.0]);
        }
        side.push(1);
        let mut tris: Vec<[usize; 3]> = side.windows(2).map(|w| [w[0], 2, w[1]]).collect();
        tris.extend_from_slice(&[[0, 1, 3], [0, 3, 2], [1, 2, 3]]);
        tris.extend_from_slice(flat);
        (ps, tris)
    }

    fn volume_of(ps: &[[f64; 3]], tris: &[[usize; 3]]) -> f64 {
        tris.iter()
            .map(|t| {
                let (a, b, c) = (ps[t[0]], ps[t[1]], ps[t[2]]);
                (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
            })
            .sum()
    }

    #[test]
    fn flat_cap_is_flipped_into_its_neighbour() {
        // точка M на AB только со стороны ABC; Т-стык закрыт колпачком A-M-B
        let (ps, mut tris) = tet_with_split_edge(&[4.0], &[[0, 4, 1]]);
        assert!(closed_two_manifold(&tris.concat()), "{tris:?}");
        let v0 = volume_of(&ps, &tris);
        assert_eq!(flip_caps(&ps, &mut tris), 1);
        assert!(closed_two_manifold(&tris.concat()), "{tris:?}");
        assert!(tris.iter().all(|t| cross32(&ps, t).1 >= 1e-6));
        assert!((volume_of(&ps, &tris) - v0).abs() < 1e-9);
    }

    #[test]
    fn flat_region_on_a_line_is_zipped() {
        // две точки на AB со стороны ABC, со стороны ABD — ни одной; между
        // ними плоская область из двух треугольников
        let (ps, mut tris) = tet_with_split_edge(&[3.0, 7.0], &[[0, 4, 5], [0, 5, 1]]);
        assert!(closed_two_manifold(&tris.concat()), "{tris:?}");
        let v0 = volume_of(&ps, &tris);
        assert_eq!(zip_flat_regions(&ps, &mut tris), 1);
        assert!(closed_two_manifold(&tris.concat()), "{tris:?}");
        assert!(tris.iter().all(|t| cross32(&ps, t).1 >= 1e-6));
        assert_eq!(tris.len(), 8);
        assert!((volume_of(&ps, &tris) - v0).abs() < 1e-9);
    }

    #[test]
    fn overlapping_cubes() {
        let (a, b) = (cube(0.0, 0.0, 0.0, 10.0), cube(5.0, 5.0, 5.0, 10.0));
        let u = manifold_boolean(&a, &b, Op::Union).unwrap();
        let s = manifold_boolean(&a, &b, Op::Subtract).unwrap();
        let i = manifold_boolean(&a, &b, Op::Intersect).unwrap();
        assert!((vol(&u) - 1875.0).abs() < 1e-6, "union {}", vol(&u));
        assert!((vol(&s) - 875.0).abs() < 1e-6, "subtract {}", vol(&s));
        assert!((vol(&i) - 125.0).abs() < 1e-6, "intersect {}", vol(&i));
        assert_eq!(crate::open_edge_count(&u), 0);
    }

    #[test]
    fn inverted_triangle_is_turned_back() {
        // куб с одним вывернутым треугольником: boolmesh без ремонта отказал бы
        let mut a = cube(0.0, 0.0, 0.0, 10.0);
        for c in 0..3 {
            a.swap(3 + c, 6 + c);
        }
        let s = manifold_boolean(&a, &cube(5.0, 5.0, 5.0, 10.0), Op::Subtract).expect("repaired input");
        assert!((vol(&s) - 875.0).abs() < 1e-6);
    }

    #[test]
    fn inverted_walls_are_turned_back() {
        // куб с тремя вывернутыми гранями из шести и полостью, у которой
        // вывернута одна: одиночный ремонт тут бессилен
        let mut a = cube(0.0, 0.0, 0.0, 10.0);
        let mut hole = cube(3.0, 3.0, 3.0, 2.0);
        let turn = |m: &mut Vec<f64>, t: usize| (0..3).for_each(|c| m.swap(t * 9 + 3 + c, t * 9 + 6 + c));
        (0..12).for_each(|t| turn(&mut hole, t));
        (0..2).for_each(|t| turn(&mut hole, t));
        (4..10).for_each(|t| turn(&mut a, t));
        let walls = a.clone();
        a.extend(hole);
        let f: Vec<f32> = a.iter().map(|&x| x as f32).collect();
        assert!(crate::turned_edge_count(&f) > 0);
        let (m, n) = align_mesh(&f).unwrap();
        assert_eq!((n, crate::turned_edge_count(&m)), (8, 0));
        assert!((vol(&m) - 992.0).abs() < 1e-3);
        assert!(align_mesh(&m).is_none(), "ровную сетку не трогает");
        // не bool_auto: движок общий, его переключает соседний тест engine_switch
        let s = manifold_boolean(&walls, &cube(5.0, 5.0, 5.0, 10.0), Op::Subtract).unwrap();
        assert_eq!(crate::turned_edge_count(&s), 0);
        assert!((vol(&s) - 875.0).abs() < 1e-3, "{}", vol(&s));
    }

    #[test]
    fn bodies_touching_by_an_edge_go_to_exact() {
        // два куба, касающиеся ребром: ребро у четырёх граней — не 2-многообразие
        let mut a = cube(0.0, 0.0, 0.0, 10.0);
        a.extend(cube(10.0, 10.0, 0.0, 10.0));
        assert!(manifold_boolean(&a, &cube(2.0, 2.0, 2.0, 3.0), Op::Subtract).is_none());
    }

    #[test]
    fn engine_switch() {
        assert!(set_bool_engine("exact"));
        let (_, e) = bool_auto(&cube(0.0, 0.0, 0.0, 10.0), &cube(5.0, 5.0, 5.0, 10.0), Op::Union).unwrap();
        assert_eq!(e, "exact");
        assert!(set_bool_engine("boolmesh"));
        let (_, e) = bool_auto(&cube(0.0, 0.0, 0.0, 10.0), &cube(5.0, 5.0, 5.0, 10.0), Op::Union).unwrap();
        assert_eq!(e, "boolmesh");
        assert!(!set_bool_engine("nope"));
    }

    /// Грань-игла (площадь 1e-13 при длине 29 мм): по её нормали отсев
    /// решал, что ребро мимо, и терял настоящее пересечение — boolmesh падал
    #[test]
    fn a_needle_face_keeps_its_crossings() {
        let tet = |a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]| {
            let e = |p: [f64; 3]| [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let (u, v, w) = (e(b), e(c), e(d));
            let s = (u[1] * v[2] - u[2] * v[1]) * w[0] + (u[2] * v[0] - u[0] * v[2]) * w[1] + (u[0] * v[1] - u[1] * v[0]) * w[2];
            let (b, c) = if s > 0.0 { (c, b) } else { (b, c) };
            [a, b, c, a, d, b, b, d, c, c, d, a].concat()
        };
        let a = tet(
            [111.53156660089172, 76.4137504291616, 60.74973339910827],
            [107.68884145285948, 105.3856292483156, 64.59245854714051],
            [108.43634255678623, 99.74991225949074, 63.84495744321376],
            [120.0, 90.0, 80.0],
        );
        let b = tet([109.8256972, 96.3016648, 62.4556028], [108.1763963, 94.5756553, 64.1049037], [110.0, 96.0, 80.0], [115.0, 90.0, 80.0]);
        for (x, y) in [(&a, &b), (&b, &a)] {
            let u = manifold_boolean(x, y, Op::Union).expect("the union is taken");
            assert_eq!(crate::open_edge_count(&u), 0);
            let v = |m: &[f64]| vol32(&m.iter().map(|&x| x as f32).collect::<Vec<f32>>());
            // у первого тетраэдра объёма почти нет — итог равен второму
            let (vb, vu) = (v(&b), vol32(&u));
            assert!(vb > 50.0 && (vu - vb).abs() < 0.5, "{vb} {vu}");
        }
    }
}

