//! `tidySlivers` из geom.js целиком: сварка микрорёбер (`weldTinyEdges`),
//! схлопывание коротких рёбер (`collapseShortEdges` с замком линий
//! `guideLock`), переворот игл (`flipNeedles`), проверки по объёму
//! (`meshVolumeOf`) и по рёбрам (`openEdgeCount`, `nonManifoldEdgeCount`).
//! Бит в бит с JS: тот же порядок перебора, те же пороги, f64 из f32.

use crate::chord::kstr;
use crate::afterbool::folded_edge_count;
use crate::{cleanup_mesh, js_hypot3, key_of, FxMap};

type V3 = [f64; 3];
type K = (i64, i64, i64);

#[inline]
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
#[inline]
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
fn len(a: V3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
#[inline]
fn len_sq(a: V3) -> f64 {
    a[0] * a[0] + a[1] * a[1] + a[2] * a[2]
}
#[inline]
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a < b { a } else { b }
}
#[inline]
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if a > b { a } else { b }
}
#[inline]
fn hyp(a: V3) -> f64 {
    js_hypot3(a[0], a[1], a[2])
}

/// Вершины сетки по ключам: номер ключа в порядке первого появления и точка
/// первого появления (как `P` в JS), ключ каждого угла треугольника
struct Keyed {
    key_at: Vec<u32>,
    p: Vec<V3>,
}
impl Keyed {
    fn key(&self, i: u32) -> K {
        let p = self.p[i as usize];
        key_of(p[0], p[1], p[2])
    }
}
fn keyed(pos: &[f32]) -> Keyed {
    let (key_at, nv) = crate::cracks::corner_ids(pos);
    let mut p: Vec<V3> = Vec::with_capacity(nv);
    // номера — в порядке первого появления
    for (i, &k) in key_at.iter().enumerate() {
        if k as usize == p.len() {
            p.push([pos[i * 3] as f64, pos[i * 3 + 1] as f64, pos[i * 3 + 2] as f64]);
        }
    }
    Keyed { key_at, p }
}
fn emit(out: &mut Vec<f32>, p: V3) {
    out.push(p[0] as f32);
    out.push(p[1] as f32);
    out.push(p[2] as f32);
}

// ---------- подсчёты ----------

/// `openEdgeCount` + `nonManifoldEdgeCount`: открытые рёбра считаются без
/// вырожденных треугольников, немногообразные — по всем
pub(crate) fn bad_edges(pos: &[f32]) -> usize {
    let (open, over) = crate::cracks::edge_defects(pos);
    open + over
}

/// `meshVolumeOf`: знаковый объём, сумма в том же порядке
pub(crate) fn volume(a: &[f32]) -> f64 {
    let mut v = 0.0f64;
    for t in a.chunks_exact(9) {
        let f = |j: usize| t[j] as f64;
        v += (f(0) * (f(4) * f(8) - f(5) * f(7)) - f(1) * (f(3) * f(8) - f(5) * f(6))
            + f(2) * (f(3) * f(7) - f(4) * f(6)))
            / 6.0;
    }
    v
}

// ---------- замок линий ----------

/// `guideLock`: конец линии и точку-якорь не двигаем, точку на линии — только
/// в другую точку той же линии
pub struct Lock {
    ends: FxMap<K, Vec<V3>>,
    segs: FxMap<K, Vec<usize>>,
    guides: Vec<(V3, V3)>,
}
const LC: f64 = 0.05;
const SC: f64 = 2.0;
const LTOL: f64 = 2e-3;
impl Lock {
    pub fn new(guides: Vec<(V3, V3)>, anchors: &[V3]) -> Lock {
        let ck = |p: V3| ((p[0] / LC).floor() as i64, (p[1] / LC).floor() as i64, (p[2] / LC).floor() as i64);
        let mut ends: FxMap<K, Vec<V3>> = FxMap::default();
        for &(a, b) in &guides {
            ends.entry(ck(a)).or_default().push(a);
            ends.entry(ck(b)).or_default().push(b);
        }
        for &a in anchors {
            ends.entry(ck(a)).or_default().push(a);
        }
        let mut segs: FxMap<K, Vec<usize>> = FxMap::default();
        if !ends.is_empty() {
            for (gi, &(a, b)) in guides.iter().enumerate() {
                let lo: [i64; 3] = std::array::from_fn(|i| ((a[i].min(b[i]) - 0.01) / SC).floor() as i64);
                let hi: [i64; 3] = std::array::from_fn(|i| ((a[i].max(b[i]) + 0.01) / SC).floor() as i64);
                if (hi[0] - lo[0] + 1) * (hi[1] - lo[1] + 1) * (hi[2] - lo[2] + 1) > 4096 {
                    continue; // огромная линия — не держим
                }
                for x in lo[0]..=hi[0] {
                    for y in lo[1]..=hi[1] {
                        for z in lo[2]..=hi[2] {
                            segs.entry((x, y, z)).or_default().push(gi);
                        }
                    }
                }
            }
        }
        Lock { ends, segs, guides }
    }
    fn is_end(&self, p: V3) -> bool {
        self.end_dist(p) < LTOL
    }
    /// расстояние до ближайшего конца линии (точки-якоря), если оно < LTOL;
    /// иначе бесконечность
    fn end_dist(&self, p: V3) -> f64 {
        let r = |i: usize| (((p[i] - LTOL) / LC).floor() as i64, ((p[i] + LTOL) / LC).floor() as i64);
        let ((x0, x1), (y0, y1), (z0, z1)) = (r(0), r(1), r(2));
        let mut best = f64::INFINITY;
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    if let Some(l) = self.ends.get(&(x, y, z)) {
                        for q in l {
                            let d = js_hypot3(q[0] - p[0], q[1] - p[1], q[2] - p[2]);
                            if d < LTOL && d < best {
                                best = d;
                            }
                        }
                    }
                }
            }
        }
        best
    }
    fn d_seg(&self, gi: usize, p: V3) -> f64 {
        let (a, b) = self.guides[gi];
        let (dx, dy, dz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
        let l2 = dx * dx + dy * dy + dz * dz;
        let t = if l2 > 1e-18 {
            js_max(0.0, js_min(1.0, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy + (p[2] - a[2]) * dz) / l2))
        } else {
            0.0
        };
        js_hypot3(a[0] + dx * t - p[0], a[1] + dy * t - p[1], a[2] + dz * t - p[2])
    }
    fn can_move(&self, p: V3, q: V3) -> bool {
        if self.ends.is_empty() {
            return true;
        }
        if self.is_end(p) {
            return false;
        }
        let sk = ((p[0] / SC).floor() as i64, (p[1] / SC).floor() as i64, (p[2] / SC).floor() as i64);
        if let Some(l) = self.segs.get(&sk) {
            for &gi in l {
                if self.d_seg(gi, p) < LTOL && self.d_seg(gi, q) >= LTOL {
                    return false;
                }
            }
        }
        true
    }
}

