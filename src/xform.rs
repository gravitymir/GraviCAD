//! Преобразования тел для документа без вкладки (doc.rs), бит в бит с
//! app.js: матрицы three.js (`Matrix4`: перенос, масштаб, поворот вокруг оси,
//! поворот из кватерниона, умножение, определитель, применение к точке),
//! зеркало, круговой массив (`polarAngles`, `polarMatrices`), срез плоскостью
//! (`planeCut`, `slicePlaneArray`), «точка лежит на поверхности»
//! (`makeFaceTester`, проверки линий при переносе тела и после среза).

use crate::solids::{add, adds, cross, dot, length, normalize, scale, sub, V3};
use zc_core::jsmath::{js_cos, js_sin};

/// Matrix4 three.js: элементы по столбцам
pub type M4 = [f64; 16];

/// Matrix4.set(n11 … n44) — аргументы по строкам
#[allow(clippy::too_many_arguments)]
fn set(r: [f64; 16]) -> M4 {
    let mut g = [0.0; 16];
    let idx = [0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15];
    for (k, &i) in idx.iter().enumerate() {
        g[i] = r[k];
    }
    g
}
pub fn translation(x: f64, y: f64, z: f64) -> M4 {
    set([1., 0., 0., x, 0., 1., 0., y, 0., 0., 1., z, 0., 0., 0., 1.])
}
pub fn scaling(x: f64, y: f64, z: f64) -> M4 {
    set([x, 0., 0., 0., 0., y, 0., 0., 0., 0., z, 0., 0., 0., 0., 1.])
}
/// makeRotationAxis(axis, angle)
pub fn rotation_axis(t: V3, e: f64) -> M4 {
    let (n, i) = (js_cos(e), js_sin(e));
    let r = 1.0 - n;
    let (s, a, o) = (t[0], t[1], t[2]);
    let (l, c) = (r * s, r * a);
    set([l * s + n, l * a - i * o, l * o + i * a, 0., l * a + i * o, c * a + n, c * o - i * s, 0., l * o - i * a, c * o + i * s, r * o * o + n, 0., 0., 0., 0., 1.])
}
/// makeRotationFromQuaternion(q) = compose(0, q, 1)
pub fn rotation_quat(x: f64, y: f64, z: f64, w: f64) -> M4 {
    let (l, c, h) = (x + x, y + y, z + z);
    let (u, d, p) = (x * l, x * c, x * h);
    let (m, f, g) = (y * c, y * h, z * h);
    let (v, yy, xx) = (w * l, w * c, w * h);
    let mut i = [0.0; 16];
    i[0] = 1.0 - (m + g);
    i[1] = d + xx;
    i[2] = p - yy;
    i[4] = d - xx;
    i[5] = 1.0 - (u + g);
    i[6] = f + v;
    i[8] = p + yy;
    i[9] = f - v;
    i[10] = 1.0 - (u + m);
    i[15] = 1.0;
    i
}
/// a.multiply(b) = multiplyMatrices(a, b)
pub fn mul(t: &M4, e: &M4) -> M4 {
    let n = t;
    let i = e;
    let (s, a, o, l) = (n[0], n[4], n[8], n[12]);
    let (c, h, u, d) = (n[1], n[5], n[9], n[13]);
    let (p, m, f, g) = (n[2], n[6], n[10], n[14]);
    let (v, y, x, z_) = (n[3], n[7], n[11], n[15]);
    let (w, b, mm, ss) = (i[0], i[4], i[8], i[12]);
    let (tt, ee, aa, ll) = (i[1], i[5], i[9], i[13]);
    let (rr, cc, pp, dd) = (i[2], i[6], i[10], i[14]);
    let (ii, nn, bb, zz) = (i[3], i[7], i[11], i[15]);
    let mut r = [0.0; 16];
    r[0] = s * w + a * tt + o * rr + l * ii;
    r[4] = s * b + a * ee + o * cc + l * nn;
    r[8] = s * mm + a * aa + o * pp + l * bb;
    r[12] = s * ss + a * ll + o * dd + l * zz;
    r[1] = c * w + h * tt + u * rr + d * ii;
    r[5] = c * b + h * ee + u * cc + d * nn;
    r[9] = c * mm + h * aa + u * pp + d * bb;
    r[13] = c * ss + h * ll + u * dd + d * zz;
    r[2] = p * w + m * tt + f * rr + g * ii;
    r[6] = p * b + m * ee + f * cc + g * nn;
    r[10] = p * mm + m * aa + f * pp + g * bb;
    r[14] = p * ss + m * ll + f * dd + g * zz;
    r[3] = v * w + y * tt + x * rr + z_ * ii;
    r[7] = v * b + y * ee + x * cc + z_ * nn;
    r[11] = v * mm + y * aa + x * pp + z_ * bb;
    r[15] = v * ss + y * ll + x * dd + z_ * zz;
    r
}
/// Matrix4.determinant()
pub fn det(t: &M4) -> f64 {
    let (e, n, i, r) = (t[0], t[4], t[8], t[12]);
    let (s, a, o, l) = (t[1], t[5], t[9], t[13]);
    let (c, h, u, d) = (t[2], t[6], t[10], t[14]);
    t[3] * (r * o * h - i * l * h - r * a * u + n * l * u + i * a * d - n * o * d)
        + t[7] * (e * o * d - e * l * u + r * s * u - i * s * d + i * l * c - r * o * c)
        + t[11] * (e * l * h - e * a * d - r * s * h + n * s * d + r * a * c - n * l * c)
        + t[15] * (-i * a * c - e * o * h + e * a * u + i * s * h - n * s * u + n * o * c)
}
/// v.applyMatrix4(M)
pub fn apply(m: &M4, v: V3) -> V3 {
    let (e, n, i) = (v[0], v[1], v[2]);
    let s = 1.0 / (m[3] * e + m[7] * n + m[11] * i + m[15]);
    [(m[0] * e + m[4] * n + m[8] * i + m[12]) * s, (m[1] * e + m[5] * n + m[9] * i + m[13]) * s, (m[2] * e + m[6] * n + m[10] * i + m[14]) * s]
}
/// v.transformDirection(M)
pub fn direction(m: &M4, v: V3) -> V3 {
    let (e, n, i) = (v[0], v[1], v[2]);
    normalize([m[0] * e + m[4] * n + m[8] * i, m[1] * e + m[5] * n + m[9] * i, m[2] * e + m[6] * n + m[10] * i])
}

