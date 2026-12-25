//! Модели и случайные операции: порт stress.py. Порядок обращений к
//! генератору и порядок сложения — как в Python, иначе зёрна не повторятся.
use crate::json::J;
use crate::obj;
use crate::pyrand::Rng;
use std::collections::HashMap;

pub type V = [f64; 3];
pub type Tri = [f64; 9];

const X: [i64; 3] = [1, 0, 0];
const Y: [i64; 3] = [0, 1, 0];
const Z: [i64; 3] = [0, 0, 1];

pub const BASE: [&str; 5] = ["cube", "cylinder", "gear", "shelf", "plate"];
/// Модели усиленного стресса: сфера и пирамида (кривые и косые грани), тонкие
/// стенки, вогнутый угол со скруглением, кольцо, купол, плитка с отверстиями
pub const WIDE: [&str; 7] = ["sphere", "pyramid", "box", "bracket", "ring", "dome", "grid"];

/// команды, которыми собирается модель; None — такой модели нет
pub fn model(m: &str) -> Option<Vec<(String, J)>> {
    let shape = |s: &str| format!(r#"new_shape {{"shape":"{s}","size":40}}"#);
    let hole = |x: i32, y: i32, z: i32, d: i32, depth: i32| {
        format!(r#"add_hole {{"point":[{x},{y},{z}],"normal":[0,0,1],"diameter":{d},"depth":{depth}}}"#)
    };
    let import = |s: &str| format!(r#"import_3mf {{"path":"tests/fixtures/bench_{s}.3mf"}}"#);
    let cmds: Vec<String> = match m {
        "cube" | "cylinder" | "sphere" | "pyramid" => vec![shape(m)],
        "gear" => vec![r#"new_shape {"shape":"gear"}"#.into()],
        "shelf" | "plate" | "final" => vec![import(m)],
        "box" => vec![shape("cube"), r#"shell_body {"thickness":2,"open_faces":[{"point":[20,20,40],"normal":[0,0,1]}]}"#.into()],
        "bracket" => vec![
            shape("cube"),
            r#"loft_profiles {"profile_a":[[8,-1,8],[41,-1,8],[41,41,8],[8,41,8]],"profile_b":[[8,-1,41],[41,-1,41],[41,41,41],[8,41,41]],"operation":"cut"}"#.into(),
            hole(24, 12, 8, 5, 8),
            hole(24, 28, 8, 5, 8),
            r#"bevel_edges {"points":[[8,20,8]],"size":3,"segments":6}"#.into(),
        ],
        "ring" => vec![
            r#"new_shape {"shape":"cylinder","size":40,"height":15}"#.into(),
            hole(20, 20, 15, 24, 15),
            r#"bevel_outline {"point":[4,20,15],"normal":[0,0,1],"size":1,"segments":3,"outlines":"all"}"#.into(),
        ],
        "dome" => vec![shape("sphere"), r#"cut_plane {"point":[20,20,20],"normal":[0,0,-1]}"#.into()],
        "grid" => {
            let mut c = vec![shape("cube"), r#"cut_plane {"point":[20,20,6],"normal":[0,0,1]}"#.into()];
            for x in [8, 20, 32] {
                c.extend([8, 20, 32].map(|y| hole(x, y, 6, 6, 6)));
            }
            c
        }
        _ => return None,
    };
    Some(
        cmds.iter()
            .map(|c| {
                let (t, a) = c.split_once(' ').unwrap();
                (t.to_string(), J::parse(a).unwrap())
            })
            .collect(),
    )
}

/// round(x, n) Python: точное десятичное, половина — к чётному
pub fn round(x: f64, n: usize) -> f64 {
    format!("{x:.n$}").parse().unwrap()
}
/// sum() Python 3.12+: сложение с поправкой (Ноймайер)
fn sum(v: [f64; 3]) -> f64 {
    let (mut hi, mut lo) = (0.0f64, 0.0f64);
    for x in v {
        let t = hi + x;
        lo += if hi.abs() >= x.abs() { (hi - t) + x } else { (x - t) + hi };
        hi = t;
    }
    if lo != 0.0 && lo.is_finite() { hi + lo } else { hi }
}
fn sub(a: &[f64], b: &[f64]) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V) -> V {
    let l = sum(a.map(|x| x * x)).sqrt();
    if l > 0.0 { a.map(|x| x / l) } else { [0.0; 3] }
}
fn r4(v: V) -> V {
    v.map(|x| round(x, 4))
}
fn tri_cross(t: &Tri) -> V {
    cross(sub(&t[3..6], &t[0..3]), sub(&t[6..9], &t[0..3]))
}

/// точка на случайной грани (по площади) и её нормаль
fn face_point(t: &[Tri], rng: &mut Rng) -> (V, V) {
    let areas: Vec<f64> = t.iter().map(|t| sum(tri_cross(t).map(|x| x * x)).sqrt()).collect();
    let t = &t[rng.weighted(&areas)];
    let (mut u, mut v) = (rng.random(), rng.random());
    if u + v > 1.0 {
        (u, v) = (1.0 - u, 1.0 - v);
    }
    let p = std::array::from_fn(|i| t[i] + u * (t[3 + i] - t[i]) + v * (t[6 + i] - t[i]));
    (r4(p), r4(norm(tri_cross(t))))
}

/// середина случайного острого ребра (между гранями больше 20°)
fn sharp_edge_point(t: &[Tri], rng: &mut Rng) -> Option<V> {
    let mut at: HashMap<[u64; 6], usize> = HashMap::new();
    let mut edges: Vec<(V, V, Vec<usize>)> = Vec::new();
    let bits = |v: V| v.map(|x| (x + 0.0).to_bits()); // −0 и 0 — один ключ
    for (i, t) in t.iter().enumerate() {
        let p: [V; 3] = std::array::from_fn(|k| std::array::from_fn(|j| round(t[3 * k + j], 3)));
        for e in 0..3 {
            let (mut a, mut b) = (p[e], p[(e + 1) % 3]);
            if b < a {
                (a, b) = (b, a);
            }
            let (x, y) = (bits(a), bits(b));
            let k = *at.entry([x[0], x[1], x[2], y[0], y[1], y[2]]).or_insert_with(|| {
                edges.push((a, b, Vec::new()));
                edges.len() - 1
            });
            edges[k].2.push(i);
        }
    }
    let n: Vec<V> = t.iter().map(|t| norm(tri_cross(t))).collect();
    let lim = 20f64.to_radians().cos();
    let dot = |a: V, b: V| sum([a[0] * b[0], a[1] * b[1], a[2] * b[2]]);
    edges.retain(|(_, _, l)| l.len() == 2 && dot(n[l[0]], n[l[1]]) < lim);
    if edges.is_empty() {
        return None;
    }
    let (a, b, _) = &edges[rng.below(edges.len())];
    Some(r4(std::array::from_fn(|i| (a[i] + b[i]) / 2.0)))
}

/// две касательные к нормали n
fn basis(n: V) -> (V, V) {
    let a = if n[0].abs() > 0.9 { [0.0, 1.0, 0.0] } else { [1.0, 0.0, 0.0] };
    let u = norm(cross(n, a));
    (u, norm(cross(n, u)))
}

/// p + сумма k·d по (d, k)
fn at(p: V, terms: &[(V, f64)]) -> V {
    let mut q = p;
    for (d, k) in terms {
        q = std::array::from_fn(|i| q[i] + d[i] * k);
    }
    r4(q)
}

const KINDS: [&str; 18] = [
    "extrude", "extrude", "cut_through", "hole", "bevel_edges", "bevel_outline", "text", "cut_plane", "frustum", "shell",
    "move_edge", "mirror", "transform", "revolve", "sweep", "loft", "undo", "edit_step",
];
const WIDE_KINDS: [&str; 6] = ["pattern", "lay_flat", "delete_step", "bevel_rim", "bevel_holes", "tube"];
/// треугольников: тяжелее — без оболочки и массива
const HEAVY: usize = 20000;

/// виды операций: все или только названные в --ops
pub fn kinds(wide: bool, only: &str) -> Vec<&'static str> {
    let all = KINDS.into_iter().chain(WIDE_KINDS.into_iter().filter(|_| wide));
    all.filter(|k| only.is_empty() || only.split(',').any(|o| o == *k)).collect()
}

pub fn random_op(t: &[Tri], rng: &mut Rng, kinds: &[&str]) -> (&'static str, J) {
    let mut kind = rng.choice(kinds);
    let (p, n) = face_point(t, rng);
    let (u, v) = basis(n);
    let op = rng.choice(&["join", "cut"]);
    let axis = |rng: &mut Rng, list: &[[i64; 3]]| {
        let mut l: Vec<J> = list.iter().map(|&a| J::from(a)).collect();
        l.push(n.into());
        rng.choice(&l)
    };
    match kind {
        // шаг и новое число выбирает цикл (по истории)
        "undo" => return ("undo", obj! {}),
        "edit_step" => return ("edit_step", obj! {}),
        "delete_step" => return ("delete_step", obj! {}),
        "lay_flat" => return ("lay_flat", obj! {"point" => p, "normal" => n}),
        "bevel_rim" => {
            let e = rng.choice(&["top_rim", "bottom_rim", "front_rim", "left_rim", "vertical", "along_x", "all"]);
            return ("bevel_edges", obj! {"edges" => e, "size" => round(rng.uniform(0.3, 1.5), 2), "segments" => rng.randint(1, 4)});
        }
        "bevel_holes" => {
            return (
                "bevel_outline",
                obj! {"point" => p, "normal" => n, "size" => round(rng.uniform(0.2, 1.0), 2), "segments" => rng.randint(1, 3),
                "outlines" => rng.choice(&["holes", "all"])},
            );
        }
        "tube" => {
            let (r0, l1, l2) = (round(rng.uniform(0.8, 3.0), 2), rng.uniform(5.0, 20.0), rng.uniform(3.0, 12.0));
            let a = at(p, &[(n, -2.0)]);
            let b = at(p, &[(n, l1 / 2.0)]);
            let path = vec![a, b, at(b, &[(u, l1)]), at(b, &[(u, l1), (v, l2), (n, l2 / 2.0)])];
            return ("add_sweep", obj! {"path" => path, "radius" => r0, "segments" => 16i64, "operation" => op});
        }
        "pattern" if t.len() <= HEAVY => {
            return (
                "pattern_body",
                obj! {"axis_point" => at(p, &[(u, rng.uniform(-10.0, 10.0))]), "axis" => axis(rng, &[Z, Y]),
                "count" => rng.randint(2, 5), "angle" => rng.choice(&[360i64, 360, 90, 150])},
            );
        }
        "pattern" => kind = "transform",
        // оболочка тяжёлой сетки — минуты, не стресс
        "shell" if t.len() > HEAVY => kind = "transform",
        "shell" => {
            let mut a = obj! {"thickness" => round(rng.uniform(0.8, 3.0), 1)};
            if rng.random() < 0.7 {
                a.push("open_faces", vec![obj! {"point" => p, "normal" => n}]);
            }
            return ("shell_body", a);
        }
        _ => {}
    }
    if kind == "move_edge" {
        if let Some(e) = sharp_edge_point(t, rng) {
            let d = rng.choice(&[-1.0, 1.0]) * rng.uniform(0.3, 2.0);
            return ("move_edge", obj! {"point" => e, "distance" => round(d, 2), "end" => rng.choice(&["face", "straight"])});
        }
        kind = "mirror";
    }
    if kind == "bevel_edges" {
        if let Some(e) = sharp_edge_point(t, rng) {
            return ("bevel_edges", obj! {"points" => vec![e], "size" => round(rng.uniform(0.3, 2.0), 2), "segments" => rng.randint(1, 4)});
        }
        kind = "bevel_outline";
    }
    match kind {
        "mirror" => ("mirror_body", obj! {"plane_point" => p, "plane_normal" => axis(rng, &[X, Y, Z]), "mode" => rng.choice(&["join", "join", "flip"])}),
        "transform" => {
            if rng.random() < 0.5 {
                let mut a = obj! {"move" => std::array::from_fn::<f64, 3, _>(|_| round(rng.uniform(-5.0, 5.0), 2))};
                if rng.random() < 0.5 {
                    a.push("copies", 1i64);
                }
                return ("transform_body", a);
            }
            ("transform_body", obj! {"rotate" => obj! {"axis" => rng.choice(&[X, Y, Z]), "angle" => rng.choice(&[30i64, 90, 180])}})
        }
        "revolve" => {
            let (r0, w, h) = (rng.uniform(1.0, 3.0), rng.uniform(1.0, 3.0), rng.uniform(1.0, 4.0));
            let prof = vec![at(p, &[(u, r0), (n, -1.0)]), at(p, &[(u, r0 + w), (n, -1.0)]), at(p, &[(u, r0 + w), (n, h)]), at(p, &[(u, r0), (n, h)])];
            ("revolve_profile", obj! {"profile" => prof, "axis_point" => p, "axis_direction" => n, "segments" => 32i64, "operation" => op})
        }
        "sweep" => {
            let (s0, l1, l2) = (rng.uniform(1.0, 2.5), rng.uniform(5.0, 15.0), rng.uniform(3.0, 10.0));
            let st = at(p, &[(n, 0.5)]);
            let path = vec![st, at(st, &[(u, l1)]), at(st, &[(u, l1), (v, l2)])];
            let c = |a: f64, b: f64| at(st, &[(v, a), (n, b)]);
            let (m, q) = (-s0 / 2.0, s0 / 2.0);
            ("sweep_profile", obj! {"profile" => vec![c(m, m), c(q, m), c(q, q), c(m, q)], "path" => path, "operation" => op})
        }
        "loft" => {
            let (a0, b0, h) = (rng.uniform(2.0, 8.0), rng.uniform(1.0, 8.0), rng.uniform(2.0, 8.0));
            let (pa, pb) = (at(p, &[(n, -0.5)]), at(p, &[(n, h)]));
            let sq = |c: V, s: f64| {
                let (m, q) = (-s / 2.0, s / 2.0);
                vec![at(c, &[(u, m), (v, m)]), at(c, &[(u, q), (v, m)]), at(c, &[(u, q), (v, q)]), at(c, &[(u, m), (v, q)])]
            };
            ("loft_profiles", obj! {"profile_a" => sq(pa, a0), "profile_b" => sq(pb, b0), "operation" => op})
        }
        "extrude" => {
            let d = rng.choice(&[-1.0, 1.0]) * rng.uniform(0.5, 6.0);
            ("extrude_face", obj! {"point" => p, "normal" => n, "distance" => round(d, 2)})
        }
        "cut_through" => ("cut_through", obj! {"point" => p, "normal" => n}),
        "hole" => {
            ("add_hole", obj! {"point" => p, "normal" => n, "diameter" => round(rng.uniform(2.0, 8.0), 1), "depth" => round(rng.uniform(1.0, 8.0), 1)})
        }
        "bevel_outline" => {
            ("bevel_outline", obj! {"point" => p, "normal" => n, "size" => round(rng.uniform(0.3, 1.5), 2), "segments" => rng.randint(1, 3)})
        }
        "text" => {
            let s = rng.choice(&["AB", "ZC", "R8", "OK"]);
            let h = round(rng.uniform(3.0, 8.0), 1);
            let d = rng.choice(&[-1.0, 1.0]) * rng.uniform(0.3, 1.0);
            ("add_text", obj! {"text" => s, "center" => p, "normal" => n, "height" => h, "depth" => round(d, 2)})
        }
        "cut_plane" => ("cut_plane", obj! {"point" => p, "normal" => axis(rng, &[X, Y, Z, [-1, 0, 0], [0, -1, 0], [0, 0, -1]])}),
        _ => {
            let h = round(rng.uniform(2.0, 10.0), 1);
            let end = |s: f64| r4(std::array::from_fn(|i| p[i] + s * (n[i] * h / 2.0)));
            (
                "add_frustum",
                obj! {"from" => end(-1.0), "to" => end(1.0), "r1" => round(rng.uniform(1.0, 5.0), 1), "r2" => round(rng.uniform(0.5, 5.0), 1),
                "segments" => 24i64, "operation" => rng.choice(&["cut", "add"])},
            )
        }
    }
}