// ---------- weldTinyEdges ----------

pub fn weld_tiny_edges(pos: &[f32], max_len: f64) -> Option<Vec<f32>> {
    weld_tiny_edges_locked(pos, max_len, None)
}

/// `weldTinyEdges(pos, maxLen, lock)`: с замком линий конец линии не уходит —
/// к нему переезжает соседняя точка, а не он к ней. Замок выбирает только
/// направление, ребро сваривается всегда (иначе микрорёбра давали рёбра на
/// три грани). Заперты обе (кучка точек в 0.002 мм от одного угла — текст
/// 8 мм) — остаётся та, что ближе к концу линии, при равенстве — b.
/// Без замка (и без линий) — как прежде: корень a к b.
/// Угол засечки «I» (16 мм на плитке) сваривался с точкой хорды на стволе в
/// 0.007 мм и уезжал с линии — засечка выделялась отдельно от ствола
pub fn weld_tiny_edges_locked(pos: &[f32], max_len: f64, lock: Option<&Lock>) -> Option<Vec<f32>> {
    let nt = pos.len() / 9;
    let m = keyed(pos);
    let mut par: Vec<u32> = (0..m.p.len() as u32).collect();
    fn find(par: &mut [u32], mut k: u32) -> u32 {
        while par[k as usize] != k {
            par[k as usize] = par[par[k as usize] as usize];
            k = par[k as usize];
        }
        k
    }
    // звезда вершины: треугольники с ней (по возрастанию номера)
    // — только когда нашлось что сваривать: обычно коротких рёбер нет
    let star = std::cell::OnceCell::new();
    let star = |k: u32| star.get_or_init(|| crate::cracks::Half::new(nt * 3, m.p.len(), |c| m.key_at[c] as usize)).from(k as usize);
    // изменение объёма (×6), если вершину k перенести в q
    let star_dv = |k: u32, q: V3| -> f64 {
        let mut dv = 0.0;
        for &(_, t) in star(k) {
            let v = |j: usize| m.p[m.key_at[t as usize * 3 + j] as usize];
            let (p0, p1, p2) = (v(0), v(1), v(2));
            let r = |j: usize, p: V3| if m.key_at[t as usize * 3 + j] == k { q } else { p };
            dv += det(r(0, p0), r(1, p1), r(2, p2)) - det(p0, p1, p2);
        }
        dv
    };
    // двигать ту, чей перенос меньше меняет объём: точка на хорде дуги уходит
    // вдоль хорды в вершину дуги, а не вершина дуги — с дуги (торец
    // скругления полки: −0.26 мм³). Почти равно — как прежде, a к b
    let keep_a_by_volume = |ra: u32, rb: u32| -> bool {
        let (pa, pb) = (m.p[ra as usize], m.p[rb as usize]);
        star_dv(rb, pa).abs() + 1e-9 < star_dv(ra, pb).abs()
    };
    let mut welds = 0;
    for t in 0..nt {
        for e in 0..3 {
            let (a, b) = (m.key_at[t * 3 + e], m.key_at[t * 3 + (e + 1) % 3]);
            if a == b {
                continue;
            }
            if hyp(sub(m.p[a as usize], m.p[b as usize])) > max_len {
                continue;
            }
            let (ra, rb) = (find(&mut par, a), find(&mut par, b));
            if ra != rb {
                match lock {
                    None => {
                        if keep_a_by_volume(ra, rb) {
                            par[rb as usize] = ra;
                        } else {
                            par[ra as usize] = rb;
                        }
                    }
                    Some(l) => {
                        let (pa, pb) = (m.p[ra as usize], m.p[rb as usize]);
                        let (ma, mb) = (l.can_move(pa, pb), l.can_move(pb, pa));
                        let keep_a = if !ma && !mb {
                            l.end_dist(pa) < l.end_dist(pb)
                        } else if ma && mb {
                            keep_a_by_volume(ra, rb)
                        } else {
                            !ma && mb
                        };
                        if keep_a {
                            par[rb as usize] = ra;
                        } else {
                            par[ra as usize] = rb;
                        }
                    }
                }
                welds += 1;
            }
        }
    }
    if welds == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(pos.len());
    for t in 0..nt {
        let k: [u32; 3] = std::array::from_fn(|j| find(&mut par, m.key_at[t * 3 + j]));
        if k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
            continue;
        }
        for kk in k {
            emit(&mut out, m.p[kk as usize]);
        }
    }
    Some(out)
}

// ---------- collapseShortEdges ----------

#[inline]
fn det(p: V3, q: V3, r: V3) -> f64 {
    p[0] * (q[1] * r[2] - q[2] * r[1]) - p[1] * (q[0] * r[2] - q[2] * r[0]) + p[2] * (q[0] * r[1] - q[1] * r[0])
}

