//! Ремонт после булевой из geom.js, бит в бит: `resolveDegenerate`,
//! `foldedEdgeCount`, `repairFoldPairs`, хвост `solidBoolMesh` (всё после
//! самой булевой — она остаётся за JS: Manifold — C++ в wasm) и хвост
//! `bevelRoundCore` по одному порядку рёбер (`healAfterBool` и уборка вершин
//! на прямых с откатом).

use crate::boolean::NeedJs;
use crate::cracks::{non_manifold_edge_count, open_edge_count, remove_inverted_shells};
use crate::slivers::volume;
use crate::{cleanup_mesh, collapse_collinear_vertices, heal_all, heal_tj_loop, js_hypot3, key_of, tidy_slivers, weld_tiny_edges, FxMap, Lock, Protect};

type V3 = [f64; 3];
type K = (i64, i64, i64);

// вершины по ключам: номер ключа в порядке первой встречи, точка — первое
// вхождение (как P = new Map() в geom.js)
struct Keys {
    idx: FxMap<K, usize>,
    p: Vec<V3>,
}
impl Keys {
    fn new() -> Keys {
        Keys { idx: FxMap::default(), p: Vec::new() }
    }
    fn of(&mut self, a: &[f32], o: usize) -> usize {
        let (x, y, z) = (a[o] as f64, a[o + 1] as f64, a[o + 2] as f64);
        let k = key_of(x, y, z);
        if let Some(&i) = self.idx.get(&k) {
            return i;
        }
        let i = self.p.len();
        self.idx.insert(k, i);
        self.p.push([x, y, z]);
        i
    }
}

/// Номера вершин треугольников и точки (первое вхождение) — то же, что
/// `Keys::of` по всем углам подряд, но через `corner_ids` (ключ u32 вместо
/// usize в карте троек и без второго поиска)
fn vert_ids(pos: &[f32]) -> (Vec<[usize; 3]>, Vec<V3>) {
    let (cid, nv) = crate::cracks::corner_ids(pos);
    let mut pv: Vec<V3> = vec![[0.0; 3]; nv];
    let mut seen = vec![false; nv];
    for (c, &k) in cid.iter().enumerate() {
        if !seen[k as usize] {
            seen[k as usize] = true;
            pv[k as usize] = [pos[c * 3] as f64, pos[c * 3 + 1] as f64, pos[c * 3 + 2] as f64];
        }
    }
    let tt = (0..pos.len() / 9).map(|t| [cid[t * 3] as usize, cid[t * 3 + 1] as usize, cid[t * 3 + 2] as usize]).collect();
    (tt, pv)
}
#[inline]
fn emit(out: &mut Vec<f32>, p: V3) {
    out.extend_from_slice(&[p[0] as f32, p[1] as f32, p[2] as f32]);
}

/// `resolveDegenerate(arr)`: вырожденный треугольник (a b c), c на ребре
/// a–b, и сосед (b a d) — режем соседа в c. `None` — ничего не поправлено.
pub fn resolve_degenerate(arr: &[f32]) -> Option<Vec<f32>> {
    resolve_flat(arr, false)
}

/// То же, что `resolve_degenerate`, и ещё иглы у краёв дыр: треугольник с
/// открытым ребром и высотой над длинной стороной меньше 0.0001 мм. После
/// булевой бывает игла длиной 8 мм и шириной в микрон, к которой с другой
/// стороны Т-стыком сходятся три треугольника (перенос копией FINAL, final
/// --seed 89 --first 11): Т-стыки делят саму иглу на плоские куски, чистка
/// их выбрасывает, и 4 открытых ребра остаются. Режется сосед иглы, игла
/// уходит, остаётся обычный Т-стык. Только у дыр: все иглы сетки резали
/// друг друга лавиной (на том же теле — 1940 разрезок без конца)
pub fn resolve_needles(arr: &[f32]) -> Option<Vec<f32>> {
    resolve_flat(arr, true)
}

/// Гроздь игл у дыры — долой: игла (высота над длинной стороной меньше
/// 0.0001 мм) с открытым ребром и все иглы, связанные с ней общими рёбрами.
/// Дальше остаётся обычный Т-стык, его зашивает `heal_tj_loop`. Перенос
/// копией FINAL (final --seed 103 --first 11): по ребру x = 6.49, y = 45
/// сходятся три поверхности, и три иглы шумом f32 (площадь ~1e-5, а не
/// меньше 1e-6) считались гранями и затыкали Т-стыки — оставалась дыра-
/// треугольник нулевой площади, 3 открытых ребра; `resolve_needles` её не
/// брал (режет соседа, а соседи тут — такие же иглы). `None` — игл у дыр нет
pub fn drop_hole_needles(arr: &[f32]) -> Option<Vec<f32>> {
    drop_needles(arr, None)
}

/// Веер игл нулевой высоты вдоль сгиба: в замкнутом теле, направления у игл
/// случайные, и поворот кладёт пару навстречу — загиб (cylinder --wide
/// 83600000 --first 18, `lay_flat` после `cut_through`). Уходят иглы загиба
/// и все связанные с ними, сосед режется Т-стыком (`heal_tj_loop`). `None` —
/// в загибах нет игл
pub fn drop_fold_fans(arr: &[f32]) -> Option<Vec<f32>> {
    let only = fold_tris(arr);
    let r = drop_needles(arr, Some(&only))?;
    Some(crate::heal_tj_loop(&r, 42).unwrap_or(r))
}

