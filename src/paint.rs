//! Покраска граней (paint_face): поверхности скруглений, область краски,
//! поиск грани по точке и нормали, филамент каждого треугольника —
//! перенос paintRegionAt / curvedRegionAt / inferredSurfs / paintFaceAt /
//! paintResolve из вкладки, бит в бит
use crate::agent::Json;
use crate::jsnum::num;
use crate::sketch::Guide;
use crate::solids::{adds, cross, dot, length, normalize, scale, sub, V3};
use std::collections::HashSet;
use zc_core::jsmath::{js_asin, js_cos};
use zc_core::{js_hypot2, js_hypot3, key_of};

/// FILAMENTS: цвета филаментов 1–8 на экране
pub const FILAMENTS: [&str; 8] = ["#f2f2ee", "#e53935", "#1e88e5", "#43a047", "#fdd835", "#3a3a3a", "#fb8c00", "#8e24aa"];

/// поверхность скругления: {k:'cyl', c, e, r, t0, t1, sag} | {k:'sph', c, r, sag} | {k:'tor', c, e, R, h, r, sag}
/// и круглые грани тел вращения: {k:'cone', c, e, t0, t1, r (у t0), r2 (у t1), sag}
#[derive(Clone, Debug)]
pub struct Surf {
    k: u8, // b'c' цилиндр, b's' шар, b't' тор, b'k' конус, 0 — неизвестный
    c: V3,
    e: V3,
    r: f64,
    r2: f64,
    big_r: f64,
    h: f64,
    t0: f64,
    t1: f64,
    sag: f64,
}

fn v3n(j: Option<&Json>) -> V3 {
    // S.c[0] у отсутствующего поля — исключение во вкладке; здесь NaN
    match j {
        Some(Json::Arr(a)) => [num(a.first()), num(a.get(1)), num(a.get(2))],
        _ => [f64::NAN; 3],
    }
}

impl Surf {
    pub fn from_json(j: &Json) -> Surf {
        let k = match j.get("k").and_then(Json::as_str) {
            Some("cyl") => b'c',
            Some("sph") => b's',
            Some("tor") => b't',
            Some("cone") => b'k',
            _ => 0,
        };
        Surf {
            k,
            c: v3n(j.get("c")),
            e: v3n(j.get("e")),
            r: num(j.get("r")),
            r2: num(j.get("r2")),
            big_r: num(j.get("R")),
            h: num(j.get("h")),
            t0: num(j.get("t0")),
            t1: num(j.get("t1")),
            sag: num(j.get("sag")),
        }
    }
    /// surfDist: до оси / центра (у тора — до средней окружности трубки)
    fn dist(&self, x: f64, y: f64, z: f64) -> f64 {
        if self.k == b's' {
            return js_hypot3(x - self.c[0], y - self.c[1], z - self.c[2]);
        }
        let (wx, wy, wz) = (x - self.c[0], y - self.c[1], z - self.c[2]);
        let t = wx * self.e[0] + wy * self.e[1] + wz * self.e[2];
        let rho = js_hypot3(wx - t * self.e[0], wy - t * self.e[1], wz - t * self.e[2]);
        if self.k == b't' {
            return js_hypot2(rho - self.big_r, t - self.h);
        }
        rho
    }
    /// surfRad: радиус поверхности у точки (у конуса — по высоте вдоль оси)
    fn rad(&self, x: f64, y: f64, z: f64) -> f64 {
        if self.k != b'k' {
            return self.r;
        }
        let t = (x - self.c[0]) * self.e[0] + (y - self.c[1]) * self.e[1] + (z - self.c[2]) * self.e[2];
        self.r + (self.r2 - self.r) * (t - self.t0) / (self.t1 - self.t0)
    }
    /// surfNormalOk: у цилиндра и конуса грань треугольника наклонена к оси
    /// как сама поверхность — плоский торец (крышка, дно отверстия), все
    /// вершины которого на окружности, не в счёт
    fn normal_ok(&self, n: V3) -> bool {
        if self.k != b'c' && self.k != b'k' {
            return true;
        }
        let l = js_hypot3(n[0], n[1], n[2]);
        if !(l > 1e-12) {
            return true;
        }
        let want = if self.k == b'k' { (self.r2 - self.r).abs() / js_hypot2(self.t1 - self.t0, self.r2 - self.r) } else { 0.0 };
        (((n[0] * self.e[0] + n[1] * self.e[1] + n[2] * self.e[2]) / l).abs() - want).abs() < 0.3
    }
    /// surfHas: точка на поверхности (с прогибом хорды)
    pub fn has(&self, x: f64, y: f64, z: f64) -> bool {
        let tol = 0.01;
        if self.k == b't' {
            let d = self.dist(x, y, z);
            return d < self.r + tol && d > self.r - self.sag - tol;
        }
        if self.k == b's' {
            let d = js_hypot3(x - self.c[0], y - self.c[1], z - self.c[2]);
            return d < self.r + tol && d > self.r - self.sag - tol;
        }
        let (wx, wy, wz) = (x - self.c[0], y - self.c[1], z - self.c[2]);
        let t = wx * self.e[0] + wy * self.e[1] + wz * self.e[2];
        if t < self.t0 - tol || t > self.t1 + tol {
            return false;
        }
        let d = js_hypot3(wx - t * self.e[0], wy - t * self.e[1], wz - t * self.e[2]);
        let r = if self.k == b'k' { self.r + (self.r2 - self.r) * (t - self.t0) / (self.t1 - self.t0) } else { self.r };
        d < r + tol && d > r - self.sag - tol
    }
}