/// v.applyMatrix3(new Matrix3().getNormalMatrix(M)).normalize():
/// setFromMatrix4 → invert → transpose, формулы Matrix3 three.js
pub fn normal_dir(m: &M4, v: V3) -> V3 {
    // setFromMatrix4: элементы Matrix3 по столбцам — верхний левый угол M
    let (e, n, i, r, s, a, o, l, c) = (m[0], m[1], m[2], m[4], m[5], m[6], m[8], m[9], m[10]);
    let h = c * s - a * l;
    let u = a * o - c * r;
    let d = l * r - s * o;
    let p = e * h + n * u + i * d;
    let t: [f64; 9] = if p == 0.0 {
        [0.0; 9]
    } else {
        let k = 1.0 / p;
        [h * k, (i * l - c * n) * k, (a * n - i * s) * k, u * k, (c * e - i * o) * k, (i * r - a * e) * k, d * k, (n * o - l * e) * k, (s * e - n * r) * k]
    };
    // transpose
    let t = [t[0], t[3], t[6], t[1], t[4], t[7], t[2], t[5], t[8]];
    let (x, y, z) = (v[0], v[1], v[2]);
    normalize([t[0] * x + t[3] * y + t[6] * z, t[1] * x + t[4] * y + t[7] * z, t[2] * x + t[5] * y + t[8] * z])
}

/// T(C) · M · T(−C)
pub fn about(c: V3, m: &M4) -> M4 {
    mul(&mul(&translation(c[0], c[1], c[2]), m), &translation(-c[0], -c[1], -c[2]))
}

/// mirrorMatrix(P, n)
pub fn mirror(p: V3, n: V3) -> M4 {
    let u = normalize(n);
    let d = 2.0 * dot(u, p);
    let (x, y, z) = (u[0], u[1], u[2]);
    set([1. - 2. * x * x, -2. * x * y, -2. * x * z, d * x, -2. * y * x, 1. - 2. * y * y, -2. * y * z, d * y, -2. * z * x, -2. * z * y, 1. - 2. * z * z, d * z, 0., 0., 0., 1.])
}

