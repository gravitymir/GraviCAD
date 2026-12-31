//! Тело для STEP гранями, а не треугольниками (`ADVANCED_BREP`): куски одной
//! плоскости — одна грань, полосы круглых поверхностей — цилиндр или конус с
//! дугами на краях. Сетка не меняется: это только запись файла.
//!
//! Ход: полурёбра с парами → плоские куски (`regions`) → их контуры без
//! лишних вершин (`outline`) → цилиндры и конусы по соседним полоскам
//! (`find_cylinders`, `find_cones`) → отсев полосок, у которых край не лёг бы
//! на дугу (`settle`) → грани, рёбра, оболочки (`write`).
//!
//! Круглая грань делится пополам: у неё нет шва, а каждое ребро — с двумя
//! разными концами. Что не узнано, остаётся плоскими гранями. `None` — сетка
//! не тело (дыра, складка не разобралась): вызывающий пишет старый гранёный
//! вид. Числа — без libm (jsmath), вкладка и сервер пишут одни байты.
use crate::jsmath::{js_atan, js_atan2};
use crate::{key_of, FxMap};

type P = [f64; 3];
/// насколько вершина вправе отойти от грани или дуги, мм: после поворота
/// координаты бывают округлены до микрона, это до 0.9 мкм в сторону
const TOL: f64 = 1.2e-3;
/// край ближе к самому себе — касание, мм
const NEAR: f64 = 2e-3;
/// самый крупный шаг дуги: 12 отрезков на круг (autoCircSegs крупнее не делает)
const COS_STEP: f64 = 0.8616; // cos 30.5°
/// Самая большая стрелка отрезка, мм: у частого шага (от 24 на круг) и у
/// редкого. Отверстие Ø8 — 20 отрезков со стрелкой 0.05 (autoCircSegs), это
/// круг; тот же шаг с большей стрелкой — задуманный многогранник
const SAG: f64 = 0.1;
const SAG_COARSE: f64 = 0.055;
/// сколько полосок подряд нужно, чтобы признать поверхность
const MIN_STRIPS: usize = 4;
/// первый номер после шапки (у вкладки и сервера она одна): #9 — форма
/// изделия, #14 — единицы, #18 — оси
const FIRST_ID: usize = 19;

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul(a: P, k: f64) -> P {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P, b: P) -> P {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: P) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: P) -> P {
    let l = len(a);
    if l > 0.0 { mul(a, 1.0 / l) } else { a }
}
/// любое направление поперёк d: для Z — X, чтобы половины соосных совпадали
fn across(d: P) -> P {
    let s = if d[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    unit(sub(s, mul(d, dot(s, d))))
}
/// направление почти по оси координат — ровно по ней; ext — длина тела вдоль
fn snap_dir(d: P, ext: f64) -> P {
    for k in 0..3 {
        let off = (dot(d, d) - d[k] * d[k]).max(0.0).sqrt();
        if off * ext.max(1.0) < TOL * 0.5 {
            let mut r = [0.0; 3];
            r[k] = if d[k] < 0.0 { -1.0 } else { 1.0 };
            return r;
        }
    }
    d
}
fn point_line(p: P, a: P, b: P) -> f64 {
    let ab = sub(b, a);
    let l2 = dot(ab, ab);
    if l2 == 0.0 {
        return len(sub(p, a));
    }
    let t = (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0);
    len(sub(p, add(a, mul(ab, t))))
}

/// сетка полурёбрами: h = 3·треугольник + угол, идёт из угла к следующему
struct Mesh {
    v: Vec<P>,
    t: Vec<[usize; 3]>,
    twin: Vec<usize>,
    /// узел начала полуребра: вершина, но своя у каждого веера граней
    node: Vec<usize>,
    pos: Vec<P>,
}
fn next(h: usize) -> usize {
    if h % 3 == 2 { h - 2 } else { h + 1 }
}
fn find(p: &mut [usize], mut i: usize) -> usize {
    while p[i] != i {
        p[i] = p[p[i]];
        i = p[i];
    }
    i
}
fn join(p: &mut [usize], a: usize, b: usize) {
    let (a, b) = (find(p, a), find(p, b));
    if a != b {
        p[a.max(b)] = a.min(b);
    }
}

fn mesh_of(pos: &[f32]) -> Option<Mesh> {
    let mut ids: FxMap<(i64, i64, i64), usize> = FxMap::default();
    let (mut v, mut t): (Vec<P>, Vec<[usize; 3]>) = (Vec::new(), Vec::new());
    for c in pos.chunks_exact(9) {
        let mut f = [0usize; 3];
        for j in 0..3 {
            let p = [c[j * 3] as f64, c[j * 3 + 1] as f64, c[j * 3 + 2] as f64];
            f[j] = *ids.entry(key_of(p[0], p[1], p[2])).or_insert_with(|| {
                v.push(p);
                v.len() - 1
            });
        }
        if f[0] != f[1] && f[1] != f[2] && f[0] != f[2] {
            t.push(f);
        }
    }
    if t.is_empty() {
        return None;
    }
    let n = t.len() * 3;
    let from = |h: usize| t[h / 3][h % 3];
    let to = |h: usize| t[h / 3][(h % 3 + 1) % 3];
    // ребро → полурёбра в обе стороны; порядок — первое появление
    let mut at: FxMap<(usize, usize), usize> = FxMap::default();
    let mut edges: Vec<[Vec<usize>; 2]> = Vec::new();
    for h in 0..n {
        let (a, b) = (from(h), to(h));
        let e = *at.entry((a.min(b), a.max(b))).or_insert_with(|| {
            edges.push([Vec::new(), Vec::new()]);
            edges.len() - 1
        });
        edges[e][(a > b) as usize].push(h);
    }
    let mut twin = vec![usize::MAX; n];
    for [f, b] in &edges {
        if f.len() != b.len() {
            return None;
        }
        if f.len() == 1 {
            twin[f[0]] = b[0];
            twin[b[0]] = f[0];
            continue;
        }
        // на ребре сошлись несколько тел: пара — грань через тело, а не через
        // воздух; тело — по ходу часовой стрелки вокруг ребра
        let (o, d) = (v[from(f[0])], unit(sub(v[to(f[0])], v[from(f[0])])));
        let x = across(d);
        let y = cross(d, x);
        let ang = |h: usize| {
            let w = sub(v[t[h / 3][(h % 3 + 2) % 3]], o);
            js_atan2(dot(w, y), dot(w, x))
        };
        let mut left = b.clone();
        for &h in f {
            let a = ang(h);
            let turn = |g: usize| {
                let q = a - ang(g);
                if q <= 1e-9 { q + 2.0 * std::f64::consts::PI } else { q }
            };
            let mut best = 0;
            for i in 1..left.len() {
                if turn(left[i]) < turn(left[best]) {
                    best = i;
                }
            }
            let g = left.remove(best);
            twin[h] = g;
            twin[g] = h;
        }
    }
    let mut p: Vec<usize> = (0..n).collect();
    for h in 0..n {
        join(&mut p, h, next(twin[h]));
    }
    let (mut node, mut npos, mut name) = (vec![0; n], Vec::new(), vec![usize::MAX; n]);
    for h in 0..n {
        let r = find(&mut p, h);
        if name[r] == usize::MAX {
            name[r] = npos.len();
            npos.push(v[from(h)]);
        }
        node[h] = name[r];
    }
    Some(Mesh { v, t, twin, node, pos: npos })
}

/// плоскость куска: n·x = d
#[derive(Clone, Copy)]
struct Plane {
    n: P,
    d: f64,
}

/// как собирать треугольник в кусок: со всей плоскостью; в простой
/// многоугольник без дыр (дыра касалась края — такую грань CAD теряет); никак
const WHOLE: u8 = 0;
const SIMPLE: u8 = 1;
const ALONE: u8 = 2;

/// куски одной плоскости
fn regions(m: &Mesh, how: &[u8]) -> (Vec<usize>, Vec<Plane>) {
    let nt = m.t.len();
    let c = |t: usize| m.t[t].map(|i| m.v[i]);
    let mut nrm = Vec::with_capacity(nt);
    let mut thin = Vec::with_capacity(nt); // высота треугольника
    for t in 0..nt {
        let [a, b, q] = c(t);
        let x = cross(sub(b, a), sub(q, a));
        let l = len(sub(b, a)).max(len(sub(q, b))).max(len(sub(a, q)));
        thin.push(len(x) / l);
        nrm.push(x);
    }
    let mut order: Vec<usize> = (0..nt).collect();
    let size: Vec<f64> = nrm.iter().map(|x| dot(*x, *x)).collect();
    order.sort_by(|&a, &b| size[b].total_cmp(&size[a]).then(a.cmp(&b)));
    let mut reg = vec![usize::MAX; nt];
    let mut planes: Vec<Plane> = Vec::new();
    let mut seen = vec![usize::MAX; nt];
    let mut pass = 0;
    let mut in_piece = vec![0usize; m.v.len()]; // вершина уже у куска SIMPLE
    for &s in &order {
        if reg[s] != usize::MAX || thin[s] < TOL * 0.2 {
            continue;
        }
        let mut pl = Plane { n: unit(nrm[s]), d: 0.0 };
        pl.d = dot(pl.n, c(s)[0]);
        let mut got = vec![s];
        if how[s] != ALONE {
            // дважды: второй раз — по плоскости всего куска, а не затравки
            for again in 0..2 {
                pass += 1;
                got.clear();
                got.push(s);
                seen[s] = pass;
                m.t[s].iter().for_each(|&v| in_piece[v] = pass);
                let mut i = 0;
                while i < got.len() {
                    let t = got[i];
                    i += 1;
                    for j in 0..3 {
                        let q = m.twin[t * 3 + j] / 3;
                        if seen[q] == pass || reg[q] != usize::MAX || how[q] != how[s] {
                            continue;
                        }
                        // наклон: 0.8°, а у узкого — сколько даёт само округление
                        let tilt = len(cross(nrm[q], pl.n));
                        let most = (TOL * 1.5 / thin[q]).max(0.014);
                        if most < 1.0 && (tilt > most * size[q].sqrt() || dot(nrm[q], pl.n) < 0.0) {
                            continue;
                        }
                        // плоскость одной затравки у дальних вершин качается сильнее
                        let most = if again == 0 { TOL * 2.5 } else { TOL };
                        if c(q).iter().any(|p| (dot(*p, pl.n) - pl.d).abs() > most) {
                            continue;
                        }
                        if how[s] == SIMPLE {
                            // новая вершина или ухо между двумя сторонами куска:
                            // иначе край прошёл бы через вершину дважды
                            let shared = (0..3).filter(|&j| seen[m.twin[q * 3 + j] / 3] == pass).count();
                            let known = m.t[q].iter().filter(|&&v| in_piece[v] == pass).count();
                            if known == 3 && shared < 2 {
                                continue;
                            }
                            m.t[q].iter().for_each(|&v| in_piece[v] = pass);
                        }
                        seen[q] = pass;
                        got.push(q);
                    }
                }
                if again == 0 {
                    let mut n = [0.0; 3];
                    let mut ext: f64 = 0.0;
                    let o = c(s)[0];
                    for &t in &got {
                        n = add(n, nrm[t]);
                        ext = ext.max(len(sub(c(t)[0], o)));
                    }
                    pl.n = snap_dir(unit(n), ext);
                    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
                    for &t in &got {
                        for p in c(t) {
                            let x = dot(p, pl.n);
                            lo = lo.min(x);
                            hi = hi.max(x);
                        }
                    }
                    pl.d = (lo + hi) / 2.0;
                }
            }
        }
        for &t in &got {
            reg[t] = planes.len();
        }
        planes.push(pl);
    }
    // щепки без своей плоскости — к соседу за длинным ребром
    let mut rest: Vec<usize> = (0..nt).filter(|&t| reg[t] == usize::MAX).collect();
    while !rest.is_empty() {
        let before = rest.len();
        let mut wait = Vec::new();
        for &t in &rest {
            let p = c(t);
            let mut js = [0, 1, 2];
            let l = |j: usize| len(sub(p[(j + 1) % 3], p[j]));
            js.sort_by(|&a, &b| l(b).total_cmp(&l(a)));
            match js.iter().take(1).map(|&j| reg[m.twin[t * 3 + j] / 3]).find(|&r| r != usize::MAX) {
                Some(r) => reg[t] = r,
                None => wait.push(t),
            }
        }
        if wait.len() == before {
            // кольцо щепок: любой сосед с плоскостью
            for &t in &wait {
                if let Some(r) = (0..3).map(|j| reg[m.twin[t * 3 + j] / 3]).find(|&r| r != usize::MAX) {
                    reg[t] = r;
                }
            }
            wait.retain(|&t| reg[t] == usize::MAX);
            if wait.len() == before {
                return (Vec::new(), Vec::new());
            }
        }
        rest = wait;
    }
    (reg, planes)
}

/// контуры кусков отрезками: сторона s = 2·отрезок + направление, грань слева
struct Outline {
    from: Vec<usize>, // узел начала стороны
    reg: Vec<usize>,
    next: Vec<usize>,
}
impl Outline {
    fn to(&self, s: usize) -> usize {
        self.from[s ^ 1]
    }
}

/// края треугольников, оставшихся сами по себе, — без упрощения
fn outline(m: &Mesh, reg: &[usize], how: &[u8], shared: &[bool]) -> Outline {
    let n = m.twin.len();
    let edge: Vec<bool> = (0..n).map(|h| reg[h / 3] != reg[m.twin[h] / 3]).collect();
    let mut deg = vec![0usize; m.pos.len()];
    for h in 0..n {
        if edge[h] {
            deg[m.node[h]] += 1;
        }
    }
    // следующее полуребро края того же куска
    let step = |h: usize| {
        let mut g = next(h);
        while !edge[g] {
            g = next(m.twin[g]);
        }
        g
    };
    let mut o = Outline { from: Vec::new(), reg: Vec::new(), next: Vec::new() };
    let mut side = vec![usize::MAX; n]; // полуребро → сторона, которая с него начинается
    let mut last: Vec<usize> = Vec::new(); // последнее полуребро стороны
    let mut done = vec![false; n];
    let mut chain = |start: usize, closed: bool, done: &mut Vec<bool>| {
        let mut hs = vec![start];
        let mut h = start;
        while closed || deg[m.node[next(h)]] == 2 {
            h = step(h);
            if h == start {
                break;
            }
            hs.push(h);
        }
        for &h in &hs {
            done[h] = true;
            done[m.twin[h]] = true;
        }
        let mut pts: Vec<usize> = hs.iter().map(|&h| m.node[h]).collect();
        pts.push(m.node[next(*hs.last().unwrap())]);
        let p = |i: usize| m.pos[pts[i]];
        // узлы, без которых ломаная ушла бы дальше допуска
        let mut keep = vec![false; pts.len()];
        let e = pts.len() - 1;
        keep[0] = true;
        keep[e] = true;
        let mut stack = Vec::new();
        if closed {
            let far = |a: usize| (0..e).fold(a, |b, i| if len(sub(p(i), p(a))) > len(sub(p(b), p(a))) { i } else { b });
            let q = far(0);
            keep[q] = true;
            stack.push((0, q));
            stack.push((q, e));
        } else {
            stack.push((0, e));
        }
        while let Some((a, b)) = stack.pop() {
            let (mut w, mut wd) = (0, TOL * 0.4);
            for i in a + 1..b {
                let d = point_line(p(i), p(a), p(b));
                if d > wd {
                    w = i;
                    wd = d;
                }
            }
            if w > 0 {
                keep[w] = true;
                stack.push((a, w));
                stack.push((w, b));
            }
        }
        let whole = how[start / 3] == ALONE || how[m.twin[start] / 3] == ALONE;
        let ks: Vec<usize> = (0..=e).filter(|&i| keep[i] || whole || shared[pts[i]]).collect();
        for w in ks.windows(2) {
            let s = o.from.len();
            let (h0, h1) = (hs[w[0]], hs[w[1] - 1]);
            o.from.push(pts[w[0]]);
            o.from.push(pts[w[1]]);
            o.reg.push(reg[h0 / 3]);
            o.reg.push(reg[m.twin[h0] / 3]);
            side[h0] = s;
            side[m.twin[h1]] = s + 1;
            last.push(h1);
            last.push(m.twin[h0]);
        }
    };
    for h in 0..n {
        if edge[h] && !done[h] && deg[m.node[h]] != 2 {
            chain(h, false, &mut done);
        }
    }
    for h in 0..n {
        if edge[h] && !done[h] {
            // начало — самый дальний узел цепи: он точно угол, а не точка прямой
            let (mut b, mut g) = (h, h);
            loop {
                if len(sub(m.pos[m.node[g]], m.pos[m.node[h]])) > len(sub(m.pos[m.node[b]], m.pos[m.node[h]])) {
                    b = g;
                }
                g = step(g);
                if g == h {
                    break;
                }
            }
            chain(b, true, &mut done);
        }
    }
    o.next = last.iter().map(|&h| side[step(h)]).collect();
    o
}

/// обходы сторон; контур, прошедший узел дважды, делится на простые
fn loops(from: &[usize], nx: &[usize], on: &[bool]) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    let mut done = vec![false; from.len()];
    for s in 0..from.len() {
        if done[s] || !on[s] {
            continue;
        }
        let mut path: Vec<usize> = Vec::new();
        let mut at: FxMap<usize, usize> = FxMap::default();
        let mut h = s;
        loop {
            if let Some(&i) = at.get(&from[h]) {
                let cut = path.split_off(i);
                for &g in &cut {
                    at.remove(&from[g]);
                }
                out.push(cut);
            }
            if done[h] {
                break;
            }
            done[h] = true;
            at.insert(from[h], path.len());
            path.push(h);
            h = nx[h];
        }
        if !path.is_empty() {
            out.push(path);
        }
    }
    out
}

