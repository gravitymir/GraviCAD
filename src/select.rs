//! Выбор граней и рёбер по смыслу (`zcSelect` в app.js, бит в бит).
//!
//! Агенту не нужно считать координаты точки на грани или на каждом ребре:
//! `extrude_face {face: "top"}`, `bevel_edges {edges: "top_rim"}`. Слово
//! превращается в точку (точки) перед командой, а дальше команда идёт как
//! обычно. В историю пишется само слово, поэтому `edit_step` (другой размер
//! куба, другая глубина) ищет верх заново — шаг держится за смысл, а не за
//! координату, которая после правки может оказаться в пустоте.
//!
//! Грань `face`: top, bottom, front, back, left, right (как на ViewCube:
//! front смотрит в −Y, right — в +X) или +x, −x, +y, −y, +z, −z.
//! Берутся треугольники, смотрящие в эту сторону (отклонение меньше 1°), в
//! самой дальней по ней плоскости (допуск 0.001 мм); их области (как у
//! клика: до рёбер и нарисованных линий) — и самая большая по площади.
//! Точка — центр её самого крупного треугольника, нормаль — сама сторона:
//! `face_at` находит по ней ровно этот треугольник, команда — ту же область.
//!
//! Рёбра `edges`: `<сторона>_rim` (рёбра в той самой дальней плоскости —
//! обвод верхней грани и всего, что на её высоте), `along_x`, `along_y`,
//! `along_z` (= `vertical`) — прямые рёбра вдоль оси, `all` — все прямые
//! рёбра тела. Ребро — незамкнутая цепочка тела (не линия), прямая (все
//! точки ближе 0.001 мм к прямой через её концы); точка — середина цепочки
//! по длине, как берёт её `bevel_edges`.

use crate::agent::Json;
use crate::edges::{chain_point_at, Chain};
use crate::jsnum::fixed;
use crate::solids::V3;

/// Math.cos(1°)
const SEL_COS: f64 = 0.99984769515639127;

fn side(w: &str) -> Option<V3> {
    Some(match w {
        "top" | "+z" => [0.0, 0.0, 1.0],
        "bottom" | "-z" => [0.0, 0.0, -1.0],
        "right" | "+x" => [1.0, 0.0, 0.0],
        "left" | "-x" => [-1.0, 0.0, 0.0],
        "back" | "+y" => [0.0, 1.0, 0.0],
        "front" | "-y" => [0.0, -1.0, 0.0],
        _ => return None,
    })
}

const FACE_WORDS: &str = "top, bottom, front, back, left, right, +x, -x, +y, -y, +z, -z";
const EDGE_WORDS: &str = "top_rim, bottom_rim, front_rim, back_rim, left_rim, right_rim, along_x, along_y, along_z, vertical, all";

#[inline]
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// треугольники, смотрящие в сторону `ax`, и высота самой дальней плоскости:
/// (номер, высота центра, |u×v|)
fn facing(pos: &[f32], ax: V3) -> (Vec<(usize, f64, f64)>, f64) {
    let mut out = Vec::new();
    let mut hmax = f64::NEG_INFINITY;
    for t in 0..pos.len() / 9 {
        let o = t * 9;
        let p = |i: usize| [pos[o + i * 3] as f64, pos[o + i * 3 + 1] as f64, pos[o + i * 3 + 2] as f64];
        let (a, b, c) = (p(0), p(1), p(2));
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l = dot(n, n).sqrt();
        if !(l > 1e-9) {
            continue;
        }
        if dot(n, ax) / l <= SEL_COS {
            continue;
        }
        let h = (dot(a, ax) + dot(b, ax) + dot(c, ax)) / 3.0;
        if h > hmax {
            hmax = h;
        }
        out.push((t, h, l));
    }
    (out, hmax)
}

fn pt(v: V3) -> Json {
    Json::Arr(v.iter().map(|&x| Json::Num(x)).collect())
}
fn pt3(v: V3) -> Json {
    Json::Arr(v.iter().map(|&x| Json::Num(fixed(x, 3))).collect())
}

/// аргументы с новыми ключами (старые с теми же именами заменяются)
fn with(a: &Json, add: Vec<(&str, Json)>) -> Json {
    let mut kv: Vec<(String, Json)> = match a {
        Json::Obj(kv) => kv.iter().filter(|(k, _)| !add.iter().any(|(n, _)| n == k)).cloned().collect(),
        _ => Vec::new(),
    };
    for (k, v) in add {
        kv.push((k.to_string(), v));
    }
    Json::Obj(kv)
}

fn given(a: &Json, k: &str) -> bool {
    !matches!(a.get(k), None | Some(Json::Null))
}