/// Math.min / Math.max: NaN заразен
fn jmin(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a < b { a } else { b }
}
fn jmax(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a > b { a } else { b }
}

/// polarAngles(count, totalDeg): углы копий без оригинала
pub fn polar_angles(count: f64, total_deg: f64) -> Vec<f64> {
    let c0 = crate::jsnum::js_round(if count == 0.0 || count.is_nan() { 6.0 } else { count });
    let cnt = jmax(2.0, jmin(360.0, c0));
    let t0 = if total_deg == 0.0 || total_deg.is_nan() { 360.0 } else { total_deg };
    let total = jmax(1.0, jmin(360.0, t0));
    let step = if (total - 360.0).abs() < 1e-6 { 360.0 / cnt } else { total / (cnt - 1.0) };
    (1..cnt as usize).map(|k| k as f64 * step * std::f64::consts::PI / 180.0).collect()
}
/// polarMatrices(C, n, angles)
pub fn polar_matrices(c: V3, n: V3, angles: &[f64]) -> Vec<M4> {
    let u = normalize(n);
    angles.iter().map(|&a| about(c, &rotation_axis(u, a))).collect()
}

/// Box3 из точек (expandByPoint: Math.min / Math.max)
#[derive(Clone, Copy)]
pub struct Bx {
    pub min: V3,
    pub max: V3,
}
impl Bx {
    pub fn empty() -> Bx {
        Bx { min: [f64::INFINITY; 3], max: [f64::NEG_INFINITY; 3] }
    }
    pub fn add(&mut self, p: V3) {
        for k in 0..3 {
            self.min[k] = jmin(self.min[k], p[k]);
            self.max[k] = jmax(self.max[k], p[k]);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.max[0] < self.min[0] || self.max[1] < self.min[1] || self.max[2] < self.min[2]
    }
    pub fn center(&self) -> V3 {
        if self.is_empty() { [0.0; 3] } else { scale(add(self.min, self.max), 0.5) }
    }
    pub fn size(&self) -> V3 {
        if self.is_empty() { [0.0; 3] } else { sub(self.max, self.min) }
    }
    pub fn expand(&mut self, s: f64) {
        for k in 0..3 {
            self.min[k] += -s;
            self.max[k] += s;
        }
    }
    pub fn intersects(&self, b: &Bx) -> bool {
        !(b.max[0] < self.min[0] || b.min[0] > self.max[0] || b.max[1] < self.min[1] || b.min[1] > self.max[1] || b.max[2] < self.min[2] || b.min[2] > self.max[2])
    }
    pub fn contains(&self, p: V3) -> bool {
        !(p[0] < self.min[0] || p[0] > self.max[0] || p[1] < self.min[1] || p[1] > self.max[1] || p[2] < self.min[2] || p[2] > self.max[2])
    }
    /// distanceToPoint: точка, прижатая к коробке, минус точка
    pub fn distance(&self, p: V3) -> f64 {
        let c = [jmax(self.min[0], jmin(self.max[0], p[0])), jmax(self.min[1], jmin(self.max[1], p[1])), jmax(self.min[2], jmin(self.max[2], p[2]))];
        length(sub(c, p))
    }
}

#[inline]
fn at(pos: &[f32], o: usize) -> V3 {
    [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64]
}

/// bodyBox(pos, tris)
pub fn body_box(pos: &[f32], tris: &[usize]) -> Bx {
    let mut b = Bx::empty();
    for &t in tris {
        for k in 0..3 {
            b.add(at(pos, t * 9 + k * 3));
        }
    }
    b
}

/// bodyComponents: номер компоненты (корень) у каждого треугольника
pub fn body_components(pos: &[f32]) -> Vec<usize> {
    let n = pos.len() / 9;
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut owner: std::collections::HashMap<(i64, i64, i64), usize> = std::collections::HashMap::new();
    for t in 0..n {
        for e in 0..3 {
            let v = at(pos, t * 9 + e * 3);
            let k = zc_core::key_of(v[0], v[1], v[2]);
            match owner.get(&k) {
                None => {
                    owner.insert(k, t);
                }
                Some(&u) => {
                    let a = find(&mut parent, u);
                    let b = find(&mut parent, t);
                    if a != b {
                        parent[a] = b;
                    }
                }
            }
        }
    }
    (0..n).map(|t| find(&mut parent, t)).collect()
}

/// треугольник ABC: ближайшая к P точка (Triangle.closestPointToPoint)
fn closest(a: V3, b: V3, c: V3, p: V3) -> V3 {
    crate::solids::closest_point_pub(a, b, c, p)
}

/// «точка на треугольниках набора»: коробка треугольника ближе 0.02 и
/// ближайшая точка ближе 0.02 (onBody / onMesh в app.js)
pub fn on_tris(pos: &[f32], tris: &mut dyn Iterator<Item = usize>, p: V3) -> bool {
    for t in tris {
        let (a, b, c) = (at(pos, t * 9), at(pos, t * 9 + 3), at(pos, t * 9 + 6));
        let mut tb = Bx::empty();
        tb.add(a);
        tb.add(b);
        tb.add(c);
        if tb.distance(p) > 0.02 {
            continue;
        }
        if length(sub(closest(a, b, c, p), p)) < 0.02 {
            return true;
        }
    }
    false
}

/// Треугольники по ячейкам для on_tris и face_at, ответ тот же: ячейка
/// берётся одной монотонной функцией и у точки, и у коробки треугольника с
/// запасом 0.06 (пороги 0.02 и 0.05), и порядок в ячейке прежний, так что подходящий треугольник в ячейке точки есть всегда. Перебор всех
/// треугольников на каждую линию стоил зеркалу плитки 35–58 с
/// (plate --wide 17200002, 24500000)
pub struct OnTris<'a> {
    pos: &'a [f32],
    lo: V3,
    cell: V3,
    grid: Vec<Vec<u32>>,
}
impl<'a> OnTris<'a> {
    const N: usize = 32;
    pub fn new(pos: &'a [f32], tris: &mut dyn Iterator<Item = usize>) -> Self {
        let tris: Vec<usize> = tris.collect();
        let bx = |t: usize| {
            let mut b = Bx::empty();
            for k in 0..3 {
                b.add(at(pos, t * 9 + k * 3));
            }
            b
        };
        let mut all = Bx::empty();
        for &t in &tris {
            let b = bx(t);
            all.add(b.min);
            all.add(b.max);
        }
        let sz = all.size();
        let mut s = OnTris { pos, lo: all.min, cell: [0, 1, 2].map(|k| jmax(sz[k] / Self::N as f64, 0.1)), grid: vec![Vec::new(); Self::N.pow(3)] };
        for &t in &tris {
            let mut b = bx(t);
            b.expand(0.06);
            let (l, h) = (s.at(b.min), s.at(b.max));
            for i in l[0]..=h[0] {
                for j in l[1]..=h[1] {
                    for k in l[2]..=h[2] {
                        s.grid[(i * Self::N + j) * Self::N + k].push(t as u32);
                    }
                }
            }
        }
        s
    }
    fn at(&self, p: V3) -> [usize; 3] {
        [0, 1, 2].map(|k| (((p[k] - self.lo[k]) / self.cell[k]).floor().max(0.0) as usize).min(Self::N - 1))
    }
    fn near(&self, p: V3) -> impl Iterator<Item = usize> + '_ {
        let [i, j, k] = self.at(p);
        self.grid[(i * Self::N + j) * Self::N + k].iter().map(|&t| t as usize)
    }
    pub fn has(&self, p: V3) -> bool {
        on_tris(self.pos, &mut self.near(p), p)
    }
    /// solids::face_at по всей сетке (grid построен по всем треугольникам)
    pub fn face_at(&self, p: V3, normal: Option<V3>) -> Option<usize> {
        crate::solids::face_among(self.pos, &mut self.near(p), p, normal)
    }
}

