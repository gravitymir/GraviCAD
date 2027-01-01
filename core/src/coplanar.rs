//! `healCoplanarOverlaps` из geom.js целиком: стенка кармана, легшая в
//! плоскость соседней грани, аннигилирует с её материалом.
//! Фаза 1 — в плоскостях, где есть обе ориентации, рёбра меньшей стороны
//! врезаются в сетку (`split_chords`); фаза 2 — треугольник, чей центроид
//! накрыт противоположным копланарным, удаляется (с обеих сторон пары).
//! Бит в бит с JS: те же f64-вычисления в том же порядке.

use crate::{js_hypot3, js_round, key_of, split_chords, FxMap};

/// ключ плоскости: нормаль и расстояние, огрублённые
type PlaneKey = (i64, i64, i64, i64);

struct Group {
    key: PlaneKey,
    n: [f64; 3],
    tris: Vec<(usize, bool)>, // (треугольник, ориентация «+»)
}

// Math.round для ключа плоскости; NaN — отдельное значение, как строка "NaN"
#[inline]
fn rk(x: f64) -> i64 {
    if x.is_nan() { i64::MIN } else { js_round(x) as i64 }
}

/// Группы копланарных треугольников в порядке первого появления (Map в JS).
fn plane_groups(pos: &[f32]) -> Vec<Group> {
    let mut idx: FxMap<PlaneKey, usize> = FxMap::default();
    let mut groups: Vec<Group> = Vec::new();
    for t in 0..pos.len() / 9 {
        let o = t * 9;
        let p = |i: usize| pos[o + i] as f64;
        let (ux, uy, uz) = (p(3) - p(0), p(4) - p(1), p(5) - p(2));
        let (vx, vy, vz) = (p(6) - p(0), p(7) - p(1), p(8) - p(2));
        let (mut nx, mut ny, mut nz) = (uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx);
        let l = js_hypot3(nx, ny, nz);
        if l < 1e-6 {
            continue;
        }
        nx /= l;
        ny /= l;
        nz /= l;
        let mut orient = true;
        if nx < -1e-4 || (nx.abs() <= 1e-4 && (ny < -1e-4 || (ny.abs() <= 1e-4 && nz < 0.0))) {
            nx = -nx;
            ny = -ny;
            nz = -nz;
            orient = false;
        }
        let d = nx * p(0) + ny * p(1) + nz * p(2);
        let key = (rk(nx * 200.0), rk(ny * 200.0), rk(nz * 200.0), rk(d * 20.0));
        let gi = *idx.entry(key).or_insert_with(|| {
            groups.push(Group { key, n: [nx, ny, nz], tris: Vec::new() });
            groups.len() - 1
        });
        groups[gi].tris.push((t, orient));
    }
    groups
}

#[inline]
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Вход — треугольники по 9 чисел. `None` — сетка не изменилась.
pub fn heal_coplanar_overlaps(before: &[f32]) -> Option<Vec<f32>> {
    annihilate(before, None)
}

/// Две стенки легли друг на друга навстречу лишь частью, и у края остался
/// загиб: копия встала стороной к телу, а булева двойную стенку не сняла.
/// `heal_coplanar_overlaps` режет только крупную сторону рёбрами меньшей, и
/// непокрытый край меньшей уходил вместе с накрытым — дыра (зеркало
/// plate --wide 8620000000018). Здесь обе стороны режут друг друга, и только
/// в плоскостях, где есть загибы; потом швы сводятся. `None` — нечего
pub fn cancel_fold_walls(pos: &[f32]) -> Option<Vec<f32>> {
    let marks = crate::fold_tris(pos);
    let planes: Vec<PlaneKey> = plane_groups(pos).into_iter().filter(|g| g.tris.iter().any(|x| marks[x.0])).map(|g| g.key).collect();
    if planes.is_empty() {
        return None;
    }
    let out = annihilate(pos, Some(&planes))?;
    Some(crate::heal_tj_loop(&out, 42).unwrap_or(out))
}