/// Сетка правится на месте: номера вершин — с первого прохода, треугольники
/// идут в прежнем порядке, выпавшие вычёркиваются. Прежде каждый проход
/// собирал сетку заново из чисел (ключи — хеш на 3·nt углов, рёбра — ещё
/// хеш) и выписывал её обратно. Номера вершин на результат не влияют: от них
/// зависит только порядок внутри множеств, а порядок рёбер и треугольников —
/// прежний (рёбра — по первому появлению), так что выход тот же бит в бит
pub fn collapse_short_edges(pos: &[f32], max_len: f64, max_passes: usize, max_dv: f64, lock: &Lock) -> Option<Vec<f32>> {
    let m = keyed(pos);
    let nv = m.p.len();
    let p = &m.p;
    let mut tris: Vec<[u32; 3]> = m.key_at.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let mut changed = false;
    let mut ta_off = vec![0u32; nv + 1];
    let mut ta_buf: Vec<u32> = Vec::new();
    let mut fill: Vec<u32> = vec![0; nv];
    let mut map: Vec<u32> = vec![u32::MAX; nv];
    let mut touched = vec![false; nv];
    // грубый отсев по квадрату длины; точная проверка — как прежде, hypot
    let lim2 = max_len * max_len * 1.001;
    let (mut na, mut nbb): (Vec<u32>, Vec<u32>) = (Vec::new(), Vec::new());
    for _pass in 0..max_passes {
        // треугольники при вершине — по возрастанию номера, без повторов
        ta_off.fill(0);
        for k in &tris {
            ta_off[k[0] as usize + 1] += 1;
            if k[1] != k[0] {
                ta_off[k[1] as usize + 1] += 1;
            }
            if k[2] != k[0] && k[2] != k[1] {
                ta_off[k[2] as usize + 1] += 1;
            }
        }
        for v in 0..nv {
            ta_off[v + 1] += ta_off[v];
        }
        ta_buf.clear();
        ta_buf.resize(ta_off[nv] as usize, 0);
        fill.copy_from_slice(&ta_off[..nv]);
        for (t, k) in tris.iter().enumerate() {
            for j in 0..3 {
                let x = k[j] as usize;
                if (j == 1 && k[0] == k[1]) || (j == 2 && (k[0] == k[2] || k[1] == k[2])) {
                    continue;
                }
                ta_buf[fill[x] as usize] = t as u32;
                fill[x] += 1;
            }
        }
        let tri_at = |v: u32| -> &[u32] { &ta_buf[ta_off[v as usize] as usize..ta_off[v as usize + 1] as usize] };
        let tris_r = &tris;
        // соседи вершины — отсортированы, без повторов
        let nbrs = |v: u32, out: &mut Vec<u32>| {
            out.clear();
            for &t in tri_at(v) {
                for x in tris_r[t as usize] {
                    if x != v {
                        out.push(x);
                    }
                }
            }
            out.sort_unstable();
            out.dedup();
        };
        let opp = |k: &[u32; 3], a: u32| -> (V3, V3) {
            let i = k.iter().position(|&x| x == a).unwrap();
            (p[k[(i + 1) % 3] as usize], p[k[(i + 2) % 3] as usize])
        };
        let move_vol = |a: u32, b: u32| -> f64 {
            let (pa, pb) = (p[a as usize], p[b as usize]);
            let mut dv = 0.0f64;
            for &t in tri_at(a) {
                let (q, r) = opp(&tris_r[t as usize], a);
                dv += (det(pb, q, r) - det(pa, q, r)) / 6.0;
            }
            dv.abs()
        };
        let collapse_flips = |a: u32, b: u32| -> bool {
            let (pa, pb) = (p[a as usize], p[b as usize]);
            for &t in tri_at(a) {
                let k = tris_r[t as usize];
                if k.contains(&b) {
                    continue;
                }
                let (q, r) = opp(&k, a);
                let nrm = |p0: V3| cross(sub(q, p0), sub(r, p0));
                let (n0, n1) = (nrm(pa), nrm(pb));
                let (l0, l1) = (hyp(n0), hyp(n1));
                if l0 < 2e-4 {
                    continue;
                }
                if l1 < 1e-12 {
                    return true;
                }
                if (n0[0] * n1[0] + n0[1] * n1[1] + n0[2] * n1[2]) / (l0 * l1) < 0.5 {
                    return true;
                }
                let off = ((pb[0] - pa[0]) * n0[0] + (pb[1] - pa[1]) * n0[1] + (pb[2] - pa[2]) * n0[2]) / l0;
                if off.abs() > 0.002 {
                    return true;
                }
            }
            false
        };
        // число треугольников ребра x–y
        let ecount = |x: u32, y: u32| tri_at(x).iter().filter(|&&t| tris_r[t as usize].contains(&y)).count();
        // короткие рёбра в порядке первого появления; a — меньший ключ как
        // СТРОКА (так их разбирает JS), это важно только при равных объёмах
        struct Cand {
            a: u32,
            b: u32,
            l: f64,
        }
        let mut cand: Vec<Cand> = Vec::new();
        for (t, k) in tris.iter().enumerate() {
            for e in 0..3 {
                let (x, y) = (k[e], k[(e + 1) % 3]);
                if x == y {
                    continue;
                }
                let (pa, pb) = (p[x as usize], p[y as usize]);
                let d = sub(pa, pb);
                if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] > lim2 {
                    continue;
                }
                let l = hyp(d);
                if l > max_len {
                    continue;
                }
                // ребро уже встречалось — в раннем треугольнике или раньше в этом
                let first = tri_at(x).iter().find(|&&u| tris_r[u as usize].contains(&y)).copied();
                if first != Some(t as u32) || (0..e).any(|f| {
                    let (u, w) = (k[f], k[(f + 1) % 3]);
                    (u == x && w == y) || (u == y && w == x)
                }) {
                    continue;
                }
                let (va, vb) = (move_vol(x, y), move_vol(y, x));
                let ok_a = lock.can_move(pa, pb) && va <= max_dv;
                let ok_b = lock.can_move(pb, pa) && vb <= max_dv;
                if !ok_a && !ok_b {
                    continue;
                }
                let x_first = kstr(&m.key(x)) < kstr(&m.key(y));
                let (a, b, ok_a, ok_b, va, vb) = if x_first {
                    (x, y, ok_a, ok_b, va, vb)
                } else {
                    (y, x, ok_b, ok_a, vb, va)
                };
                let keep_b = ok_a && (!ok_b || va <= vb);
                cand.push(Cand { a: if keep_b { a } else { b }, b: if keep_b { b } else { a }, l });
            }
        }
        if cand.is_empty() {
            break;
        }
        cand.sort_by(|x, y| x.l.partial_cmp(&y.l).unwrap_or(std::cmp::Ordering::Equal));
        let mut mapped: Vec<u32> = Vec::new();
        for c in &cand {
            let (a, b) = (c.a as usize, c.b as usize);
            if touched[a] || touched[b] {
                continue;
            }
            nbrs(c.a, &mut na);
            nbrs(c.b, &mut nbb);
            let mut common = 0;
            let (mut i, mut j) = (0, 0);
            while i < na.len() && j < nbb.len() {
                if na[i] == nbb[j] {
                    common += 1;
                    i += 1;
                    j += 1;
                } else if na[i] < nbb[j] {
                    i += 1;
                } else {
                    j += 1;
                }
            }
            if common != ecount(c.a, c.b) {
                continue;
            }
            if collapse_flips(c.a, c.b) {
                continue;
            }
            map[a] = c.b;
            mapped.push(c.a);
            touched[a] = true;
            touched[b] = true;
            for &k in na.iter().chain(nbb.iter()) {
                touched[k as usize] = true;
            }
        }
        if mapped.is_empty() {
            break;
        }
        tris.retain_mut(|k| {
            for x in k.iter_mut() {
                let mm = map[*x as usize];
                if mm != u32::MAX {
                    *x = mm;
                }
            }
            !(k[0] == k[1] || k[1] == k[2] || k[0] == k[2])
        });
        for a in mapped {
            map[a as usize] = u32::MAX;
        }
        touched.fill(false);
        changed = true;
    }
    if !changed {
        return None;
    }
    let mut out = Vec::with_capacity(tris.len() * 9);
    for k in &tris {
        for &kk in k {
            emit(&mut out, p[kk as usize]);
        }
    }
    Some(out)
}