impl Surf {
    /// triOn для одной поверхности: вершины на ней, центр внутри, наклон грани
    fn holds(&self, p: &[f32], u: usize) -> bool {
        let o = u * 9;
        let f = |i: usize| p[o + i] as f64;
        let cx = (f(0) + f(3) + f(6)) / 3.0;
        let cy = (f(1) + f(4) + f(7)) / 3.0;
        let cz = (f(2) + f(5) + f(8)) / 3.0;
        let nrm = cross([f(3) - f(0), f(4) - f(1), f(5) - f(2)], [f(6) - f(0), f(7) - f(1), f(8) - f(2)]);
        self.has(f(0), f(1), f(2)) && self.has(f(3), f(4), f(5)) && self.has(f(6), f(7), f(8))
            && self.dist(cx, cy, cz) < self.rad(cx, cy, cz) - 0.15 * self.sag
            && self.normal_ok(nrm)
    }
}

/// roundFacesList: круглые грани из записей (отверстия, цилиндры, конусы,
/// шары, скругления), которые ещё есть на сетке: вид, отверстие или выступ,
/// диаметр, ось, начало и длина по треугольникам на ней
pub fn round_faces(pos: &[f32], recorded: Option<&Json>) -> Json {
    use crate::jsnum::fixed;
    let Some(Json::Arr(list)) = recorded else { return Json::Arr(Vec::new()) };
    let nt = pos.len() / 9;
    let r3 = |v: V3, n: usize| Json::Arr(v.iter().map(|&x| Json::Num(fixed(x, n))).collect());
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for j in list {
        let s = Surf::from_json(j);
        if s.k == 0 {
            continue;
        }
        let (mut cnt, mut tmin, mut tmax, mut inward) = (0usize, f64::INFINITY, f64::NEG_INFINITY, 0.0f64);
        for u in 0..nt {
            if !s.holds(pos, u) {
                continue;
            }
            cnt += 1;
            let o = u * 9;
            let f = |i: usize| pos[o + i] as f64;
            for k in 0..3 {
                let w = [f(k * 3) - s.c[0], f(k * 3 + 1) - s.c[1], f(k * 3 + 2) - s.c[2]];
                if s.k == b'c' || s.k == b'k' {
                    let t = w[0] * s.e[0] + w[1] * s.e[1] + w[2] * s.e[2];
                    tmin = if t < tmin { t } else { tmin };
                    tmax = if t > tmax { t } else { tmax };
                }
            }
            // грань смотрит к оси (центру) — отверстие
            let nrm = cross([f(3) - f(0), f(4) - f(1), f(5) - f(2)], [f(6) - f(0), f(7) - f(1), f(8) - f(2)]);
            let m = [(f(0) + f(3) + f(6)) / 3.0 - s.c[0], (f(1) + f(4) + f(7)) / 3.0 - s.c[1], (f(2) + f(5) + f(8)) / 3.0 - s.c[2]];
            let radial = if s.k == b's' {
                m
            } else {
                let t = m[0] * s.e[0] + m[1] * s.e[1] + m[2] * s.e[2];
                [m[0] - t * s.e[0], m[1] - t * s.e[1], m[2] - t * s.e[2]]
            };
            inward += dot(nrm, radial);
        }
        if cnt == 0 {
            continue;
        }
        let mut e: Vec<(&'static str, Json)> = Vec::new();
        let kind = match s.k { b'c' => "cylinder", b'k' => "cone", b's' => "sphere", _ => "torus" };
        e.push(("kind", Json::str(kind)));
        e.push(("hole", Json::Bool(inward < 0.0)));
        if s.k == b'k' {
            let r_at = |t: f64| s.r + (s.r2 - s.r) * (t - s.t0) / (s.t1 - s.t0);
            e.push(("diameter1", Json::Num(fixed(2.0 * r_at(tmin), 3))));
            e.push(("diameter2", Json::Num(fixed(2.0 * r_at(tmax), 3))));
        } else {
            e.push(("diameter", Json::Num(fixed(2.0 * s.r, 3))));
        }
        if s.k == b'c' || s.k == b'k' {
            e.push(("center", r3(adds(s.c, s.e, tmin), 3)));
            e.push(("axis", r3(s.e, 4)));
            e.push(("length", Json::Num(fixed(tmax - tmin, 3))));
        } else {
            // у тора — центр трубки: c сдвинут по оси на h
            e.push(("center", r3(if s.k == b't' { adds(s.c, s.e, s.h) } else { s.c }, 3)));
            if s.k == b't' {
                e.push(("axis", r3(s.e, 4)));
                e.push(("fillet_radius", Json::Num(fixed(s.r, 3))));
                e.push(("ring_diameter", Json::Num(fixed(2.0 * s.big_r, 3))));
            }
        }
        e.push(("triangles", Json::Num(cnt as f64)));
        // одна стенка — одна запись: правка глубины туда и обратно в старом
        // проекте (снимок base без surfs) оставляла рядом с новой
        // поверхностью прежнюю, и отверстие называлось дважды
        let e = Json::obj(e);
        let same = e.dump();
        if !seen.contains(&same) {
            seen.push(same);
            out.push(e);
        }
    }
    Json::Arr(out)
}

fn dist3(a: V3, b: V3) -> f64 {
    length(sub(a, b))
}

/// inferredSurfs: скругления старых моделей — по жёстким линиям полос
pub fn inferred_surfs(hard: &[(V3, V3)]) -> Vec<Surf> {
    struct Line {
        a: V3,
        b: V3,
        e: V3,
    }
    let mut list: Vec<Surf> = Vec::new();
    let lines: Vec<Line> = hard
        .iter()
        .filter_map(|&(a, b)| {
            let d = sub(b, a);
            let l = length(d);
            if l > 1e-6 { Some(Line { a, b, e: scale(d, 1.0 / l) }) } else { None }
        })
        .collect();
    let mut groups: Vec<(V3, Vec<usize>)> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        match groups.iter_mut().find(|g| dot(g.0, l.e).abs() > 0.99999) {
            Some(g) => g.1.push(i),
            None => groups.push((l.e, vec![i])),
        }
    }
    struct Cand {
        cx: f64,
        cy: f64,
        r: f64,
        i: usize,
        chord: f64,
    }
    for (e, items) in &groups {
        if items.len() < 3 {
            continue;
        }
        let e = *e;
        let base = if e[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let u = normalize(cross(base, e));
        let v = cross(e, u);
        let o = lines[items[0]].a;
        let q: Vec<[f64; 2]> = items.iter().map(|&li| {
            let w = sub(lines[li].a, o);
            [dot(w, u), dot(w, v)]
        }).collect();
        let mut cands: Vec<Cand> = Vec::new();
        for i in 0..q.len() {
            let mut nb: Vec<(usize, f64)> = q
                .iter()
                .enumerate()
                .map(|(j, p)| (j, js_hypot2(p[0] - q[i][0], p[1] - q[i][1])))
                .filter(|x| x.0 != i && x.1 > 1e-4)
                .collect();
            nb.sort_by(|x, y| {
                let d = x.1 - y.1;
                if d < 0.0 { std::cmp::Ordering::Less } else if d > 0.0 { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal }
            });
            nb.truncate(2);
            if nb.len() < 2 {
                continue;
            }
            let (a, b, c) = (q[i], q[nb[0].0], q[nb[1].0]);
            let dd = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
            if dd.abs() < 1e-9 {
                continue;
            }
            let a2 = a[0] * a[0] + a[1] * a[1];
            let b2 = b[0] * b[0] + b[1] * b[1];
            let c2 = c[0] * c[0] + c[1] * c[1];
            let cx = (a2 * (b[1] - c[1]) + b2 * (c[1] - a[1]) + c2 * (a[1] - b[1])) / dd;
            let cy = (a2 * (c[0] - b[0]) + b2 * (a[0] - c[0]) + c2 * (b[0] - a[0])) / dd;
            let r = js_hypot2(a[0] - cx, a[1] - cy);
            if r > 0.2 && r < 100.0 {
                cands.push(Cand { cx, cy, r, i, chord: nb[0].1 });
            }
        }
        let mut used = vec![false; cands.len()];
        for ci in 0..cands.len() {
            if used[ci] {
                continue;
            }
            let c = &cands[ci];
            let same: Vec<usize> = (0..cands.len())
                .filter(|&oi| {
                    let o = &cands[oi];
                    !used[oi] && js_hypot2(o.cx - c.cx, o.cy - c.cy) < 0.02 && (o.r - c.r).abs() < 0.02
                })
                .collect();
            for &oi in &same {
                used[oi] = true;
            }
            let mut members: Vec<usize> = Vec::new();
            for &oi in &same {
                if !members.contains(&cands[oi].i) {
                    members.push(cands[oi].i);
                }
            }
            if members.len() < 3 {
                continue;
            }
            let c3 = adds(adds(o, u, c.cx), v, c.cy);
            let (mut t0, mut t1, mut chord) = (f64::INFINITY, f64::NEG_INFINITY, 0.0f64);
            for &oi in &same {
                chord = js_max(chord, cands[oi].chord);
            }
            for &mi in &members {
                let l = &lines[items[mi]];
                for p in [l.a, l.b] {
                    let t = dot(sub(p, c3), e);
                    t0 = js_min(t0, t);
                    t1 = js_max(t1, t);
                }
            }
            let half = js_asin(js_min(1.0, chord / (2.0 * c.r)));
            list.push(Surf {
                k: b'c',
                c: c3,
                e,
                r: c.r,
                r2: f64::NAN,
                big_r: f64::NAN,
                h: f64::NAN,
                t0: t0 - c.r,
                t1: t1 + c.r,
                sag: c.r * (1.0 - js_cos(half)) * 1.2,
            });
        }
    }
    // шары углов: оси двух выкружек одного радиуса под 90° пересекаются
    let cyl = list.clone();
    for i in 0..cyl.len() {
        for j in i + 1..cyl.len() {
            let (a, b) = (&cyl[i], &cyl[j]);
            if (a.r - b.r).abs() > 0.02 {
                continue;
            }
            let (ea, eb) = (a.e, b.e);
            if dot(ea, eb).abs() > 0.05 {
                continue;
            }
            let (pa, pb) = (a.c, b.c);
            let w = sub(pa, pb);
            let bb = dot(ea, eb);
            let d = dot(ea, w);
            let e2 = dot(eb, w);
            let den = 1.0 - bb * bb;
            let sa = (bb * e2 - d) / den;
            let sb = (e2 - bb * d) / den;
            let xa = adds(pa, ea, sa);
            let xb = adds(pb, eb, sb);
            if dist3(xa, xb) > 0.02 {
                continue;
            }
            let x = scale([xa[0] + xb[0], xa[1] + xb[1], xa[2] + xb[2]], 0.5);
            if list.iter().any(|s| s.k == b's' && js_hypot3(s.c[0] - x[0], s.c[1] - x[1], s.c[2] - x[2]) < 0.02) {
                continue;
            }
            list.push(Surf {
                k: b's',
                c: x,
                e: [f64::NAN; 3],
                r: a.r,
                r2: f64::NAN,
                big_r: f64::NAN,
                h: f64::NAN,
                t0: f64::NAN,
                t1: f64::NAN,
                sag: js_max(a.sag, b.sag) * 1.5,
            });
        }
    }
    list
}

fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if b > a { b } else { a }
}
fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else if b < a { b } else { a }
}

