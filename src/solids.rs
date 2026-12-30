//! Построители тел из app.js для документа без вкладки (doc.rs), бит в бит:
//! `orientSolid`, `simplifyLoop`, `loopPlaneNormal`, `profileFromLoop`,
//! `earClip`, `revolveLoopTris`, `sweepLoopTris`, `orientPathToProfile`,
//! `loftLoopTris`, отверстие (`holeProfileRH`, `holeCutTris`,
//! `holeThroughDepth`) и поиск грани под точкой (`zcFaceAt`). Векторы и
//! кватернионы — как в three.js (порядок операций тот же).

use zc_core::jsmath::{js_cos, js_sin, js_tan};

pub type V3 = [f64; 3];
pub type Tri = [V3; 3];

#[inline]
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
/// a.addScaledVector(v, s)
#[inline]
pub fn adds(a: V3, v: V3, s: f64) -> V3 {
    [a[0] + v[0] * s, a[1] + v[1] * s, a[2] + v[2] * s]
}
#[inline]
pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
#[inline]
pub fn len_sq(a: V3) -> f64 {
    a[0] * a[0] + a[1] * a[1] + a[2] * a[2]
}
#[inline]
pub fn length(a: V3) -> f64 {
    len_sq(a).sqrt()
}
#[inline]
pub fn dist(a: V3, b: V3) -> f64 {
    length(sub(a, b))
}
/// THREE normalize: multiplyScalar(1 / (length || 1))
#[inline]
pub fn normalize(a: V3) -> V3 {
    let l = length(a);
    scale(a, 1.0 / if l == 0.0 || l.is_nan() { 1.0 } else { l })
}
/// a.lerp(b, t): x += (b.x - x) * t
#[inline]
fn lerp(a: V3, b: V3, t: f64) -> V3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
/// базис, перпендикулярный d: (|d.z| < 0.9 ? Z : X).cross(d).normalize()
#[inline]
fn perp(d: V3) -> V3 {
    normalize(cross(if d[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }, d))
}
const PI: f64 = std::f64::consts::PI;
/// Math.min / Math.max: NaN заразен
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a < b { a } else { b }
}
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a > b { a } else { b }
}

// ---------- кватернион three.js ----------
#[derive(Clone, Copy)]
struct Q {
    x: f64,
    y: f64,
    z: f64,
    w: f64,
}
impl Q {
    const ID: Q = Q { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };
    fn normalize(self) -> Q {
        let l = (self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w).sqrt();
        if l == 0.0 {
            return Q::ID;
        }
        let t = 1.0 / l;
        Q { x: self.x * t, y: self.y * t, z: self.z * t, w: self.w * t }
    }
    /// setFromUnitVectors(t, e)
    fn from_unit(t: V3, e: V3) -> Q {
        let n = dot(t, e) + 1.0;
        let q = if n < f64::EPSILON {
            if t[0].abs() > t[2].abs() { Q { x: -t[1], y: t[0], z: 0.0, w: 0.0 } } else { Q { x: 0.0, y: -t[2], z: t[1], w: 0.0 } }
        } else {
            Q { x: t[1] * e[2] - t[2] * e[1], y: t[2] * e[0] - t[0] * e[2], z: t[0] * e[1] - t[1] * e[0], w: n }
        };
        q.normalize()
    }
    /// this.multiply(b) = multiplyQuaternions(this, b)
    fn mul(self, b: Q) -> Q {
        let (n, i, r, s) = (self.x, self.y, self.z, self.w);
        let (a, o, l, c) = (b.x, b.y, b.z, b.w);
        Q { x: n * c + s * a + i * l - r * o, y: i * c + s * o + r * a - n * l, z: r * c + s * l + n * o - i * a, w: s * c - n * a - i * o - r * l }
    }
}
/// v.applyQuaternion(q)
fn apply_q(v: V3, q: Q) -> V3 {
    let (e, n, i) = (v[0], v[1], v[2]);
    let (r, s, a, o) = (q.x, q.y, q.z, q.w);
    let l = o * e + s * i - a * n;
    let c = o * n + a * e - r * i;
    let h = o * i + r * n - s * e;
    let u = -r * e - s * n - a * i;
    [l * o + u * -r + c * -a - h * -s, c * o + u * -s + h * -r - l * -a, h * o + u * -a + l * -s - c * -r]
}

