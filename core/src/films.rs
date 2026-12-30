//! Плёнка между двумя стенками одного тела: грани навстречу друг другу в
//! одной плоскости. Общих рёбер у них нет, поэтому `fold_kinds` её не видит,
//! а следующая булева режет плёнку на загибы (копия, вставшая гранью к
//! грани: pyramid --wide 52200013 и 50700008).

type V = [f64; 3];

/// стенки ближе — плёнка, мм
const FILM_GAP: f64 = 0.005;
/// меньшее перекрытие — касание у ребра, а не плёнка, мм²
const FILM_AREA: f64 = 1e-3;

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// площадь общей части двух треугольников в плоскости с нормалью `n`
/// (оба против часовой, если смотреть навстречу `n`)
fn overlap(p: [V; 3], q: &[V; 3], n: V) -> f64 {
    let mut poly: Vec<V> = p.to_vec();
    for i in 0..3 {
        let (a, e) = (q[i], cross(n, sub(q[(i + 1) % 3], q[i])));
        let mut out = Vec::with_capacity(poly.len() + 1);
        for j in 0..poly.len() {
            let (s, t) = (poly[j], poly[(j + 1) % poly.len()]);
            let (x, y) = (dot(e, sub(s, a)), dot(e, sub(t, a)));
            if x >= 0.0 {
                out.push(s);
            }
            if (x >= 0.0) != (y >= 0.0) {
                let k = x / (x - y);
                out.push([s[0] + k * (t[0] - s[0]), s[1] + k * (t[1] - s[1]), s[2] + k * (t[2] - s[2])]);
            }
        }
        poly = out;
        if poly.len() < 3 {
            return 0.0;
        }
    }
    let mut s = 0.0;
    for i in 1..poly.len() - 1 {
        s += dot(cross(sub(poly[i], poly[0]), sub(poly[i + 1], poly[0])), n);
    }
    s.abs() / 2.0
}

/// есть ли в теле плёнка
pub fn has_film(pos: &[f32]) -> bool {
    struct T {
        p: [V; 3],
        n: V,
        lo: V,
        hi: V,
    }
    let mut ts: Vec<T> = Vec::with_capacity(pos.len() / 9);
    for c in pos.chunks_exact(9) {
        let v = |o: usize| [c[o] as f64, c[o + 1] as f64, c[o + 2] as f64];
        let p = [v(0), v(3), v(6)];
        let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        let l = dot(n, n).sqrt();
        if l < 2.0 * FILM_AREA {
            continue;
        }
        let (mut lo, mut hi) = (p[0], p[0]);
        for q in &p[1..] {
            for i in 0..3 {
                lo[i] = lo[i].min(q[i]);
                hi[i] = hi[i].max(q[i]);
            }
        }
        ts.push(T { p, n: [n[0] / l, n[1] / l, n[2] / l], lo, hi });
    }
    ts.sort_by(|a, b| a.lo[0].total_cmp(&b.lo[0]));
    // габариты отдельно и подряд: соседей по X у грани тысячи, а отсев — по ним
    let bx: Vec<[f64; 5]> = ts.iter().map(|t| [t.lo[0], t.lo[1], t.hi[1], t.lo[2], t.hi[2]]).collect();
    for (i, a) in ts.iter().enumerate() {
        let (x1, y0, y1, z0, z1) = (a.hi[0] + FILM_GAP, a.lo[1], a.hi[1] + FILM_GAP, a.lo[2], a.hi[2] + FILM_GAP);
        for (j, b) in bx.iter().enumerate().skip(i + 1) {
            if b[0] > x1 {
                break;
            }
            if (b[1] > y1) | (y0 > b[2] + FILM_GAP) | (b[3] > z1) | (z0 > b[4] + FILM_GAP) {
                continue;
            }
            let b = &ts[j];
            if dot(a.n, b.n) > -0.9999 {
                continue;
            }
            if b.p.iter().any(|q| dot(a.n, sub(*q, a.p[0])).abs() > FILM_GAP) {
                continue;
            }
            if overlap([b.p[0], b.p[2], b.p[1]], &a.p, a.n) > FILM_AREA {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::has_film;

    fn cube(x0: f32) -> Vec<f32> {
        let v = |i: usize| [x0 + if i & 1 != 0 { 10.0 } else { 0.0 }, if i & 2 != 0 { 10.0 } else { 0.0 }, if i & 4 != 0 { 10.0 } else { 0.0 }];
        [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]
            .iter()
            .flat_map(|q| [q[0], q[1], q[2], q[0], q[2], q[3]])
            .flat_map(v)
            .collect()
    }

    #[test]
    fn a_film_between_two_cubes_is_seen() {
        for (x, film) in [(10.0, true), (10.001, true), (10.1, false), (30.0, false)] {
            assert_eq!(has_film(&[cube(0.0), cube(x)].concat()), film, "{x}");
        }
        assert!(!has_film(&cube(0.0)));
    }
}