// ---------- flipNeedles ----------

/// Как и схлопывание — на месте: позиции вершин не меняются, у треугольника
/// длинное ребро и высота считаются один раз, новые идут в конец списка
pub fn flip_needles(pos: &[f32], h_max: f64, max_passes: usize) -> Option<Vec<f32>> {
    flip_needles_in(pos, h_max, max_passes, None)
}

/// `flipFoldNeedles(pos)` — восьмая свеча лестницы (заход 70): переворот
/// длинного ребра только у игл (высота < 0.01 мм), которые сами входят в пару
/// загиба, один проход. Вершина на ребре стыка двух граней, округлённая до
/// сетки 0.001 мм, выходит за прямую стыка на доли микрона, и игла вдоль
/// стыка выворачивается навстречу соседу по грани (final --seed 16
/// --first 11: две такие иглы, 3 загиба). `flip_needles` по всей сетке
/// переворачивает и чужие иглы — там 43 загиба вместо 3
pub fn flip_fold_needles(pos: &[f32]) -> Option<Vec<f32>> {
    let only = crate::afterbool::fold_tris(pos);
    if !only.iter().any(|&x| x) {
        return None;
    }
    flip_needles_in(pos, 0.01, 1, Some(&only))
}

fn flip_needles_in(pos: &[f32], h_max: f64, max_passes: usize, only: Option<&[bool]>) -> Option<Vec<f32>> {
    let m = keyed(pos);
    let p = &m.p;
    let nv = p.len();
    let mut tris: Vec<[u32; 3]> = m.key_at.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let cr = |a: u32, b: u32, c: u32| {
        let pa = p[a as usize];
        cross(sub(p[b as usize], pa), sub(p[c as usize], pa))
    };
    // (a, b, v, L)
    let longest = |k: [u32; 3]| -> (u32, u32, u32, f64) {
        let mut best: Option<(u32, u32, u32, f64)> = None;
        for j in 0..3 {
            let (a, b) = (k[j], k[(j + 1) % 3]);
            let l = len(sub(p[a as usize], p[b as usize]));
            if best.is_none() || l > best.unwrap().3 {
                best = Some((a, b, k[(j + 2) % 3], l));
            }
        }
        best.unwrap()
    };
    let height = |b: (u32, u32, u32, f64)| len(cr(b.0, b.1, b.2)) / b.3;
    // щепка ли треугольник: (a, b, v, h) при h < h_max
    let needle = |k: [u32; 3]| -> Option<(u32, u32, u32, f64)> {
        if k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
            return None;
        }
        let b = longest(k);
        let h = height(b);
        if h < h_max { Some((b.0, b.1, b.2, h)) } else { None }
    };
    let mut nd: Vec<Option<(u32, u32, u32, f64)>> = tris.iter().enumerate().map(|(t, &k)| if only.is_none_or(|o| o[t]) { needle(k) } else { None }).collect();
    let mut changed = false;
    let mut off = vec![0u32; nv + 1];
    let mut fill: Vec<u32> = vec![0; nv];
    let mut out_e: Vec<(u32, u32)> = Vec::new();
    let mut busy = vec![false; nv];
    for _pass in 0..max_passes {
        let nt = tris.len();
        // направленное ребро -> треугольник (последний, как Map.set в JS):
        // списки исходящих рёбер по вершинам, по возрастанию t
        off.fill(0);
        for k in &tris {
            for &x in k {
                off[x as usize + 1] += 1;
            }
        }
        for v in 0..nv {
            off[v + 1] += off[v];
        }
        out_e.clear();
        out_e.resize(off[nv] as usize, (0, 0));
        fill.copy_from_slice(&off[..nv]);
        for (t, k) in tris.iter().enumerate() {
            for j in 0..3 {
                let a = k[j] as usize;
                out_e[fill[a] as usize] = (k[(j + 1) % 3], t as u32);
                fill[a] += 1;
            }
        }
        let e_get = |a: u32, b: u32| -> Option<u32> {
            out_e[off[a as usize] as usize..off[a as usize + 1] as usize].iter().rev().find(|x| x.0 == b).map(|x| x.1)
        };
        struct C {
            a: u32,
            b: u32,
            v: u32,
            h: f64,
            t: usize,
        }
        let mut cand: Vec<C> = Vec::new();
        for (t, n) in nd.iter().enumerate() {
            if let Some((a, b, v, h)) = *n {
                cand.push(C { a, b, v, h, t });
            }
        }
        if cand.is_empty() {
            break;
        }
        cand.sort_by(|x, y| x.h.partial_cmp(&y.h).unwrap_or(std::cmp::Ordering::Equal));
        let mut gone = vec![false; nt];
        let mut add: Vec<[u32; 3]> = Vec::new();
        for c in &cand {
            if gone[c.t] || busy[c.a as usize] || busy[c.b as usize] || busy[c.v as usize] {
                continue;
            }
            let pa = p[c.a as usize];
            let ab = sub(p[c.b as usize], pa);
            let s = dot(sub(p[c.v as usize], pa), ab) / len_sq(ab);
            if !(s > 1e-4 && s < 1.0 - 1e-4) {
                continue;
            }
            let Some(u) = e_get(c.b, c.a) else { continue };
            let u = u as usize;
            if gone[u] {
                continue;
            }
            let Some(&w) = tris[u].iter().find(|&&x| x != c.a && x != c.b) else { continue };
            if w == c.v || busy[w as usize] || e_get(c.v, w).is_some() || e_get(w, c.v).is_some() {
                continue;
            }
            let nu = cr(c.b, c.a, w);
            if len_sq(nu) < 1e-18 {
                continue;
            }
            if dot(cr(c.v, c.a, w), nu) <= 0.0 || dot(cr(c.v, w, c.b), nu) <= 0.0 {
                continue;
            }
            let h1 = height(longest([c.v, c.a, w]));
            let h2 = height(longest([c.v, w, c.b]));
            if js_min(h1, h2) <= c.h {
                continue;
            }
            gone[c.t] = true;
            gone[u] = true;
            for x in [c.a, c.b, c.v, w] {
                busy[x as usize] = true;
            }
            add.push([c.v, c.a, w]);
            add.push([c.v, w, c.b]);
        }
        if add.is_empty() {
            break;
        }
        let mut t = 0;
        tris.retain(|_| {
            t += 1;
            !gone[t - 1]
        });
        let mut t = 0;
        nd.retain(|_| {
            t += 1;
            !gone[t - 1]
        });
        for k in add {
            nd.push(needle(k));
            tris.push(k);
        }
        busy.fill(false);
        changed = true;
    }
    if !changed {
        return None;
    }
    let mut out = Vec::with_capacity(tris.len() * 9);
    for k in &tris {
        for &kk in k {
            emit(&mut out, p[kk as usize]);
        }
    }
    Some(out)
}