/// v.applyQuaternion(q), q = [x, y, z, w]
pub fn apply_quat(v: V3, q: [f64; 4]) -> V3 {
    apply_q(v, Q { x: q[0], y: q[1], z: q[2], w: q[3] })
}

/// setFromUnitVectors(a, b): [x, y, z, w]
pub fn quat_between(a: V3, b: V3) -> [f64; 4] {
    let q = Q::from_unit(a, b);
    [q.x, q.y, q.z, q.w]
}

/// Triangle.closestPointToPoint (для xform.rs)
pub fn closest_point_pub(a: V3, b: V3, c: V3, p: V3) -> V3 {
    closest_point(a, b, c, p)
}

/// v.applyQuaternion(new Quaternion().setFromUnitVectors(a, b))
pub fn rotate_between(v: V3, a: V3, b: V3) -> V3 {
    apply_q(v, Q::from_unit(a, b))
}

// ---------- ключи вершин как строки JS ----------
fn key_str(v: V3) -> String {
    let k = zc_core::key_of(v[0], v[1], v[2]);
    format!("{},{},{}", k.0, k.1, k.2)
}

/// orientSolid: треугольники без вырожденных (по ключу), согласованный обход
/// обходом в глубину, наружу по знаку объёма
pub fn orient_solid(tris: &[Tri]) -> Vec<Tri> {
    let mut good: Vec<Tri> = Vec::new();
    let mut keys: Vec<[String; 3]> = Vec::new();
    for t in tris {
        let k = [key_str(t[0]), key_str(t[1]), key_str(t[2])];
        if k[0] != k[1] && k[1] != k[2] && k[0] != k[2] {
            good.push(*t);
            keys.push(k);
        }
    }
    let mut eidx: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    let mut edges: Vec<Vec<(usize, bool)>> = Vec::new();
    for (i, k) in keys.iter().enumerate() {
        for e in 0..3 {
            let (a, b) = (&k[e], &k[(e + 1) % 3]);
            let ek = if a < b { (a.clone(), b.clone()) } else { (b.clone(), a.clone()) };
            let n = edges.len();
            let id = *eidx.entry(ek).or_insert(n);
            if id == n {
                edges.push(Vec::new());
            }
            edges[id].push((i, a < b));
        }
    }
    let mut flip: Vec<Option<bool>> = vec![None; good.len()];
    for s in 0..good.len() {
        if flip[s].is_some() {
            continue;
        }
        flip[s] = Some(false);
        let mut stack = vec![s];
        while let Some(i) = stack.pop() {
            let k = &keys[i];
            for e in 0..3 {
                let (a, b) = (&k[e], &k[(e + 1) % 3]);
                let ek = if a < b { (a.clone(), b.clone()) } else { (b.clone(), a.clone()) };
                let fwd = (a < b) != flip[i].unwrap();
                for &(oi, ofwd) in &edges[eidx[&ek]] {
                    if oi == i || flip[oi].is_some() {
                        continue;
                    }
                    flip[oi] = Some(ofwd == fwd);
                    stack.push(oi);
                }
            }
        }
    }
    let mut out: Vec<Tri> = good.iter().zip(&flip).map(|(t, f)| if f.unwrap() { [t[0], t[2], t[1]] } else { *t }).collect();
    let mut vol = 0.0;
    for t in &out {
        vol += dot(t[0], cross(t[1], t[2])) / 6.0;
    }
    if vol < 0.0 {
        for t in out.iter_mut() {
            t.swap(1, 2);
        }
    }
    out
}

/// simplifyLoop: номера оставшихся точек (лишние — на прямой с соседями)
fn simplify_idx(loop_: &[V3], closed: bool) -> Vec<usize> {
    let mut pts: Vec<usize> = (0..loop_.len()).collect();
    let mut changed = true;
    while changed && pts.len() > 3 {
        changed = false;
        let mut i: isize = if closed { 0 } else { 1 };
        while (i as usize) < pts.len() - if closed { 0 } else { 1 } && pts.len() > 3 {
            let n = pts.len();
            let iu = i as usize;
            let (a, b, c) = (loop_[pts[(iu + n - 1) % n]], loop_[pts[iu]], loop_[pts[(iu + 1) % n]]);
            let ac = sub(c, a);
            let l2 = len_sq(ac);
            let off = if l2 < 1e-12 { 0.0 } else { length(cross(sub(b, a), ac)) / l2.sqrt() };
            if dist(a, b) < 1e-4 || off < 1e-4 {
                pts.remove(iu);
                changed = true;
                i -= 1;
            }
            i += 1;
        }
    }
    pts
}