/// всё, что нужно области краски: сетка, линии, поверхности скруглений
pub struct Ctx<'a> {
    pub pos: &'a [f32],
    pub guides: &'a [Guide],
    pub surfs: Vec<Surf>, // curvedSurfs.concat(inferredSurfs())
    // карты сетки — одни на все грани, строятся при первой нужде: на плитке
    // (262 крашеные грани) карта заново на каждую грань была почти всем
    // временем paint_face
    eadj: std::cell::OnceCell<crate::face::EdgeAdj>,
    curved: std::cell::OnceCell<crate::face::EdgeAdj>, // только рёбра скруглений
}

impl<'a> Ctx<'a> {
    pub fn new(pos: &'a [f32], guides: &'a [Guide], recorded: Option<&Json>, hard: &[(V3, V3)]) -> Ctx<'a> {
        let mut surfs: Vec<Surf> = match recorded {
            Some(Json::Arr(l)) => l.iter().map(Surf::from_json).collect(),
            _ => Vec::new(),
        };
        surfs.extend(inferred_surfs(hard));
        Ctx { pos, guides, surfs, eadj: Default::default(), curved: Default::default() }
    }

    fn tri_on(&self, u: usize) -> bool {
        self.surfs.iter().any(|s| s.holds(self.pos, u))
    }

    /// curvedRegionAt(t): связная область на скруглениях вокруг t
    fn curved_region_at(&self, t: usize) -> Option<Vec<usize>> {
        if self.surfs.is_empty() || !self.tri_on(t) {
            return None;
        }
        let p = self.pos;
        let nt = p.len() / 9;
        let key = |o: usize| key_of(p[o] as f64, p[o + 1] as f64, p[o + 2] as f64);
        let em = self.curved.get_or_init(|| {
            let mut em = crate::face::EdgeAdj::new();
            for u in 0..nt {
                if !self.tri_on(u) {
                    continue;
                }
                for e in 0..3 {
                    let (k1, k2) = (key(u * 9 + e * 3), key(u * 9 + ((e + 1) % 3) * 3));
                    if k1 == k2 {
                        continue;
                    }
                    let ek = if k1 < k2 { (k1, k2) } else { (k2, k1) };
                    em.entry(ek).or_default().push(u);
                }
            }
            em
        });
        let mut seen = vec![false; nt];
        let mut out = vec![t];
        let mut stack = vec![t];
        seen[t] = true;
        while let Some(u) = stack.pop() {
            for e in 0..3 {
                let (k1, k2) = (key(u * 9 + e * 3), key(u * 9 + ((e + 1) % 3) * 3));
                if k1 == k2 {
                    continue;
                }
                let ek = if k1 < k2 { (k1, k2) } else { (k2, k1) };
                if let Some(l) = em.get(&ek) {
                    for &v in l {
                        if !seen[v] {
                            seen[v] = true;
                            out.push(v);
                            stack.push(v);
                        }
                    }
                }
            }
        }
        Some(out)
    }

    /// paintRegionAt(t): всё скругление целиком или плоская область грани
    pub fn region_at(&self, t: usize) -> Vec<usize> {
        self.curved_region_at(t).unwrap_or_else(|| {
            let eadj = self.eadj.get_or_init(|| crate::face::edge_adjacency(self.pos));
            crate::face::face_patch_with(self.pos, self.guides, eadj, t).tris
        })
    }

    /// paintRegionAt(t, true): всё тело под t — связная часть сетки
    /// (общие вершины, как у transform_body); comp — bodyComponents, считается
    /// один раз на всю покраску
    pub fn body_region(&self, comp: &mut Option<Vec<usize>>, t: usize) -> Vec<usize> {
        let c = comp.get_or_insert_with(|| crate::xform::body_components(self.pos));
        let r = c[t];
        (0..c.len()).filter(|&u| c[u] == r).collect()
    }
}