/// makeFaceTester(pos): точка в плоскости и в пределах какого-то треугольника
pub struct FaceTester<'a> {
    pos: &'a [f32],
    grid: std::collections::HashMap<(i64, i64, i64), Vec<usize>>,
}
impl<'a> FaceTester<'a> {
    pub fn new(pos: &'a [f32]) -> Self {
        const CELL: f64 = 5.0;
        let mut grid: std::collections::HashMap<(i64, i64, i64), Vec<usize>> = std::collections::HashMap::new();
        for t in 0..pos.len() / 9 {
            let o = t * 9;
            let f = |i: usize| pos[o + i] as f64;
            let lo: Vec<i64> = (0..3).map(|k| ((jmin(jmin(f(k), f(3 + k)), f(6 + k)) - 0.02) / CELL).floor() as i64).collect();
            let hi: Vec<i64> = (0..3).map(|k| ((jmax(jmax(f(k), f(3 + k)), f(6 + k)) + 0.02) / CELL).floor() as i64).collect();
            for i in lo[0]..=hi[0] {
                for j in lo[1]..=hi[1] {
                    for k in lo[2]..=hi[2] {
                        grid.entry((i, j, k)).or_default().push(t);
                    }
                }
            }
        }
        FaceTester { pos, grid }
    }
    pub fn test(&self, p: V3) -> bool {
        const CELL: f64 = 5.0;
        let key = ((p[0] / CELL).floor() as i64, (p[1] / CELL).floor() as i64, (p[2] / CELL).floor() as i64);
        let Some(list) = self.grid.get(&key) else { return false };
        for &t in list {
            let o = t * 9;
            let (a, b, c) = (at(self.pos, o), at(self.pos, o + 3), at(self.pos, o + 6));
            let (v0, v1, v2) = (sub(b, a), sub(c, a), sub(p, a));
            let nrm = cross(v0, v1);
            let l = length(nrm);
            if l < 1e-9 {
                continue;
            }
            if dot(v2, nrm).abs() / l > 0.02 {
                continue;
            }
            let (d00, d01, d11, d20, d21) = (dot(v0, v0), dot(v0, v1), dot(v1, v1), dot(v2, v0), dot(v2, v1));
            let den = d00 * d11 - d01 * d01;
            if den.abs() < 1e-12 {
                continue;
            }
            let v = (d11 * d20 - d01 * d21) / den;
            let w = (d00 * d21 - d01 * d20) / den;
            let e = 0.01 / jmax(d00, d11).sqrt();
            if v >= -e && w >= -e && v + w <= 1.0 + e {
                return true;
            }
        }
        false
    }
}