pub fn simplify_loop(loop_: &[V3], closed: bool) -> Vec<V3> {
    simplify_idx(loop_, closed).into_iter().map(|i| loop_[i]).collect()
}

/// loopPlaneNormal (Ньюэлл); None — вырожденный контур
pub fn loop_plane_normal(l: &[V3]) -> Option<V3> {
    let mut n = [0.0; 3];
    for i in 0..l.len() {
        let (p, q) = (l[i], l[(i + 1) % l.len()]);
        n[0] += (p[1] - q[1]) * (p[2] + q[2]);
        n[1] += (p[2] - q[2]) * (p[0] + q[0]);
        n[2] += (p[0] - q[0]) * (p[1] + q[1]);
    }
    if length(n) > 1e-9 { Some(normalize(n)) } else { None }
}

/// profileFromLoop: контур без лишних точек, плоский
pub fn profile_from_loop(l: &[V3]) -> Result<Vec<V3>, String> {
    let pts = simplify_loop(l, true);
    let n = loop_plane_normal(&pts).ok_or("the selected contour is degenerate")?;
    let d0 = dot(n, pts[0]);
    if pts.iter().any(|p| (dot(n, *p) - d0).abs() > 0.05) {
        return Err("the selected contour is not flat".into());
    }
    Ok(pts)
}

/// earClip: плоский контур — уши
pub fn ear_clip(l: &[V3]) -> Vec<Tri> {
    let mut n = [0.0; 3];
    for i in 0..l.len() {
        let (p, q) = (l[i], l[(i + 1) % l.len()]);
        n[0] += (p[1] - q[1]) * (p[2] + q[2]);
        n[1] += (p[2] - q[2]) * (p[0] + q[0]);
        n[2] += (p[0] - q[0]) * (p[1] + q[1]);
    }
    if len_sq(n) < 1e-12 {
        return Vec::new();
    }
    let n = normalize(n);
    let u = perp(n);
    let v = cross(n, u);
    let xy: Vec<[f64; 2]> = l.iter().map(|p| [dot(*p, u), dot(*p, v)]).collect();
    let cr = |a: usize, b: usize, c: usize| (xy[b][0] - xy[a][0]) * (xy[c][1] - xy[a][1]) - (xy[b][1] - xy[a][1]) * (xy[c][0] - xy[a][0]);
    let mut idx: Vec<usize> = (0..l.len()).collect();
    let mut tris = Vec::new();
    let mut guard = (idx.len() * idx.len() + 10) as i64;
    while idx.len() > 3 {
        let go = guard > 0;
        guard -= 1;
        if !go {
            break;
        }
        let mut cut = false;
        let m = idx.len();
        for i in 0..m {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            if cr(a, b, c) <= 1e-9 {
                continue;
            }
            let mut ok = true;
            for &j in &idx {
                if a == j || b == j || c == j {
                    continue;
                }
                if cr(a, b, j) >= -1e-9 && cr(b, c, j) >= -1e-9 && cr(c, a, j) >= -1e-9 {
                    ok = false;
                    break;
                }
            }
            if !ok {
                continue;
            }
            tris.push([l[a], l[b], l[c]]);
            idx.remove(i);
            cut = true;
            break;
        }
        if !cut {
            break;
        }
    }
    if idx.len() == 3 {
        tris.push([l[idx[0]], l[idx[1]], l[idx[2]]]);
    }
    tris
}

/// revolveLoopTris(loop, A, dir, angleDeg, seg)
/// revolveLoopSurfs: ось (как у revolve_loop_tris) и профиль [радиус, высота от a]
/// по замкнутому контуру — для записи круглых граней; None — контур на оси
pub fn revolve_loop_rh(l: &[V3], a: V3, dir: V3, angle_deg: f64) -> Option<(V3, Vec<[f64; 2]>)> {
    let d = normalize(if angle_deg < 0.0 { scale(dir, -1.0) } else { dir });
    let hr: Vec<(f64, V3)> = l
        .iter()
        .map(|p| {
            let w = sub(*p, a);
            let h = dot(w, d);
            (h, adds(w, d, -h))
        })
        .collect();
    let e1 = hr.iter().find(|x| length(x.1) > 0.01).map(|x| normalize(x.1))?;
    let mut prof: Vec<[f64; 2]> = hr.iter().map(|(h, w)| [dot(*w, e1).max(0.0), *h]).collect();
    prof.push(prof[0]);
    Some((d, prof))
}