// ---------- retileFlat ----------

/// Плоская грань после булевой замощена веером: из одной дальней вершины к
/// каждому отрезку круга идёт игла в десятки мм длиной и в микроны толщиной.
/// `flip_needles` её не берёт: сосед через длинное ребро — такая же игла.
/// Здесь диагонали переставляются по Делоне (сумма углов напротив ребра
/// больше 180°) внутри плоского куска вокруг каждой щепки тоньше `h_max`;
/// вершины и край куска на месте, куски без щепок не трогаются. Плоский —
/// все четыре вершины пары ближе 0.5 мкм к плоскости большего треугольника.
/// Только у команд с файлами (`mesh_boolean`, `mesh_repair`), двойника в JS
/// нет. `None` — щепок нет или их не стало меньше
pub fn retile_flat(pos: &[f32], h_max: f64) -> Option<Vec<f32>> {
    const FLAT: f64 = 5e-4;
    let flat = retile(pos, h_max, FLAT, false);
    let round = retile(flat.as_deref().unwrap_or(pos), h_max, h_max, true);
    round.or(flat)
}

/// `near` — второй заход, для кривых граней (край инструмента почти касается
/// сферы): допуск плоскости `tol` больше, зато переставляются только пары,
/// где есть щепка
fn retile(pos: &[f32], h_max: f64, tol: f64, near: bool) -> Option<Vec<f32>> {
    let m = keyed(pos);
    let p = &m.p;
    let mut tris: Vec<[u32; 3]> = m.key_at.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let at = |i: u32| p[i as usize];
    let cr = |a: u32, b: u32, c: u32| cross(sub(at(b), at(a)), sub(at(c), at(a)));
    let thin = |k: &[u32; 3]| {
        let l = (0..3).map(|j| len(sub(at(k[j]), at(k[(j + 1) % 3])))).fold(0.0, f64::max);
        l > 0.0 && len(cr(k[0], k[1], k[2])) / l < h_max
    };
    let seeds: Vec<usize> = (0..tris.len()).filter(|&t| thin(&tris[t])).collect();
    if seeds.is_empty() {
        return None;
    }
    let mut edge: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
    for (t, k) in tris.iter().enumerate() {
        for j in 0..3 {
            if edge.insert((k[j], k[(j + 1) % 3]), t).is_some() {
                return None; // ребро на три грани — замощать нечего
            }
        }
    }
    let third = |k: &[u32; 3], a: u32, b: u32| k.iter().copied().find(|&x| x != a && x != b);
    // нормаль большего из пары через ребро a–b, если пара плоская
    let flat = |t: &[u32; 3], u: &[u32; 3], v: u32, w: u32| -> Option<V3> {
        let (nt, nu) = (cr(t[0], t[1], t[2]), cr(u[0], u[1], u[2]));
        let (n, o, x) = if len_sq(nt) >= len_sq(nu) { (nt, t[0], w) } else { (nu, u[0], v) };
        let l = len(n);
        if l < 1e-9 || dot(sub(at(x), at(o)), n).abs() / l > tol {
            return None;
        }
        Some([n[0] / l, n[1] / l, n[2] / l])
    };
    let mut seen = vec![false; tris.len()];
    let mut queue: std::collections::VecDeque<(u32, u32)> = std::collections::VecDeque::new();
    let mut stack = seeds.clone();
    seeds.iter().for_each(|&t| seen[t] = true);
    while let Some(t) = stack.pop() {
        let k = tris[t];
        for j in 0..3 {
            let (a, b) = (k[j], k[(j + 1) % 3]);
            let Some(&u) = edge.get(&(b, a)) else { continue };
            let (Some(v), Some(w)) = (third(&k, a, b), third(&tris[u], a, b)) else { continue };
            if flat(&k, &tris[u], v, w).is_none() {
                continue;
            }
            queue.push_back((a, b));
            if !near && !seen[u] {
                seen[u] = true;
                stack.push(u);
            }
        }
    }
    // каждая перестановка уменьшает сумму описанных кругов — запас на округление
    let mut left = queue.len() * 40;
    let mut changed = false;
    while let Some((a, b)) = queue.pop_front() {
        if left == 0 {
            break;
        }
        left -= 1;
        let (Some(&t), Some(&u)) = (edge.get(&(a, b)), edge.get(&(b, a))) else { continue };
        let (Some(v), Some(w)) = (third(&tris[t], a, b), third(&tris[u], a, b)) else { continue };
        if t == u || v == w || edge.contains_key(&(v, w)) || edge.contains_key(&(w, v)) {
            continue;
        }
        if near && !thin(&tris[t]) && !thin(&tris[u]) {
            continue;
        }
        let Some(n) = flat(&tris[t], &tris[u], v, w) else { continue };
        let corner = |o: u32, sg: f64| {
            let (x, y) = (sub(at(a), at(o)), sub(at(b), at(o)));
            (dot(x, y), sg * dot(cross(x, y), n))
        };
        let ((c1, s1), (c2, s2)) = (corner(v, 1.0), corner(w, -1.0));
        let scale = len(sub(at(a), at(v))) * len(sub(at(b), at(v))) * len(sub(at(a), at(w))) * len(sub(at(b), at(w)));
        if c1 * s2 + s1 * c2 >= -1e-9 * scale {
            continue;
        }
        let (n1, n2) = (cr(a, w, v), cr(w, b, v));
        if dot(n1, n) <= 1e-7 || dot(n2, n) <= 1e-7 {
            continue;
        }
        edge.remove(&(a, b));
        edge.remove(&(b, a));
        tris[t] = [a, w, v];
        tris[u] = [w, b, v];
        for x in [t, u] {
            for j in 0..3 {
                edge.insert((tris[x][j], tris[x][(j + 1) % 3]), x);
            }
        }
        for e in [(a, w), (w, b), (b, v), (v, a)] {
            queue.push_back(e);
        }
        changed = true;
    }
    if !changed || tris.iter().filter(|k| thin(k)).count() >= seeds.len() {
        return None;
    }
    let mut out = Vec::with_capacity(tris.len() * 9);
    for k in &tris {
        for &x in k {
            emit(&mut out, p[x as usize]);
        }
    }
    Some(out)
}