/// Слова `face` / `edges` → точки. `patch(t)` — область грани у треугольника
/// (`face_patch_at`), `chains()` — цепочки рёбер (`edges::extract`). Ответ —
/// аргументы для команды и что выбрано (`selected` в ответе), или те же
/// аргументы, если слов нет
pub fn resolve(
    name: &str,
    a: &Json,
    pos: &[f32],
    patch: &dyn Fn(usize) -> Vec<usize>,
    chains: &dyn Fn() -> Vec<Chain>,
) -> Result<(Json, Option<Json>), String> {
    let face_cmd = matches!(name, "extrude_face" | "cut_through" | "paint_face");
    if given(a, "face") {
        if !face_cmd {
            return Err(format!("face is not supported by {name}"));
        }
        let w = a.get("face").and_then(Json::as_str).unwrap_or("");
        let ax = side(w).ok_or_else(|| format!("face must be one of {FACE_WORDS}"))?;
        if given(a, "point") || given(a, "faces") {
            return Err("give either face or point, not both".into());
        }
        let (cand, hmax) = facing(pos, ax);
        if cand.is_empty() {
            return Err(format!("no face of the body looks {w}"));
        }
        let plane: Vec<&(usize, f64, f64)> = cand.iter().filter(|c| c.1 >= hmax - 1e-3).collect();
        let mut big = vec![0.0f64; pos.len() / 9];
        for c in &plane {
            big[c.0] = c.2;
        }
        let mut covered = vec![false; pos.len() / 9];
        let (mut regions, mut best): (usize, Option<(f64, usize)>) = (0, None);
        for c in &plane {
            if covered[c.0] {
                continue;
            }
            let tris = patch(c.0);
            regions += 1;
            let mut area = 0.0;
            let mut rep = c.0;
            for &t in &tris {
                covered[t] = true;
                let o = t * 9;
                let f = |i: usize| pos[o + i] as f64;
                let (ux, uy, uz) = (f(3) - f(0), f(4) - f(1), f(5) - f(2));
                let (vx, vy, vz) = (f(6) - f(0), f(7) - f(1), f(8) - f(2));
                area += zc_core::js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx) / 2.0;
                // самый крупный треугольник области из смотрящих в сторону
                // (при равенстве — с меньшим номером)
                if big[t] > big[rep] || (big[t] == big[rep] && t < rep) {
                    rep = t;
                }
            }
            if best.is_none_or(|b| area > b.0) {
                best = Some((area, rep));
            }
        }
        let (area, t) = best.unwrap();
        let o = t * 9;
        let p = |i: usize| (pos[o + i] as f64 + pos[o + 3 + i] as f64 + pos[o + 6 + i] as f64) / 3.0;
        let point = [p(0), p(1), p(2)];
        let args = with(a, vec![("point", pt(point)), ("normal", pt(ax))]);
        let sel = Json::obj(vec![
            ("face", Json::str(w)),
            ("point", pt3(point)),
            ("normal", pt(ax)),
            ("area_mm2", Json::Num(fixed(area, 3))),
            ("faces_on_plane", Json::Num(regions as f64)),
        ]);
        return Ok((args, Some(sel)));
    }
    if given(a, "edges") {
        if name != "bevel_edges" {
            return Err(format!("edges is not supported by {name}"));
        }
        let w = a.get("edges").and_then(Json::as_str).unwrap_or("");
        if given(a, "points") {
            return Err("give either edges or points, not both".into());
        }
        enum Rule {
            Plane(V3, f64),
            Along(V3),
            All,
        }
        let rule = if let Some(sd) = w.strip_suffix("_rim").and_then(side) {
            let (cand, hmax) = facing(pos, sd);
            if cand.is_empty() {
                return Err(format!("no face of the body looks {}", w.trim_end_matches("_rim")));
            }
            Rule::Plane(sd, hmax)
        } else {
            match w {
                "along_x" => Rule::Along([1.0, 0.0, 0.0]),
                "along_y" => Rule::Along([0.0, 1.0, 0.0]),
                "along_z" | "vertical" => Rule::Along([0.0, 0.0, 1.0]),
                "all" => Rule::All,
                _ => return Err(format!("edges must be one of {EDGE_WORDS}")),
            }
        };
        let mut pts: Vec<Json> = Vec::new();
        let mut shown: Vec<Json> = Vec::new();
        for ch in chains() {
            if ch.guide || ch.closed || ch.pts.len() < 2 {
                continue;
            }
            let (s, e) = (ch.pts[0], ch.pts[ch.pts.len() - 1]);
            let d = [e[0] - s[0], e[1] - s[1], e[2] - s[2]];
            let l = dot(d, d).sqrt();
            if !(l > 1e-6) {
                continue;
            }
            let u = [d[0] / l, d[1] / l, d[2] / l];
            // прямая: все точки ближе 0.001 мм к прямой через концы
            let straight = ch.pts.iter().all(|q| {
                let w = [q[0] - s[0], q[1] - s[1], q[2] - s[2]];
                let t = dot(w, u);
                let r = [w[0] - u[0] * t, w[1] - u[1] * t, w[2] - u[2] * t];
                dot(r, r) <= 1e-6
            });
            if !straight {
                continue;
            }
            let ok = match rule {
                Rule::Plane(ax, h) => ch.pts.iter().all(|q| (dot(*q, ax) - h).abs() <= 1e-3),
                Rule::Along(ax) => dot(u, ax).abs() > SEL_COS,
                Rule::All => true,
            };
            if !ok {
                continue;
            }
            let m = chain_point_at(&ch, ch.total / 2.0);
            pts.push(pt(m));
            shown.push(pt3(m));
        }
        if pts.is_empty() {
            return Err(format!("no straight edge of the body matches edges {w}"));
        }
        let n = pts.len();
        let args = with(a, vec![("points", Json::Arr(pts))]);
        let sel = Json::obj(vec![("edges", Json::str(w)), ("count", Json::Num(n as f64)), ("points", Json::Arr(shown))]);
        return Ok((args, Some(sel)));
    }
    Ok((a.clone(), None))
}