/// узлы, где край куска пересекает себя или подходит к себе вплотную: такую
/// грань CAD теряет целиком, поэтому треугольники у этих узлов идут отдельно
fn tight(m: &Mesh, o: &Outline, sides: &[usize], n: P) -> Vec<usize> {
    let mut out = Vec::new();
    if sides.len() < 4 {
        return out;
    }
    let x = across(n);
    let y = cross(n, x);
    let two = |v: usize| [dot(m.pos[v], x), dot(m.pos[v], y)];
    let mut e: Vec<([f64; 2], [f64; 2], usize)> = sides.iter().map(|&s| (two(o.from[s]), two(o.to(s)), s)).collect();
    e.sort_by(|a, b| a.0[0].min(a.1[0]).total_cmp(&b.0[0].min(b.1[0])).then(a.2.cmp(&b.2)));
    let gap = |a: [f64; 2], b: [f64; 2]| ((a[0] - b[0]) * (a[0] - b[0]) + (a[1] - b[1]) * (a[1] - b[1])).sqrt();
    // короткая сторона сама сближает своих соседей — это не касание
    let mut short: Vec<(usize, usize)> = Vec::new();
    for &(a, b, s) in &e {
        if gap(a, b) < NEAR {
            short.push((o.from[s].min(o.to(s)), o.from[s].max(o.to(s))));
        }
    }
    short.sort();
    let turn = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let dist = |p: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        let l = gap(a, b);
        if l == 0.0 {
            return gap(p, a);
        }
        let t = (((p[0] - a[0]) * (b[0] - a[0]) + (p[1] - a[1]) * (b[1] - a[1])) / (l * l)).clamp(0.0, 1.0);
        gap(p, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
    };
    for i in 0..e.len() {
        let (a, b, s) = e[i];
        let far = a[0].max(b[0]) + NEAR;
        for &(c, d, q) in &e[i + 1..] {
            if c[0].min(d[0]) > far {
                break;
            }
            if c[1].max(d[1]) < a[1].min(b[1]) - NEAR || c[1].min(d[1]) > a[1].max(b[1]) + NEAR {
                continue;
            }
            if turn(a, b, c) * turn(a, b, d) < 0.0 && turn(c, d, a) * turn(c, d, b) < 0.0 {
                out.extend([o.from[s], o.to(s), o.from[q], o.to(q)]);
                continue;
            }
            let ends = |s: usize| [o.from[s], o.to(s)];
            for (p, v, k, l, h) in [(a, ends(s)[0], c, d, q), (b, ends(s)[1], c, d, q), (c, ends(q)[0], a, b, s), (d, ends(q)[1], a, b, s)] {
                let [f, t] = ends(h);
                if v == f || v == t || dist(p, k, l) >= NEAR {
                    continue;
                }
                let tied = |w: usize| short.binary_search(&(v.min(w), v.max(w))).is_ok();
                if !tied(f) && !tied(t) {
                    out.push(v);
                }
            }
        }
    }
    out
}