// ---------- unfoldFlat ----------

/// `unfoldFlat(pos)`: плоская щепка t = (a, b, v), перевёрнутая на соседа
/// u = (b, a, w) через своё длинное ребро (вершина v легла внутрь u — так
/// бывает, когда сварка подтягивает точку к углу буквы): пара t + u
/// заменяется на (v, a, w) и (v, w, b) — та же площадь без загиба, рёбра
/// t и u по краю те же. Только если u и новые треугольники смотрят в одну
/// сторону (крышка плоская), иначе не трогаем. `None` — нечего чинить.
/// Порядок перебора — по номерам треугольников, бит в бит с JS
///
/// Сетка правится на месте, как в схлопывании: номера вершин — с первого
/// прохода, выжившие треугольники — в прежнем порядке, новые — в конце
pub fn unfold_flat(pos: &[f32], max_passes: usize, lock: &Lock) -> Option<Vec<f32>> {
    let m = keyed(pos);
    let p = &m.p;
    let nv = p.len();
    let mut tris: Vec<[u32; 3]> = m.key_at.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let mut changed = false;
    // исходящие рёбра вершины (b, t) по возрастанию t; они же — звезда
    let mut off = vec![0u32; nv + 1];
    let mut fill: Vec<u32> = vec![0; nv];
    let mut out_e: Vec<(u32, u32)> = Vec::new();
    for _pass in 0..max_passes {
        let nt = tris.len();
        off.fill(0);
        for k in &tris {
            for &x in k {
                off[x as usize + 1] += 1;
            }
        }
        for v in 0..nv {
            off[v + 1] += off[v];
        }
        out_e.clear();
        out_e.resize(off[nv] as usize, (0, 0));
        fill.copy_from_slice(&off[..nv]);
        for (t, k) in tris.iter().enumerate() {
            for j in 0..3 {
                let a = k[j] as usize;
                out_e[fill[a] as usize] = (k[(j + 1) % 3], t as u32);
                fill[a] += 1;
            }
        }
        let tris_r = &tris;
        let tk = |t: usize| -> [u32; 3] { tris_r[t] };
        // направленное ребро a→b -> последний треугольник (как Map.set в JS)
        let e_get = |a: u32, b: u32| -> Option<u32> {
            out_e[off[a as usize] as usize..off[a as usize + 1] as usize].iter().rev().find(|x| x.0 == b).map(|x| x.1)
        };
        let unit = |a: u32, b: u32, c: u32| -> Option<V3> {
            let pa = p[a as usize];
            let n = cross(sub(p[b as usize], pa), sub(p[c as usize], pa));
            let l = len(n);
            if l > 1e-12 { Some([n[0] / l, n[1] / l, n[2] / l]) } else { None }
        };
        let mut gone = vec![false; nt];
        let mut busy = vec![false; p.len()];
        let mut add: Vec<[u32; 3]> = Vec::new();
        for t in 0..nt {
            if gone[t] {
                continue;
            }
            let k = tk(t);
            if k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
                continue;
            }
            // длинное ребро a–b, вершина v
            let mut j0 = 0;
            let mut l0 = -1.0;
            for j in 0..3 {
                let l = len(sub(p[k[j] as usize], p[k[(j + 1) % 3] as usize]));
                if l > l0 {
                    l0 = l;
                    j0 = j;
                }
            }
            let (a, b, v) = (k[j0], k[(j0 + 1) % 3], k[(j0 + 2) % 3]);
            let u = match e_get(b, a) {
                Some(u) if u as usize != t && !gone[u as usize] => u as usize,
                _ => continue,
            };
            let ku = tk(u);
            let w = match ku.iter().find(|&&x| x != a && x != b) {
                Some(&w) => w,
                None => continue,
            };
            if w == v || busy[a as usize] || busy[b as usize] || busy[v as usize] || busy[w as usize] {
                continue;
            }
            let (nt_, nu) = match (unit(k[0], k[1], k[2]), unit(ku[0], ku[1], ku[2])) {
                (Some(x), Some(y)) => (x, y),
                _ => continue,
            };
            if dot(nt_, nu) >= -0.98 {
                continue; // не загиб
            }
            let ok = |x: Option<V3>| x.is_some_and(|n| dot(n, nu) > 0.98);
            if !ok(unit(v, a, w)) || !ok(unit(v, w, b)) {
                continue;
            }
            gone[t] = true;
            gone[u] = true;
            for x in [a, b, v, w] {
                busy[x as usize] = true;
            }
            add.push([v, a, w]);
            add.push([v, w, b]);
        }
        // 2) перевёрнутая щепка, которую не берёт пара (вершина ушла дальше
        // соседа): её вершина v со всей звездой лежит в плоскости — v едет в
        // соседнюю вершину q (ближние первыми, замок линий спрашиваем), если
        // после этого все треугольники звезды смотрят как надо. Контур звезды
        // тот же — форма грани и объём не меняются
        // звезда вершины: треугольники по возрастанию, повтор — на каждый угол
        let star: Vec<u32> = out_e.iter().map(|x| x.1).collect();
        let mut moved: Vec<(u32, u32)> = Vec::new(); // (v, q)
        for t in 0..nt {
            if gone[t] {
                continue;
            }
            let k = tk(t);
            if k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
                continue;
            }
            let n0 = match unit(k[0], k[1], k[2]) {
                Some(n) => n,
                None => continue,
            };
            // перевёрнут: загнут хотя бы по двум рёбрам
            let mut folds = 0;
            for j in 0..3 {
                if let Some(u) = e_get(k[(j + 1) % 3], k[j]) {
                    let ku = tk(u as usize);
                    if let Some(nu) = unit(ku[0], ku[1], ku[2]) {
                        if dot(n0, nu) < -0.98 {
                            folds += 1;
                        }
                    }
                }
            }
            if folds < 2 {
                continue;
            }
            let rf = [-n0[0], -n0[1], -n0[2]];
            'v: for &v in &k {
                let sv = &star[off[v as usize] as usize..off[v as usize + 1] as usize];
                if sv.iter().any(|&s| gone[s as usize] || tk(s as usize).iter().any(|&x| busy[x as usize])) {
                    continue;
                }
                // звезда плоская (загнутые — тоже в плоскости)
                if !sv.iter().all(|&s| {
                    let ks = tk(s as usize);
                    unit(ks[0], ks[1], ks[2]).is_some_and(|n| dot(n, rf).abs() > 0.98)
                }) {
                    continue;
                }
                let mut qs: Vec<u32> = Vec::new();
                for &s in sv {
                    for x in tk(s as usize) {
                        if x != v && !qs.contains(&x) {
                            qs.push(x);
                        }
                    }
                }
                let pv = p[v as usize];
                qs.sort_by(|&x, &y| {
                    len(sub(p[x as usize], pv)).partial_cmp(&len(sub(p[y as usize], pv))).unwrap_or(std::cmp::Ordering::Equal)
                });
                for &q in &qs {
                    if !lock.can_move(pv, p[q as usize]) {
                        continue;
                    }
                    let good = sv.iter().all(|&s| {
                        let ks = tk(s as usize);
                        if ks.contains(&q) {
                            return true; // выпадет
                        }
                        let r = ks.map(|x| if x == v { q } else { x });
                        unit(r[0], r[1], r[2]).is_some_and(|n| dot(n, rf) > 0.98)
                    });
                    if !good {
                        continue;
                    }
                    for &s in sv {
                        for x in tk(s as usize) {
                            busy[x as usize] = true;
                        }
                    }
                    moved.push((v, q));
                    break 'v;
                }
            }
        }
        if add.is_empty() && moved.is_empty() {
            break;
        }
        let mut to: Vec<u32> = (0..nv as u32).collect();
        for &(v, q) in &moved {
            to[v as usize] = q;
        }
        let mut t = 0;
        tris.retain_mut(|k| {
            t += 1;
            if gone[t - 1] {
                return false;
            }
            *k = k.map(|x| to[x as usize]);
            !(k[0] == k[1] || k[1] == k[2] || k[0] == k[2])
        });
        tris.extend(add);
        changed = true;
    }
    if !changed {
        return None;
    }
    let mut out = Vec::with_capacity(tris.len() * 9);
    for k in &tris {
        for &kk in k {
            emit(&mut out, p[kk as usize]);
        }
    }
    Some(out)
}

