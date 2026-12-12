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