/// `only` — плоскости, где обе стороны режут друг друга; остальные не трогать
fn annihilate(before: &[f32], only: Option<&[PlaneKey]>) -> Option<Vec<f32>> {
    let skip = |g: &Group| only.is_some_and(|o| !o.contains(&g.key));
    // фаза 1: взаимная врезка рёбер (нережущие хорды split_chords пропустит)
    let mut segs: Vec<f64> = Vec::new();
    for g in plane_groups(before) {
        let np = g.tris.iter().filter(|x| x.1).count();
        let nm = g.tris.len() - np;
        if np == 0 || nm == 0 || skip(&g) {
            continue;
        }
        let side = np <= nm; // меньшая сторона: её рёбрами режем крупную
        let mut seen: FxMap<((i64, i64, i64), (i64, i64, i64)), ()> = FxMap::default();
        for &(t, o) in &g.tris {
            if o != side && only.is_none() {
                continue;
            }
            for e in 0..3 {
                let o1 = t * 9 + e * 3;
                let o2 = t * 9 + ((e + 1) % 3) * 3;
                let a = [before[o1] as f64, before[o1 + 1] as f64, before[o1 + 2] as f64];
                let b = [before[o2] as f64, before[o2 + 1] as f64, before[o2 + 2] as f64];
                let (k1, k2) = (key_of(a[0], a[1], a[2]), key_of(b[0], b[1], b[2]));
                let ek = if k1 <= k2 { (k1, k2) } else { (k2, k1) };
                if seen.insert(ek, ()).is_some() {
                    continue;
                }
                segs.extend_from_slice(&[a[0], a[1], a[2], b[0], b[1], b[2], 0.0]);
            }
        }
    }
    let cut = if segs.len() / 7 <= 400 { split_chords(before, &segs) } else { None };
    let pos: &[f32] = cut.as_deref().unwrap_or(before);

    // фаза 2: аннигиляция накрытых треугольников
    let n_t = pos.len() / 9;
    let mut drop = vec![false; n_t];
    for g in plane_groups(pos) {
        let pls: Vec<usize> = g.tris.iter().filter(|x| x.1).map(|x| x.0).collect();
        let mns: Vec<usize> = g.tris.iter().filter(|x| !x.1).map(|x| x.0).collect();
        if pls.is_empty() || mns.is_empty() || skip(&g) {
            continue;
        }
        let n = g.n;
        let mut u = cross(if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] }, n);
        let ul = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
        let s = 1.0 / if ul == 0.0 { 1.0 } else { ul };
        u = [u[0] * s, u[1] * s, u[2] * s];
        let v = cross(n, u);
        if (pls.len() * mns.len()) as f64 > 2e6 {
            continue; // пара крупных плоскостей — мимо
        }
        let p2 = |i: usize| -> [f64; 2] {
            let (x, y, z) = (pos[i] as f64, pos[i + 1] as f64, pos[i + 2] as f64);
            [x * u[0] + y * u[1] + z * u[2], x * v[0] + y * v[1] + z * v[2]]
        };
        let tri2 = |t: usize| [p2(t * 9), p2(t * 9 + 3), p2(t * 9 + 6)];
        let cent = |t: &[[f64; 2]; 3]| {
            [(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0]
        };
        let in_tri = |p: [f64; 2], t: &[[f64; 2]; 3]| {
            let cr = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
            let (s1, s2, s3) = (cr(t[0], t[1]), cr(t[1], t[2]), cr(t[2], t[0]));
            (s1 >= -1e-6 && s2 >= -1e-6 && s3 >= -1e-6) || (s1 <= 1e-6 && s2 <= 1e-6 && s3 <= 1e-6)
        };
        let p_t: Vec<[[f64; 2]; 3]> = pls.iter().map(|&t| tri2(t)).collect();
        let m_t: Vec<[[f64; 2]; 3]> = mns.iter().map(|&t| tri2(t)).collect();
        for (i, a) in p_t.iter().enumerate() {
            let c = cent(a);
            if m_t.iter().any(|b| in_tri(c, b)) {
                drop[pls[i]] = true;
            }
        }
        for (i, b) in m_t.iter().enumerate() {
            let c = cent(b);
            if p_t.iter().any(|a| in_tri(c, a)) {
                drop[mns[i]] = true;
            }
        }
    }
    if !drop.iter().any(|&d| d) {
        return cut;
    }
    let mut out = Vec::with_capacity(pos.len());
    for t in 0..n_t {
        if !drop[t] {
            out.extend_from_slice(&pos[t * 9..t * 9 + 9]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// большой квадрат вверх и малый вниз внутри него в той же плоскости:
    /// малый и накрытая им часть большого уходят
    #[test]
    fn overlapping_opposite_faces_annihilate() {
        let mut pos: Vec<f32> = vec![
            0., 0., 0., 4., 0., 0., 4., 4., 0., //
            0., 0., 0., 4., 4., 0., 0., 4., 0.,
        ];
        // малый квадрат 1..2, ориентация вниз
        pos.extend_from_slice(&[1., 1., 0., 2., 2., 0., 2., 1., 0., 1., 1., 0., 1., 2., 0., 2., 2., 0.]);
        let out = heal_coplanar_overlaps(&pos).expect("меняет");
        // вниз смотрящих не осталось
        for t in out.chunks_exact(9) {
            let (ux, uy) = (t[3] - t[0], t[4] - t[1]);
            let (vx, vy) = (t[6] - t[0], t[7] - t[1]);
            assert!(ux * vy - uy * vx > 0.0);
        }
    }

    /// тело из двух брусков, чьи стенки x = 1 легли навстречу с нахлёстом:
    /// накрытое уходит с обеих сторон, края остаются, дыр нет
    #[test]
    fn half_covered_walls_cancel_without_a_hole() {
        let quad = |o: &mut Vec<f32>, p: [[f32; 3]; 4]| for i in [0, 1, 2, 0, 2, 3] { o.extend_from_slice(&p[i]); };
        let bx = |o: &mut Vec<f32>, a: [f32; 3], b: [f32; 3]| {
            let p = |i: usize| [if i & 1 > 0 { b[0] } else { a[0] }, if i & 2 > 0 { b[1] } else { a[1] }, if i & 4 > 0 { b[2] } else { a[2] }];
            for f in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
                quad(o, f.map(p));
            }
        };
        let mut m = Vec::new();
        bx(&mut m, [0., 0., 0.], [1., 2., 1.]);
        bx(&mut m, [1., 1., 0.], [2., 3., 1.]);
        let n = plane_groups(&m).into_iter().find(|g| g.n[0] > 0.9 && g.tris.len() == 4).unwrap().key;
        let out = annihilate(&m, Some(&[n])).unwrap();
        let out = crate::heal_tj_loop(&out, 42).unwrap_or(out);
        assert_eq!(crate::open_edge_count(&out), 0);
        let wall: f32 = out.chunks_exact(9).filter(|t| t[0] == 1. && t[3] == 1. && t[6] == 1.)
            .map(|t| ((t[4] - t[1]) * (t[8] - t[2]) - (t[5] - t[2]) * (t[7] - t[1])).abs() / 2.).sum();
        assert!((wall - 2.0).abs() < 1e-5, "{wall}");
    }

    #[test]
    fn single_orientation_untouched() {
        let pos: Vec<f32> = vec![0., 0., 0., 1., 0., 0., 0., 1., 0.];
        assert!(heal_coplanar_overlaps(&pos).is_none());
    }
}