/// круглая поверхность: ось через c вдоль d; радиус r на высоте 0 и k — его
/// прибавка на миллиметр высоты (0 — цилиндр)
#[derive(Clone, Copy)]
struct Round {
    c: P,
    d: P,
    r: f64,
    k: f64,
    out: bool, // грань смотрит от оси
}
impl Round {
    fn h(&self, p: P) -> f64 {
        dot(sub(p, self.c), self.d)
    }
    fn dist(&self, p: P) -> f64 {
        let q = sub(p, self.c);
        len(sub(q, mul(self.d, dot(q, self.d))))
    }
    fn holds(&self, p: P) -> bool {
        (self.dist(p) - self.r - self.k * self.h(p)).abs() <= TOL
    }
}

/// Окружности с общим центром по кольцам точек (наименьшие квадраты Косы):
/// центр и радиусы. Порознь центры коротких дуг разошлись бы
fn fit(rings: &[&[[f64; 2]]]) -> Option<([f64; 2], Vec<f64>)> {
    let mean = |v: &mut dyn Iterator<Item = f64>, n: usize| v.sum::<f64>() / n as f64;
    let n: usize = rings.iter().map(|r| r.len()).sum();
    let o = [0, 1].map(|k| mean(&mut rings.iter().flat_map(|r| r.iter()).map(|p| p[k]), n));
    let (mut xx, mut xy, mut yy, mut xz, mut yz) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for r in rings {
        let z = |p: &[f64; 2]| (p[0] - o[0]) * (p[0] - o[0]) + (p[1] - o[1]) * (p[1] - o[1]);
        let m = [mean(&mut r.iter().map(|p| p[0]), r.len()), mean(&mut r.iter().map(|p| p[1]), r.len())];
        let mz = mean(&mut r.iter().map(z), r.len());
        for p in *r {
            let (x, y, z) = (p[0] - m[0], p[1] - m[1], z(p) - mz);
            xx += x * x;
            xy += x * y;
            yy += y * y;
            xz += x * z;
            yz += y * z;
        }
    }
    let det = xx * yy - xy * xy;
    if !(det > 1e-14 * (xx + yy) * (xx + yy)) {
        return None;
    }
    let c = [o[0] + (xz * yy - yz * xy) / det / 2.0, o[1] + (yz * xx - xz * xy) / det / 2.0];
    let far = |p: &[f64; 2]| ((p[0] - c[0]) * (p[0] - c[0]) + (p[1] - c[1]) * (p[1] - c[1])).sqrt();
    let rs: Vec<f64> = rings.iter().map(|r| mean(&mut r.iter().map(far), r.len())).collect();
    if rs.iter().all(|r| r.is_finite()) { Some((c, rs)) } else { None }
}
/// почти круглое число — круглым: 3.99985 → 4 (вершины стоят на микронной
/// сетке); годится ли, решает проверка всех вершин
fn neat(r: f64) -> f64 {
    for (grid, near) in [(100.0, 5e-4), (1000.0, 1e-4)] {
        let q = (r * grid + 0.5).floor() / grid;
        if (q - r).abs() < near {
            return q;
        }
    }
    r
}