/// Поиск грани под точкой для многих красок одной сетки: треугольники по
/// ячейкам и зонд строятся один раз. У плитки после двух массивов и зеркала
/// 11.6 тысячи красок, и каждая перебирала все треугольники: перенос красок
/// зеркалом шёл 33 с из 34 (plate --wide 17200002)
#[derive(Default)]
pub struct Finder<'a> {
    near: std::cell::OnceCell<crate::xform::OnTris<'a>>,
    probe: std::cell::OnceCell<crate::face::Probe>,
}
impl<'a> Finder<'a> {
    fn face_at(&self, pos: &'a [f32], p: V3, n: V3) -> Option<usize> {
        self.near.get_or_init(|| crate::xform::OnTris::new(pos, &mut (0..pos.len() / 9))).face_at(p, Some(n))
    }
}

/// paintFaceAt: грань краски по точке и нормали; грань сдвинули — лучом вдоль нормали
pub fn face_of<'a>(pos: &'a [f32], find: &Finder<'a>, p: V3, n: V3) -> Option<usize> {
    let n = normalize(n);
    if let Some(t) = find.face_at(pos, p, n) {
        return Some(t);
    }
    let pr = find.probe.get_or_init(|| crate::face::Probe::new(pos));
    let origin = adds(p, n, 500.0);
    let dir = [-n[0], -n[1], -n[2]];
    for (_, t) in pr.hits(origin, dir, 1000.0, true) {
        if dot(crate::solids::tri_normal(pos, t), n) > 0.999 {
            return Some(t);
        }
    }
    None
}