// ---------- tidySlivers ----------

/// `None` — сетка не изменилась. Число убранных щепок JS считает сам по длине
pub fn tidy_slivers(before: &[f32], max_len: f64, lock: &Lock) -> Option<Vec<f32>> {
    tidy_slivers_by(before, max_len, 0.01, lock)
}

/// то же, `weld` — длина рёбер, которые свариваются, и ширина игл, которые
/// переворачиваются
pub(crate) fn tidy_slivers_by(before: &[f32], max_len: f64, weld: f64, lock: &Lock) -> Option<Vec<f32>> {
    let bad0 = bad_edges(before);
    let worse = |m: &[f32]| bad_edges(m) > bad0;
    // 1) сварка микрорёбер — только бы сетка не стала хуже
    // Сначала с замком линий (углы букв не уходят с линий); стало хуже —
    // прежняя сварка без замка (текст 8 мм на плитке: с замком сетка выходила
    // хуже, и чистка откатывалась целиком); хуже и она — как было
    // Т-стыки после сварки с замком: точка, подтянутая к углу буквы, делит
    // длинную сторону с одной стороны, а с другой треугольник выпал — сторона
    // целая (16 мм: 12 открытых рёбер). Залечиваем — и только потом судим
    let mut cur: Vec<f32> = match weld_tiny_edges_locked(before, weld, Some(lock)) {
        Some(w) => {
            let mut c = cleanup_mesh(&w).unwrap_or(w);
            if !lock.ends.is_empty() {
                for _ in 0..20 {
                    let n = c.len();
                    if let Some(h) = crate::heal_t_junctions(&c) {
                        c = cleanup_mesh(&h).unwrap_or(h);
                    }
                    if c.len() == n {
                        break;
                    }
                }
            }
            if !worse(&c) {
                c
            } else {
                match weld_tiny_edges(before, weld) {
                    Some(w2) => {
                        let c2 = cleanup_mesh(&w2).unwrap_or(w2);
                        if worse(&c2) { before.to_vec() } else { c2 }
                    }
                    None => before.to_vec(),
                }
            }
        }
        None => before.to_vec(),
    };
    // 2) схлопывание и переворот — объём держим
    let v0 = volume(&cur);
    let tol = js_max(0.05, v0.abs() * 5e-4);
    let mut last_good = cur.clone();
    for _pass in 0..6 {
        let a = collapse_short_edges(&cur, max_len, 6, 0.02, lock);
        let b = flip_needles(a.as_deref().unwrap_or(&cur), weld, 12);
        let out = match (a, b) {
            (None, None) => break,
            (_, Some(b)) => b,
            (Some(a), None) => a,
        };
        let now = cleanup_mesh(&out).unwrap_or(out);
        if worse(&now) || (volume(&now) - v0).abs() > tol {
            cur = last_good;
            break;
        }
        last_good = now.clone();
        cur = now;
    }
    // 3) загибы: сварка подтягивает точки к углам букв, и длинная щепка рядом
    // переворачивается (текст 15 мм на плитке — 15 загибов). Ремонт плоский —
    // объём тот же; берём, только если загибов меньше и сетка не хуже
    let f0 = folded_edge_count(&cur);
    if f0 > 0 {
        if let Some(u) = unfold_flat(&cur, 4, lock) {
            let u = cleanup_mesh(&u).unwrap_or(u);
            if !worse(&u) && folded_edge_count(&u) < f0 && (volume(&u) - v0).abs() <= tol {
                cur = u;
            }
        }
    }
    if cur.as_slice() == before { None } else { Some(cur) }
}

#[cfg(test)]
mod tests {
    use super::*;