struct Shape<'a> {
    m: &'a Mesh,
    o: &'a Outline,
    planes: &'a [Plane],
    /// единственный контур куска (у кусков с дырами — пусто)
    ring: Vec<Vec<usize>>,
    rounds: Vec<Round>,
    of: Vec<Option<usize>>,
}
impl Shape<'_> {
    fn a(&self, s: usize) -> P {
        self.m.pos[self.o.from[s]]
    }
    fn b(&self, s: usize) -> P {
        self.m.pos[self.o.to(s)]
    }
    fn turn_ok(&self, a: usize, b: usize) -> bool {
        let c = dot(self.planes[a].n, self.planes[b].n);
        (COS_STEP..0.999_999).contains(&c)
    }

    /// Полоски вдоль d. Кусок подходит, если поперёк d он — отрезок: все
    /// вершины на двух его концах. Ответ — концы; первый — тот, что у стороны s
    fn strip(&self, s: usize, d: P) -> Option<(P, P)> {
        let flat = |p: P| sub(p, mul(d, dot(p, d)));
        let ring = &self.ring[self.o.reg[s]];
        let p0 = flat(self.a(s));
        let mut p1 = p0;
        for &h in ring {
            let q = flat(self.a(h));
            if len(sub(q, p0)) > len(sub(p1, p0)) {
                p1 = q;
            }
        }
        let w = len(sub(p1, p0));
        let near = |h: usize| len(sub(flat(self.a(h)), p0)).min(len(sub(flat(self.a(h)), p1)));
        if w < TOL * 4.0 || ring.is_empty() || ring.iter().any(|&h| near(h) > TOL) {
            return None;
        }
        Some((p0, p1))
    }

    /// цилиндр от стороны s — ребра между двумя полосками
    fn cylinder(&self, s: usize) -> Option<(Round, Vec<usize>)> {
        let (r0, r1) = (self.o.reg[s], self.o.reg[s ^ 1]);
        if !self.turn_ok(r0, r1) {
            return None;
        }
        let d = unit(sub(self.b(s), self.a(s)));
        let x = across(d);
        let y = cross(d, x);
        let two = |p: P| [dot(p, x), dot(p, y)];
        let (a0, a1) = self.strip(s, d)?;
        let (_, b1) = self.strip(s ^ 1, d)?;
        let mut pts = vec![two(a1), two(a0), two(b1)];
        let mut got = vec![r0, r1];
        let one = |pts: &[[f64; 2]]| fit(&[pts]).map(|(c, r)| (c, r[0]));
        let (mut c, mut r) = one(&pts)?;
        let mut sides = mul(d, len(sub(self.b(s), self.a(s))));
        let mut i = 0;
        while i < got.len() {
            let ring = &self.ring[got[i]];
            i += 1;
            for &h in ring {
                let e = sub(self.b(h), self.a(h));
                if len(sub(e, mul(d, dot(e, d)))) > TOL {
                    continue;
                }
                let q = self.o.reg[h ^ 1];
                if got.contains(&q) || self.of[q].is_some() || !self.turn_ok(self.o.reg[h], q) {
                    continue;
                }
                let Some((_, far)) = self.strip(h ^ 1, d) else { continue };
                let f = two(far);
                let off = |c: [f64; 2], r: f64| (((f[0] - c[0]) * (f[0] - c[0]) + (f[1] - c[1]) * (f[1] - c[1])).sqrt() - r).abs();
                if off(c, r) > TOL * 2.0 {
                    continue;
                }
                pts.push(f);
                match one(&pts) {
                    Some((c2, r2)) if off(c2, r2) <= TOL => (c, r) = (c2, r2),
                    _ => {
                        pts.pop();
                        continue;
                    }
                }
                sides = if dot(e, d) < 0.0 { sub(sides, e) } else { add(sides, e) };
                got.push(q);
            }
        }
        if got.len() < MIN_STRIPS {
            return None;
        }
        // ось — по всем сторонам сразу, центр — по всем вершинам
        let ps: Vec<P> = got.iter().flat_map(|&g| self.ring[g].iter().map(|&h| self.a(h))).collect();
        let ext = ps.iter().fold(0.0f64, |e, p| e.max(dot(sub(*p, ps[0]), d).abs()));
        let d = snap_dir(unit(sides), ext * 2.0);
        self.round(d, &ps, &[], &got).map(|r| (r, got))
    }

    /// поверхность с осью d через кольца точек ps и qs (qs пуст — цилиндр)
    fn round(&self, d: P, ps: &[P], qs: &[P], got: &[usize]) -> Option<Round> {
        let x = across(d);
        let y = cross(d, x);
        let two = |v: &[P]| v.iter().map(|p| [dot(*p, x), dot(*p, y)]).collect::<Vec<_>>();
        let mid = |v: &[P]| v.iter().map(|p| dot(*p, d)).sum::<f64>() / v.len() as f64;
        let place = |c: [f64; 2], h: f64| add(add(mul(x, c[0]), mul(y, c[1])), mul(d, h));
        let mut s = if qs.is_empty() {
            let (c, r) = fit(&[&two(ps)])?;
            Round { c: place(c, mid(ps)), d, r: r[0], k: 0.0, out: true }
        } else {
            // вершина конуса — кольцо из одной точки, радиус ровно 0
            let one = |v: &[P]| v.iter().all(|p| *p == v[0]);
            let (c, r) = fit(&[&two(ps), &two(qs)])?;
            let (rp, rq) = (if one(ps) { 0.0 } else { r[0] }, if one(qs) { 0.0 } else { r[1] });
            let (hp, hq) = (mid(ps), mid(qs));
            if (hq - hp).abs() < TOL * 2.0 {
                return None;
            }
            let of = |rp: f64, rq: f64| Round { c: place(c, hp), d, r: rp, k: (rq - rp) / (hq - hp), out: true };
            let q = of(neat(rp), neat(rq));
            if ps.iter().chain(qs).all(|p| q.holds(*p)) { q } else { of(rp, rq) }
        };
        // ось, которая уже есть у соседней поверхности, — та же самая
        for t in &self.rounds {
            let far = ps.iter().chain(qs).fold(1.0f64, |e, p| e.max(len(sub(*p, t.c))));
            if len(cross(t.d, d)) * far < TOL && t.dist(s.c) < TOL {
                let h = t.h(s.c);
                let sign = if dot(t.d, d) < 0.0 { -1.0 } else { 1.0 };
                let q = Round { c: add(t.c, mul(t.d, h)), d: t.d, k: s.k * sign, ..s };
                if ps.iter().chain(qs).all(|p| q.holds(*p)) {
                    s = q;
                    break;
                }
            }
        }
        if qs.is_empty() {
            let q = Round { r: neat(s.r), ..s };
            if ps.iter().all(|p| q.holds(*p)) {
                s = q;
            }
        }
        if !ps.iter().chain(qs).all(|p| s.holds(*p)) {
            return None;
        }
        // наружу или внутрь — у всех полосок одинаково; шаг дуги не крупнее меры
        let mut sign = 0.0;
        for &g in got {
            let ring = &self.ring[g];
            let mut c = [0.0; 3];
            for &h in ring {
                c = add(c, self.a(h));
            }
            let q = sub(mul(c, 1.0 / ring.len() as f64), s.c);
            let q = sub(q, mul(s.d, dot(q, s.d)));
            let v = dot(q, self.planes[g].n);
            if v == 0.0 || v * sign < 0.0 {
                return None;
            }
            sign = v;
            // у конуса мера — меньшее кольцо: фаска наследует шаг отверстия
            let mut least = f64::INFINITY;
            for &h in ring {
                let e = sub(self.b(h), self.a(h));
                let w = len(sub(e, mul(s.d, dot(e, s.d))));
                let (ra, rb) = (s.dist(self.a(h)), s.dist(self.b(h)));
                let r = ra.max(rb);
                // образующая: оба конца на одном луче от оси
                if s.k != 0.0 && ((s.h(self.a(h)) - s.h(self.b(h))).abs() > TOL || r <= TOL) || w <= TOL {
                    continue;
                }
                let sag = r - (r * r - w * w / 4.0).max(0.0).sqrt();
                // от 70 отрезков на круг — круг при любом размере
                least = least.min(if w > 0.27 * r { sag / SAG_COARSE } else if w > 0.09 * r { sag / SAG } else { 0.0 });
            }
            if least > 1.0 {
                return None;
            }
        }
        s.out = sign > 0.0;
        Some(s)
    }

    /// конус от стороны s между двумя трапециями (у вершины — треугольниками)
    fn cone(&self, s: usize) -> Option<(Round, Vec<usize>)> {
        if !self.turn_ok(self.o.reg[s], self.o.reg[s ^ 1]) {
            return None;
        }
        // для стороны a→b: дальние концы того же куска у кольца a и у кольца b
        // и сторона, что их соединяет
        let far = |s: usize| -> Option<(P, P, usize)> {
            let r = &self.ring[self.o.reg[s]];
            let i = r.iter().position(|&h| h == s)?;
            let g = |k: usize| r[(i + k) % r.len()];
            match r.len() {
                4 => Some((self.a(g(3)), self.a(g(2)), g(2))),
                _ => None,
            }
        };
        let tip = |s: usize, at_a: bool| -> Option<(P, P, usize)> {
            let r = &self.ring[self.o.reg[s]];
            if r.len() != 3 {
                return None;
            }
            let i = r.iter().position(|&h| h == s)?;
            let q = self.a(r[(i + 2) % 3]);
            // вершина конуса в a: дальняя сторона q→a; в b: b→q
            Some(if at_a { (self.a(s), q, r[(i + 2) % 3]) } else { (q, self.b(s), r[(i + 1) % 3]) })
        };
        let (a, b) = (self.a(s), self.b(s));
        // Куда может смотреть ось: по трём точкам короткой дуги её не видно,
        // а плоскость, в которую конус упирается, её знает
        let mut hints: Vec<P> = vec![[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        for q in [s, s ^ 1] {
            for &h in &self.ring[self.o.reg[q]] {
                if h >> 1 != s >> 1 {
                    hints.push(self.planes[self.o.reg[h ^ 1]].n);
                }
            }
        }
        let kind = if self.ring[self.o.reg[s]].len() == 3 { 1 } else { 0 };
        for mode in if kind == 1 { 1..3 } else { 0..1 } {
            // у пары стороны (s^1 идёт b→a) кольца меняются местами
            let look = |h: usize, up: bool| -> Option<(P, P, usize)> {
                let r = match mode {
                    0 => far(h),
                    1 => tip(h, up),
                    _ => tip(h, !up),
                }?;
                Some(if up { r } else { (r.1, r.0, r.2) })
            };
            let (Some(l), Some(r)) = (look(s, true), look(s ^ 1, false)) else { continue };
            let mut ps = vec![l.0, a, r.0];
            let mut qs = vec![l.1, b, r.1];
            let mut got = vec![self.o.reg[s], self.o.reg[s ^ 1]];
            // дальше — в обе стороны; l.2 идёт против s, r.2 — как s
            for (back, start) in [(true, l.2), (false, r.2)] {
                // сторона start принадлежит последнему куску; за ней — сосед
                let mut h = start ^ 1;
                loop {
                    let q = self.o.reg[h];
                    if got.contains(&q) || self.of[q].is_some() || !self.turn_ok(q, self.o.reg[h ^ 1]) {
                        break;
                    }
                    // h идёт от кольца a к b, если шли назад
                    let Some(n) = look(h, back) else { break };
                    let (p2, q2) = if back { ((n.0, ps[0]), (n.1, qs[0])) } else { ((n.0, ps[ps.len() - 1]), (n.1, qs[qs.len() - 1])) };
                    let same = |u: f64, v: f64| (u - v).abs() <= TOL * 2.0 + 0.002 * u.max(v);
                    // шаг кольца — как у соседей: грубый отсев до точной проверки
                    if !same(len(sub(p2.0, p2.1)), len(sub(ps[0], ps[1]))) || !same(len(sub(q2.0, q2.1)), len(sub(qs[0], qs[1]))) {
                        break;
                    }
                    if back {
                        ps.insert(0, n.0);
                        qs.insert(0, n.1);
                    } else {
                        ps.push(n.0);
                        qs.push(n.1);
                    }
                    if ps.len() > 4 && self.cone_of(&ps, &qs, &[], &hints).is_none() {
                        if back {
                            ps.remove(0);
                            qs.remove(0);
                        } else {
                            ps.pop();
                            qs.pop();
                        }
                        break;
                    }
                    got.push(q);
                    h = n.2 ^ 1;
                }
            }
            if got.len() >= MIN_STRIPS {
                if let Some(r) = self.cone_of(&ps, &qs, &got, &hints) {
                    return Some((r, got));
                }
            }
        }
        None
    }
    fn cone_of(&self, ps: &[P], qs: &[P], got: &[usize], hints: &[P]) -> Option<Round> {
        let mut n = [0.0; 3];
        for v in [ps, qs] {
            for w in v[1..].windows(2) {
                n = add(n, cross(sub(w[0], v[0]), sub(w[1], v[0])));
            }
        }
        if len(n) == 0.0 {
            return None;
        }
        let ext = ps.iter().chain(qs).fold(0.0f64, |e, p| e.max(len(sub(*p, ps[0]))));
        let n = unit(n);
        // ось соседней поверхности или плоскости точнее, чем по короткой дуге
        for d in self.rounds.iter().map(|t| t.d).chain(hints.iter().copied()) {
            let d = if dot(d, n) < 0.0 { mul(d, -1.0) } else { d };
            if dot(d, n) > 0.98 {
                if let Some(r) = self.round(d, ps, qs, got) {
                    return Some(r);
                }
            }
        }
        self.round(snap_dir(n, ext), ps, qs, got)
    }

    fn find_rounds(&mut self) {
        // Полоса шара — и конус вокруг его оси, и короткий «цилиндр» поперёк:
        // побеждает поверхность, у которой больше полосок. Занятые выбывают,
        // остатки ищутся заново
        let ne = self.o.from.len() / 2;
        let mut live = vec![[true; 2]; ne];
        loop {
            let mut all: Vec<(usize, usize, bool, Vec<usize>)> = Vec::new();
            let mut seen = vec![[false; 2]; ne];
            for e in 0..ne {
                let (a, b) = (self.o.reg[2 * e], self.o.reg[2 * e + 1]);
                if self.of[a].is_some() || self.of[b].is_some() || self.ring[a].is_empty() || self.ring[b].is_empty() {
                    continue;
                }
                for cone in [false, true] {
                    if seen[e][cone as usize] || !live[e][cone as usize] {
                        continue;
                    }
                    let Some((_, got)) = (if cone { self.cone(2 * e) } else { self.cylinder(2 * e) }) else {
                        live[e][cone as usize] = false;
                        continue;
                    };
                    // остальные рёбра между этими полосками дали бы то же самое
                    let set: std::collections::HashSet<usize> = got.iter().copied().collect();
                    for &g in &got {
                        for &h in &self.ring[g] {
                            if set.contains(&self.o.reg[h ^ 1]) {
                                seen[h / 2][cone as usize] = true;
                            }
                        }
                    }
                    all.push((got.len(), e, cone, got));
                }
            }
            if all.is_empty() {
                return;
            }
            all.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)).then(a.1.cmp(&b.1)));
            for (_, e, cone, got) in all {
                if got.iter().any(|&g| self.of[g].is_some()) {
                    continue;
                }
                // ось могла появиться у соседа — считаем поверхность ещё раз
                let Some((r, got)) = (if cone { self.cone(2 * e) } else { self.cylinder(2 * e) }) else { continue };
                for g in got {
                    self.of[g] = Some(self.rounds.len());
                }
                self.rounds.push(r);
            }
        }
    }

    /// сторона полоски вдоль образующей (не хорда дуги)
    fn along(&self, s: usize, r: &Round) -> bool {
        let (a, b) = (sub(self.a(s), r.c), sub(self.b(s), r.c));
        let (a, b) = (sub(a, mul(r.d, dot(a, r.d))), sub(b, mul(r.d, dot(b, r.d))));
        let (la, lb) = (len(a), len(b));
        // одно направление от оси; у вершины конуса направления нет
        if la <= TOL || lb <= TOL {
            return true;
        }
        dot(a, b) > 0.0 && len(cross(a, b)) <= 2.0 * TOL * la.max(lb)
    }
    fn level(&self, s: usize, r: &Round) -> bool {
        (r.h(self.a(s)) - r.h(self.b(s))).abs() <= TOL
    }

    /// Убрать полоски, чья хорда не вправе стать дугой: сосед — не секущая
    /// плоскость и не соосная поверхность с той же окружностью
    fn settle(&mut self, on_reg: &[Vec<usize>]) {
        let ns = self.o.from.len();
        let mut clear: Vec<Option<bool>> = vec![None; ns];
        loop {
            // сколько хорд поверхности на каждом плоском куске
            let mut cuts: FxMap<(usize, usize), usize> = FxMap::default();
            for s in 0..ns {
                if let (Some(i), None) = (self.of[self.o.reg[s]], self.of[self.o.reg[s ^ 1]]) {
                    if !self.along(s, &self.rounds[i]) {
                        *cuts.entry((self.o.reg[s ^ 1], i)).or_insert(0) += 1;
                    }
                }
            }
            let mut bad = Vec::new();
            for s in 0..ns {
                let g = self.o.reg[s];
                let Some(i) = self.of[g] else { continue };
                let r = self.rounds[i];
                if self.along(s, &r) {
                    continue;
                }
                let q = self.o.reg[s ^ 1];
                let ok = match self.of[q] {
                    Some(j) if j == i => false,
                    Some(j) => {
                        let t = self.rounds[j];
                        let c = add(r.c, mul(r.d, r.h(self.a(s))));
                        !self.along(s ^ 1, &t)
                            && self.level(s, &r)
                            && self.level(s, &t)
                            && t.dist(c) <= TOL
                            && len(cross(t.d, r.d)) * r.dist(self.a(s)) <= TOL
                    }
                    None => {
                        let n = self.planes[q].n;
                        let k = dot(n, r.d).abs();
                        let square = len(cross(n, r.d)) * r.dist(self.a(s)) <= TOL;
                        (square && self.level(s, &r) || r.k == 0.0 && k > 0.2)
                            && cuts[&(q, i)] >= 2
                            && *clear[s].get_or_insert_with(|| self.bulge_clear(s, &r, &on_reg[q]))
                    }
                };
                if !ok {
                    bad.push(g);
                }
            }
            if bad.is_empty() {
                return;
            }
            for g in bad {
                self.of[g] = None;
            }
        }
    }
    /// дуга вместо хорды не заденет других сторон плоского куска (с запасом:
    /// у соседней дуги своя стрелка)
    fn bulge_clear(&self, s: usize, r: &Round, sides: &[usize]) -> bool {
        let (a, b) = (self.a(s), self.b(s));
        let n = self.planes[self.o.reg[s ^ 1]].n;
        let mid = mul(add(a, b), 0.5);
        let q = sub(mid, r.c);
        let q = sub(q, mul(r.d, dot(q, r.d)));
        let l = len(q);
        // вдоль оси до секущей плоскости
        let v = mul(q, 1.0 / l);
        let v = sub(v, mul(r.d, dot(v, n) / dot(r.d, n)));
        let top = add(mid, mul(v, (r.dist(a) - l) * 2.0));
        let x = unit(sub(b, a));
        let y = cross(n, x);
        let two = |p: P| [dot(sub(p, a), x), dot(sub(p, a), y)];
        let tri = [two(a), two(top), two(b)];
        let turn = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let up = tri[1][1];
        for &h in sides {
            if h >> 1 == s >> 1 {
                continue;
            }
            let (p, q) = (two(self.a(h)), two(self.b(h)));
            if p[0].max(q[0]) < 0.0 || p[0].min(q[0]) > tri[2][0] {
                continue;
            }
            if (p[1].max(q[1])) < up.min(0.0) || p[1].min(q[1]) > up.max(0.0) {
                continue;
            }
            // соседние стороны касаются хорды концом: важен их другой конец
            let inside = |p: [f64; 2]| {
                let w = [turn(tri[0], tri[1], p), turn(tri[1], tri[2], p), turn(tri[2], tri[0], p)];
                w.iter().all(|x| *x > 0.0) || w.iter().all(|x| *x < 0.0)
            };
            if inside(p) || inside(q) {
                return false;
            }
            for (u, v) in [(tri[0], tri[1]), (tri[1], tri[2])] {
                if turn(u, v, p) * turn(u, v, q) < 0.0 && turn(p, q, u) * turn(p, q, v) < 0.0 {
                    return false;
                }
            }
        }
        true
    }
}

