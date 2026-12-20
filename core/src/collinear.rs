//! `weldVertices` и `collapseCollinearVertices` из geom.js, бит в бит.
//!
//! Сварка: вершины ближе eps (по каждой оси) сводятся к первой встреченной.
//! Коллинеарные: вершина, лежащая между двумя соседями на одной прямой,
//! стягивается в ближайшего из них, если треугольники остаются в своих
//! плоскостях и не выворачиваются. Концы линий и точки не трогаются.

use crate::{cleanup_mesh, key_of, FxMap};

type V3 = [f64; 3];
type Key = (i64, i64, i64);

#[inline]
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
#[inline]
fn len(a: V3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
// THREE: distanceTo = sqrt(dx² + dy² + dz²), dx = this - v
#[inline]
fn dist(a: V3, b: V3) -> f64 {
    len(sub(a, b))
}
#[inline]
fn fl(x: f64) -> i64 {
    x.floor() as i64
}

/// `weldVertices(eps)`. `None` — ничего не сдвинулось.
pub fn weld_vertices(pos: &[f32], eps: f64) -> Option<Vec<f32>> {
    let mut out = pos.to_vec();
    let mut grid: FxMap<Key, Vec<V3>> = FxMap::default();
    // Точки, легшие в сетку сами (те же биты). Их повтор поиск всегда
    // находит в них же: до них ближе eps (по каждой оси) никого не было,
    // а после них в сетку ложатся только точки, у которых ближе eps
    // никого нет, — и их самих тоже. Повтор — без поиска по 27 ячейкам
    // (вершина входит в шесть углов: на срезе FINAL в 235 тысяч
    // треугольников свеча втрое быстрее)
    let mut own: FxMap<[u32; 3], ()> = FxMap::default();
    let mut changed = false;
    for i in (0..out.len() / 3 * 3).step_by(3) {
        let bits = [out[i].to_bits(), out[i + 1].to_bits(), out[i + 2].to_bits()];
        if own.contains_key(&bits) {
            continue;
        }
        let (x, y, z) = (out[i] as f64, out[i + 1] as f64, out[i + 2] as f64);
        let (ci, cj, ck) = (fl(x / eps), fl(y / eps), fl(z / eps));
        let mut hit: Option<V3> = None;
        's: for a in -1..=1 {
            for b in -1..=1 {
                for c in -1..=1 {
                    if let Some(arr) = grid.get(&(ci + a, cj + b, ck + c)) {
                        for r in arr {
                            if (r[0] - x).abs() <= eps && (r[1] - y).abs() <= eps && (r[2] - z).abs() <= eps {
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
                if h[0] != x || h[1] != y || h[2] != z {
                    out[i] = h[0] as f32;
                    out[i + 1] = h[1] as f32;
                    out[i + 2] = h[2] as f32;
                    changed = true;
                }
            }
            None => {
                grid.entry((ci, cj, ck)).or_default().push([x, y, z]);
                own.insert(bits, ());
            }
        }
    }
    if changed { Some(out) } else { None }
}

/// Сварка только вершин загнутых треугольников (`fold_tris`): вершина
/// уходит в первую (по порядку треугольников) вершину загибов, отстоящую
/// не дальше `eps` по каждой оси, — во всей сетке. Остальные вершины не
/// двигаются, в отличие от `weld_vertices`, которая на 0.003 мм ломает
/// мелкие грани по всей модели. Лечит «щель» объединения: копия прошла
/// в 0.5–2 мкм от старых вершин, и между почти совпавшими парами осталась
/// двойная плёнка из двух треугольников (зеркало final --seed 5 --first 9).
/// `None` — загибов нет или ничего не сварилось.
/// Бит в бит с weldFoldVertices (web/geom.js)
pub fn weld_fold_vertices(pos: &[f32], eps: f64) -> Option<Vec<f32>> {
    let only = crate::afterbool::fold_tris(pos);
    let mut reps: Vec<[f32; 3]> = Vec::new();
    let mut map: FxMap<[u32; 3], [f32; 3]> = FxMap::default();
    for t in 0..pos.len() / 9 {
        if !only[t] {
            continue;
        }
        for j in 0..3 {
            let o = t * 9 + j * 3;
            let v = [pos[o], pos[o + 1], pos[o + 2]];
            let k = v.map(f32::to_bits);
            if map.contains_key(&k) {
                continue;
            }
            let near = |r: &&[f32; 3]| (0..3).all(|i| (r[i] as f64 - v[i] as f64).abs() <= eps);
            match reps.iter().find(near) {
                Some(r) => {
                    map.insert(k, *r);
                }
                None => {
                    reps.push(v);
                    map.insert(k, v);
                }
            }
        }
    }
    let mut out = pos.to_vec();
    let mut changed = false;
    for o in (0..out.len() / 3 * 3).step_by(3) {
        let k = [out[o].to_bits(), out[o + 1].to_bits(), out[o + 2].to_bits()];
        if let Some(r) = map.get(&k) {
            if r.map(f32::to_bits) != k {
                out[o..o + 3].copy_from_slice(r);
                changed = true;
            }
        }
    }
    if changed { Some(out) } else { None }
}

/// Стягивание кромки загиба (одиннадцатая свеча). Кончик честного лезвия
/// (клин исходной модели ~5.5°), торчащий из-под копии на 20 мкм: вершины
/// его кромки — на сетке 0.001 мм через каждые 12 мкм, и узкие треугольники
/// у кромки от округления перекошены на градусы — пара меряется раствором
/// меньше 3° и считается загибом (копия копии final --seed 35 --first 7:
/// 10 из 11 загибов). Общее ребро пары стягивается в точку: вершина уходит
/// в соседнюю по ребру, пара исчезает, соседи становятся шире. Берётся,
/// только если у концов ребра общие соседи — ровно две третьи вершины пары
/// (иначе склейка ломает многообразие) и ни один из перенесённых
/// треугольников не вырождается и не меняет сторону. Вершины в одном
/// проходе не трогаются дважды. `None` — нечего стягивать.
/// Бит в бит с collapseFoldRidges (web/geom.js)
pub fn collapse_fold_ridges(pos: &[f32]) -> Option<Vec<f32>> {
    let only = crate::afterbool::fold_tris(pos);
    let nt = pos.len() / 9;
    let mut ids: FxMap<Key, u32> = FxMap::default();
    let mut p: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(nt);
    for t in 0..nt {
        let mut k = [0u32; 3];
        for j in 0..3 {
            let o = t * 9 + j * 3;
            let n = p.len() as u32;
            k[j] = *ids.entry(key_at(pos, o)).or_insert_with(|| {
                p.push([pos[o], pos[o + 1], pos[o + 2]]);
                n
            });
        }
        tris.push(k);
    }
    let nv = p.len();
    let pv = |i: u32| -> V3 {
        let v = p[i as usize];
        [v[0] as f64, v[1] as f64, v[2] as f64]
    };
    let nrm = |k: [u32; 3]| -> V3 { cross(sub(pv(k[1]), pv(k[0])), sub(pv(k[2]), pv(k[0]))) };
    let mut de: FxMap<(u32, u32), usize> = FxMap::default();
    let mut vt: Vec<Vec<usize>> = vec![Vec::new(); nv];
    for (t, k) in tris.iter().enumerate() {
        for j in 0..3 {
            de.insert((k[j], k[(j + 1) % 3]), t);
            vt[k[j] as usize].push(t);
        }
    }
    let nbr = |v: u32| -> Vec<u32> {
        let mut s: Vec<u32> = Vec::new();
        for &t in &vt[v as usize] {
            for &x in &tris[t] {
                if x != v && !s.contains(&x) {
                    s.push(x);
                }
            }
        }
        s
    };
    let mut busy = vec![false; nv];
    let mut gone = vec![false; nt];
    let mut remap: FxMap<u32, u32> = FxMap::default();
    for t in 0..nt {
        if !only[t] || gone[t] {
            continue;
        }
        let k = tris[t];
        if k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
            continue;
        }
        for j in 0..3 {
            let (a, b, r1) = (k[j], k[(j + 1) % 3], k[(j + 2) % 3]);
            let Some(&u) = de.get(&(b, a)) else { continue };
            if u == t || !only[u] || gone[u] {
                continue;
            }
            let Some(&r2) = tris[u].iter().find(|&&x| x != a && x != b) else { continue };
            let (na, nb) = (nrm(k), nrm(tris[u]));
            let (la, lb) = (len(na), len(nb));
            if la < 1e-18 || lb < 1e-18 || dot(na, nb) / (la * lb) >= -0.98 {
                continue;
            }
            if [a, b, r1, r2].iter().any(|&x| busy[x as usize]) {
                continue;
            }
            // рёбра-кандидаты: сама кромка, потом короткие (до 0.02 мм)
            // рёбра пары — от короткого к длинному. Игла на стыке граней
            // (x = −1.476 там же): кромку не стянуть, стягивается её
            // короткая сторона в 12 мкм
            // кромка — не длиннее 0.5 мм (на 35/07 до 0.17 мм): длинная
            // уводила бы вершину далеко (фаска полки: кромка 19.7 мм, 7.6 мм³)
            let mut cand: Vec<(u32, u32)> = Vec::new();
            if dist(pv(a), pv(b)) <= 0.5 {
                cand.push((a, b));
            }
            let mut short: Vec<(f64, u32, u32)> = Vec::new();
            for kk in [k, tris[u]] {
                for i in 0..3 {
                    let (x, y) = (kk[i], kk[(i + 1) % 3]);
                    if (x == a && y == b) || (x == b && y == a) {
                        continue;
                    }
                    let l = dist(pv(x), pv(y));
                    if l <= 0.02 {
                        short.push((l, x, y));
                    }
                }
            }
            short.sort_by(|p, q| p.0.partial_cmp(&q.0).unwrap_or(std::cmp::Ordering::Equal));
            cand.extend(short.iter().map(|s| (s.1, s.2)));
            let mut pick: Option<(u32, u32, usize, usize)> = None;
            'c: for &(x, y) in &cand {
                let (Some(&t1), Some(&t2)) = (de.get(&(x, y)), de.get(&(y, x))) else { continue };
                if t1 == t2 || gone[t1] || gone[t2] {
                    continue;
                }
                let (Some(&w1), Some(&w2)) = (tris[t1].iter().find(|&&z| z != x && z != y), tris[t2].iter().find(|&&z| z != x && z != y)) else { continue };
                if w1 == w2 || [x, y, w1, w2].iter().any(|&z| busy[z as usize]) {
                    continue;
                }
                // общие соседи концов — ровно w1 и w2 (иначе склейка ломает
                // многообразие)
                let (sx, sy) = (nbr(x), nbr(y));
                let common: Vec<u32> = sx.iter().copied().filter(|z| sy.contains(z)).collect();
                if common.len() != 2 || !common.contains(&w1) || !common.contains(&w2) {
                    continue;
                }
                for (from, to) in [(x, y), (y, x)] {
                    let mut ok = true;
                    for &s in &vt[from as usize] {
                        if s == t1 || s == t2 {
                            continue;
                        }
                        let o = tris[s];
                        if o.contains(&to) {
                            ok = false;
                            break;
                        }
                        let m = o.map(|z| if z == from { to } else { z });
                        let (n0, n1) = (nrm(o), nrm(m));
                        if len(n1) < 1e-12 || dot(n0, n1) <= 0.0 {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        pick = Some((from, to, t1, t2));
                        break 'c;
                    }
                }
            }
            let Some((from, to, t1, t2)) = pick else { continue };
            gone[t1] = true;
            gone[t2] = true;
            for &s in &vt[from as usize] {
                for &x in &tris[s] {
                    busy[x as usize] = true;
                }
            }
            for &s in &vt[to as usize] {
                for &x in &tris[s] {
                    busy[x as usize] = true;
                }
            }
            remap.insert(from, to);
            break;
        }
    }
    if remap.is_empty() {
        return None;
    }
    let mut out: Vec<f32> = Vec::with_capacity(pos.len());
    for t in 0..nt {
        if gone[t] {
            continue;
        }
        for &x in &tris[t] {
            let y = *remap.get(&x).unwrap_or(&x);
            out.extend_from_slice(&p[y as usize]);
        }
    }
    Some(out)
}

/// Разрезка полосы игл (двенадцатая свеча). Острое ребро стенки: с одной
/// стороны вдоль него цепочка вершин, с другой — одно длинное ребро
/// треугольника T, а щель между ними забита иглами нулевой площади. Одна
/// вершина цепочки отошла от прямой на 2 мкм — две иглы вывернулись
/// (зеркало с Join на FINAL, final --seed 37 --first 19). Полоса игл
/// (связная по рёбрам, высота меньше 0.005 мм, длина до 2 мм) вынимается
/// вместе с T, а многоугольник «цепочка + третья вершина T» режется по ушам
/// в плоскости T. Берётся, только если край полосы — простая петля из
/// прямой цепочки и одного ребра T, вершины внутри полосы ни к чему больше
/// не пристают, новые рёбра не заняты снаружи, и ни один новый треугольник
/// не вырождается и не смотрит против T. `None` — нечего резать.
/// Бит в бит с refanSliverStrips (web/geom.js)
pub fn refan_sliver_strips(pos: &[f32]) -> Option<Vec<f32>> {
    let only = crate::afterbool::fold_tris(pos);
    let nt = pos.len() / 9;
    let mut ids: FxMap<Key, u32> = FxMap::default();
    let mut p: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(nt);
    for t in 0..nt {
        let mut k = [0u32; 3];
        for j in 0..3 {
            let o = t * 9 + j * 3;
            let n = p.len() as u32;
            k[j] = *ids.entry(key_at(pos, o)).or_insert_with(|| {
                p.push([pos[o], pos[o + 1], pos[o + 2]]);
                n
            });
        }
        tris.push(k);
    }
    let nv = p.len();
    let pv = |i: u32| -> V3 {
        let v = p[i as usize];
        [v[0] as f64, v[1] as f64, v[2] as f64]
    };
    let nrm = |k: [u32; 3]| -> V3 { cross(sub(pv(k[1]), pv(k[0])), sub(pv(k[2]), pv(k[0]))) };
    let mut de: FxMap<(u32, u32), usize> = FxMap::default();
    let mut vt: Vec<Vec<usize>> = vec![Vec::new(); nv];
    for (t, k) in tris.iter().enumerate() {
        for j in 0..3 {
            de.insert((k[j], k[(j + 1) % 3]), t);
            vt[k[j] as usize].push(t);
        }
    }
    // игла: высота к длинной стороне меньше 0.005 мм, длинная сторона до 2 мм
    let thin = |t: usize| -> bool {
        let k = tris[t];
        if k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
            return false;
        }
        let l = dist(pv(k[0]), pv(k[1])).max(dist(pv(k[1]), pv(k[2]))).max(dist(pv(k[2]), pv(k[0])));
        l > 0.0 && l <= 2.0 && len(nrm(k)) / l < 0.005
    };
    let mut busy = vec![false; nv];
    let mut gone = vec![false; nt];
    let mut add: Vec<[u32; 3]> = Vec::new();
    for t0 in 0..nt {
        if !only[t0] || gone[t0] || !thin(t0) || tris[t0].iter().any(|&x| busy[x as usize]) {
            continue;
        }
        // полоса игл от t0 по общим рёбрам
        let mut reg: Vec<usize> = vec![t0];
        let mut i = 0;
        let mut big = false;
        while i < reg.len() {
            let k = tris[reg[i]];
            i += 1;
            for j in 0..3 {
                let Some(&s) = de.get(&(k[(j + 1) % 3], k[j])) else { continue };
                if gone[s] || reg.contains(&s) || !thin(s) {
                    continue;
                }
                reg.push(s);
                if reg.len() > 64 {
                    big = true;
                    break;
                }
            }
            if big {
                break;
            }
        }
        if big || reg.len() < 2 {
            continue;
        }
        // край полосы — рёбра, чей обратный не в полосе
        let mut bd: Vec<(u32, u32)> = Vec::new();
        let mut bad = false;
        for &r in &reg {
            let k = tris[r];
            for j in 0..3 {
                let (x, y) = (k[j], k[(j + 1) % 3]);
                match de.get(&(y, x)) {
                    None => bad = true,
                    Some(s) if !reg.contains(s) => bd.push((x, y)),
                    _ => {}
                }
            }
        }
        if bad || bd.len() < 3 {
            continue;
        }
        // простая петля
        let mut lp: Vec<u32> = vec![bd[0].0];
        let mut cur = bd[0].1;
        while cur != lp[0] {
            if lp.contains(&cur) || lp.len() > bd.len() {
                bad = true;
                break;
            }
            lp.push(cur);
            let nx: Vec<u32> = bd.iter().filter(|e| e.0 == cur).map(|e| e.1).collect();
            if nx.len() != 1 {
                bad = true;
                break;
            }
            cur = nx[0];
        }
        if bad || lp.len() != bd.len() {
            continue;
        }
        let m = lp.len();
        // концы — самая далёкая пара; все вершины петли — у прямой между ними
        let (mut ia, mut ib, mut dm) = (0usize, 0usize, -1.0f64);
        for a in 0..m {
            for b in a + 1..m {
                let d = dist(pv(lp[a]), pv(lp[b]));
                if d > dm {
                    (ia, ib, dm) = (a, b, d);
                }
            }
        }
        let (pa, pb) = (pv(lp[ia]), pv(lp[ib]));
        let ab = sub(pb, pa);
        if lp.iter().any(|&x| len(cross(ab, sub(pv(x), pa))) / dm > 0.005) {
            continue;
        }
        // одна сторона — одно ребро (u → v по полосе), другая — цепочка
        let (u, v, chain) = if (ia + 1) % m == ib {
            let c: Vec<u32> = (0..=(m - 1)).map(|q| lp[(ib + q) % m]).collect();
            (lp[ia], lp[ib], c)
        } else if (ib + 1) % m == ia {
            let c: Vec<u32> = (0..=(m - 1)).map(|q| lp[(ia + q) % m]).collect();
            (lp[ib], lp[ia], c)
        } else {
            continue;
        };
        // chain: v → … → u по полосе
        let Some(&tt) = de.get(&(v, u)) else { continue };
        if gone[tt] || reg.contains(&tt) {
            continue;
        }
        let Some(&w) = tris[tt].iter().find(|&&z| z != u && z != v) else { continue };
        if chain.contains(&w) || busy[w as usize] {
            continue;
        }
        // вершины внутри полосы — только в полосе
        let mut ok = true;
        for &r in &reg {
            for &x in &tris[r] {
                if !lp.contains(&x) && vt[x as usize].iter().any(|s| !reg.contains(s)) {
                    ok = false;
                }
            }
        }
        if !ok || lp.iter().any(|&x| busy[x as usize]) {
            continue;
        }
        // многоугольник v → цепочка → u → w в плоскости T режется по ушам:
        // веер из w выворачивал треугольник, когда вершина цепочки на 0.3 мкм
        // за прямой на w (T сам игла — высота 1.5 мкм на 22 мм)
        let n0 = nrm(tris[tt]);
        let e1 = sub(pv(u), pv(v));
        let e1 = [e1[0] / dm, e1[1] / dm, e1[2] / dm];
        let e2 = cross(n0, e1);
        let l2 = len(e2);
        if l2 < 1e-18 {
            continue;
        }
        let e2 = [e2[0] / l2, e2[1] / l2, e2[2] / l2];
        let mut poly: Vec<u32> = chain.clone();
        poly.push(w);
        let o = pv(v);
        let uv: Vec<[f64; 2]> = poly.iter().map(|&x| {
            let d = sub(pv(x), o);
            [dot(d, e1), dot(d, e2)]
        }).collect();
        let mut idx: Vec<usize> = (0..poly.len()).collect();
        let mut fan: Vec<[u32; 3]> = Vec::new();
        let ar = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| -> f64 { (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) };
        while idx.len() > 3 && ok {
            let n = idx.len();
            let mut cut = None;
            for q in 0..n {
                let (a, b, c) = (idx[(q + n - 1) % n], idx[q], idx[(q + 1) % n]);
                if ar(uv[a], uv[b], uv[c]) <= 0.0 {
                    continue;
                }
                let inside = idx.iter().any(|&z| {
                    z != a && z != b && z != c && ar(uv[a], uv[b], uv[z]) >= 0.0 && ar(uv[b], uv[c], uv[z]) >= 0.0 && ar(uv[c], uv[a], uv[z]) >= 0.0
                });
                if !inside {
                    cut = Some(q);
                    break;
                }
            }
            match cut {
                None => ok = false,
                Some(q) => {
                    fan.push([poly[idx[(q + n - 1) % n]], poly[idx[q]], poly[idx[(q + 1) % n]]]);
                    idx.remove(q);
                }
            }
        }
        if ok {
            fan.push([poly[idx[0]], poly[idx[1]], poly[idx[2]]]);
        }
        // новые рёбра (не по краю многоугольника) — не заняты снаружи; новые
        // треугольники не вырождены и смотрят как T
        let np = poly.len();
        let rim = |x: u32, y: u32| -> bool {
            (0..np).any(|q| (poly[q] == x && poly[(q + 1) % np] == y) || (poly[q] == y && poly[(q + 1) % np] == x))
        };
        for f in &fan {
            if !ok {
                break;
            }
            let n = nrm(*f);
            if len(n) < 1e-12 || dot(n, n0) <= 0.0 {
                ok = false;
            }
            for j in 0..3 {
                let (x, y) = (f[j], f[(j + 1) % 3]);
                // занято треугольником вне полосы и T (иглы полосы уходят)
                let taken = |e: (u32, u32)| de.get(&e).is_some_and(|&s| s != tt && !reg.contains(&s));
                if !rim(x, y) && (taken((x, y)) || taken((y, x))) {
                    ok = false;
                }
            }
        }
        if !ok {
            continue;
        }
        for &r in &reg {
            gone[r] = true;
        }
        gone[tt] = true;
        for &x in &lp {
            busy[x as usize] = true;
        }
        busy[w as usize] = true;
        add.extend(fan);
    }
    if add.is_empty() {
        return None;
    }
    let mut out: Vec<f32> = Vec::with_capacity(pos.len());
    for t in 0..nt {
        if gone[t] {
            continue;
        }
        for &x in &tris[t] {
            out.extend_from_slice(&p[x as usize]);
        }
    }
    for k in &add {
        for &x in k {
            out.extend_from_slice(&p[x as usize]);
        }
    }
    Some(out)
}

/// Концы линий и точки — по корзинам 0.02 мм.
pub struct Protect {
    grid: FxMap<Key, Vec<V3>>,
}

const PC: f64 = 0.02;

impl Protect {
    pub fn new(pts: &[V3]) -> Self {
        let mut grid: FxMap<Key, Vec<V3>> = FxMap::default();
        for p in pts {
            grid.entry((fl(p[0] / PC), fl(p[1] / PC), fl(p[2] / PC))).or_default().push(*p);
        }
        Protect { grid }
    }
    fn has(&self, v: V3) -> bool {
        if self.grid.is_empty() {
            return false;
        }
        let (x0, x1) = (fl((v[0] - 0.01) / PC), fl((v[0] + 0.01) / PC));
        let (y0, y1) = (fl((v[1] - 0.01) / PC), fl((v[1] + 0.01) / PC));
        let (z0, z1) = (fl((v[2] - 0.01) / PC), fl((v[2] + 0.01) / PC));
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    if let Some(l) = self.grid.get(&(x, y, z)) {
                        // distanceToSquared: P - v
                        if l.iter().any(|p| {
                            let d = sub(*p, v);
                            d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 1e-4
                        }) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

struct Vert {
    p: V3,
    tris: Vec<(usize, usize)>,
}

#[inline]
fn at(pos: &[f32], o: usize) -> V3 {
    [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64]
}
#[inline]
fn key_at(pos: &[f32], o: usize) -> Key {
    key_of(pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64)
}

/// `collapseCollinearVertices()`: (новая сетка или `None`, число стянутых).
pub fn collapse_collinear_vertices(before: &[f32], prot: &Protect) -> (Option<Vec<f32>>, usize) {
    const TOL: f64 = 0.002;
    let mut cur: Option<Vec<f32>> = None;
    let mut total = 0usize;
    for _pass in 0..20 {
        let mut pos: Vec<f32> = cur.clone().unwrap_or_else(|| before.to_vec());
        let n_t = pos.len() / 9;
        let mut idx: FxMap<Key, usize> = FxMap::default();
        let mut verts: Vec<Vert> = Vec::new();
        for t in 0..n_t {
            for j in 0..3 {
                let o = t * 9 + j * 3;
                let k = key_at(&pos, o);
                let vi = *idx.entry(k).or_insert_with(|| {
                    verts.push(Vert { p: at(&pos, o), tris: Vec::new() });
                    verts.len() - 1
                });
                verts[vi].tris.push((t, j));
            }
        }
        let mut touched = vec![false; n_t];
        let mut n = 0usize;
        for ve in &verts {
            if ve.tris.iter().any(|r| touched[r.0]) {
                continue;
            }
            let v = ve.p;
            if prot.has(v) {
                continue;
            }
            // соседи в порядке первой встречи
            let mut nbl: Vec<(Key, V3)> = Vec::new();
            for &(t, rj) in &ve.tris {
                for j in 0..3 {
                    if j == rj {
                        continue;
                    }
                    let k = key_at(&pos, t * 9 + j * 3);
                    if !nbl.iter().any(|e| e.0 == k) {
                        nbl.push((k, verts[idx[&k]].p));
                    }
                }
            }
            let mut best_u: Option<(Key, V3)> = None;
            let mut best_d: V3 = [0.0; 3];
            let mut best_len = 0.0f64;
            let mut u_dist = f64::INFINITY;
            for i in 0..nbl.len() {
                for m in i + 1..nbl.len() {
                    let (a, b) = (nbl[i].1, nbl[m].1);
                    let ab = sub(b, a);
                    let l = len(ab);
                    if l < 1e-6 {
                        continue;
                    }
                    let inv = 1.0 / l;
                    let d = [ab[0] * inv, ab[1] * inv, ab[2] * inv];
                    let s = dot(sub(v, a), d);
                    if s <= 1e-6 || s >= l - 1e-6 {
                        continue;
                    }
                    let f = [a[0] + d[0] * s, a[1] + d[1] * s, a[2] + d[2] * s];
                    if dist(f, v) > TOL {
                        continue;
                    }
                    if l > best_len {
                        best_len = l;
                        best_d = d;
                    }
                    for e in [nbl[i], nbl[m]] {
                        let dd = dist(e.1, v);
                        if dd < u_dist {
                            u_dist = dd;
                            best_u = Some(e);
                        }
                    }
                }
            }
            let Some((bu, u)) = best_u else { continue };
            let d = best_d;
            let on_line = |x: V3| {
                let mut w = sub(x, v);
                let s = -dot(w, d);
                w = [w[0] + d[0] * s, w[1] + d[1] * s, w[2] + d[2] * s];
                len(w) < TOL
            };
            let mut ok = true;
            for &(t, rj) in &ve.tris {
                let o = t * 9;
                let (oa, ob) = (o + ((rj + 1) % 3) * 3, o + ((rj + 2) % 3) * 3);
                let (a, b) = (at(&pos, oa), at(&pos, ob));
                let (ka, kb) = (key_of(a[0], a[1], a[2]), key_of(b[0], b[1], b[2]));
                if ka == bu || kb == bu {
                    continue; // треугольник на ребре v-u схлопнется
                }
                if !on_line(a) && !on_line(b) {
                    let nrm = cross(sub(a, v), d);
                    let l = len(nrm);
                    if l < 1e-9 || dot(sub(b, v), nrm).abs() / l > TOL {
                        ok = false;
                        break;
                    }
                }
                let n_old = cross(sub(a, v), sub(b, v));
                let n_new = cross(sub(a, u), sub(b, u));
                if len(n_new) > 1e-6 && dot(n_old, n_new) <= 0.0 {
                    ok = false;
                    break;
                }
            }
            if !ok {
                continue;
            }
            for &(t, rj) in &ve.tris {
                let o = t * 9 + rj * 3;
                pos[o] = u[0] as f32;
                pos[o + 1] = u[1] as f32;
                pos[o + 2] = u[2] as f32;
                touched[t] = true;
            }
            n += 1;
        }
        if n == 0 {
            break;
        }
        total += n;
        cur = Some(match cleanup_mesh(&pos) {
            Some(c) => c,
            None => pos,
        });
    }
    (cur, total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weld_snaps_split_point() {
        let pos: Vec<f32> = vec![0., 0., 0., 1., 0., 0., 0., 1., 0., 1.001, 0., 0., 2., 0., 0., 1., 1., 0.];
        let out = weld_vertices(&pos, 0.0015).expect("сварка");
        assert_eq!(&out[9..12], &[1., 0., 0.]);
        assert!(weld_vertices(&out, 0.0015).is_none());
    }

    /// щель: две дольки на общем ребре q–r навстречу друг другу, третьи
    /// вершины разошлись на 2 мкм; рядом чужой треугольник с вершиной в 1 мкм
    /// от p — его не трогают
    fn slit_case() -> Vec<f32> {
        vec![
            0., 0., 0., 1., 0., 0., 0., 1., 0., // A = p q r
            0.002, 0., 0., 0., 1., 0., 1., 0., 0., // B = p' r q
            5., 0., 0., 6., 0., 0., 5., 1., 0., // далёкий
            0.001, 0., 0., 0., 0., 1., 0., 1., 1., // чужой у p
        ]
    }

    #[test]
    fn weld_fold_vertices_closes_the_slit() {
        let pos = slit_case();
        assert_eq!(crate::fold_kinds(&pos).0, 1);
        let out = weld_fold_vertices(&pos, 0.003).expect("сварка");
        assert_eq!(&out[9..12], &[0., 0., 0.]);
        assert_eq!(&out[..9], &pos[..9]);
        assert_eq!(&out[12..], &pos[12..]);
        assert!(weld_fold_vertices(&out, 0.003).is_none());
        assert!(weld_fold_vertices(&pos, 0.001).is_none());
    }

    /// квадрат 0..2 с лишней вершиной посреди нижнего ребра (веер из неё)
    #[test]
    fn collapses_midpoint_on_edge() {
        let pos: Vec<f32> = vec![
            0., 0., 0., 1., 0., 0., 0., 2., 0., //
            1., 0., 0., 2., 2., 0., 0., 2., 0., //
            1., 0., 0., 2., 0., 0., 2., 2., 0.,
        ];
        let (out, n) = collapse_collinear_vertices(&pos, &Protect::new(&[]));
        assert!(n >= 1);
        let out = out.expect("меняет");
        assert!(out.chunks_exact(3).all(|p| !(p[0] == 1. && p[1] == 0.)));
        // защищённая — остаётся
        let (o2, n2) = collapse_collinear_vertices(&pos, &Protect::new(&[[1., 0., 0.]]));
        assert!(o2.is_none() && n2 == 0);
    }
}