    // общий случай для ядра и node (flip_fold_needles.test.js): игла (A B C)
    // вдоль ребра стыка B–C, вершина A на 0.4 мкм за прямой стыка — вывернута
    // на обе соседки по грани z = 0 (2 загиба); за B–C вертикальная грань.
    // Отдельно правильная игла в той же плоскости — её свеча не трогает
    fn fold_needle_case() -> Vec<f32> {
        let (a, b, c, f, w) = ([1f32, -0.0004, 0.], [0f32, 0., 0.], [2f32, 0., 0.], [1f32, 1., 0.], [1f32, 0., -1.]);
        let (p0, p1, p2, p3) = ([10f32, 0., 0.], [12f32, 0., 0.], [11f32, 0.0004, 0.], [11f32, -1., 0.]);
        let mut pos = Vec::new();
        for tri in [[b, a, f], [a, c, f], [a, b, c], [c, b, w], [p0, p1, p2], [p1, p0, p3]] {
            for v in tri {
                pos.extend_from_slice(&v);
            }
        }
        pos
    }

    #[test]
    fn folded_needle_on_a_crease_is_flipped() {
        let pos = fold_needle_case();
        assert_eq!(crate::afterbool::fold_kinds(&pos).0, 2);
        let r = flip_fold_needles(&pos).expect("flipped");
        assert_eq!(r.len(), 6 * 9);
        assert_eq!(crate::afterbool::fold_kinds(&r).0, 0);
        // правильная игла на месте (выжившие — в прежнем порядке)
        assert_eq!(&r[18..36], &pos[36..54]);
        assert!(flip_fold_needles(&r).is_none());
        // новые треугольники — в конце, как у flipFoldNeedles
        assert_eq!(&r[36..], &[1f32, -0.0004, 0., 0., 0., 0., 1., 0., -1., 1., -0.0004, 0., 1., 0., -1., 2., 0., 0.]);
        // а flip_needles переворачивает и её
        assert_ne!(&flip_needles(&pos, 0.01, 1).unwrap()[18..36], &pos[36..54]);
    }

    fn no_lock() -> Lock {
        Lock::new(Vec::new(), &[])
    }

    /// микроребро A–B (0.005 мм), A — конец линии: с замком B едет к A, без
    /// замка — A к B (угол засечки «I» уезжал с линии)
    #[test]
    fn weld_keeps_line_end() {
        let (a, b, c, d, e) = ([0f32, 0., 0.], [0.005f32, 0., 0.], [1f32, 1., 0.], [1f32, -1., 0.], [-1f32, 1., 0.]);
        let mut pos: Vec<f32> = Vec::new();
        for t in [[a, b, c], [b, a, d], [a, c, e]] {
            for v in t {
                pos.extend_from_slice(&v);
            }
        }
        let has_x = |out: &[f32], x: f32| out.chunks_exact(3).any(|p| p[0] == x && p[1] == 0.0);
        let free = weld_tiny_edges(&pos, 0.01).unwrap();
        assert!(has_x(&free, 0.005) && !has_x(&free, 0.0), "без замка выживает B");
        let lock = Lock::new(vec![([0., 0., 0.], [-1., -1., 0.])], &[]);
        let held = weld_tiny_edges_locked(&pos, 0.01, Some(&lock)).unwrap();
        assert!(has_x(&held, 0.0) && !has_x(&held, 0.005), "с замком выживает конец линии A");
        // заперты обе (B в 0.0005 от конца другой линии) — выживает та, что
        // ближе к концу линии: A (текст 8 мм — кучка точек у одного угла)
        let both = Lock::new(vec![([0., 0., 0.], [-1., -1., 0.]), ([0.0055, 0., 0.], [1., -2., 0.])], &[]);
        assert_eq!(weld_tiny_edges_locked(&pos, 0.01, Some(&both)), Some(held.clone()));
        let both_b = Lock::new(vec![([0.0005, 0., 0.], [-1., -1., 0.]), ([0.005, 0., 0.], [1., -2., 0.])], &[]);
        let kept_b = weld_tiny_edges_locked(&pos, 0.01, Some(&both_b)).unwrap();
        assert!(has_x(&kept_b, 0.005) && !has_x(&kept_b, 0.0), "ближе к концу линии B");
    }

    /// тетраэдр: щепок нет — ничего не меняется
    /// щепка t = (a, b, v), перевёрнутая на соседа u = (b, a, w): пара
    /// заменяется на (v, a, w) и (v, w, b), обе смотрят вверх, площадь та же
    #[test]
    fn unfold_flat_pair() {
        let (a, b, w, v) = ([0f32, 0., 0.], [4f32, 0., 0.], [2f32, -2., 0.], [2f32, -0.5, 0.]);
        let pos: Vec<f32> = [b, a, w, a, b, v].concat();
        let out = unfold_flat(&pos, 4, &no_lock()).unwrap();
        assert_eq!(out, [v, a, w, v, w, b].concat());
        // не загиб (v по ту сторону a–b) — не трогаем
        let ok: Vec<f32> = [b, a, w, a, b, [2., 0.5, 0.]].concat();
        assert!(unfold_flat(&ok, 4, &no_lock()).is_none());
    }

    #[test]
    fn clean_tetra_untouched() {
        let a = [0f32, 0., 0.];
        let b = [10f32, 0., 0.];
        let c = [0f32, 10., 0.];
        let d = [0f32, 0., 10.];
        let pos: Vec<f32> = [a, c, b, a, b, d, a, d, c, b, c, d].concat();
        assert!(tidy_slivers(&pos, 0.05, &no_lock()).is_none());
        assert_eq!(bad_edges(&pos), 0);
        assert!((volume(&pos) - 1000.0 / 6.0).abs() < 1e-9);
    }

    #[test]
    fn weld_joins_micro_edge() {
        // два треугольника, у второго вершина в 0.005 от вершины первого
        let pos: Vec<f32> = vec![0., 0., 0., 1., 0., 0., 0., 1., 0., 1.005, 0., 0., 1., 1., 0., 0., 1., 0.];
        let out = weld_tiny_edges(&pos, 0.01);
        assert!(out.is_none()); // 1.0 и 1.005 — не ребро треугольника, сварка только по рёбрам
        let pos2: Vec<f32> = vec![0., 0., 0., 1., 0., 0., 1.005, 0., 0.];
        assert_eq!(weld_tiny_edges(&pos2, 0.01).unwrap().len(), 0);
    }

    #[test]
    fn lock_keeps_line_ends() {
        let l = Lock::new(vec![([0., 0., 0.], [1., 0., 0.])], &[]);
        assert!(!l.can_move([0., 0., 0.], [0.01, 0., 0.])); // конец линии
        assert!(l.can_move([0.5, 0., 0.], [0.51, 0., 0.])); // вдоль линии
        assert!(!l.can_move([0.5, 0., 0.], [0.5, 0.01, 0.])); // с линии вбок
        assert!(l.can_move([5., 5., 0.], [5.01, 5., 0.])); // вдали от линий
    }
}