/// число STEP: до digits знаков, без хвоста нулей, с точкой
fn num(x: f64, digits: usize) -> String {
    let mut t = format!("{x:.digits$}");
    while t.ends_with('0') {
        t.pop();
    }
    if t == "-0." { "0.".into() } else { t }
}

struct Out {
    lines: String,
    id: usize,
}
impl Out {
    fn add(&mut self, txt: &str) -> usize {
        let id = self.id;
        self.lines.push('#');
        self.lines.push_str(&id.to_string());
        self.lines.push('=');
        self.lines.push_str(txt);
        self.lines.push_str(";\n");
        self.id += 1;
        id
    }
    fn point(&mut self, p: P) -> usize {
        self.add(&format!("CARTESIAN_POINT('',({},{},{}))", num(p[0], 6), num(p[1], 6), num(p[2], 6)))
    }
    fn dir(&mut self, p: P) -> usize {
        self.add(&format!("DIRECTION('',({},{},{}))", num(p[0], 12), num(p[1], 12), num(p[2], 12)))
    }
    fn axes(&mut self, o: P, z: P, x: P) -> usize {
        let (o, z, x) = (self.point(o), self.dir(z), self.dir(x));
        self.add(&format!("AXIS2_PLACEMENT_3D('',#{o},#{z},#{x})"))
    }
}
fn refs(v: &[usize]) -> String {
    let s: Vec<String> = v.iter().map(|i| format!("#{i}")).collect();
    s.join(",")
}