/// краска проекта: {p, n, f} — грань; {p, n, f, b: true} — всё тело
pub struct Paint {
    pub p: Json,
    pub n: Json,
    pub f: f64,
    pub b: bool,
}
impl Paint {
    pub fn list(j: &Json) -> Vec<Paint> {
        match j {
            Json::Arr(l) => l
                .iter()
                .map(|x| Paint { p: x.get("p").cloned().unwrap_or(Json::Null), n: x.get("n").cloned().unwrap_or(Json::Null), f: num(x.get("f")),
                                 b: matches!(x.get("b"), Some(Json::Bool(true))) })
                .collect(),
            _ => Vec::new(),
        }
    }
    pub fn to_json(list: &[Paint]) -> Json {
        Json::Arr(list.iter().map(|x| x.json(x.p.clone(), x.n.clone(), Json::Num(x.f))).collect())
    }
    /// {p, n, f} и b: true у краски тела (у грани ключа нет — старые проекты те же)
    pub fn json(&self, p: Json, n: Json, f: Json) -> Json {
        let mut kv = vec![("p", p), ("n", n), ("f", f)];
        if self.b {
            kv.push(("b", Json::Bool(true)));
        }
        Json::obj(kv)
    }
    pub fn pn(&self) -> (V3, V3) {
        (v3n(Some(&self.p)), v3n(Some(&self.n)))
    }
}