pub fn revolve_loop_tris(l: &[V3], a: V3, dir: V3, angle_deg: f64, seg: usize) -> Result<Vec<Tri>, String> {
    let d = normalize(if angle_deg < 0.0 { scale(dir, -1.0) } else { dir });
    let angle_deg = angle_deg.abs();
    let full = angle_deg >= 359.999;
    let ang = 0.1f64.max(360f64.min(angle_deg)) * PI / 180.0;
    let eps = 0.01;
    let hr: Vec<(f64, V3)> = l
        .iter()
        .map(|p| {
            let w = sub(*p, a);
            let h = dot(w, d);
            (h, adds(w, d, -h))
        })
        .collect();
    let e1 = hr.iter().find(|x| length(x.1) > eps).map(|x| normalize(x.1)).ok_or("the profile lies on the axis")?;
    let e2 = cross(d, e1);
    let mut prof = Vec::with_capacity(hr.len());
    for (h, w) in &hr {
        let (r, off) = (dot(*w, e1), dot(*w, e2));
        if off.abs() > 0.05 {
            return Err("the axis must lie in the plane of the profile".into());
        }
        if r < -eps {
            return Err("the profile crosses the axis — it must lie on one side of it".into());
        }
        prof.push((*h, r.max(0.0)));
    }
    let steps = 3f64.max(zc_round(3f64.max(seg as f64) * if full { 1.0 } else { ang / (2.0 * PI) })) as usize;
    let n_ring = if full { steps } else { steps + 1 };
    let pole: Vec<Option<V3>> = prof.iter().map(|&(h, r)| if r < 1e-6 { Some(adds(a, d, h)) } else { None }).collect();
    let ring: Vec<Vec<V3>> = prof
        .iter()
        .enumerate()
        .map(|(i, &(h, r))| {
            if pole[i].is_some() {
                return Vec::new();
            }
            (0..n_ring)
                .map(|j| {
                    let th = j as f64 / steps as f64 * if full { 2.0 * PI } else { ang };
                    adds(adds(adds(a, d, h), e1, r * js_cos(th)), e2, r * js_sin(th))
                })
                .collect()
        })
        .collect();
    let at = |i: usize, j: usize| -> V3 { pole[i].unwrap_or_else(|| ring[i][j]) };
    let mut tris = Vec::new();
    let m = prof.len();
    for i in 0..m {
        let i2 = (i + 1) % m;
        for j in 0..steps {
            let j2 = if full { (j + 1) % steps } else { j + 1 };
            let (pa, pb, pc, pe) = (at(i, j), at(i2, j), at(i2, j2), at(i, j2));
            // b !== c и a !== e — сравнение объектов: совпадают только у полюса
            if pole[i2].is_none() {
                tris.push([pa, pb, pc]);
            }
            if pole[i].is_none() {
                tris.push([pa, pc, pe]);
            }
        }
    }
    if !full {
        for j in [0, steps] {
            let cap: Vec<V3> = (0..m).map(|i| at(i, j)).collect();
            tris.extend(ear_clip(&cap));
        }
    }
    Ok(orient_solid(&tris))
}

fn zc_round(x: f64) -> f64 {
    crate::jsnum::js_round(x)
}