/// что получилось: граней плоских, цилиндров, конусов
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct StepStat {
    pub planes: usize,
    pub cylinders: usize,
    pub cones: usize,
}

/// Строки раздела DATA от #19 (после общей шапки) до конца; `%N` — место
/// имени модели (уже с удвоенными кавычками). None — писать гранёный вид
pub fn step_solid(pos: &[f32]) -> Option<(String, StepStat)> {
    let m = mesh_of(pos)?;
    let mut how = vec![WHOLE; m.t.len()];
    let mut at = vec![0usize; m.pos.len()]; // узел → его вершина
    (0..m.node.len()).for_each(|h| at[m.node[h]] = m.t[h / 3][h % 3]);
    // узлы, у вершины которых есть ещё один: там края касаются
    let mut count = vec![0usize; m.v.len()];
    at.iter().for_each(|&v| count[v] += 1);
    let shared: Vec<bool> = at.iter().map(|&v| count[v] > 1).collect();
    let mut met = vec![usize::MAX; m.v.len()];
    // кусок с негодным контуром делится мельче — и заново
    for pass in 0..10 {
        let (reg, planes) = regions(&m, &how);
        if reg.is_empty() {
            return None;
        }
        let o = outline(&m, &reg, &how, &shared);
        let all = loops(&o.from, &o.next, &vec![true; o.from.len()]);
        let mut of_reg: Vec<Vec<Vec<usize>>> = vec![Vec::new(); planes.len()];
        for l in all {
            of_reg[o.reg[l[0]]].push(l);
        }
        let area = |l: &[usize], n: P| {
            let a = m.pos[o.from[l[0]]];
            let mut s = [0.0; 3];
            for &h in l {
                s = add(s, cross(sub(m.pos[o.from[h]], a), sub(m.pos[o.to(h)], a)));
            }
            dot(s, n)
        };
        let mut bad = vec![false; planes.len()];
        let mut cross_at: Vec<(usize, usize)> = Vec::new(); // кусок и вершина
        let mut hopeless = false;
        let mut again = false;
        for (r, ls) in of_reg.iter().enumerate() {
            let outer = ls.iter().filter(|l| area(l, planes[r].n) > 0.0).count();
            if outer != 1 || ls.iter().any(|l| l.len() < 3) {
                bad[r] = true;
                hopeless = true;
            }
            if pass < 6 {
                cross_at.extend(tight(&m, &o, &ls.concat(), planes[r].n).into_iter().map(|n| (r, at[n])));
            }
            for &h in ls.iter().flatten() {
    let v = at[o.from[h]];
                bad[r] |= met[v] == r;
                met[v] = r;
            }
        }
        met.fill(usize::MAX);
        for t in 0..m.t.len() {
            if bad[reg[t]] && how[t] != ALONE {
                how[t] += 1;
                again = true;
            }
        }
        // касание — беда местная: отдельно идут только треугольники у него
        cross_at.sort();
        cross_at.dedup();
        for t in 0..m.t.len() {
            if how[t] != ALONE && !bad[reg[t]] && m.t[t].iter().any(|&v| cross_at.binary_search(&(reg[t], v)).is_ok()) {
                how[t] = ALONE;
                again = true;
            }
        }
        if again {
            continue;
        }
        // касания у самих треугольников — уже щепки сетки
        if hopeless {
            return None;
        }
        let sides: Vec<Vec<usize>> = of_reg.iter().map(|ls| ls.concat()).collect();
        let ring = of_reg.into_iter().map(|mut ls| if ls.len() == 1 { ls.remove(0) } else { Vec::new() }).collect();
        let mut sh = Shape { m: &m, o: &o, planes: &planes, ring, rounds: Vec::new(), of: vec![None; planes.len()] };
        sh.find_rounds();
        sh.settle(&sides);
        return write(&sh, &reg);
    }
    None
}

/// кривая ребра: прямая или дуга сечения поверхности
#[derive(Clone, Copy, PartialEq)]
enum Curve {
    Line,
    Arc(usize),
}
struct Edge {
    a: usize,
    b: usize,
    curve: Curve,
    side: usize, // первая сторона, по ней — плоскость сечения и ход дуги
}