/// paintResolve: филамент каждого треугольника (0 — не крашено, поздняя
/// краска сверху) и «потеряна» у каждой краски
pub fn resolve(ctx: &Ctx, paints: &[Paint]) -> (Vec<u8>, Vec<bool>) {
    let mut out = vec![0u8; ctx.pos.len() / 9];
    let mut lost = Vec::with_capacity(paints.len());
    let probe = Finder::default();
    let mut comp = None;
    for pt in paints {
        let (p, n) = pt.pn();
        match face_of(ctx.pos, &probe, p, n) {
            Some(t) => {
                lost.push(false);
                // out[u] = pt.f (Uint8Array: по модулю 256)
                let f = if pt.f.is_finite() { (pt.f.trunc().rem_euclid(256.0)) as u8 } else { 0 };
                for u in if pt.b { ctx.body_region(&mut comp, t) } else { ctx.region_at(t) } {
                    out[u] = f;
                }
            }
            None => lost.push(true),
        }
    }
    (out, lost)
}

/// paintFaces(faces, f, body): покрасить грани [(точка, нормаль)] филаментом f
/// (1 — снять); body — каждое тело под точкой целиком. Ответ — по каждой
/// грани {filament, triangles} или {lost}
pub fn paint_faces(ctx: &Ctx, paints: &mut Vec<Paint>, faces: &[(V3, V3)], f: f64, body: bool) -> Result<Vec<Json>, String> {
    if !(f >= 1.0 && f <= 8.0) {
        return Err("filament must be 1…8".into());
    }
    let mut res = Vec::new();
    let probe = Finder::default();
    // сетка в цикле не меняется: треугольник каждой краски ищется один раз
    // (как в paintFaces; иначе 262 грани plate — 34 тысячи поисков)
    let mut at: Vec<Option<Option<usize>>> = vec![None; paints.len()];
    let mut comp = None;
    for &(p, n) in faces {
        let Some(t) = probe.face_at(ctx.pos, p, normalize(n)) else {
            res.push(Json::obj(vec![("lost", Json::Bool(true))]));
            continue;
        };
        let set: HashSet<usize> = if body { ctx.body_region(&mut comp, t) } else { ctx.region_at(t) }.into_iter().collect();
        let mut keep_at = Vec::with_capacity(at.len());
        let mut i = 0;
        paints.retain(|pt| {
            let u = *at[i].get_or_insert_with(|| {
                let (pp, pn) = pt.pn();
                face_of(ctx.pos, &probe, pp, pn)
            });
            i += 1;
            // грань краску тела не снимает — она ляжет сверху (поздняя
            // краска сверху); тело снимает всё, что на нём
            let keep = (pt.b && !body) || !matches!(u, Some(u) if set.contains(&u));
            if keep {
                keep_at.push(Some(u));
            }
            keep
        });
        at = keep_at;
        // филамент 1 на грани покрашенного тела — не «снять», а вернуть
        // грани основной: краска 1 поверх краски тела
        let under_body = f == 1.0 && !body && paints.iter().zip(at.iter()).any(|(pt, u)| {
            pt.b && matches!(u, Some(Some(u)) if {
                let c = comp.get_or_insert_with(|| crate::xform::body_components(ctx.pos));
                c[*u] == c[t]
            })
        });
        if f > 1.0 || under_body {
            let a = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
            paints.push(Paint { p: a(p), n: a(n), f, b: body });
            at.push(None);
        }
        res.push(Json::obj(vec![("filament", Json::Num(f)), ("triangles", Json::Num(set.len() as f64))]));
    }
    Ok(res)
}