/// `seeds` — с каких игл начинать; None — с игл у открытых рёбер
fn drop_needles(arr: &[f32], seeds: Option<&[bool]>) -> Option<Vec<f32>> {
    let n = arr.len() / 9;
    let pt = |t: usize, j: usize| -> [f64; 3] { let o = t * 9 + j * 3; [arr[o] as f64, arr[o + 1] as f64, arr[o + 2] as f64] };
    let mut id: FxMap<(i64, i64, i64), u32> = FxMap::default();
    let mut vid = vec![[0u32; 3]; n];
    for t in 0..n {
        for j in 0..3 {
            let p = pt(t, j);
            let nx = id.len() as u32;
            vid[t][j] = *id.entry(key_of(p[0], p[1], p[2])).or_insert(nx);
        }
    }
    let crs = |t: usize| -> f64 {
        let (a, b, c) = (pt(t, 0), pt(t, 1), pt(t, 2));
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        js_hypot3(u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
    };
    let longest = |t: usize| -> f64 {
        let d = |a: [f64; 3], b: [f64; 3]| js_hypot3(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
        let (a, b, c) = (pt(t, 0), pt(t, 1), pt(t, 2));
        d(a, b).max(d(b, c)).max(d(c, a))
    };
    let ek = |x: u32, y: u32| if x < y { (x as u64) << 32 | y as u64 } else { (y as u64) << 32 | x as u64 };
    // рёбра: счёт по невырожденным (как open_edge_count) и треугольники на них
    let mut cnt: FxMap<u64, u32> = FxMap::default();
    let mut on: FxMap<u64, Vec<u32>> = FxMap::default();
    let cr: Vec<f64> = (0..n).map(crs).collect();
    for t in 0..n {
        for e in 0..3 {
            let (x, y) = (vid[t][e], vid[t][(e + 1) % 3]);
            if x == y {
                continue;
            }
            if cr[t] >= 1e-6 {
                *cnt.entry(ek(x, y)).or_insert(0) += 1;
            }
            on.entry(ek(x, y)).or_default().push(t as u32);
        }
    }
    let needle = |t: usize| cr[t] < longest(t) * 1e-4;
    let mut gone = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    for t in 0..n {
        if needle(t) && seeds.map_or_else(|| (0..3).any(|e| { let (x, y) = (vid[t][e], vid[t][(e + 1) % 3]); x != y && cnt.get(&ek(x, y)) == Some(&1) }), |s| s[t]) {
            gone[t] = true;
            stack.push(t);
        }
    }
    if stack.is_empty() {
        return None;
    }
    while let Some(t) = stack.pop() {
        for e in 0..3 {
            let (x, y) = (vid[t][e], vid[t][(e + 1) % 3]);
            if let Some(ts) = on.get(&ek(x, y)) {
                for &s in ts {
                    let s = s as usize;
                    if !gone[s] && needle(s) {
                        gone[s] = true;
                        stack.push(s);
                    }
                }
            }
        }
    }
    let mut out = Vec::with_capacity(arr.len());
    for t in 0..n {
        if !gone[t] {
            out.extend_from_slice(&arr[t * 9..t * 9 + 9]);
        }
    }
    Some(out)
}

fn resolve_flat(arr: &[f32], needles: bool) -> Option<Vec<f32>> {
    let mut ks = Keys::new();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for o in (0..arr.len() / 9 * 9).step_by(9) {
        tris.push([ks.of(arr, o), ks.of(arr, o + 3), ks.of(arr, o + 6)]);
    }
    let p = &ks.p;
    let mut alive: Vec<bool> = Vec::new();
    let mut em: FxMap<(usize, usize), usize> = FxMap::default();
    fn add_e(em: &mut FxMap<(usize, usize), usize>, t: &[usize; 3], i: usize) {
        for e in 0..3 {
            em.insert((t[e], t[(e + 1) % 3]), i);
        }
    }
    fn del_e(em: &mut FxMap<(usize, usize), usize>, t: &[usize; 3], i: usize) {
        for e in 0..3 {
            let k = (t[e], t[(e + 1) % 3]);
            if em.get(&k) == Some(&i) {
                em.remove(&k);
            }
        }
    }
    let cross = |t: &[usize; 3]| {
        let (a, b, c) = (p[t[0]], p[t[1]], p[t[2]]);
        let (ux, uy, uz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
        let (vx, vy, vz) = (c[0] - a[0], c[1] - a[1], c[2] - a[2]);
        js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx)
    };
    let len = |a: usize, b: usize| js_hypot3(p[a][0] - p[b][0], p[a][1] - p[b][1], p[a][2] - p[b][2]);
    for i in 0..tris.len() {
        let t = tris[i];
        let al = !(t[0] == t[1] || t[1] == t[2] || t[0] == t[2]);
        alive.push(al);
        if al {
            add_e(&mut em, &t, i);
        }
    }
    let mut queue: Vec<usize> = Vec::new();
    // иглы у дыр: ребро на одном живом треугольнике
    let mut ecnt: FxMap<(usize, usize), u32> = FxMap::default();
    if needles {
        for i in 0..tris.len() {
            if alive[i] {
                let t = tris[i];
                for e in 0..3 {
                    let (x, y) = (t[e], t[(e + 1) % 3]);
                    *ecnt.entry((x.min(y), x.max(y))).or_insert(0) += 1;
                }
            }
        }
    }
    let needle = |t: &[usize; 3]| {
        needles
            && (0..3).any(|e| { let (x, y) = (t[e], t[(e + 1) % 3]); ecnt.get(&(x.min(y), x.max(y))) == Some(&1) })
            && cross(t) < len(t[0], t[1]).max(len(t[1], t[2])).max(len(t[2], t[0])) * 1e-4
    };
    for i in 0..tris.len() {
        if alive[i] && (cross(&tris[i]) < 1e-6 || needle(&tris[i])) {
            queue.push(i);
        }
    }
    let mut fixed = 0usize;
    let mut guard = queue.len() as i64 * 20 + 100;
    while !queue.is_empty() {
        let go = guard > 0;
        guard -= 1;
        if !go {
            break;
        }
        let i = queue.pop().unwrap();
        if !alive[i] {
            continue;
        }
        let t = tris[i];
        if cross(&t) >= 1e-6 && !needle(&t) {
            continue;
        }
        let (mut li, mut lm) = (0usize, -1.0f64);
        for e in 0..3 {
            let l = len(t[e], t[(e + 1) % 3]);
            if l > lm {
                lm = l;
                li = e;
            }
        }
        let (a, b, c) = (t[li], t[(li + 1) % 3], t[(li + 2) % 3]);
        let Some(&j) = em.get(&(b, a)) else { continue };
        if !alive[j] || j == i {
            continue;
        }
        let t2 = tris[j];
        let Some(ib) = t2.iter().position(|&x| x == b) else { continue };
        let d = t2[(ib + 2) % 3];
        if t2[(ib + 1) % 3] != a || d == c {
            continue;
        }
        del_e(&mut em, &t, i);
        del_e(&mut em, &t2, j);
        alive[i] = false;
        alive[j] = false;
        for nt in [[b, c, d], [c, a, d]] {
            let k = tris.len();
            tris.push(nt);
            alive.push(true);
            add_e(&mut em, &nt, k);
            if cross(&nt) < 1e-6 {
                queue.push(k);
            }
        }
        fixed += 1;
    }
    if fixed == 0 {
        return None;
    }
    let mut out = Vec::new();
    for i in 0..tris.len() {
        if alive[i] {
            for &k in &tris[i] {
                emit(&mut out, p[k]);
            }
        }
    }
    Some(out)
}

/// единичные нормали треугольников; None — вырожденный
fn unit_normals(pos: &[f32]) -> Vec<Option<V3>> {
    (0..pos.len() / 9).map(|t| {
        let f = |i: usize| pos[t * 9 + i] as f64;
        let u = [f(3) - f(0), f(4) - f(1), f(5) - f(2)];
        let v = [f(6) - f(0), f(7) - f(1), f(8) - f(2)];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l2 = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
        if l2 > 1e-18 {
            let s = 1.0 / l2.sqrt();
            Some([n[0] * s, n[1] * s, n[2] * s])
        } else {
            None
        }
    }).collect()
}

/// `foldedEdgeCount(pos)`: рёбра, где два треугольника смотрят навстречу.
pub fn folded_edge_count(pos: &[f32]) -> usize {
    facts(pos).folded
}

/// `flipFolds(pos)`: загиб — треугольник лёг на соседа в той же плоскости
/// (как в `foldKinds`: вершины ближе 0.01 мм к плоскости друг друга), обе
/// третьи вершины по одну сторону общего ребра a–b. Ребро переворачивается:
/// (a b r1) + (b a r2) → (a r2 r1) + (r2 b r1). Берётся, только если оба
/// новых не вырождены, смотрят как больший из старых и ребра r1–r2 ещё нет.
/// Ребро r1–r2 уже есть, а у a (или b) ровно три треугольника — это
/// «шатёр» нулевой высоты: вершина уходит, три треугольника становятся
/// одним (r1 r2 b) или (a r2 r1). До четырёх проходов; `None` — нечего.
pub fn flip_folds(pos: &[f32]) -> Option<Vec<f32>> {
    let mut cur = pos.to_vec();
    let mut any = false;
    for _ in 0..4 {
        let n_t = cur.len() / 9;
        let (tt, pv) = vert_ids(&cur);
        let p = &pv;
        let half = crate::cracks::Half::new(n_t * 3, p.len(), |c| tt[c / 3][c % 3]);
        let cr = |a: V3, b: V3, c: V3| -> V3 {
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
        };
        let dt = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let raw = |t: usize| cr(p[tt[t][0]], p[tt[t][1]], p[tt[t][2]]);
        let unit = |t: usize| -> Option<V3> {
            let n = raw(t);
            let l2 = dt(n, n);
            if l2 > 1e-18 {
                let s = 1.0 / l2.sqrt();
                Some([n[0] * s, n[1] * s, n[2] * s])
            } else {
                None
            }
        };
        let off = |t: usize, s: usize, ns: V3| -> f64 {
            let b = p[tt[s][0]];
            let mut m = 0.0f64;
            for j in 0..3 {
                let a = p[tt[t][j]];
                let d = ((a[0] - b[0]) * ns[0] + (a[1] - b[1]) * ns[1] + (a[2] - b[2]) * ns[2]).abs();
                if d > m {
                    m = d;
                }
            }
            m
        };
        let mut used = vec![false; n_t];
        let mut add: Vec<[usize; 3]> = Vec::new();
        for t in 0..n_t {
            if used[t] {
                continue;
            }
            let Some(nt) = unit(t) else { continue };
            for e in 0..3 {
                let (a, b) = (tt[t][e], tt[t][(e + 1) % 3]);
                let Some(u) = half.get(b, a) else { continue };
                if u == t || used[u] {
                    continue;
                }
                let Some(nu) = unit(u) else { continue };
                if dt(nt, nu) >= -0.98 || !(off(t, u, nu) < 0.01 && off(u, t, nt) < 0.01) {
                    continue;
                }
                let r1 = tt[t][(e + 2) % 3];
                let Some(&r2) = tt[u].iter().find(|&&k| k != a && k != b) else { continue };
                if r1 == r2 {
                    continue;
                }
                let big = if dt(raw(t), raw(t)) >= dt(raw(u), raw(u)) { nt } else { nu };
                if half.get(r1, r2).is_some() || half.get(r2, r1).is_some() {
                    // шатёр: третий треугольник вершины a — с ребром r1→r2,
                    // у b — с ребром r2→r1
                    let mut done = false;
                    for (v, w_edge, tri) in [(a, (r1, r2), [r1, r2, b]), (b, (r2, r1), [a, r2, r1])] {
                        let Some(w) = half.get(w_edge.0, w_edge.1) else { continue };
                        if half.from(v).len() != 3 || w == t || w == u || used[w] || !tt[w].contains(&v) {
                            continue;
                        }
                        let nn = cr(p[tri[0]], p[tri[1]], p[tri[2]]);
                        if !(dt(nn, nn) > 1e-18 && dt(nn, big) > 0.0) {
                            continue;
                        }
                        used[t] = true;
                        used[u] = true;
                        used[w] = true;
                        add.push(tri);
                        done = true;
                        break;
                    }
                    if done {
                        break;
                    }
                    continue;
                }
                let (n1, n2) = (cr(p[a], p[r2], p[r1]), cr(p[r2], p[b], p[r1]));
                if !(dt(n1, n1) > 1e-18 && dt(n2, n2) > 1e-18) {
                    continue;
                }
                if !(dt(n1, big) > 0.0 && dt(n2, big) > 0.0) {
                    continue;
                }
                used[t] = true;
                used[u] = true;
                add.push([a, r2, r1]);
                add.push([r2, b, r1]);
                break;
            }
        }
        if add.is_empty() {
            break;
        }
        let mut out = Vec::with_capacity(cur.len());
        for t in 0..n_t {
            if !used[t] {
                for &k in &tt[t] {
                    emit(&mut out, p[k]);
                }
            }
        }
        for tri in &add {
            for &k in tri {
                emit(&mut out, p[k]);
            }
        }
        cur = out;
        any = true;
    }
    if any { Some(cur) } else { None }
}

/// Загиб «бантиком»: два треугольника с общим ребром a–b лежат друг на
/// друге, а сторона одного скрещивается со стороной другого. Переворот
/// ребра (`flip_folds`) такую пару не берёт: новые треугольники снова легли
/// бы навстречу. Так выходит стык копии с телом грань к грани на наклонной
/// плоскости: булева снимает двойную стенку, а у края остаётся клочок
/// (зеркало plate --wide 67700013 — 4 загиба и 113 с попыток). В точку
/// скрещения ставится вершина, сдвоенный кусок уходит, соседи через обе
/// стороны режутся в ней же. Точка — на сетке 0.001, не вышло — без
/// округления. До четырёх проходов; `None` — нечего
pub fn cut_folds(pos: &[f32]) -> Option<Vec<f32>> {
    let mut cur = pos.to_vec();
    let mut any = false;
    for _ in 0..4 {
        let n_t = cur.len() / 9;
        let marks = fold_tris(&cur);
        let (tt, p) = vert_ids(&cur);
        let half = crate::cracks::Half::new(n_t * 3, p.len(), |c| tt[c / 3][c % 3]);
        let sub = |a: V3, b: V3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let dt = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let cr = |a: V3, b: V3, c: V3| -> V3 {
            let (u, v) = (sub(b, a), sub(c, a));
            [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
        };
        // где отрезки ближе всего; None — не скрещиваются или разошлись
        let meet = |a: V3, b: V3, c: V3, d: V3| -> Option<V3> {
            let (u, v, w) = (sub(b, a), sub(d, c), sub(a, c));
            let (uu, uv, vv, uw, vw) = (dt(u, u), dt(u, v), dt(v, v), dt(u, w), dt(v, w));
            let det = uu * vv - uv * uv;
            if !(det > 1e-9 * uu * vv) {
                return None;
            }
            let (s, t) = ((uv * vw - vv * uw) / det, (uu * vw - uv * uw) / det);
            if !(s > 0.0 && s < 1.0 && t > 0.0 && t < 1.0) {
                return None;
            }
            let g = [0, 1, 2].map(|i| (a[i] + u[i] * s, c[i] + v[i] * t));
            if g.iter().map(|(x, y)| (x - y) * (x - y)).sum::<f64>() > CUT_GAP * CUT_GAP {
                return None;
            }
            Some(g.map(|(x, y)| (x + y) / 2.0))
        };
        let mut used = vec![false; n_t];
        let mut add: Vec<[V3; 3]> = Vec::new();
        for t in 0..n_t {
            if !marks[t] || used[t] {
                continue;
            }
            'edges: for e in 0..3 {
                let (a, b, r1) = (tt[t][e], tt[t][(e + 1) % 3], tt[t][(e + 2) % 3]);
                let Some(u) = half.get(b, a) else { continue };
                if u == t || !marks[u] || used[u] {
                    continue;
                }
                let Some(&r2) = tt[u].iter().find(|&&k| k != a && k != b) else { continue };
                let (nt, nu) = (cr(p[a], p[b], p[r1]), cr(p[b], p[a], p[r2]));
                if r1 == r2 || !(dt(nt, nu) < 0.0) {
                    continue;
                }
                // (стороны t и u) → соседи через них и что останется от пары
                for (s1, s2) in [((b, r1), (a, r2)), ((a, r1), (b, r2))] {
                    let Some(x) = meet(p[s1.0], p[s1.1], p[s2.0], p[s2.1]) else { continue };
                    let nb = |s: (usize, usize), own: usize| half.get(s.0, s.1).into_iter().chain(half.get(s.1, s.0)).find(|&w| w != own);
                    let (Some(w1), Some(w2)) = (nb(s1, t), nb(s2, u)) else { continue };
                    if w1 == w2 || [w1, w2].iter().any(|&w| w == t || w == u || used[w]) {
                        continue;
                    }
                    // треугольник, у которого угол k заменён на точку x
                    let put = |w: usize, k: usize, x: V3| tt[w].map(|i| if i == k { x } else { p[i] });
                    let grid = x.map(|c| ((c * 1000.0).round() / 1000.0) as f32 as f64);
                    for x in [grid, x.map(|c| c as f32 as f64)] {
                        let new = [(t, put(t, s1.0, x)), (u, put(u, s2.0, x)), (w1, put(w1, s1.0, x)), (w1, put(w1, s1.1, x)), (w2, put(w2, s2.0, x)), (w2, put(w2, s2.1, x))];
                        let ok = new.iter().all(|(w, q)| {
                            let (n, m) = (cr(q[0], q[1], q[2]), cr(p[tt[*w][0]], p[tt[*w][1]], p[tt[*w][2]]));
                            dt(n, n) > 1e-12 && dt(n, m) > 0.0
                        });
                        if ok {
                            for w in [t, u, w1, w2] {
                                used[w] = true;
                            }
                            add.extend(new.iter().map(|(_, q)| *q));
                            break 'edges;
                        }
                    }
                }
            }
        }
        if add.is_empty() {
            break;
        }
        let mut out = Vec::with_capacity(cur.len() + add.len() * 9);
        for t in (0..n_t).filter(|&t| !used[t]) {
            out.extend_from_slice(&cur[t * 9..t * 9 + 9]);
        }
        for &q in add.iter().flatten() {
            emit(&mut out, q);
        }
        cur = out;
        any = true;
    }
    if any { Some(cur) } else { None }
}
/// стороны «бантика» дальше друг от друга — не скрещиваются, мм
const CUT_GAP: f64 = 0.005;

/// `foldGap(pos)`: вектор щели первого загиба. Две копии тела, легшие
/// гранями ближе 0.01 мм друг к другу, булева отдаёт тонкой воздушной щелью,
/// и ступенька с мостиком между уровнями смотрят навстречу — загиб по
/// `fold_kinds`. Ответ — нормаль большего треугольника пары, умноженная на
/// расстояние до самой дальней от его плоскости вершины меньшего (со знаком):
/// на столько надо сдвинуть копию, чтобы грани совпали и булева слила их
/// сама. Первый — по порядку треугольников и их рёбер (как во вкладке).
/// `None` — загибов нет.
pub fn fold_gap(pos: &[f32]) -> Option<[f64; 3]> {
    let n_t = pos.len() / 9;
    let mut ks = Keys::new();
    let mut tt: Vec<[usize; 3]> = Vec::with_capacity(n_t);
    for t in 0..n_t {
        tt.push([ks.of(pos, t * 9), ks.of(pos, t * 9 + 3), ks.of(pos, t * 9 + 6)]);
    }
    let mut nn: Vec<Option<V3>> = Vec::with_capacity(n_t);
    let mut ar: Vec<f64> = Vec::with_capacity(n_t);
    for t in 0..n_t {
        let o = t * 9;
        let f = |i: usize| pos[o + i] as f64;
        let u = [f(3) - f(0), f(4) - f(1), f(5) - f(2)];
        let v = [f(6) - f(0), f(7) - f(1), f(8) - f(2)];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l2 = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
        let l = l2.sqrt();
        ar.push(l);
        nn.push(if l2 > 1e-18 {
            let s = 1.0 / l;
            Some([n[0] * s, n[1] * s, n[2] * s])
        } else {
            None
        });
    }
    let mut edges: FxMap<(usize, usize), Vec<usize>> = FxMap::default();
    for t in 0..n_t {
        for e in 0..3 {
            let (a, b) = (tt[t][e], tt[t][(e + 1) % 3]);
            if a != b {
                edges.entry(if a < b { (a, b) } else { (b, a) }).or_default().push(t);
            }
        }
    }
    // расстояния вершин t до плоскости треугольника s со знаком; ответ —
    // наибольшее по модулю (первое при равенстве)
    let far = |t: usize, s: usize, ns: V3| -> f64 {
        let (a, b) = (t * 9, s * 9);
        let mut m = 0.0f64;
        for j in 0..3 {
            let d = (pos[a + j * 3] as f64 - pos[b] as f64) * ns[0]
                + (pos[a + j * 3 + 1] as f64 - pos[b + 1] as f64) * ns[1]
                + (pos[a + j * 3 + 2] as f64 - pos[b + 2] as f64) * ns[2];
            if d.abs() > m.abs() {
                m = d;
            }
        }
        m
    };
    for t in 0..n_t {
        for e in 0..3 {
            let (a, b) = (tt[t][e], tt[t][(e + 1) % 3]);
            if a == b {
                continue;
            }
            let l = &edges[&if a < b { (a, b) } else { (b, a) }];
            if l.len() != 2 || l[0] != t {
                continue;
            }
            let u = l[1];
            let (Some(na), Some(nb)) = (nn[t], nn[u]) else { continue };
            if na[0] * nb[0] + na[1] * nb[1] + na[2] * nb[2] >= -0.98 {
                continue;
            }
            let (dt, du) = (far(t, u, nb), far(u, t, na));
            if dt.abs() >= 0.01 || du.abs() >= 0.01 {
                continue;
            }
            return Some(if ar[t] >= ar[u] { [na[0] * du, na[1] * du, na[2] * du] } else { [nb[0] * dt, nb[1] * dt, nb[2] * dt] });
        }
    }
    None
}

/// `foldKinds(pos)`: рёбра с треугольниками навстречу (как
/// `foldedEdgeCount`) — на два вида. Загиб: треугольники лежат друг на
/// друге (каждая вершина одного — ближе 0.01 мм к плоскости другого):
/// плёнка нулевой толщины или вывернутый треугольник — изъян сетки.
/// Клин: расходятся заметнее — честное тонкое лезвие материала (буква за
/// краем цилиндра под 11°, вырез вдоль стенки с наклоном 0.03 мм).
/// cos 3°: раствор пары меньше — загиб, больше — клин (`fold_kinds`)
pub const FOLD_COS: f64 = 0.9986295347545738;

/// Ворота по углу (заход 70): загиб — только если раствор пары меньше 3°
/// (нормали навстречу точнее, чем cos 3°). Порог 0.01 мм абсолютный, и
/// булева, нарезав честное лезвие на куски по 0.07 мм, делала из клина
/// «загиб»: у FINAL лезвие высотой 33 мкм с раствором 6.6…7.7° на конце
/// ребра, после зеркала — 4 загиба (final --seed 20 --first 8). Плёнка —
/// грани в одной плоскости навстречу — даёт 0…2.3°.
/// (загибы, клинья)
pub fn fold_kinds(pos: &[f32]) -> (usize, usize) {
    let f = facts(pos);
    (f.folds, f.folded - f.folds)
}

/// Счёт дефектов сетки
#[derive(Clone, Copy, Default)]
pub(crate) struct Facts {
    pub open: usize,
    pub over: usize,
    pub turned: usize,
    pub folds: usize,
    /// загибы вместе с клиньями — foldedEdgeCount
    pub folded: usize,
}

/// Все счётчики за один проход, с памятью на последние сетки: лестница
/// лечилок спрашивает у одной сетки открытые рёбра, немногообразные, загибы
/// и вывернутые по очереди, и каждый раз рёбра раскладывались заново — на
/// зеркале FINAL это была половина времени команды
pub(crate) fn facts(pos: &[f32]) -> Facts {
    const KEEP: usize = 4;
    thread_local! {
        static LAST: std::cell::RefCell<Vec<(Vec<f32>, Facts)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let count = || {
        let (cid, nv) = crate::cracks::corner_ids(pos);
        fold_scan(pos, &cid, nv, None)
    };
    // мелкие (окно загибов) дёшевы и вытесняли бы большие
    if pos.len() < 9000 {
        return count();
    }
    LAST.with(|l| {
        let mut l = l.borrow_mut();
        let same = |a: &[f32]| a.len() == pos.len() && a.iter().zip(pos).all(|(x, y)| x.to_bits() == y.to_bits());
        if let Some(i) = l.iter().position(|e| same(&e.0)) {
            l[..=i].rotate_right(1);
            return l[0].1;
        }
        let f = count();
        // место самой старой — под новую, без выделения памяти
        let mut e = if l.len() < KEEP { (Vec::new(), f) } else { l.pop().unwrap() };
        e.0.clear();
        e.0.extend_from_slice(pos);
        e.1 = f;
        l.insert(0, e);
        f
    })
}

/// `foldTris(pos)`: треугольники, входящие хоть в одну пару загиба (те же
/// правила, что у `fold_kinds`). Нужна свече `flip_fold_needles`
pub fn fold_tris(pos: &[f32]) -> Vec<bool> {
    let (cid, nv) = crate::cracks::corner_ids(pos);
    let mut m = vec![false; pos.len() / 9];
    fold_scan(pos, &cid, nv, Some(&mut m));
    m
}

/// `foldWindow(pos, rings)`: окно лестницы лечилок — треугольники загибов
/// и `rings` колец соседей по вершинам (вершины — по сетке 0.001 мм), и
/// остальное тело. Оба куска — в порядке треугольников. Лечилки обходят
/// всё тело на каждый запуск, и на копии копии FINAL (110 тысяч
/// треугольников, 33–48 запусков на лестницу) это 11–14 с из каждой
/// попытки (final --seed 35 --first 7). `None` — загибов нет.
/// Бит в бит с foldWindow (web/geom.js)
pub fn fold_window(pos: &[f32], rings: usize) -> Option<(Vec<f32>, Vec<f32>)> {
    let nt = pos.len() / 9;
    let (corner, nv) = crate::cracks::corner_ids(pos);
    let mut only = vec![false; nt];
    if fold_scan(pos, &corner, nv, Some(&mut only)).folds == 0 {
        return None;
    }
    // кольцо вершины; u32::MAX — вне окна
    let mut ring = vec![u32::MAX; nv];
    for t in 0..nt {
        if only[t] {
            for j in 0..3 {
                ring[corner[t * 3 + j] as usize] = 0;
            }
        }
    }
    for r in 0..rings as u32 {
        for c in corner.chunks_exact(3) {
            if c.iter().any(|&v| ring[v as usize] <= r) {
                for &v in c {
                    if ring[v as usize] == u32::MAX {
                        ring[v as usize] = r + 1;
                    }
                }
            }
        }
    }
    let (mut sub, mut rest) = (Vec::new(), Vec::new());
    for t in 0..nt {
        let w = (0..3).any(|j| ring[corner[t * 3 + j] as usize] != u32::MAX);
        (if w { &mut sub } else { &mut rest }).extend_from_slice(&pos[t * 9..t * 9 + 9]);
    }
    Some((sub, rest))
}

fn fold_scan(pos: &[f32], cid: &[u32], nv: usize, mut mark: Option<&mut Vec<bool>>) -> Facts {
    let nn = unit_normals(pos);
    let dg: Vec<bool> = (0..pos.len() / 9).map(|t| crate::cracks::degenerate(pos, t * 9)).collect();
    let up = |c: u32| {
        let c = c as usize;
        cid[c] < cid[if c % 3 == 2 { c - 2 } else { c + 1 }]
    };
    // наибольшее расстояние вершин треугольника t до плоскости треугольника s
    let off = |t: usize, s: usize, ns: V3| -> f64 {
        let (a, b) = (t * 9, s * 9);
        let mut m = 0.0f64;
        for j in 0..3 {
            let d = (pos[a + j * 3] as f64 - pos[b] as f64) * ns[0]
                + (pos[a + j * 3 + 1] as f64 - pos[b + 1] as f64) * ns[1]
                + (pos[a + j * 3 + 2] as f64 - pos[b + 2] as f64) * ns[2];
            let d = d.abs();
            if d > m {
                m = d;
            }
        }
        m
    };
    let mut r = Facts::default();
    crate::cracks::each_edge(cid, nv, |e| {
        r.open += (e.iter().filter(|x| !dg[x.1 as usize / 3]).count() == 1) as usize;
        r.over += (e.len() > 2) as usize;
        if e.len() == 2 {
            r.turned += (up(e[0].1) == up(e[1].1)) as usize;
            let l = [e[0].1 as usize / 3, e[1].1 as usize / 3];
            if let (Some(a), Some(b)) = (nn[l[0]], nn[l[1]]) {
                let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                if d < -0.98 {
                    r.folded += 1;
                    if d < -FOLD_COS && off(l[0], l[1], b) < 0.01 && off(l[1], l[0], a) < 0.01 {
                        r.folds += 1;
                        if let Some(m) = mark.as_deref_mut() {
                            m[l[0]] = true;
                            m[l[1]] = true;
                        }
                    }
                }
            }
        }
    });
    r
}

/// `dropNeedleFins(pos)`: «плавник» — две иглы (высота над длинной стороной
/// меньше 0.001 мм) на общем ребре, сложенные друг на друга (нормали
/// навстречу, как в `foldedEdgeCount`). Обе выбрасываются; Т-стыки вдоль их
/// линии зашивает вызывающий. Фаска 1 мм на ребре 222 мм полки: такой
/// плавник длиной 8 мм у нижней кромки фаски. `None` — плавников нет.
pub fn drop_needle_fins(pos: &[f32]) -> Option<Vec<f32>> {
    let n_t = pos.len() / 9;
    let mut edges: FxMap<(K, K), Vec<usize>> = FxMap::default();
    let mut nn: Vec<Option<V3>> = Vec::with_capacity(n_t);
    let mut thin: Vec<bool> = Vec::with_capacity(n_t);
    for t in 0..n_t {
        let o = t * 9;
        let f = |i: usize| pos[o + i] as f64;
        let u = [f(3) - f(0), f(4) - f(1), f(5) - f(2)];
        let v = [f(6) - f(0), f(7) - f(1), f(8) - f(2)];
        let w = [f(6) - f(3), f(7) - f(4), f(8) - f(5)];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l2 = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
        let l = l2.sqrt();
        nn.push(if l2 > 1e-18 {
            let s = 1.0 / if l == 0.0 { 1.0 } else { l };
            Some([n[0] * s, n[1] * s, n[2] * s])
        } else {
            None
        });
        let len = |a: V3| (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        let m = len(u).max(len(v)).max(len(w));
        thin.push(m > 0.0 && l / m < 1e-3);
        for e in 0..3 {
            let (o1, o2) = (o + e * 3, o + ((e + 1) % 3) * 3);
            let k1 = key_of(pos[o1] as f64, pos[o1 + 1] as f64, pos[o1 + 2] as f64);
            let k2 = key_of(pos[o2] as f64, pos[o2 + 1] as f64, pos[o2 + 2] as f64);
            if k1 == k2 {
                continue;
            }
            edges.entry(if k1 < k2 { (k1, k2) } else { (k2, k1) }).or_default().push(t);
        }
    }
    let mut drop = vec![false; n_t];
    let mut any = false;
    for l in edges.values() {
        if l.len() == 2 && thin[l[0]] && thin[l[1]] {
            if let (Some(a), Some(b)) = (nn[l[0]], nn[l[1]]) {
                if a[0] * b[0] + a[1] * b[1] + a[2] * b[2] < -0.98 {
                    drop[l[0]] = true;
                    drop[l[1]] = true;
                    any = true;
                }
            }
        }
    }
    if !any {
        return None;
    }
    let mut out = Vec::with_capacity(pos.len());
    for t in 0..n_t {
        if !drop[t] {
            out.extend_from_slice(&pos[t * 9..t * 9 + 9]);
        }
    }
    Some(out)
}

/// `repairFoldPairs(pos)`: щепка u, сложенная на треугольник t, — t режется
/// в вершине r щепки, u выпадает, сосед w через ребро x–y режется там же.
/// `Err` — там, где JS упал бы (у вырожденного треугольника нет третьей
/// вершины: `P.get(undefined)`).
pub fn repair_fold_pairs(pos: &[f32], max_passes: usize) -> Result<Vec<f32>, NeedJs> {
    let mut cur = pos.to_vec();
    for _ in 0..max_passes {
        let n_t = cur.len() / 9;
        // номера вершин и полурёбра — числа (на зеркале FINAL вдвое быстрее)
        let (tt, pv) = vert_ids(&cur);
        let p = &pv;
        let half = crate::cracks::Half::new(n_t * 3, p.len(), |c| tt[c / 3][c % 3]);
        let nrm = |t: usize| -> V3 {
            let (a, b, c) = (p[tt[t][0]], p[tt[t][1]], p[tt[t][2]]);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
        };
        let on_seg = |r: V3, x: V3, y: V3| -> bool {
            let d = [y[0] - x[0], y[1] - x[1], y[2] - x[2]];
            let l2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if !(l2 > 0.0) {
                return false;
            }
            let s = ((r[0] - x[0]) * d[0] + (r[1] - x[1]) * d[1] + (r[2] - x[2]) * d[2]) / l2;
            if s <= 1e-6 || s >= 1.0 - 1e-6 {
                return false;
            }
            js_hypot3(x[0] + s * d[0] - r[0], x[1] + s * d[1] - r[1], x[2] + s * d[2] - r[2]) < 0.002
        };
        let mut drop = vec![false; n_t];
        let mut any_drop = false;
        let mut add: Vec<[usize; 3]> = Vec::new();
        let mut used = vec![false; n_t];
        for t in 0..n_t {
            if used[t] {
                continue;
            }
            let nt = nrm(t);
            // длина нормали — лениво: она нужна только соседу навстречу
            // (скалярное произведение < 0; при ≥ 0 отношение ниже и так
            // ≥ 0 > −0.98). Вырожденный t (длина < 1e-12) по-прежнему
            // пропускается целиком — до этой точки он ничего не менял
            let mut lt = -1.0f64;
            let mut e = 0;
            while e < 3 && !used[t] {
                let (a, b) = (tt[t][e], tt[t][(e + 1) % 3]);
                let Some(u) = half.get(b, a) else {
                    e += 1;
                    continue;
                };
                if used[u] {
                    e += 1;
                    continue;
                }
                let nu = nrm(u);
                if nt[0] * nu[0] + nt[1] * nu[1] + nt[2] * nu[2] >= 0.0 {
                    e += 1;
                    continue;
                }
                if lt < 0.0 {
                    lt = js_hypot3(nt[0], nt[1], nt[2]);
                }
                if lt < 1e-12 {
                    break;
                }
                let lu = js_hypot3(nu[0], nu[1], nu[2]);
                // Площадь напарника. Было 0.05 мм²: чинились только мелкие
                // щепки, а булева зеркала отдавала сложенный лоскут 0.285 мм²
                // (полка shelf_crookstown_FINAL, 2 загиба из 33). Вершина
                // лоскута и так обязана лежать НА ребре соседа (on_seg ниже),
                // то есть он прижат к нему, а не торчит — для такого 0.5 мм²
                // безопасно
                if lu < 1e-12 || lu / 2.0 > 0.5 {
                    e += 1;
                    continue;
                }
                if (nt[0] * nu[0] + nt[1] * nu[1] + nt[2] * nu[2]) / (lt * lu) > -0.98 {
                    e += 1;
                    continue;
                }
                let r = tt[u].iter().copied().find(|&k| k != a && k != b);
                for f in 0..3 {
                    if f == e {
                        continue;
                    }
                    let (x, y, o) = (tt[t][f], tt[t][(f + 1) % 3], tt[t][(f + 2) % 3]);
                    let Some(r) = r else { return Err(NeedJs) };
                    if !on_seg(p[r], p[x], p[y]) {
                        continue;
                    }
                    let Some(w) = half.get(y, x) else { break };
                    if w == u || used[w] {
                        break;
                    }
                    let z = tt[w].iter().copied().find(|&k| k != x && k != y);
                    let parts = [[x, r, o], [r, y, o]];
                    let keep: Vec<[usize; 3]> = parts.iter().copied().filter(|pp| !pp.iter().all(|k| tt[u].contains(k))).collect();
                    if keep.len() != 1 {
                        break;
                    }
                    let Some(z) = z else { return Err(NeedJs) };
                    drop[t] = true;
                    drop[u] = true;
                    drop[w] = true;
                    any_drop = true;
                    add.push(keep[0]);
                    add.push([y, r, z]);
                    add.push([r, x, z]);
                    used[t] = true;
                    used[u] = true;
                    used[w] = true;
                    break;
                }
                e += 1;
            }
        }
        if !any_drop {
            break;
        }
        let mut out = Vec::new();
        for t in 0..n_t {
            if !drop[t] {
                for &k in &tt[t] {
                    emit(&mut out, p[k]);
                }
            }
        }
        for tri in &add {
            for &k in tri {
                emit(&mut out, p[k]);
            }
        }
        cur = out;
    }
    Ok(cur)
}

#[inline]
fn step(cur: &mut Vec<f32>, f: impl FnOnce(&[f32]) -> Option<Vec<f32>>) -> bool {
    match f(cur) {
        Some(v) => {
            *cur = v;
            true
        }
        None => false,
    }
}

// finish из solidBoolMesh: (сетка, «плохость»)
fn finish(arr: &[f32], lock: &Lock) -> Result<(Vec<f32>, usize), NeedJs> {
    let mut cur = arr.to_vec();
    step(&mut cur, cleanup_mesh);
    if open_edge_count(&cur) > 0 {
        step(&mut cur, heal_all);
    }
    for _ in 0..4 {
        let n0 = cur.len();
        step(&mut cur, |p| tidy_slivers(p, 0.05, lock));
        if cur.len() == n0 {
            break; // tidySlivers() > 0 — только если длина изменилась
        }
    }
    let f0 = folded_edge_count(&cur);
    if f0 > 0 {
        let keep_a = cur.clone();
        cur = repair_fold_pairs(&keep_a, 4)?;
        step(&mut cur, cleanup_mesh);
        if open_edge_count(&cur) > 0 || non_manifold_edge_count(&cur) > 0 || folded_edge_count(&cur) >= f0 {
            cur = keep_a;
        }
    }
    let bad = (open_edge_count(&cur) + non_manifold_edge_count(&cur)) * 1000 + folded_edge_count(&cur);
    Ok((cur, bad))
}

/// Хвост `solidBoolMesh`: `out` — результат булевой (непустой).
pub fn solid_bool_finish(out: &[f32], lock: &Lock) -> Result<Vec<f32>, NeedJs> {
    let welded = weld_tiny_edges(out, 0.01);
    let base: &[f32] = welded.as_deref().unwrap_or(out);
    let resolved = resolve_degenerate(base);
    let changed = welded.is_some() || resolved.is_some();
    let fixed_out: Vec<f32> = match resolved {
        Some(v) => v,
        None => base.to_vec(),
    };
    let mut best = finish(&fixed_out, lock)?;
    let open_bad = best.1 >= 1000;
    let small = out.len() / 9 < 40000;
    if best.1 > 0 && changed && (open_bad || small) {
        let alt = finish(out, lock)?;
        if alt.1 < best.1 {
            best = alt;
        }
    }
    Ok(best.0)
}

/// Отступ от рамки инструмента, за которым булева тела не касается
pub const LOCAL_MARGIN: f64 = 1.0;

/// Хвост булевой, который не трогает тело вдали от инструмента.
///
/// Сначала обычный хвост (`solid_bool_finish`). Если загибов (не клиньев) в
/// нём не больше, чем было в теле, — он и ответ. Иначе: треугольники тела, рамка которых не
/// заходит в рамку инструмента с отступом `LOCAL_MARGIN`, булева не меняла —
/// берём их из тела как были, а остальное — из обычного хвоста. Сварка
/// микрорёбер и уборка щепок идут по всей сетке и сплющивали в плёнку
/// микронные щепки вдали от места операции: зеркало FINAL по наклонной
/// плоскости, затем отверстие на другом конце модели — 20 загибов на сотах
/// дна. Сшитое берём, только если оно замкнуто, без рёбер на три грани,
/// загибов в нём меньше и объём тот же, что у самой булевой.
pub fn solid_bool_finish_local(out: &[f32], body: &[f32], lo: V3, hi: V3, lock: &Lock) -> Result<Vec<f32>, NeedJs> {
    let full = solid_bool_finish(out, lock)?;
    let ff = fold_kinds(&full).0;
    if ff == 0 || ff <= fold_kinds(body).0 {
        return Ok(full);
    }
    // Хвост дал загибы, а сама булева безупречна (без загибов и дыр) — она
    // и есть ответ, раньше вклейки и отката кусков: заметание после двух
    // копий FINAL (final --seed 35 --first 7, тело после правки переноса
    // 21.12.2026): у булевой 0, у хвоста 23, откат кусков давал 6 и
    // выигрывал как «меньше 23» — заметание откатывалось с отказом
    if fold_kinds(out).0 == 0 && open_edge_count(out) == 0 && non_manifold_edge_count(out) == 0 {
        return Ok(out.to_vec());
    }
    let m = LOCAL_MARGIN;
    let (blo, bhi) = ([lo[0] - m, lo[1] - m, lo[2] - m], [hi[0] + m, hi[1] + m, hi[2] + m]);
    let near = |t: &[f32]| -> bool {
        (0..3).all(|i| {
            let (a, b, c) = (t[i] as f64, t[3 + i] as f64, t[6 + i] as f64);
            a.max(b).max(c) >= blo[i] && a.min(b).min(c) <= bhi[i]
        })
    };
    let mut spliced: Vec<f32> = Vec::with_capacity(full.len());
    let mut far = 0usize;
    for t in body.chunks_exact(9) {
        if !near(t) {
            spliced.extend_from_slice(t);
            far += 1;
        }
    }
    if far == 0 {
        return Ok(full);
    }
    for t in full.chunks_exact(9) {
        if near(t) {
            spliced.extend_from_slice(t);
        }
    }
    let fs = fold_kinds(&spliced).0;
    let vo = volume(out);
    // объём сверяем с самой булевой, а не с хвостом: хвост по всей сетке и
    // объём вдали менял
    let tol = 0.05f64.max(vo.abs() * 1e-5);
    if fs < ff && open_edge_count(&spliced) == 0 && non_manifold_edge_count(&spliced) == 0 && (volume(&spliced) - vo).abs() <= tol {
        return Ok(spliced);
    }
    // Вклейка по рамке не сошлась: хвост сдвинул вершины треугольников,
    // которые рамку пересекают, и на границе остаются щели. Тогда откатываем
    // не по рамке, а по кускам самого хвоста: треугольники, которые он убрал
    // из булевой и которые добавил, связываются через общие вершины в куски;
    // кусок, целиком лежащий вдали от инструмента, возвращается каким был в
    // булевой. Граница куска — нетронутые треугольники, шва нет. Заметание
    // после двух копий FINAL (final --seed 35 --first 7, шаг 2): хвост убирал
    // 27 тысяч треугольников по всему телу и сплющивал щепки на стыках копий
    // в 8 загибов, вклейка по рамке давала 26 открытых рёбер
    if let Some(r) = revert_far_patches(out, &full, &near) {
        // объём: откат возвращает куски булевой, так что уводить его от
        // булевой дальше, чем весь хвост, он не должен (на 35/07 хвост ушёл
        // на 11.3 мм³, откат — на 3.3 при допуске вклейки 3.06)
        let tol_r = tol.max((volume(&full) - vo).abs());
        if fold_kinds(&r).0 < ff && open_edge_count(&r) == 0 && non_manifold_edge_count(&r) == 0 && (volume(&r) - vo).abs() <= tol_r {
            return Ok(r);
        }
    }
    // Ни вклейка, ни откат кусков не помогли, а загиб у самого инструмента:
    // хвост бывает хуже самой булевой. Заметание на plate (plate --seed 96
    // --first 15): булева без загибов, после хвоста — 1; конус вырезом у
    // фаски FINAL (final --seed 98 --first 9): у булевой 6, у хвоста 20.
    // Тогда — сама булева, если в ней загибов меньше, а дыр не больше
    if fold_kinds(out).0 < ff
        && open_edge_count(out) <= open_edge_count(&full)
        && non_manifold_edge_count(out) <= non_manifold_edge_count(&full)
    {
        return Ok(out.to_vec());
    }
    Ok(full)
}

/// Куски хвоста булевой вдали от инструмента — обратно как в булевой
/// (`solid_bool_finish_local`). None — откатывать нечего
fn revert_far_patches(out: &[f32], full: &[f32], near: &dyn Fn(&[f32]) -> bool) -> Option<Vec<f32>> {
    // треугольник — девять битовых слов, повёрнутый так, чтобы первой шла
    // наименьшая вершина (обход сохраняется)
    let tkey = |t: &[f32]| -> [u32; 9] {
        let v: [[u32; 3]; 3] = std::array::from_fn(|k| std::array::from_fn(|i| t[k * 3 + i].to_bits()));
        let s = (0..3).min_by_key(|&k| v[k]).unwrap();
        std::array::from_fn(|j| v[(s + j / 3) % 3][j % 3])
    };
    let mut cnt: FxMap<[u32; 9], i64> = FxMap::default();
    for t in full.chunks_exact(9) {
        *cnt.entry(tkey(t)).or_default() += 1;
    }
    // убранные хвостом — из out, которых нет в full (с кратностью)
    let mut removed: Vec<usize> = Vec::new();
    for (i, t) in out.chunks_exact(9).enumerate() {
        let c = cnt.entry(tkey(t)).or_default();
        if *c > 0 {
            *c -= 1;
        } else {
            removed.push(i);
        }
    }
    // добавленные — из full, которых не осталось после вычета out
    let mut added: Vec<usize> = Vec::new();
    for (i, t) in full.chunks_exact(9).enumerate() {
        let c = cnt.entry(tkey(t)).or_default();
        if *c > 0 {
            *c -= 1;
            added.push(i);
        }
    }
    if removed.is_empty() && added.is_empty() {
        return None;
    }
    // куски: связность через общие вершины (по битам)
    let n = removed.len() + added.len();
    let tri = |j: usize| -> &[f32] {
        if j < removed.len() {
            let i = removed[j];
            &out[i * 9..i * 9 + 9]
        } else {
            let i = added[j - removed.len()];
            &full[i * 9..i * 9 + 9]
        }
    };
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    let mut first: FxMap<[u32; 3], usize> = FxMap::default();
    for j in 0..n {
        let t = tri(j);
        for k in 0..3 {
            let vk: [u32; 3] = std::array::from_fn(|i| t[k * 3 + i].to_bits());
            match first.get(&vk) {
                Some(&o) => {
                    let (a, b) = (find(&mut parent, j), find(&mut parent, o));
                    if a != b {
                        parent[a] = b;
                    }
                }
                None => {
                    first.insert(vk, j);
                }
            }
        }
    }
    let mut is_near = vec![false; n];
    for j in 0..n {
        if near(tri(j)) {
            let r = find(&mut parent, j);
            is_near[r] = true;
        }
    }
    let far = |p: &mut [usize], j: usize| !is_near[find(p, j)];
    let mut drop = vec![false; full.len() / 9];
    let mut back: Vec<usize> = Vec::new();
    let mut any = false;
    for j in 0..n {
        if far(&mut parent, j) {
            any = true;
            if j < removed.len() {
                back.push(removed[j]);
            } else {
                drop[added[j - removed.len()]] = true;
            }
        }
    }
    if !any {
        return None;
    }
    let mut r: Vec<f32> = Vec::with_capacity(full.len() + back.len() * 9);
    for (i, t) in full.chunks_exact(9).enumerate() {
        if !drop[i] {
            r.extend_from_slice(t);
        }
    }
    for i in back {
        r.extend_from_slice(&out[i * 9..i * 9 + 9]);
    }
    Some(r)
}

/// Хвост `bevelRoundCore` для одного порядка: `arr` — тело после булевых,
/// округлённое до 0.001 мм. `healAfterBool`, затем уборка вершин на прямых —
/// откат, если она открыла рёбра, дала рёбра на три грани или сдвинула объём.
pub fn bevel_finish(arr: &[f32], prot: &Protect, lock: &Lock) -> Vec<f32> {
    let mut cur = arr.to_vec();
    // healAfterBool
    step(&mut cur, cleanup_mesh);
    if !(open_edge_count(&cur) == 0 && non_manifold_edge_count(&cur) == 0) {
        step(&mut cur, heal_all);
    }
    let pre = cur.clone();
    let (b0o, b0n, b0v) = (open_edge_count(&pre), non_manifold_edge_count(&pre), volume(&pre));
    let (col, n) = collapse_collinear_vertices(&cur, prot);
    if n > 0 {
        if let Some(c) = col {
            cur = c;
        }
        step(&mut cur, |p| heal_tj_loop(p, 40));
        step(&mut cur, remove_inverted_shells);
        let (b1o, b1n, b1v) = (open_edge_count(&cur), non_manifold_edge_count(&cur), volume(&cur));
        let tol = if 0.05 > (b0v.abs() * 1e-5) { 0.05 } else { b0v.abs() * 1e-5 };
        if b1o > b0o || b1n > b0n || (b1v - b0v).abs() > tol {
            cur = pre;
        }
    }
    // загибы (две иглы друг на друге у торца фаски — косое ребро крыши
    // полки, 1 мм) — тот же ремонт, что у solidBoolMesh; берём, только если
    // сетка осталась замкнутой, загибов меньше и объём тот же
    let f0 = folded_edge_count(&cur);
    if f0 > 0 {
        if let Ok(mut r) = repair_fold_pairs(&cur, 4) {
            step(&mut r, cleanup_mesh);
            let (o0, n0, v0) = (open_edge_count(&cur), non_manifold_edge_count(&cur), volume(&cur));
            let tol = if 0.05 > (v0.abs() * 1e-5) { 0.05 } else { v0.abs() * 1e-5 };
            if open_edge_count(&r) <= o0 && non_manifold_edge_count(&r) <= n0 && folded_edge_count(&r) < f0 && (volume(&r) - v0).abs() <= tol {
                cur = r;
            }
        }
    }
    // остались загибы — плавник из двух игл: выбросить и зашить Т-стыки,
    // с теми же условиями
    let f1 = folded_edge_count(&cur);
    if f1 > 0 {
        if let Some(mut r) = drop_needle_fins(&cur) {
            step(&mut r, |p| heal_tj_loop(p, 60));
            step(&mut r, cleanup_mesh);
            let (o0, n0, v0) = (open_edge_count(&cur), non_manifold_edge_count(&cur), volume(&cur));
            let tol = if 0.05 > (v0.abs() * 1e-5) { 0.05 } else { v0.abs() * 1e-5 };
            if open_edge_count(&r) <= o0 && non_manifold_edge_count(&r) <= n0 && folded_edge_count(&r) < f1 && (volume(&r) - v0).abs() <= tol {
                cur = r;
            }
        }
    }
    tidy_after_bool(&cur, lock).unwrap_or(cur)
}

/// Чистка щепок после булевой (`tidyAfterBool`): до четырёх проходов
/// `tidySlivers`, пока число треугольников меняется. Откат, если стало
/// больше открытых или немногообразных рёбер или загибов, либо объём ушёл
/// дальше max(0.05, |V|·1e-6) мм³ (дугу скругления двигать нельзя). None —
/// сетка та же.
///
/// Объём ушёл за допуск уже после прохода — отказ сразу, без оставшихся
/// проходов: tidy_slivers держит объём в 5e-4·|V| (на FINAL ~150 мм³), а
/// здесь допуск 1e-6·|V| (~0.3 мм³), и на переносе копией FINAL первый
/// проход сдвигал объём на 2–26 мм³, следующие — только дальше; три прохода
/// из четырёх шли в откат впустую (4–6 с на сервере, 8–10 с во вкладке)
pub fn tidy_after_bool(pos: &[f32], lock: &Lock) -> Option<Vec<f32>> {
    tidy_after(pos, 0.01, lock)
}

/// То же с мелкой сваркой, 0.003 мм: обычная закрывала настоящую щель 9 мкм —
/// её торцевая стенка схлопывалась, и пол с потолком сходились клином
/// (копия final --wide 8090000000002, загиб, которого не брала лестница)
pub fn tidy_after_bool_fine(pos: &[f32], lock: &Lock) -> Option<Vec<f32>> {
    tidy_after(pos, 0.003, lock)
}

fn tidy_after(pos: &[f32], weld: f64, lock: &Lock) -> Option<Vec<f32>> {
    let (o0, n0, f0, v0) = (open_edge_count(pos), non_manifold_edge_count(pos), folded_edge_count(pos), volume(pos));
    let tol = if 0.05 > v0.abs() * 1e-6 { 0.05 } else { v0.abs() * 1e-6 };
    let mut cur = pos.to_vec();
    for _ in 0..4 {
        let n = cur.len();
        if let Some(t) = crate::slivers::tidy_slivers_by(&cur, 0.05, weld, lock) {
            cur = t;
        }
        if cur.len() == n {
            break;
        }
        if (volume(&cur) - v0).abs() > tol {
            return None;
        }
    }
    if open_edge_count(&cur) > o0 || non_manifold_edge_count(&cur) > n0 || folded_edge_count(&cur) > f0 || (volume(&cur) - v0).abs() > tol {
        return None;
    }
    if cur.as_slice() == pos { None } else { Some(cur) }
}

/// Сколько материала вправе снять или добавить один шаг подрезки, мм³
const TIP_VOL: f64 = 0.003;

/// Кончик честного лезвия тоньше 0.01 мм с раствором меньше 3°: тело срезало
/// лезвие копии, и из-под него торчит полоска в несколько микрон толщиной
/// (копия final --wide 8970000000008, копия gear 8950000000019). Сдвиг копии
/// тут не поможет — лезвие такое у самой детали. Вершина кромки уходит
/// в соседнюю; выбирается шаг, после которого загибов меньше всего, а при
/// равных меньше их площадь. Снятый объём (тетраэдры между старым и новым
/// местом граней) — не больше TIP_VOL на шаг. `None` — нечего
pub fn trim_fold_tips(pos: &[f32]) -> Option<Vec<f32>> {
    let mut cur = pos.to_vec();
    let mut any = false;
    for _ in 0..24 {
        let mark = fold_tris(&cur);
        let bad: Vec<usize> = (0..mark.len()).filter(|&t| mark[t]).collect();
        if bad.is_empty() || bad.len() > 64 {
            break;
        }
        let (cid, nv) = crate::cracks::corner_ids(&cur);
        let mut on: Vec<Vec<usize>> = vec![Vec::new(); nv];
        for (c, &v) in cid.iter().enumerate() {
            if on[v as usize].last() != Some(&(c / 3)) {
                on[v as usize].push(c / 3);
            }
        }
        let at = |v: usize| {
            let t = on[v][0];
            let c = (0..3).map(|j| t * 3 + j).find(|&c| cid[c] as usize == v).unwrap();
            [cur[c * 3], cur[c * 3 + 1], cur[c * 3 + 2]]
        };
        let ids = |ts: &[usize]| {
            let mut out: Vec<usize> = Vec::new();
            for &t in ts {
                for j in 0..3 {
                    let v = cid[t * 3 + j] as usize;
                    if !out.contains(&v) {
                        out.push(v);
                    }
                }
            }
            out
        };
        let mut best: Option<(i64, f64, usize, Vec<f32>, Vec<usize>)> = None;
        // кромка: общее ребро двух помеченных, что смотрят навстречу. Корень
        // лезвия не трогаем — его сдвиг кривил бы стенку рядом
        let mut ridge: Vec<usize> = Vec::new();
        for (i, &t) in bad.iter().enumerate() {
            for &u in &bad[i + 1..] {
                let (a, b) = (ids(&[t]), ids(&[u]));
                let common: Vec<usize> = a.into_iter().filter(|v| b.contains(v)).collect();
                let (n, k) = (tri_cross(&cur, t), tri_cross(&cur, u));
                if common.len() == 2 && n[0] * k[0] + n[1] * k[1] + n[2] * k[2] < 0.0 {
                    for v in common {
                        if !ridge.contains(&v) {
                            ridge.push(v);
                        }
                    }
                }
            }
        }
        for v in ridge {
            let near = ids(&on[v]);
            let mut zone: Vec<usize> = near.iter().flat_map(|&w| on[w].iter().copied()).collect();
            zone.sort_unstable();
            zone.dedup();
            let take = |f: &dyn Fn(usize) -> Option<[[f32; 3]; 3]>| zone.iter().filter_map(|&t| f(t)).flatten().flatten().collect::<Vec<f32>>();
            let tri = |t: usize| [0, 1, 2].map(|j| at(cid[t * 3 + j] as usize));
            let was = take(&|t| Some(tri(t)));
            let score = |m: &[f32]| {
                let k = fold_tris(m);
                let a: f64 = (0..k.len()).filter(|&t| k[t]).map(|t| tri_area(m, t)).sum();
                (fold_kinds(m).0 as i64, a)
            };
            let (f0, a0) = score(&was);
            let (o0, n0, t0) = (open_edge_count(&was), non_manifold_edge_count(&was), crate::turned_edge_count(&was));
            for &w in near.iter().filter(|&&w| w != v) {
                let (pv, pw) = (at(v).map(|x| x as f64), at(w).map(|x| x as f64));
                let swept: f64 = on[v].iter().map(|&t| {
                    let q = tri(t).map(|p| p.map(|x| x as f64));
                    let [a, b, c] = q.map(|p| [p[0] - pw[0], p[1] - pw[1], p[2] - pw[2]]);
                    ((a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0).abs()
                }).sum();
                if swept > TIP_VOL || pv == pw {
                    continue;
                }
                // новые номера вершин; сложившиеся треугольники и встречные пары долой
                let to = |t: usize| [0, 1, 2].map(|j| { let u = cid[t * 3 + j] as usize; if u == v { w } else { u } });
                let mut gone: Vec<usize> = on[v].iter().copied().filter(|&t| { let q = to(t); q[0] == q[1] || q[1] == q[2] || q[2] == q[0] }).collect();
                for &t in &on[v] {
                    if gone.contains(&t) {
                        continue;
                    }
                    let q = to(t);
                    let twin = on[w].iter().chain(on[v].iter()).copied().find(|&u| {
                        let r = to(u);
                        u != t && !gone.contains(&u) && (0..3).any(|k| r[k] == q[0] && r[(k + 1) % 3] == q[2] && r[(k + 2) % 3] == q[1])
                    });
                    if let Some(u) = twin {
                        gone.extend([t, u]);
                    }
                }
                let now = take(&|t| if gone.contains(&t) { None } else { Some(to(t).map(&at)) });
                let (f, a) = score(&now);
                let (df, da) = (f - f0, a - a0);
                if df > 0 || (df == 0 && da > -1e-9) {
                    continue;
                }
                if best.as_ref().is_some_and(|b| (b.0, b.1) <= (df, da)) {
                    continue;
                }
                if open_edge_count(&now) > o0 || non_manifold_edge_count(&now) > n0 || crate::turned_edge_count(&now) > t0 {
                    continue;
                }
                best = Some((df, da, zone[0], now, zone.clone()));
            }
        }
        let Some((_, _, _, now, zone)) = best else { break };
        let mut out = Vec::with_capacity(cur.len());
        let mut z = zone.iter().peekable();
        for t in 0..cur.len() / 9 {
            if z.peek() == Some(&&t) {
                z.next();
            } else {
                out.extend_from_slice(&cur[t * 9..t * 9 + 9]);
            }
        }
        out.extend_from_slice(&now);
        cur = out;
        any = true;
    }
    if any && fold_kinds(&cur).0 < fold_kinds(pos).0 { Some(cur) } else { None }
}
fn tri_area(m: &[f32], t: usize) -> f64 {
    let n = tri_cross(m, t);
    (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() * 0.5
}
fn tri_cross(m: &[f32], t: usize) -> V3 {
    let p = |k: usize| [m[t * 9 + k] as f64, m[t * 9 + k + 1] as f64, m[t * 9 + k + 2] as f64];
    let (a, b, c) = (p(0), p(3), p(6));
    let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blade_tip_thinner_than_ten_microns_is_trimmed() {
        // брусок 2 × 1 × 1, снизу у края — лезвие высотой 0.13 и толщиной
        // 0.006 мм у корня
        let q = [[0f32, 0.], [0.003, -0.13], [0.006, 0.], [1., 0.], [1., 1.], [0., 1.]];
        let mut pos: Vec<f32> = Vec::new();
        let mut tri = |t: [[f32; 3]; 3]| pos.extend(t.iter().flatten());
        let p = |x: f32, i: usize| [x, q[i][0], q[i][1]];
        for i in 0..6 {
            let j = (i + 1) % 6;
            tri([p(0., i), p(0., j), p(2., j)]);
            tri([p(0., i), p(2., j), p(2., i)]);
        }
        for [a, b, c] in [[0, 1, 2], [5, 0, 2], [5, 2, 3], [5, 3, 4]] {
            tri([p(2., a), p(2., b), p(2., c)]);
            tri([p(0., a), p(0., c), p(0., b)]);
        }
        assert_eq!((open_edge_count(&pos), non_manifold_edge_count(&pos)), (0, 0));
        assert!(fold_kinds(&pos).0 > 0);
        let r = trim_fold_tips(&pos).expect("trimmed");
        assert_eq!((open_edge_count(&r), non_manifold_edge_count(&r), fold_kinds(&r).0), (0, 0, 0));
        assert!((volume(&r).abs() - 2.0).abs() < 1e-3, "{} -> {}", volume(&pos), volume(&r));
        // без лезвия снимать нечего
        assert!(trim_fold_tips(&r).is_none());
    }

    #[test]
    fn zero_height_tent_is_dissolved() {
        // вершина a = (0, 0, 0) с тремя треугольниками в плоскости z = 0,
        // два из них сложены друг на друга: a уходит, остаётся (r1 r2 b)
        let (a, b, r1, r2) = ([0f32, 0., 0.], [4f32, 10., 0.], [0.5f32, -1., 0.], [0.5f32, -3., 0.]);
        let mut pos: Vec<f32> = Vec::new();
        for tri in [[a, b, r1], [b, a, r2], [r2, a, r1]] {
            for v in tri {
                pos.extend_from_slice(&v);
            }
        }
        assert!(fold_kinds(&pos).0 > 0);
        let r = flip_folds(&pos).expect("dissolved");
        assert_eq!(r.len(), 9);
        assert_eq!(fold_kinds(&r).0, 0);
    }

    #[test]
    fn flat_fold_is_flipped_away() {
        // квадрат 10×10 в плоскости z = 0 и треугольник, сложенный на соседа:
        // переворот ребра убирает загиб, площадь та же
        let fold: Vec<f32> = vec![0., 0., 0., 10., 0., 0., 5., 5., 0., 10., 0., 0., 0., 0., 0., 5., 4., 0.];
        assert_eq!(fold_kinds(&fold).0, 1);
        let r = flip_folds(&fold).expect("flipped");
        assert_eq!(fold_kinds(&r), (0, 0));
        assert!(flip_folds(&r).is_none());
    }

    #[test]
    fn fold_and_wedge_are_told_apart() {
        // треугольник поверх соседа в той же плоскости — загиб;
        // те же нормали навстречу, но третья вершина на 0.5 мм выше — клин
        let fold: Vec<f32> = vec![0., 0., 0., 10., 0., 0., 5., 5., 0., 10., 0., 0., 0., 0., 0., 5., 4., 0.];
        assert_eq!(fold_kinds(&fold), (1, 0));
        let wedge: Vec<f32> = vec![0., 0., 0., 10., 0., 0., 5., 5., 0., 10., 0., 0., 0., 0., 0., 5., 4., 0.5];
        assert_eq!(fold_kinds(&wedge), (0, 1));
        assert_eq!(folded_edge_count(&wedge), 1);
        // мелкий кусок лезвия (заход 70): ребро 0.07 мм, третья вершина на
        // 5 мкм выше — по порогу 0.01 мм «загиб», но раствор 5.7° — клин;
        // плёнка того же размера (раствор 0°) — по-прежнему загиб
        let piece: Vec<f32> = vec![0., 0., 0., 0.07, 0., 0., 0.035, 0.05, 0., 0.07, 0., 0., 0., 0., 0., 0.035, 0.05, 0.005];
        assert_eq!(fold_kinds(&piece), (0, 1));
        let film: Vec<f32> = vec![0., 0., 0., 0.07, 0., 0., 0.035, 0.05, 0., 0.07, 0., 0., 0., 0., 0., 0.035, 0.04, 0.];
        assert_eq!(fold_kinds(&film), (1, 0));
    }

    #[test]
    fn needle_fin_is_dropped() {
        // две иглы на ребре A-B, сложенные друг на друга, и обычный треугольник
        let fin: Vec<f32> = vec![
            0.0, 0.0, 10.0, 8.0, 0.0, 10.0, 3.0, 0.0002, 10.0, // вверх
            8.0, 0.0, 10.0, 0.0, 0.0, 10.0, 5.0, 0.0001, 10.0, // вниз
            0.0, 0.0, 0.0, 8.0, 0.0, 0.0, 4.0, 5.0, 0.0,
        ];
        let out = drop_needle_fins(&fin).expect("fin found");
        assert_eq!(out, fin[18..].to_vec());
        assert!(drop_needle_fins(&out).is_none());
    }

    #[test]
    fn fold_count_on_flat_pair() {
        // два одинаковых треугольника навстречу
        let pos: Vec<f32> = vec![0., 0., 0., 1., 0., 0., 0., 1., 0., 1., 0., 0., 0., 0., 0., 0., 1., 0.];
        assert_eq!(folded_edge_count(&pos), 3); // общие все три ребра
    }

    #[test]
    fn degenerate_with_neighbour_is_split() {
        // вырожденный (0,0)-(2,0)-(1,0) и сосед (2,0)-(0,0)-(1,-1)
        let pos: Vec<f32> = vec![0., 0., 0., 2., 0., 0., 1., 0., 0., 2., 0., 0., 0., 0., 0., 1., -1., 0.];
        let out = resolve_degenerate(&pos).expect("режет");
        assert_eq!(out.len(), 18);
    }
}