/// sweepLoopTris(loop, path, closedPath)
pub fn sweep_loop_tris(l: &[V3], path: &[V3], closed: bool) -> Result<Vec<Tri>, String> {
    let n = path.len();
    if n < 2 {
        return Err("the path needs at least 2 points".into());
    }
    let mut tt = Vec::with_capacity(n);
    let mut miter = Vec::with_capacity(n);
    let mut bend: Vec<Option<V3>> = Vec::with_capacity(n);
    for k in 0..n {
        let has_in = closed || k > 0;
        let has_out = closed || k < n - 1;
        let din = if has_in { Some(normalize(sub(path[k], path[(k + n - 1) % n]))) } else { None };
        let dout = if has_out { Some(normalize(sub(path[(k + 1) % n], path[k]))) } else { None };
        let t = match (din, dout) {
            (Some(a), Some(b)) => add(a, b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            _ => unreachable!(),
        };
        if length(t) < 1e-6 {
            return Err("the path turns back on itself".into());
        }
        let t = normalize(t);
        tt.push(t);
        if let (Some(di), Some(dout_v)) = (din, dout) {
            let c = dot(t, di);
            if c < 0.26 {
                return Err("the path has a corner sharper than 30°".into());
            }
            let b = sub(dout_v, di);
            let b = adds(b, t, -dot(b, t));
            miter.push(c);
            bend.push(if length(b) > 1e-9 { Some(normalize(b)) } else { None });
        } else {
            miter.push(1.0);
            bend.push(None);
        }
    }
    let mut rq = vec![Q::ID];
    for k in 1..n {
        let q = Q::from_unit(tt[k - 1], tt[k]).mul(rq[k - 1]);
        rq.push(q);
    }
    let rel: Vec<V3> = l.iter().map(|p| sub(*p, path[0])).collect();
    let rings: Vec<Vec<V3>> = (0..n)
        .map(|k| {
            rel.iter()
                .map(|q| {
                    let mut o = apply_q(*q, rq[k]);
                    if let Some(b) = bend[k] {
                        o = adds(o, b, dot(o, b) * (1.0 / miter[k] - 1.0));
                    }
                    add(o, path[k])
                })
                .collect()
        })
        .collect();
    let mut tris = Vec::new();
    let m = l.len();
    let last = if closed { n } else { n - 1 };
    for k in 0..last {
        let (ra, rb) = (&rings[k], &rings[(k + 1) % n]);
        for i in 0..m {
            let i2 = (i + 1) % m;
            tris.push([ra[i], ra[i2], rb[i2]]);
            tris.push([ra[i], rb[i2], rb[i]]);
        }
    }
    if !closed {
        for r in [&rings[0], &rings[n - 1]] {
            tris.extend(ear_clip(r));
        }
    }
    Ok(orient_solid(&tris))
}

/// orientPathToProfile: начало пути — у профиля
pub fn orient_path_to_profile(pts0: &[V3], closed: bool, l: &[V3]) -> Vec<V3> {
    let mut c = [0.0; 3];
    for p in l {
        c = add(c, *p);
    }
    let c = scale(c, 1.0 / l.len() as f64);
    let mut pts: Vec<V3> = pts0.to_vec();
    // объекты точек сравниваются по личности: держим номера исходных точек
    let mut ids: Vec<usize> = (0..pts.len()).collect();
    if closed {
        let mut best: Option<(usize, f64, V3, f64)> = None;
        for i in 0..pts.len() {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            let d = sub(b, a);
            let l2 = len_sq(d);
            let t = if l2 < 1e-12 { 0.0 } else { 0f64.max(1f64.min(dot(sub(c, a), d) / l2)) };
            let x = adds(a, d, t);
            let dd = dist(x, c);
            if best.is_none() || dd < best.unwrap().3 {
                best = Some((i, t, x, dd));
            }
        }
        let (bi, bt, bx, _) = best.unwrap();
        let n = pts.len();
        if bt > 1e-6 && bt < 1.0 - 1e-6 {
            pts.insert(bi + 1, bx);
            ids.insert(bi + 1, usize::MAX); // новая точка
            pts.rotate_left(bi + 1);
            ids.rotate_left(bi + 1);
        } else {
            let k = (bi + if bt >= 0.5 { 1 } else { 0 }) % n;
            pts.rotate_left(k);
            ids.rotate_left(k);
        }
    } else if dist(pts[pts.len() - 1], c) < dist(pts[0], c) {
        pts.reverse();
        ids.reverse();
    }
    let first = 0usize;
    let rest = simplify_idx(&pts, closed);
    if !rest.contains(&first) {
        let mut out = vec![pts[0]];
        out.extend(rest.iter().map(|&i| pts[i]));
        return out;
    }
    let k = rest.iter().position(|&i| i == first).unwrap();
    rest[k..].iter().chain(rest[..k].iter()).map(|&i| pts[i]).collect()
}

// ---------- loft ----------
fn loop_centroid(l: &[V3]) -> V3 {
    let mut c = [0.0; 3];
    for p in l {
        c = add(c, *p);
    }
    scale(c, 1.0 / l.len() as f64)
}
fn loop_params(l: &[V3], start: usize) -> (Vec<f64>, f64, Vec<f64>) {
    let n = l.len();
    let mut cum = vec![0.0];
    for i in 0..n {
        cum.push(cum[i] + dist(l[(start + i) % n], l[(start + i + 1) % n]));
    }
    let total = cum[n];
    let s = cum[..n].iter().map(|x| x / total).collect();
    (cum, total, s)
}
fn loop_at(l: &[V3], cum: &[f64], total: f64, s: f64, start: usize) -> V3 {
    let want = ((s % 1.0) + 1.0) % 1.0 * total;
    let n = l.len();
    let (mut lo, mut hi) = (0usize, n);
    while lo + 1 < hi {
        let mid = (lo + hi) >> 1;
        if cum[mid] <= want {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let (a, b) = (l[(start + lo) % n], l[(start + lo + 1) % n]);
    let seg = cum[lo + 1] - cum[lo];
    let t = if seg < 1e-12 { 0.0 } else { (want - cum[lo]) / seg };
    lerp(a, b, t)
}

/// loftLoopTris(loopA, loopB)
pub fn loft_loop_tris(la0: &[V3], lb0: &[V3]) -> Result<Vec<Tri>, String> {
    if la0.len() < 3 || lb0.len() < 3 {
        return Err("both profiles need at least 3 points".into());
    }
    let (ca, cb) = (loop_centroid(la0), loop_centroid(lb0));
    let axis = sub(cb, ca);
    if length(axis) < 0.05 {
        return Err("the profiles are in the same place — move one of them".into());
    }
    let axis = normalize(axis);
    let (na, nb) = (loop_plane_normal(la0), loop_plane_normal(lb0));
    let (Some(na), Some(nb)) = (na, nb) else { return Err("a profile is degenerate".into()) };
    let mut la = la0.to_vec();
    if dot(na, axis) < 0.0 {
        la.reverse();
    }
    let mut lb = lb0.to_vec();
    if dot(nb, axis) < 0.0 {
        lb.reverse();
    }
    let u = sub(la[0], ca);
    let u = adds(u, axis, -dot(u, axis));
    if length(u) < 1e-9 {
        return Err("a profile is degenerate".into());
    }
    let u = normalize(u);
    let (mut start, mut best) = (0usize, f64::NEG_INFINITY);
    for (i, p) in lb.iter().enumerate() {
        let w = sub(*p, cb);
        let w = adds(w, axis, -dot(w, axis));
        let l = length(w);
        if l < 1e-9 {
            continue;
        }
        let d = dot(w, u) / l;
        if d > best {
            best = d;
            start = i;
        }
    }
    let (pa_cum, pa_tot, pa_s) = loop_params(&la, 0);
    let (pb_cum, pb_tot, pb_s) = loop_params(&lb, start);
    // [...new Set(… Math.round(x·1e9)/1e9)].sort((x, y) => x - y)
    let mut params: Vec<f64> = Vec::new();
    for x in pa_s.iter().chain(pb_s.iter()) {
        let r = zc_round(x * 1e9) / 1e9;
        if !params.iter().any(|&p| p == r || (p.is_nan() && r.is_nan())) {
            params.push(r);
        }
    }
    params.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let ra: Vec<V3> = params.iter().map(|&s| loop_at(&la, &pa_cum, pa_tot, s, 0)).collect();
    let rb: Vec<V3> = params.iter().map(|&s| loop_at(&lb, &pb_cum, pb_tot, s, start)).collect();
    let mut tris = Vec::new();
    for i in 0..params.len() {
        let j = (i + 1) % params.len();
        tris.push([ra[i], ra[j], rb[j]]);
        tris.push([ra[i], rb[j], rb[i]]);
    }
    tris.extend(ear_clip(&ra));
    tris.extend(ear_clip(&rb));
    Ok(orient_solid(&tris))
}

// ---------- отверстие ----------
pub struct Hole {
    pub kind: String,
    pub d: f64,
    pub head: f64,
    pub head_depth: f64,
    pub angle: f64,
    pub tip: bool,
    pub through: bool,
    pub depth: f64,
    pub segments: usize,
}

/// holeProfileRH(o, e): (радиус, глубина от грани)
fn hole_profile_rh(o: &Hole, e: f64) -> Result<Vec<[f64; 2]>, String> {
    let (r, dd) = (o.d / 2.0, o.depth);
    let mut out = vec![[0.0, e]];
    if o.kind == "counterbore" {
        let (rh, hh) = (o.head / 2.0, o.head_depth);
        if !(rh > r) {
            return Err("the counterbore must be wider than the hole".into());
        }
        if !(hh > 0.0 && hh < dd) {
            return Err("the counterbore depth must be between 0 and the hole depth".into());
        }
        out.extend([[rh, e], [rh, -hh], [r, -hh]]);
    } else if o.kind == "countersink" {
        let rh = o.head / 2.0;
        // Math.max(15, Math.min(175, angle)): NaN проходит насквозь, как в JS
        let half = js_max(15.0, js_min(175.0, o.angle)) / 2.0 * PI / 180.0;
        if !(rh > r) {
            return Err("the countersink must be wider than the hole".into());
        }
        let dc = (rh - r) / js_tan(half);
        if !(dc < dd) {
            return Err("the countersink is deeper than the hole".into());
        }
        out.extend([[rh, e], [rh, 0.0], [r, -dc]]);
    } else {
        out.push([r, e]);
    }
    if o.tip {
        out.extend([[r, -dd], [0.0, -dd - r / js_tan(59.0 * PI / 180.0)]]);
    } else {
        out.extend([[r, -dd], [0.0, -dd]]);
    }
    Ok(out)
}

/// holeCutTris(P, n, o)
pub fn hole_cut_tris(p: V3, n: V3, o: &Hole, auto_segs: impl Fn(f64) -> usize) -> Result<Vec<Tri>, String> {
    let d = normalize(n);
    let (rh, seg) = hole_profile_seg(o, auto_segs)?;
    let u = perp(d);
    let l: Vec<V3> = rh.iter().map(|&[r, h]| adds(adds(p, u, r), d, h)).collect();
    revolve_loop_tris(&l, p, d, 360.0, seg)
}

/// holeProfileSeg(o): профиль (радиус, высота вдоль нормали) и число сегментов
pub fn hole_profile_seg(o: &Hole, auto_segs: impl Fn(f64) -> usize) -> Result<(Vec<[f64; 2]>, usize), String> {
    let e = 0.1 + if o.through { 0.4 } else { 0.0 };
    let rh = hole_profile_rh(o, e)?;
    let seg = if o.segments > 0 { o.segments } else { auto_segs((o.d / 2.0).max(if o.kind == "simple" { 0.0 } else { o.head / 2.0 })) };
    Ok((rh, seg))
}

/// holeThroughDepth(P, n): до выхода из габарита тела и запас
pub fn hole_through_depth(mesh: &[f32], p: V3, n: V3) -> f64 {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in mesh.chunks_exact(3) {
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
    let (c, size) = if hi[0] < lo[0] { ([0.0; 3], [0.0; 3]) } else { (scale(add(lo, hi), 0.5), sub(hi, lo)) };
    let r = length(size) / 2.0 + 1.0;
    1f64.max(r + dot(sub(c, p), scale(n, -1.0)) + 1.0)
}

/// нормаль треугольника t (triNormalAt)
pub fn tri_normal(mesh: &[f32], t: usize) -> V3 {
    let v = |o: usize| [mesh[o] as f64, mesh[o + 1] as f64, mesh[o + 2] as f64];
    normalize(cross(sub(v(t * 9 + 3), v(t * 9)), sub(v(t * 9 + 6), v(t * 9))))
}

/// THREE.Triangle.closestPointToPoint
fn closest_point(a: V3, b: V3, c: V3, p: V3) -> V3 {
    let (he, ge, ke) = (sub(b, a), sub(c, a), sub(p, a));
    let (o, l) = (dot(he, ke), dot(ge, ke));
    if o <= 0.0 && l <= 0.0 {
        return a;
    }
    let ve = sub(p, b);
    let (cc, h) = (dot(he, ve), dot(ge, ve));
    if cc >= 0.0 && h <= cc {
        return b;
    }
    let u = o * h - cc * l;
    if u <= 0.0 && o >= 0.0 && cc <= 0.0 {
        return adds(a, he, o / (o - cc));
    }
    let we = sub(p, c);
    let (d, pp) = (dot(he, we), dot(ge, we));
    if pp >= 0.0 && d <= pp {
        return c;
    }
    let m = d * l - o * pp;
    if m <= 0.0 && l >= 0.0 && pp <= 0.0 {
        return adds(a, ge, l / (l - pp));
    }
    let f = cc * pp - d * h;
    if f <= 0.0 && h - cc >= 0.0 && d - pp >= 0.0 {
        let ue = sub(c, b);
        return adds(b, ue, (h - cc) / (h - cc + (d - pp)));
    }
    let g = 1.0 / (f + m + u);
    adds(adds(a, he, m * g), ge, u * g)
}

/// габарит треугольника (9 чисел) дальше r от точки хотя бы по одной оси
pub fn box_apart(t: &[f32], p: V3, r: f64) -> bool {
    (0..3).any(|k| {
        let (a, b, c) = (t[k] as f64, t[k + 3] as f64, t[k + 6] as f64);
        (a > p[k] + r && b > p[k] + r && c > p[k] + r) || (a < p[k] - r && b < p[k] - r && c < p[k] - r)
    })
}

/// zcFaceAt(P, normal): треугольник под точкой (до 0.05 мм); -1 — нет
pub fn face_at(mesh: &[f32], p: V3, normal: Option<V3>) -> Option<usize> {
    face_among(mesh, &mut (0..mesh.len() / 9), p, normal)
}
/// то же среди данных треугольников (по возрастанию номера)
pub fn face_among(mesh: &[f32], tris: &mut dyn Iterator<Item = usize>, p: V3, normal: Option<V3>) -> Option<usize> {
    let mut best = None;
    let mut best_d = 0.05;
    for t in tris {
        let v = |o: usize| [mesh[o] as f64, mesh[o + 1] as f64, mesh[o + 2] as f64];
        // далёкий треугольник виден по габариту: точное расстояние не считаем
        if box_apart(&mesh[t * 9..t * 9 + 9], p, best_d + 1e-3) {
            continue;
        }
        let (a, b, c) = (v(t * 9), v(t * 9 + 3), v(t * 9 + 6));
        if 0.5 * length(cross(sub(c, b), sub(a, b))) < 1e-6 {
            continue;
        }
        let q = closest_point(a, b, c, p);
        let d = dist(q, p);
        if d > best_d {
            continue;
        }
        if let Some(nn) = normal {
            if dot(tri_normal(mesh, t), nn) < 0.99 {
                continue;
            }
        }
        best = Some(t);
        best_d = d;
    }
    best
}

#[cfg(test)]
mod box_tests {
    use super::*;
    /// отсев по габариту не теряет ни одного треугольника, до которого
    /// меньше r, и короткий луч по куску сетки видит то же, что по всей
    #[test]
    fn far_triangles_are_skipped_without_losing_near_ones() {
        let mut s = 1u32;
        let mut rnd = |a: f64| {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            (s >> 8) as f64 / (1u32 << 24) as f64 * a
        };
        let mut mesh: Vec<f32> = Vec::new();
        for _ in 0..4000 {
            let c = [rnd(20.0), rnd(20.0), rnd(20.0)];
            for _ in 0..3 {
                mesh.extend(c.iter().map(|&x| (x + rnd(3.0)) as f32));
            }
        }
        let probe = crate::face::Probe::new(&mesh);
        let (mut skipped, mut hit) = (0, 0);
        for _ in 0..1500 {
            let p = [rnd(22.0), rnd(22.0), rnd(22.0)];
            for t in mesh.chunks_exact(9) {
                let v = |o: usize| [t[o] as f64, t[o + 1] as f64, t[o + 2] as f64];
                if box_apart(t, p, 0.5) {
                    skipped += 1;
                    assert!(dist(closest_point(v(0), v(3), v(6), p), p) > 0.5);
                }
            }
            let dir = normalize([rnd(2.0) - 1.0, rnd(2.0) - 1.0, rnd(2.0) - 1.0]);
            let far = |h: Vec<(f64, usize)>| h.into_iter().filter(|x| x.0 <= 0.5).collect::<Vec<_>>();
            let all = far(probe.hits(p, dir, f64::INFINITY, true));
            hit += all.len();
            assert_eq!(probe.hits(p, dir, 0.5, true), all);
            assert_eq!(probe.hits_among(&mut probe.near(p, 2.0).into_iter(), p, dir, 0.5, true), all);
        }
        assert!(skipped > 1_000_000 && hit > 50, "{skipped} {hit}");
    }
}