fn key_str(v: V3) -> String {
    let k = zc_core::key_of(v[0], v[1], v[2]);
    format!("{},{},{}", k.0, k.1, k.2)
}

/// planeCut(pos, P, n): снять всё по сторону нормали, сечение — крышкой.
/// None — сечение не одной петлёй (тогда slicePlaneArray вычитает коробку)
pub fn plane_cut(pos: &[f32], p: V3, n: V3) -> Option<Vec<f32>> {
    const EPS: f64 = 1e-5;
    let dist = |x: V3| {
        let d = dot(n, x) - dot(n, p);
        if d.abs() < EPS { 0.0 } else { d }
    };
    let mut out: Vec<f64> = Vec::new();
    let mut segs: Vec<(V3, V3)> = Vec::new();
    let push = |out: &mut Vec<f64>, a: V3, b: V3, c: V3| out.extend_from_slice(&[a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]]);
    for o in (0..pos.len() / 9 * 9).step_by(9) {
        let vs = [at(pos, o), at(pos, o + 3), at(pos, o + 6)];
        let ds = [dist(vs[0]), dist(vs[1]), dist(vs[2])];
        if ds.iter().all(|&d| d >= 0.0) {
            if ds.iter().all(|&d| d == 0.0) && dot(cross(sub(vs[1], vs[0]), sub(vs[2], vs[0])), n) < 0.0 {
                push(&mut out, vs[0], vs[1], vs[2]);
                for e in 0..3 {
                    segs.push((vs[(e + 1) % 3], vs[e]));
                }
            }
            continue;
        }
        let mut poly: Vec<(V3, bool)> = Vec::new();
        for e in 0..3 {
            let (mut a, mut b, mut da, mut db) = (vs[e], vs[(e + 1) % 3], ds[e], ds[(e + 1) % 3]);
            if da <= 0.0 {
                poly.push((a, da == 0.0));
            }
            if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
                // порядок концов по ключу — одна и та же точка у обоих треугольников
                if key_str(a) > key_str(b) {
                    std::mem::swap(&mut a, &mut b);
                    std::mem::swap(&mut da, &mut db);
                }
                let t = da / (da - db);
                poly.push(([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t], true));
            }
        }
        for k in 1..poly.len().saturating_sub(1) {
            push(&mut out, poly[0].0, poly[k].0, poly[k + 1].0);
        }
        for k in 0..poly.len() {
            let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
            if a.1 && b.1 && key_str(a.0) != key_str(b.0) {
                segs.push((b.0, a.0));
            }
        }
    }
    let f32s = |v: &[f64]| v.iter().map(|&x| x as f32).collect::<Vec<f32>>();
    if out.is_empty() {
        return Some(Vec::new());
    }
    if segs.is_empty() {
        return Some(f32s(&out));
    }
    // петли: следующий отрезок по ключу начала
    let mut next: std::collections::HashMap<String, Vec<V3>> = std::collections::HashMap::new();
    for (a, b) in &segs {
        next.entry(key_str(*a)).or_default().push(*b);
    }
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut loops: Vec<Vec<V3>> = Vec::new();
    for (a0, _) in &segs {
        let k0 = key_str(*a0);
        if used.contains(&k0) || !next.contains_key(&k0) {
            continue;
        }
        let mut lp = Vec::new();
        let mut cur = *a0;
        let mut guard = segs.len() as i64 + 2;
        loop {
            let go = guard > 0;
            guard -= 1;
            if !go {
                break;
            }
            let kc = key_str(cur);
            if used.contains(&kc) {
                break;
            }
            used.insert(kc.clone());
            lp.push(cur);
            let nx = next.get(&kc).and_then(|l| l.iter().find(|q| !used.contains(&key_str(**q)) || key_str(**q) == k0).copied());
            let nx = nx?;
            if key_str(nx) == k0 {
                break;
            }
            cur = nx;
        }
        if lp.len() >= 3 {
            loops.push(lp);
        }
    }
    if loops.len() != 1 {
        return None;
    }
    let tris = crate::solids::ear_clip(&loops[0]);
    if tris.is_empty() {
        return None;
    }
    for [a, b, c] in tris {
        if dot(cross(sub(b, a), sub(c, a)), n) >= 0.0 {
            push(&mut out, a, b, c);
        } else {
            push(&mut out, a, c, b);
        }
    }
    Some(f32s(&out))
}