fn write(sh: &Shape, reg: &[usize]) -> Option<(String, StepStat)> {
    let (m, o) = (sh.m, sh.o);
    let (nr, ns) = (sh.planes.len(), o.from.len());
    // круглые куски — в грани: соседи по образующей, одна половина оборота
    let mut p: Vec<usize> = (0..nr).collect();
    let half: Vec<bool> = (0..nr)
        .map(|g| {
            let Some(i) = sh.of[g] else { return false };
            let r = sh.rounds[i];
            let x = across(r.d);
            let y = cross(r.d, x);
            let mut c = [0.0; 3];
            for &h in &sh.ring[g] {
                c = add(c, sh.a(h));
            }
            let c = sub(mul(c, 1.0 / sh.ring[g].len() as f64), r.c);
            dot(c, y) > 0.0
        })
        .collect();
    for s in 0..ns {
        let (a, b) = (o.reg[s], o.reg[s ^ 1]);
        if let Some(i) = sh.of[a] {
            if sh.of[b] == Some(i) && half[a] == half[b] && sh.along(s, &sh.rounds[i]) {
                join(&mut p, a, b);
            }
        }
    }
    let face: Vec<usize> = (0..nr).map(|g| find(&mut p, g)).collect();
    let on: Vec<bool> = (0..ns).map(|s| face[o.reg[s]] != face[o.reg[s ^ 1]]).collect();
    let nx: Vec<usize> = (0..ns)
        .map(|s| {
            // внутри круглой грани обходить нечего (и узел мог остаться без края)
            if !on[s] {
                return usize::MAX;
            }
            let mut g = o.next[s];
            while !on[g] {
                g = o.next[g ^ 1];
            }
            g
        })
        .collect();
    let mut deg = vec![0usize; m.pos.len()];
    for s in 0..ns {
        if on[s] {
            deg[o.from[s]] += 1;
        }
    }
    let curve = |s: usize| {
        let arc = |s: usize| sh.of[o.reg[s]].filter(|&i| !sh.along(s, &sh.rounds[i]));
        match (arc(s), arc(s ^ 1)) {
            (Some(a), Some(b)) => Curve::Arc(a.min(b)),
            (Some(a), None) | (None, Some(a)) => Curve::Arc(a),
            _ => Curve::Line,
        }
    };
    // хорды одной дуги подряд — одно ребро
    let mut edges: Vec<Edge> = Vec::new();
    let mut of_side: Vec<(usize, bool)> = vec![(usize::MAX, true); ns];
    // сторона s — продолжение дуги предыдущей: в её начале только две грани
    let runs_on = |s: usize| deg[o.from[s]] == 2 && curve(s) != Curve::Line && curve(nx[s ^ 1]) == curve(s);
    for s in 0..ns {
        if !on[s] || of_side[s].0 != usize::MAX || runs_on(s) {
            continue;
        }
        let e = edges.len();
        let mut h = s;
        loop {
            of_side[h] = (e, true);
            of_side[h ^ 1] = (e, false);
            let g = nx[h];
            if !runs_on(g) {
                break;
            }
            h = g;
        }
        edges.push(Edge { a: o.from[s], b: o.to(h), curve: curve(s), side: s });
        if o.from[s] == o.to(h) {
            return None;
        }
    }
    if (0..ns).any(|s| on[s] && of_side[s].0 == usize::MAX) {
        return None;
    }
    // контуры граней рёбрами
    let ne = edges.len();
    let mut first = vec![usize::MAX; ne * 2]; // ребро с направлением → его следующая сторона
    let mut efrom = vec![0; ne * 2];
    let mut eface = vec![0; ne * 2];
    for s in 0..ns {
        if !on[s] {
            continue;
        }
        let (e, fwd) = of_side[s];
        let k = 2 * e + !fwd as usize;
        let g = nx[s];
        let (e2, f2) = of_side[g];
        if e2 != e || f2 != fwd {
            first[k] = 2 * e2 + !f2 as usize;
        }
        efrom[k] = if fwd { edges[e].a } else { edges[e].b };
        eface[k] = face[o.reg[s]];
    }
    if first.contains(&usize::MAX) {
        return None;
    }
    let mut bounds: Vec<Vec<Vec<usize>>> = vec![Vec::new(); nr];
    for l in loops(&efrom, &first, &vec![true; ne * 2]) {
        if l.len() < 2 || l.len() == 2 && l.iter().all(|&k| edges[k / 2].curve == Curve::Line) {
            return None;
        }
        bounds[eface[l[0]]].push(l);
    }

    // оболочки: наружные — тела, вывернутые — полости в них
    let mut q: Vec<usize> = (0..nr).collect();
    for s in 0..ns {
        join(&mut q, o.reg[s], o.reg[s ^ 1]);
    }
    let shell_of: Vec<usize> = (0..nr).map(|g| find(&mut q, g)).collect();
    let mut vol = vec![0.0; nr];
    for (t, c) in m.t.iter().enumerate() {
        let [a, b, c] = c.map(|i| m.v[i]);
        vol[shell_of[reg[t]]] += dot(a, cross(b, c));
    }

    let mut w = Out { lines: String::new(), id: FIRST_ID };
    let mut vert = vec![0usize; m.pos.len()];
    let mut pt = vec![0usize; m.pos.len()];
    for e in &edges {
        for n in [e.a, e.b] {
            if vert[n] == 0 {
                pt[n] = w.point(m.pos[n]);
                vert[n] = w.add(&format!("VERTEX_POINT('',#{})", pt[n]));
            }
        }
    }
    let mut eid = Vec::with_capacity(ne);
    for e in &edges {
        let (a, b) = (m.pos[e.a], m.pos[e.b]);
        let (c, same) = match e.curve {
            Curve::Line => {
                let l = len(sub(b, a));
                let d = w.dir(unit(sub(b, a)));
                let v = w.add(&format!("VECTOR('',#{d},{})", num(l, 6)));
                (w.add(&format!("LINE('',#{},#{v})", pt[e.a])), true)
            }
            Curve::Arc(i) => {
                let r = sh.rounds[i];
                let s = e.side;
                let a2 = sh.b(s); // конец первой хорды: по ней — ход дуги
                // секущая плоскость, если она косая
                let flat = [o.reg[s], o.reg[s ^ 1]].into_iter().find(|&g| sh.of[g].is_none()).map(|g| sh.planes[g]);
                let slant = flat.filter(|p| r.k == 0.0 && len(cross(p.n, r.d)) * r.r > TOL);
                let (c, z, id) = match slant {
                    Some(p) => {
                        let k = dot(p.n, r.d);
                        let c = add(r.c, mul(r.d, (p.d - dot(p.n, r.c)) / k));
                        let minor = unit(cross(r.d, p.n));
                        let major = cross(minor, p.n);
                        let ax = w.axes(c, p.n, major);
                        (c, p.n, w.add(&format!("ELLIPSE('',#{ax},{},{})", num(r.r / k.abs(), 6), num(r.r, 6))))
                    }
                    None => {
                        let h = r.h(a);
                        let c = add(r.c, mul(r.d, h));
                        let ax = w.axes(c, r.d, across(r.d));
                        (c, r.d, w.add(&format!("CIRCLE('',#{ax},{})", num(r.r + r.k * h, 6))))
                    }
                };
                (id, dot(cross(sub(a, c), sub(a2, c)), z) > 0.0)
            }
        };
        let f = if same { "T" } else { "F" };
        eid.push(w.add(&format!("EDGE_CURVE('',#{},#{},#{c},.{f}.)", vert[e.a], vert[e.b])));
    }

    let mut stat = StepStat::default();
    let mut shells: Vec<Vec<usize>> = vec![Vec::new(); nr];
    for g in 0..nr {
        if face[g] != g {
            continue;
        }
        let ls = &bounds[g];
        if ls.is_empty() {
            return None;
        }
        // внешний контур — с самой большой площадью; у круглой грани — на
        // плоскости вдоль оси, куда половина оборота ложится без наложений
        let look = match sh.of[g] {
            None => sh.planes[g].n,
            Some(i) => {
                let y = cross(sh.rounds[i].d, across(sh.rounds[i].d));
                mul(y, if half[g] == sh.rounds[i].out { 1.0 } else { -1.0 })
            }
        };
        let mut outer = 0;
        let mut best = f64::NEG_INFINITY;
        for (i, l) in ls.iter().enumerate() {
            let a = m.pos[efrom[l[0]]];
            let mut s = [0.0; 3];
            for &k in l {
                s = add(s, cross(sub(m.pos[efrom[k]], a), sub(m.pos[efrom[k ^ 1]], a)));
            }
            // дуга по двум концам площади не даёт — ширины хватает сравнить
            let v = dot(s, look).abs();
            let ext = l.iter().fold(0.0f64, |e, &k| e.max(len(sub(m.pos[efrom[k]], a))));
            let v = v.max(ext * ext);
            if v > best {
                best = v;
                outer = i;
            }
        }
        let mut bs = Vec::new();
        for (i, l) in ls.iter().enumerate() {
            let os: Vec<usize> = l
                .iter()
                .map(|&k| {
                    let f = if k % 2 == 0 { "T" } else { "F" };
                    w.add(&format!("ORIENTED_EDGE('',*,*,#{},.{f}.)", eid[k / 2]))
                })
                .collect();
            let lp = w.add(&format!("EDGE_LOOP('',({}))", refs(&os)));
            let kind = if i == outer { "FACE_OUTER_BOUND" } else { "FACE_BOUND" };
            bs.push(w.add(&format!("{kind}('',#{lp},.T.)")));
        }
        let (srf, same) = match sh.of[g] {
            None => {
                let pl = sh.planes[g];
                let a = m.pos[efrom[ls[outer][0]]];
                let ax = w.axes(sub(a, mul(pl.n, dot(a, pl.n) - pl.d)), pl.n, across(pl.n));
                stat.planes += 1;
                (w.add(&format!("PLANE('',#{ax})")), true)
            }
            Some(i) => {
                let r = sh.rounds[i];
                if r.k == 0.0 {
                    let ax = w.axes(r.c, r.d, across(r.d));
                    stat.cylinders += 1;
                    (w.add(&format!("CYLINDRICAL_SURFACE('',#{ax},{})", num(r.r, 6))), r.out)
                } else {
                    // ось — в сторону роста радиуса, начало — у меньшего кольца
                    let z = if r.k < 0.0 { mul(r.d, -1.0) } else { r.d };
                    let low = ls.concat().iter().map(|&k| dot(sub(m.pos[efrom[k]], r.c), z)).fold(f64::INFINITY, f64::min);
                    let ax = w.axes(add(r.c, mul(z, low)), z, across(z));
                    stat.cones += 1;
                    let r0 = (r.r + r.k.abs() * low).max(0.0);
                    (w.add(&format!("CONICAL_SURFACE('',#{ax},{},{})", num(r0, 6), num(js_atan(r.k.abs()), 12))), r.out)
                }
            }
        };
        let f = if same { "T" } else { "F" };
        let id = w.add(&format!("ADVANCED_FACE('',({}),#{srf},.{f}.)", refs(&bs)));
        shells[shell_of[g]].push(id);
    }

    // полость — телу поменьше из тех, что её содержат
    let solid: Vec<usize> = (0..nr).filter(|&g| shell_of[g] == g && vol[g] > 0.0).collect();
    let mut holes: Vec<Vec<usize>> = vec![Vec::new(); nr];
    for g in 0..nr {
        if shell_of[g] != g || vol[g] > 0.0 {
            continue;
        }
        let t0 = (0..m.t.len()).find(|&t| shell_of[reg[t]] == g)?;
        let c = m.v[m.t[t0][0]];
        let home = solid.iter().copied().filter(|&b| holds_point(m, reg, &shell_of, b, c)).min_by(|&a, &b| vol[a].total_cmp(&vol[b]))?;
        holes[home].push(g);
    }
    let mut items = Vec::new();
    for &g in &solid {
        let sh = w.add(&format!("CLOSED_SHELL('',({}))", refs(&shells[g])));
        if holes[g].is_empty() {
            items.push(w.add(&format!("MANIFOLD_SOLID_BREP('%N',#{sh})")));
            continue;
        }
        let mut vs = Vec::new();
        for &h in &holes[g] {
            let c = w.add(&format!("CLOSED_SHELL('',({}))", refs(&shells[h])));
            // грани полости уже смотрят из материала — разворот не нужен
            vs.push(w.add(&format!("ORIENTED_CLOSED_SHELL('',*,#{c},.T.)")));
        }
        items.push(w.add(&format!("BREP_WITH_VOIDS('%N',#{sh},({}))", refs(&vs))));
    }
    if items.is_empty() {
        return None;
    }
    items.push(18);
    let rep = w.add(&format!("ADVANCED_BREP_SHAPE_REPRESENTATION('%N',({}),#14)", refs(&items)));
    w.add(&format!("SHAPE_DEFINITION_REPRESENTATION(#9,#{rep})"));
    Some((w.lines, stat))
}