/// slicePlaneArray: planeCut, а если сечение сложное — вычесть коробку
pub fn slice_plane_array(pos: &[f32], p: V3, n: V3, box_only: bool) -> Result<Vec<f32>, String> {
    if !box_only {
        if let Some(out) = plane_cut(pos, p, n) {
            return Ok(out);
        }
    }
    let mut bx = Bx::empty();
    for v in pos.chunks_exact(3) {
        bx.add([v[0] as f64, v[1] as f64, v[2] as f64]);
    }
    let r = length(bx.size()) + 10.0;
    let c = bx.center();
    let o = adds(c, n, dot(n, sub(p, c)));
    let u = normalize(cross(if n[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }, n));
    let w = cross(n, u);
    let pt = |a: f64, b: f64, h: f64| adds(adds(adds(o, u, a * r), w, b * r), n, h * r);
    let q = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]];
    let lo: Vec<V3> = q.iter().map(|&[a, b]| pt(a, b, 0.0)).collect();
    let hi: Vec<V3> = q.iter().map(|&[a, b]| pt(a, b, 1.0)).collect();
    let mut tris = vec![[lo[0], lo[2], lo[1]], [lo[0], lo[3], lo[2]], [hi[0], hi[1], hi[2]], [hi[0], hi[2], hi[3]]];
    for i in 0..4 {
        let j = (i + 1) % 4;
        tris.push([lo[i], lo[j], hi[j]]);
        tris.push([lo[i], hi[j], hi[i]]);
    }
    let mut vol = 0.0;
    for t in &tris {
        vol += dot(t[0], cross(t[1], t[2])) / 6.0;
    }
    if vol < 0.0 {
        for t in tris.iter_mut() {
            t.swap(1, 2);
        }
    }
    let body: Vec<f64> = pos.iter().map(|&x| x as f64).collect();
    let tool: Vec<f64> = tris.iter().flat_map(|t| t.iter().flat_map(|v| v.iter().copied())).collect();
    // запасной путь среза (box_only) — точной булевой: у boolmesh на плоскости,
    // совпавшей с гранью, остаются плоские иглы во всю грань
    let r = if box_only { zc_core::mesh_boolean(&body, &tool, zc_core::Op::Subtract) } else { zc_core::bool_auto(&body, &tool, zc_core::Op::Subtract).map(|r| r.0) };
    r.map_err(|_| "could not triangulate an intersected triangle".to_string())
}