/// точка внутри оболочки b: число пересечений косого луча
fn holds_point(m: &Mesh, reg: &[usize], shell_of: &[usize], b: usize, p: P) -> bool {
    let d = [0.8017, 0.2673, 0.5345];
    let mut odd = false;
    for (t, c) in m.t.iter().enumerate() {
        if shell_of[reg[t]] != b {
            continue;
        }
        let [a, u, v] = c.map(|i| sub(m.v[i], p));
        let s = [dot(d, cross(a, u)), dot(d, cross(u, v)), dot(d, cross(v, a))];
        if !(s.iter().all(|x| *x > 0.0) || s.iter().all(|x| *x < 0.0)) {
            continue;
        }
        let n = cross(sub(u, a), sub(v, a));
        if dot(a, n) * dot(d, n) > 0.0 {
            odd = !odd;
        }
    }
    odd
}

#[cfg(test)]
mod tests {
    use super::*;

    /// тело вращения вокруг Z: профиль (r, z) снизу вверх, замкнутый
    fn lathe(profile: &[[f64; 2]], n: usize) -> Vec<P> {
        let at = |p: [f64; 2], i: usize| {
            let a = 2.0 * std::f64::consts::PI * (i % n) as f64 / n as f64;
            [p[0] * a.cos(), p[0] * a.sin(), p[1]]
        };
        let mut t = Vec::new();
        for k in 0..profile.len() {
            let (p, q) = (profile[k], profile[(k + 1) % profile.len()]);
            for i in 0..n {
                let (a, b, c, d) = (at(p, i), at(p, i + 1), at(q, i + 1), at(q, i));
                if p[0] > 0.0 {
                    t.extend([a, b, c]);
                }
                if q[0] > 0.0 {
                    t.extend([a, c, d]);
                }
            }
        }
        t
    }
    fn mesh(v: &[P], f: impl Fn(P) -> P) -> Vec<f32> {
        v.iter().flat_map(|p| f(*p).map(|x| x as f32)).collect()
    }
    /// файл целый: каждая ссылка есть, каждое ребро — у двух граней навстречу
    fn check(m: &[f32]) -> (String, StepStat) {
        let (t, st) = step_solid(m).expect("solid");
        let ids: std::collections::HashSet<&str> = t.lines().map(|l| l.split('=').next().unwrap()).collect();
        let mut used: std::collections::HashMap<String, [usize; 2]> = Default::default();
        for l in t.lines() {
            let (_, body) = l.split_once('=').unwrap();
            for r in body.split(|c: char| c != '#' && !c.is_ascii_digit()).filter(|r| r.starts_with('#')) {
                assert!(ids.contains(r) || r[1..].parse::<usize>().unwrap() < FIRST_ID, "{l}");
            }
            if let Some(o) = body.strip_prefix("ORIENTED_EDGE('',*,*,") {
                let (e, f) = o.split_once(',').unwrap();
                used.entry(e.into()).or_default()[f.starts_with(".T.") as usize] += 1;
            }
        }
        assert_eq!(used.len(), t.matches("EDGE_CURVE(").count());
        assert!(used.values().all(|u| *u == [1, 1]));
        assert!(!t.contains("NaN") && !t.contains("inf"));
        (t, st)
    }
    const TUBE: [[f64; 2]; 4] = [[4.0, 0.0], [10.0, 0.0], [10.0, 8.0], [4.0, 8.0]];

    #[test]
    fn tube_is_two_planes_and_two_cylinders() {
        let (t, st) = check(&mesh(&lathe(&TUBE, 96), |p| p));
        // каждая круглая грань — двумя половинами
        assert_eq!(st, StepStat { planes: 2, cylinders: 4, cones: 0 });
        assert!(t.contains(",4.)") && t.contains(",10.)"));
        assert_eq!(t.matches("CIRCLE(").count(), 8);
    }
    #[test]
    fn tilted_and_rounded_to_a_micron_is_still_round() {
        let f = |p: P| {
            let (s, c) = (0.6, 0.8);
            [p[0], p[1] * c - p[2] * s, p[1] * s + p[2] * c].map(|x: f64| ((x + 31.7) * 1000.0).round() / 1000.0)
        };
        let (_, st) = check(&mesh(&lathe(&TUBE, 96), f));
        assert_eq!(st, StepStat { planes: 2, cylinders: 4, cones: 0 });
    }
    #[test]
    fn hexagon_stays_flat() {
        let (_, st) = check(&mesh(&lathe(&[[0.0, 0.0], [10.0, 0.0], [10.0, 5.0], [0.0, 5.0]], 6), |p| p));
        assert_eq!(st, StepStat { planes: 8, cylinders: 0, cones: 0 });
    }
    #[test]
    fn chamfer_and_tip_are_cones() {
        let (_, st) = check(&mesh(&lathe(&[[0.0, 0.0], [9.0, 0.0], [10.0, 1.0], [10.0, 6.0], [0.0, 12.0]], 64), |p| p));
        assert_eq!(st, StepStat { planes: 1, cylinders: 2, cones: 4 });
    }
    /// зенковка с вершинами на микронной сетке: по одной короткой дуге ось не видна
    #[test]
    fn countersink_on_a_micron_grid_is_a_cone() {
        let bush = [[4.0, 0.0], [10.0, 0.0], [10.0, 20.0], [8.0, 20.0], [4.0, 16.0]];
        let (_, st) = check(&mesh(&lathe(&bush, 48), |p| p.map(|x| ((x + 20.0) * 1000.0).round() / 1000.0)));
        assert_eq!(st, StepStat { planes: 2, cylinders: 4, cones: 2 });
    }
    /// отверстие Ø8 — 20 отрезков; те же 20 у Ø40 — уже многогранник
    #[test]
    fn coarse_small_hole_is_round_and_coarse_big_one_is_not() {
        let plate = |r: f64| [[r, 0.0], [r + 30.0, 0.0], [r + 30.0, 5.0], [r, 5.0]];
        let (t, st) = check(&mesh(&lathe(&plate(4.0), 20), |p| p));
        assert_eq!(st, StepStat { planes: 22, cylinders: 2, cones: 0 });
        assert!(t.contains(",4.)"));
        assert_eq!(check(&mesh(&lathe(&plate(20.0), 20), |p| p)).1.cylinders, 0);
        assert_eq!(check(&mesh(&lathe(&plate(400.0), 96), |p| p)).1.cylinders, 4);
    }
    #[test]
    fn slanted_cut_is_an_ellipse() {
        // верх цилиндра срезан косо: z = 8 + x / 2
        let f = |p: P| if p[2] > 1.0 { [p[0], p[1], 8.0 + p[0] / 2.0] } else { p };
        let (t, st) = check(&mesh(&lathe(&[[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]], 96), f));
        assert_eq!(st, StepStat { planes: 2, cylinders: 2, cones: 0 });
        assert_eq!(t.matches("ELLIPSE(").count(), 2);
    }
    #[test]
    fn cavity_is_a_void_and_apart_bodies_are_solids() {
        let ball = [[0.0, 0.0], [10.0, 0.0], [10.0, 8.0], [0.0, 8.0]];
        let out = lathe(&ball, 48);
        let mut v = out.clone();
        // полость — уменьшенная копия навыворот
        v.extend(out.chunks_exact(3).flat_map(|c| [c[0], c[2], c[1]]).map(|p| [p[0] / 2.0, p[1] / 2.0, p[2] / 2.0 + 2.0]));
        v.extend(out.iter().map(|p| [p[0] + 50.0, p[1], p[2]]));
        let (t, _) = check(&mesh(&v, |p| p));
        assert_eq!((t.matches("BREP_WITH_VOIDS(").count(), t.matches("MANIFOLD_SOLID_BREP(").count()), (1, 1));
    }
    #[test]
    fn open_mesh_is_refused() {
        let m = mesh(&lathe(&TUBE, 24), |p| p);
        assert!(step_solid(&m[9..]).is_none());
        assert!(step_solid(&[]).is_none());
    }
}
