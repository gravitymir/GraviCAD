//! Модель без вкладки: документ на сервере и команды MCP, перенесённые с
//! `ZC_COMMANDS` (app.js) на Rust. Работает, когда открытой вкладки нет
//! (или явно — `/mcp?headless=1`, для сверки).
//!
//! Документ — тот же общий сеанс, что у вкладок (`/api/session`): он
//! подхватывает последний проект любой вкладки, а после каждой правки пишет
//! проект обратно как вкладка `server`. Открытая потом вкладка показывает
//! модель и историю шагов — шаги те же команды, вкладка умеет их повторить.
//!
//! Совпадение с вкладкой — бит в бит: ядро то же (крейт core/), построители
//! тел повторяют app.js, числа ответов — как в JS (jsnum.rs). Булевы по
//! умолчанию — boolmesh (Manifold на Rust, `zc_core::bool_auto`), запасной —
//! `exact`; во вкладке тот же boolmesh из zc_core.wasm. Движок manifold-3d
//! (JS) есть только во вкладке.

use crate::agent::{base64_decode, base64_encode, Json};
use crate::jsnum::{fixed, js_round, num, truthy};
use std::sync::Mutex;
use zc_core::jsmath::{js_acos, js_cos, js_sin};

/// команды, которые умеет документ
pub const COMMANDS: [&str; 45] = ["open_project", "import_3mf", "get_state", "inspect", "get_history", "edit_step", "delete_step", "get_measurements", "add_measurement", "clear_measurements", "paint_face", "get_paints", "new_shape", "add_frustum", "add_revolve", "add_sweep",
    "add_hole", "loft_profiles", "revolve_profile", "sweep_profile", "mirror_body", "transform_body", "pattern_body",
    "lay_flat", "cut_plane", "extrude_face", "cut_through", "add_text", "extrude_text", "bevel_outline", "bevel_edges", "shell_body", "move_edge", "draw_line", "draw_circle", "draw_curve", "bend_line", "undo", "export_stl", "export_3mf",
    "save_file", "export_glb", "name_part", "add_pattern", "texture_surface"];
/// команды, которые пишут шаг истории (остальные — чтение, файлы, отмена)
const RECORDED: [&str; 29] = ["texture_surface", "add_pattern", "name_part", "paint_face", "new_shape", "add_frustum", "add_revolve", "add_sweep", "add_hole", "loft_profiles",
    "revolve_profile", "sweep_profile", "mirror_body", "transform_body", "pattern_body", "lay_flat", "cut_plane",
    "extrude_face", "cut_through", "add_text", "extrude_text", "bevel_outline", "bevel_edges",
    "shell_body", "move_edge", "draw_line", "draw_circle", "draw_curve", "bend_line"];
/// PATTERN_COMMANDS: у этих команд есть аргумент pattern
const PATTERN_COMMANDS: [&str; 7] = ["add_hole", "add_frustum", "add_revolve", "add_sweep", "loft_profiles", "revolve_profile", "sweep_profile"];

pub fn supports(name: &str) -> bool {
    COMMANDS.contains(&name)
}

type V3 = [f64; 3];

#[derive(Clone)]
struct Snap {
    mesh: Vec<f32>,
    guides: Json,
    hard: Json,
    anchors: Json,
    sketches: Json,
    paints: Json,
    /// круглые поверхности (surfs): сетка и они откатываются вместе
    surfs: Json,
    hist: Vec<Json>,
    /// отдельные детали из 3MF (objects): покраска детали откатывается
    objects: Json,
}

#[derive(Clone)]
struct Doc {
    seq: u64, // версия сеанса, с которой совпадает документ
    base: Vec<(String, Json)>, // поля проекта, которые документ не трогает
    name: String,
    mesh: Vec<f32>,
    guides: Json,
    hard: Json,
    anchors: Json,
    sketches: Json,
    paints: Json,
    hist: Vec<Json>,
    undo: Vec<Snap>,
    /// undoPushes: сколько шагов записано в историю за всё время. История
    /// держит 30 шагов, и у полной длина не растёт — «был ли шаг» судим по нему
    pushes: usize,
    /// lastBoolPath: чем считала булева последней команды ('' — не считала)
    last_bool: &'static str,
    /// lastFoldGap: вектор щели (`fold_gap`) последнего переноса тела до
    /// лестницы лечилок — она могла снять все загибы, а дыры остались
    /// (копия копии final --seed 35 --first 7)
    fold_gap0: Option<[f64; 3]>,
    /// зеркало: join_tail уже пробовали до лестницы, и он не помог
    tail_tried: bool,
    /// zcPatternMats: копии тела-инструмента по кругу (аргумент pattern)
    pattern: Option<Vec<crate::xform::M4>>,
    /// measureSeq: номер последнего замера
    measure_seq: f64,
}

static DOC: Mutex<Option<Doc>> = Mutex::new(None);

fn arr() -> Json {
    Json::Arr(vec![])
}

fn f32_b64(a: &[f32]) -> String {
    let mut b = Vec::with_capacity(a.len() * 4);
    for x in a {
        b.extend_from_slice(&x.to_le_bytes());
    }
    base64_encode(&b)
}
fn b64_f32(s: &str) -> Vec<f32> {
    base64_decode(s).map(|b| b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()).unwrap_or_default()
}

impl Doc {
    fn empty(seq: u64) -> Doc {
        Doc { seq, base: Vec::new(), name: "untitled".into(), mesh: Vec::new(), guides: arr(), hard: arr(), anchors: arr(),
              sketches: arr(), paints: arr(), hist: Vec::new(), undo: Vec::new(), pushes: 0, last_bool: "", fold_gap0: None, tail_tried: false, pattern: None, measure_seq: 0.0 }
    }
    fn from_session(seq: u64, data: &[u8]) -> Doc {
        let mut d = Doc::empty(seq);
        let Some(Json::Obj(kv)) = std::str::from_utf8(data).ok().and_then(Json::parse) else { return d };
        for (k, v) in kv {
            match k.as_str() {
                "mesh" => d.mesh = v.as_str().map(b64_f32).unwrap_or_default(),
                "guides" => d.guides = v,
                "hard" => d.hard = v,
                "anchors" => d.anchors = v,
                "sketches" => d.sketches = v,
                "paints" => d.paints = v,
                "history" => d.hist = if let Json::Arr(h) = v { h } else { Vec::new() },
                "name" => d.name = v.as_str().unwrap_or("untitled").to_string(),
                _ => d.base.push((k, v)),
            }
        }
        // measureSeq = Math.max(0, ...measures.map(m => m.id))
        if let Some(Json::Arr(ms)) = d.get("measures") {
            let mut m = 0.0f64;
            for x in ms {
                let id = num(x.get("id"));
                m = if id.is_nan() || m.is_nan() { f64::NAN } else { m.max(id) };
            }
            d.measure_seq = m;
        }
        d
    }
    fn get(&self, k: &str) -> Option<&Json> {
        self.base.iter().find(|(n, _)| n == k).map(|(_, v)| v)
    }
    fn set(&mut self, k: &str, v: Json) {
        match self.base.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 = v,
            None => self.base.push((k.to_string(), v)),
        }
    }
    fn snap(&self) -> Snap {
        Snap { mesh: self.mesh.clone(), guides: self.guides.clone(), hard: self.hard.clone(), anchors: self.anchors.clone(),
               sketches: self.sketches.clone(), paints: self.paints.clone(), surfs: self.get("surfs").cloned().unwrap_or_else(arr),
               hist: self.hist.clone(), objects: self.get("objects").cloned().unwrap_or_else(arr) }
    }
    fn push_undo(&mut self, s: Snap) {
        self.pushes += 1;
        self.undo.push(s);
        if self.undo.len() > 30 {
            self.undo.remove(0);
        }
    }
    fn len_of(v: &Json) -> usize {
        if let Json::Arr(a) = v { a.len() } else { 0 }
    }
    /// снимок в истории (base), как zcHistToJSON
    fn base_step(&self, note: &str) -> Json {
        Json::obj(vec![
            ("command", Json::str("base")),
            ("note", Json::str(note)),
            ("snap", Json::obj(vec![
                ("pos", Json::Str(f32_b64(&self.mesh))),
                ("guides", self.guides.clone()),
                ("hard", self.hard.clone()),
                ("anchors", self.anchors.clone()),
                ("sketches", self.sketches.clone()),
                ("paints", self.paints.clone()),
                ("surfs", self.get("surfs").cloned().unwrap_or_else(arr)),
            ])),
        ])
    }
    /// проект целиком (как projectData + name)
    fn project(&self) -> Json {
        let hist = if self.hist.is_empty()
            || (self.hist.len() == 1 && self.hist[0].get("command").and_then(Json::as_str) == Some("base"))
        {
            Json::Null
        } else {
            Json::Arr(self.hist.clone())
        };
        let get = |k: &str, dflt: Json| self.get(k).cloned().unwrap_or(dflt);
        let mut out = Json::obj(vec![
            ("format", Json::str("zerocad")),
            ("version", get("version", Json::Num(1.0))),
            ("build", Json::str(crate::BUILD)),
            ("saved", Json::Str(iso_now())),
            ("shape", get("shape", Json::str("cube"))),
            ("params", get("params", default_params(40.0))),
            ("mesh", Json::Str(f32_b64(&self.mesh))),
            ("guides", self.guides.clone()),
            ("hard", self.hard.clone()),
            ("anchors", self.anchors.clone()),
            ("curveSeq", get("curveSeq", Json::Num(0.0))),
            ("trace", get("trace", Json::Null)),
            ("parts", get("parts", arr())),
            ("hotspots", get("hotspots", arr())),
            ("camera", get("camera", default_camera(40.0))),
            ("sketches", self.sketches.clone()),
            ("measures", get("measures", arr())),
            ("paints", self.paints.clone()),
            ("surfs", get("surfs", arr())),
            ("history", hist),
            ("name", Json::Str(self.name.clone())),
        ]);
        // отдельные детали — ключ только у проекта с ними (прежние проекты те же)
        let objs = get("objects", arr());
        if Doc::len_of(&objs) > 0 {
            obj_set(&mut out, "objects", objs);
        }
        out
    }
    fn save(&mut self) {
        let data = self.project().dump().into_bytes();
        self.seq = crate::session_put("server", data);
    }
    /// линии и точки для замка чистки щепок (как geomCoreGuides)
    fn lock(&self) -> zc_core::Lock {
        let v3 = |j: Option<&Json>| -> Option<V3> {
            match j {
                Some(Json::Arr(a)) if a.len() == 3 => Some([num(a.first()), num(a.get(1)), num(a.get(2))]),
                _ => None,
            }
        };
        let mut g = Vec::new();
        if let Json::Arr(list) = &self.guides {
            for x in list {
                if let (Some(a), Some(b)) = (v3(x.get("a")), v3(x.get("b"))) {
                    g.push((a, b));
                }
            }
        }
        let mut an = Vec::new();
        if let Json::Arr(list) = &self.anchors {
            for x in list {
                if let Some(p) = v3(x.get("pos")) {
                    an.push(p);
                }
            }
        }
        zc_core::Lock::new(g, &an)
    }
}

fn default_params(dia: f64) -> Json {
    Json::obj(vec![("dia", Json::Num(dia)), ("thk", Json::Num(11.0)), ("sh", Json::Num(5.0)), ("n", Json::Num(4.0)),
                   ("dep", Json::Num(10.0)), ("w", Json::Num(4.0))])
}
fn default_camera(dia: f64) -> Json {
    Json::obj(vec![("yaw", Json::Num(0.6)), ("pitch", Json::Num(0.5)), ("camDist", Json::Num((dia * 1.9).max(60.0))),
                   ("target", Json::Arr(vec![Json::Num(dia / 2.0); 3]))])
}

/// текущее время в ISO 8601 (UTC), как Date.toISOString()
fn iso_now() -> String {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let (secs, ms) = (d.as_secs() as i64, d.subsec_millis());
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // дни от 1970-01-01 → дата (алгоритм Хиннанта)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{ms:03}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

// ---------------- геометрия как в app.js ----------------

fn mesh_volume(a: &[f32]) -> f64 {
    let mut v = 0.0;
    for t in a.chunks_exact(9) {
        let f = |i: usize| t[i] as f64;
        v += (f(0) * (f(4) * f(8) - f(5) * f(7)) - f(1) * (f(3) * f(8) - f(5) * f(6)) + f(2) * (f(3) * f(7) - f(4) * f(6))) / 6.0;
    }
    v
}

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
fn length(a: V3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
// THREE normalize: divideScalar(length || 1) = multiplyScalar(1 / …)
#[inline]
fn normalize(a: V3) -> V3 {
    let l = length(a);
    let s = 1.0 / if l == 0.0 || l.is_nan() { 1.0 } else { l };
    [a[0] * s, a[1] * s, a[2] * s]
}

/// buildCubeArray(size)
fn cube_array(s: f64) -> Vec<f32> {
    let p = [[0., 0., 0.], [s, 0., 0.], [s, s, 0.], [0., s, 0.], [0., 0., s], [s, 0., s], [s, s, s], [0., s, s]];
    let quads = [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [2, 3, 7, 6], [1, 2, 6, 5], [3, 0, 4, 7]];
    let mut out = Vec::with_capacity(108);
    for q in quads {
        for i in [q[0], q[1], q[2], q[0], q[2], q[3]] {
            let v: [f64; 3] = p[i];
            out.extend_from_slice(&[v[0] as f32, v[1] as f32, v[2] as f32]);
        }
    }
    out
}

/// frustumTris(A, B, r1, r2, seg)
fn frustum_tris(a: V3, b: V3, r1: f64, r2: f64, seg: usize) -> Vec<[V3; 3]> {
    let axis = normalize(sub(b, a));
    let base = if axis[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] };
    let u = normalize(cross(base, axis));
    let v = cross(axis, u);
    let ring = |c: V3, r: f64| -> Vec<V3> {
        (0..seg)
            .map(|i| {
                let t = i as f64 / seg as f64 * std::f64::consts::PI * 2.0;
                let (cs, sn) = (r * js_cos(t), r * js_sin(t));
                let p = [c[0] + u[0] * cs, c[1] + u[1] * cs, c[2] + u[2] * cs];
                [p[0] + v[0] * sn, p[1] + v[1] * sn, p[2] + v[2] * sn]
            })
            .collect()
    };
    let (ra, rb) = (ring(a, r1), ring(b, r2));
    let mut tris = Vec::new();
    for i in 0..seg {
        let j = (i + 1) % seg;
        if r1 > 0.0 {
            tris.push([a, ra[j], ra[i]]);
        }
        if r2 > 0.0 {
            tris.push([b, rb[i], rb[j]]);
        }
        if r1 > 0.0 {
            tris.push([ra[i], ra[j], rb[j]]);
        }
        if r2 > 0.0 {
            tris.push([ra[i], rb[j], rb[i]]);
        }
    }
    tris
}

/// buildSphereArray(d): UV-сетка 32 × 16, центр (r, r, r)
fn sphere_array(d: f64) -> Vec<f32> {
    let (r, sl, st) = (d / 2.0, 32usize, 16usize);
    let pt = |i: usize, k: usize| -> V3 {
        let th = std::f64::consts::PI * k as f64 / st as f64;
        let ph = 2.0 * std::f64::consts::PI * i as f64 / sl as f64;
        [r + r * js_sin(th) * js_cos(ph), r + r * js_sin(th) * js_sin(ph), r + r * js_cos(th)]
    };
    let mut out = Vec::new();
    let mut put = |t: [V3; 3]| {
        for v in t {
            out.extend_from_slice(&[v[0] as f32, v[1] as f32, v[2] as f32]);
        }
    };
    for k in 0..st {
        for i in 0..sl {
            let (a, b, c, e) = (pt(i, k), pt(i + 1, k), pt(i + 1, k + 1), pt(i, k + 1));
            if k > 0 {
                put([a, e, b]);
            }
            if k < st - 1 {
                put([b, e, c]);
            }
        }
    }
    out
}

/// buildPyramidArray(s)
fn pyramid_array(s: f64) -> Vec<f32> {
    let (a, b, c, d, t) = ([0., 0., 0.], [s, 0., 0.], [s, s, 0.], [0., s, 0.], [s / 2.0, s / 2.0, s]);
    let mut out = Vec::new();
    for v in [a, c, b, a, d, c, a, b, t, b, c, t, c, d, t, d, a, t] {
        let v: V3 = v;
        out.extend_from_slice(&[v[0] as f32, v[1] as f32, v[2] as f32]);
    }
    out
}

/// autoCircSegs(R): сегменты окружности по размеру, кратно 4, 12…96
fn auto_circ_segs(r: f64) -> usize {
    let a = js_acos((-1f64).max(1.0 - 0.05 / r.max(0.05)));
    let n = (std::f64::consts::PI / a.max(1e-6) / 4.0).ceil() * 4.0;
    12f64.max(96f64.min(n)) as usize
}

/// buildCylinderArray(d, h): ось Z, центр основания (r, r), крышки веером
fn cylinder_array(d: f64, h: f64) -> Vec<f32> {
    let r = d / 2.0;
    let sg = auto_circ_segs(r);
    let pt = |i: usize, z: f64| -> V3 {
        let t = 2.0 * std::f64::consts::PI * (i % sg) as f64 / sg as f64;
        [r + r * js_cos(t), r + r * js_sin(t), z]
    };
    let mut out = Vec::new();
    for i in 0..sg {
        let (b0, b1, t0, t1) = (pt(i, 0.0), pt(i + 1, 0.0), pt(i, h), pt(i + 1, h));
        for v in [[r, r, 0.0], b1, b0, [r, r, h], t0, t1, b0, b1, t1, b0, t1, t0] {
            out.extend_from_slice(&[v[0] as f32, v[1] as f32, v[2] as f32]);
        }
    }
    out
}

/// параметры колеса после wheelClamped
struct Wheel {
    dia: f64,
    thk: f64,
    shaft: f64,
    n: f64,
    depth: f64,
    mouth: f64,
}

/// clampN: Math.min(Math.max(x, lo), hi)
fn clamp_n(x: f64, lo: f64, hi: f64) -> f64 {
    let m = if x.is_nan() || lo.is_nan() { f64::NAN } else if lo > x { lo } else { x };
    if m.is_nan() || hi.is_nan() { f64::NAN } else if hi < m { hi } else { m }
}

/// wheelContourR(p, a): радиус контура колеса с V-карманами
fn wheel_contour_r(p: &Wheel, a: f64) -> f64 {
    let r_out = p.dia / 2.0;
    if p.n == 0.0 {
        return r_out;
    }
    let apex = (p.dia / 2.0 - p.depth).max(p.shaft / 2.0 + 1.0);
    let hw = p.mouth * std::f64::consts::PI / 180.0 / 2.0;
    let sector = 2.0 * std::f64::consts::PI / p.n;
    let mut d = a % sector;
    if d > sector / 2.0 {
        d -= sector;
    }
    if d.abs() >= hw {
        return r_out;
    }
    let (mx, my) = (r_out * js_cos(hw), r_out * js_sin(hw));
    let den = js_cos(d.abs()) * my - js_sin(d.abs()) * (mx - apex);
    if den.abs() < 1e-12 {
        return r_out;
    }
    clamp_n(apex * my / den, apex.min(r_out), r_out)
}

/// buildWheelArray(p): контур на сетке 2°, крышки кольцевыми поясами, стенки
fn wheel_array(p: &Wheel) -> Vec<f32> {
    const S: usize = 180;
    const K: usize = 4;
    let (rs, z0, z1) = (p.shaft / 2.0, 0.0, p.thk);
    let mut rings = vec![vec![[0.0f64; 2]; S]; K + 1];
    for i in 0..S {
        let a = 2.0 * std::f64::consts::PI * i as f64 / S as f64;
        let (c, sn, r_out) = (js_cos(a), js_sin(a), wheel_contour_r(p, a));
        for (k, ring) in rings.iter_mut().enumerate() {
            let r = rs + (r_out - rs) * k as f64 / K as f64;
            ring[i] = [c * r, sn * r];
        }
    }
    let mut out = Vec::with_capacity(S * (K * 4 + 4) * 9);
    let mut tri = |a: [f64; 2], za: f64, b: [f64; 2], zb: f64, c: [f64; 2], zc: f64| {
        for (q, z) in [(a, za), (b, zb), (c, zc)] {
            out.extend_from_slice(&[q[0] as f32, q[1] as f32, z as f32]);
        }
    };
    for k in 0..K {
        let (rin, rout) = (&rings[k], &rings[k + 1]);
        for i in 0..S {
            let j = (i + 1) % S;
            tri(rin[i], z1, rout[i], z1, rout[j], z1);
            tri(rin[i], z1, rout[j], z1, rin[j], z1);
            tri(rin[i], z0, rout[j], z0, rout[i], z0);
            tri(rin[i], z0, rin[j], z0, rout[j], z0);
        }
    }
    let (inner, outer) = (&rings[0], &rings[K]);
    for i in 0..S {
        let j = (i + 1) % S;
        tri(outer[i], z0, outer[j], z0, outer[j], z1);
        tri(outer[i], z0, outer[j], z1, outer[i], z1);
        tri(inner[i], z0, inner[i], z1, inner[j], z1);
        tri(inner[i], z0, inner[j], z1, inner[j], z0);
    }
    out
}

/// значение ползунка <input type=range>: не число — середина, затем
/// ближайшее min + k·step (ровная половина — вверх) в пределах min…max
fn range_value(v: f64, min: f64, max: f64, step: f64) -> f64 {
    let v = if v.is_nan() { min + (max - min) / 2.0 } else { v };
    let k = ((v - min) / step + 0.5).floor();
    (min + k * step).clamp(min, max)
}

fn q3(x: f64) -> f64 {
    js_round(x * 1000.0) / 1000.0
}

/// zcSummary()
fn summary(d: &Doc) -> Vec<(&'static str, Json)> {
    let p = &d.mesh;
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let mn = |a: f64, b: f64| if a.is_nan() || b.is_nan() { f64::NAN } else if b < a { b } else { a };
    let mx = |a: f64, b: f64| if a.is_nan() || b.is_nan() { f64::NAN } else if b > a { b } else { a };
    for v in p.chunks_exact(3) {
        for k in 0..3 {
            lo[k] = mn(lo[k], v[k] as f64);
            hi[k] = mx(hi[k], v[k] as f64);
        }
    }
    let r3 = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(fixed(x, 3))).collect());
    let mut slivers = 0;
    for t in p.chunks_exact(9) {
        let a = [t[0] as f64, t[1] as f64, t[2] as f64];
        let b = [t[3] as f64, t[4] as f64, t[5] as f64];
        let c = [t[6] as f64, t[7] as f64, t[8] as f64];
        let (ab, bc, ca) = (length(sub(a, b)), length(sub(b, c)), length(sub(c, a)));
        if mn(mn(ab, bc), ca) < 0.05 {
            slivers += 1;
        }
    }
    let fk = zc_core::fold_kinds(p);
    let mut out = vec![
        ("triangles", Json::Num((p.len() / 9) as f64)),
        ("volume_mm3", Json::Num(fixed(mesh_volume(p), 3))),
        ("bbox_min", r3(lo)),
        ("bbox_max", r3(hi)),
        ("open_edges", Json::Num(zc_core::open_edge_count(p) as f64)),
        ("nonmanifold_edges", Json::Num(zc_core::non_manifold_edge_count(p) as f64)),
        ("lines", Json::Num(Doc::len_of(&d.guides) as f64)),
        ("slivers", Json::Num(slivers as f64)),
        // загибы — изъяны (плёнка, вывернутый треугольник); клинья — честные
        // тонкие лезвия материала (zc_core::fold_kinds)
        ("folded_edges", Json::Num(fk.0 as f64)),
        ("thin_wedges", Json::Num(fk.1 as f64)),
        ("undo_steps", Json::Num(d.undo.len() as f64)),
    ];
    // отдельные детали — только у модели с ними (прежние ответы те же)
    let objs = objects_of(d);
    if !objs.is_empty() {
        out.push(("objects", Json::Arr(objs.iter().map(|o| Json::obj(vec![
            ("name", Json::Str(o.name.clone())),
            ("triangles", Json::Num((o.mesh.len() / 9) as f64)),
            ("volume_mm3", Json::Num(fixed(mesh_volume(&o.mesh), 3))),
            ("filament", Json::Num(o.f)),
        ])).collect())));
    }
    out
}

// ---------------- команды ----------------

fn v3_arg(a: &Json, k: &str) -> Result<V3, String> {
    match a.get(k) {
        Some(Json::Arr(v)) if v.len() == 3 && v.iter().all(|x| num(Some(x)).is_finite()) => {
            Ok([num(v.first()), num(v.get(1)), num(v.get(2))])
        }
        _ => Err(format!("{k} must be [x, y, z] in mm")),
    }
}

fn str_arg(a: &Json, k: &str) -> Option<String> {
    match a.get(k) {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(s.clone()),
        Some(Json::Num(n)) => Some(Json::Num(*n).dump()),
        Some(Json::Bool(b)) => Some(b.to_string()),
        Some(_) => Some("[object Object]".into()),
    }
}

fn new_shape(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let shape = str_arg(a, "shape").unwrap_or_else(|| "undefined".into());
    let kind = if shape == "gear" { "wheel".to_string() } else { shape.clone() };
    if !["cube", "wheel", "sphere", "pyramid", "cylinder"].contains(&kind.as_str()) {
        return Err(format!("unknown shape {shape}"));
    }
    // applyShapePreset, затем поля формы: dia — ползунок 10…160 с шагом 1,
    // cyh (высота цилиндра) — 1…160 с шагом 0.5
    let wheel = kind == "wheel";
    let mut dia = if wheel { 140.0 } else { 40.0 };
    if !matches!(a.get("size"), None | Some(Json::Null)) {
        dia = range_value(10f64.max(160f64.min(num(a.get("size")))), 10.0, 160.0, 1.0);
    }
    let mut cyh = 40.0;
    if kind == "cylinder" && !matches!(a.get("height"), None | Some(Json::Null)) {
        cyh = range_value(1f64.max(160f64.min(num(a.get("height")))), 1.0, 160.0, 0.5);
    }
    // поля колеса: у шестерни — пресет, у остальных — как были (params)
    let old = |k: &str, dflt: f64| d.get("params").and_then(|p| p.get(k)).map(|v| num(Some(v))).unwrap_or(dflt);
    let (thk, sh, n, dep, w) = if wheel {
        (11.0, 5.0, 4.0, 10.0, 4.0)
    } else {
        (old("thk", 11.0), old("sh", 5.0), old("n", 12.0), old("dep", 6.0), old("w", 11.0))
    };
    let size = clamp_n(dia, 2.0, 400.0);
    d.mesh = match kind.as_str() {
        "cube" => cube_array(size),
        "sphere" => sphere_array(size),
        "pyramid" => pyramid_array(size),
        "cylinder" => cylinder_array(size, clamp_n(cyh, 0.5, 400.0)),
        _ => {
            // wheelClamped
            let mut p = Wheel { dia: clamp_n(dia, 10.0, 400.0), thk: clamp_n(thk, 1.0, 100.0), shaft: sh,
                                n: n.trunc().max(0.0).min(90.0), depth: dep, mouth: w };
            if p.n > 0.0 {
                p.mouth = clamp_n(p.mouth, 1.0, 360.0 / p.n - 1.0);
            }
            p.shaft = clamp_n(p.shaft, 0.5, p.dia - 4.0);
            p.depth = clamp_n(p.depth, 0.0, p.dia / 2.0);
            wheel_array(&p)
        }
    };
    d.guides = arr();
    d.anchors = arr();
    d.sketches = arr();
    d.hard = arr();
    d.paints = arr();
    d.set("surfs", arr());
    clear_parts(d);
    // круглая грань цилиндра и шар — записями, как у отверстий
    if kind == "cylinder" {
        let r = size / 2.0;
        remember_revolve_surfs(d, [r, r, 0.0], [0.0, 0.0, 1.0], &[[r, 0.0], [r, clamp_n(cyh, 0.5, 400.0)]], auto_circ_segs(r));
    } else if kind == "sphere" {
        let r = size / 2.0;
        let pt = Json::Arr(vec![Json::Num(r), Json::Num(r), Json::Num(r)]);
        remember_surf(d, Json::obj(vec![("k", Json::str("sph")), ("c", pt), ("r", Json::Num(r)),
                                        ("sag", Json::Num(r * (1.0 - js_cos(std::f64::consts::PI / 16.0)) * 1.5))]));
    }
    d.set("curveSeq", Json::Num(0.0));
    d.set("shape", Json::Str(kind.clone()));
    d.set("params", Json::obj(vec![("dia", Json::Num(dia)), ("thk", Json::Num(thk)), ("sh", Json::Num(sh)), ("n", Json::Num(n)),
                                   ("dep", Json::Num(dep)), ("w", Json::Num(w))]));
    let target = match kind.as_str() {
        "cylinder" => vec![dia / 2.0, dia / 2.0, cyh / 2.0],
        "wheel" => vec![0.0, 0.0, thk / 2.0],
        _ => vec![dia / 2.0; 3],
    };
    let mut cam = d.get("camera").cloned().unwrap_or_else(|| default_camera(dia));
    if let Json::Obj(kv) = &mut cam {
        for (k, v) in kv.iter_mut() {
            match k.as_str() {
                "camDist" => *v = Json::Num((dia * 1.9).max(60.0)),
                "target" => *v = Json::Arr(target.iter().map(|&x| Json::Num(x)).collect()),
                _ => {}
            }
        }
    }
    d.set("camera", cam);
    d.undo.clear();
    d.name = "untitled".into();
    d.hist.clear();
    Ok(Json::obj(summary(d)))
}

/// Имена деталей и горячие точки — координаты на прежней сетке: после новой
/// формы или импорта они указывают в пустоту. load_project их заменяет
/// проектными, а new_shape и import_mesh не трогали вовсе — имена переживали
/// любую смену модели. Из-за этого MCP-прогон сразу после стресса падал:
/// `draw_curve_and_name_a_part` видел ['wheel-fl', 'hood', 'body-main'] и
/// `hotspot-engine` от прошлых тестов, а `export_glb_for_three_js` ждал
/// ['body-main'] и получал ['hood']
fn clear_parts(d: &mut Doc) {
    d.set("parts", arr());
    d.set("hotspots", arr());
    d.set("objects", arr());
}

// ---------------- отдельные детали (objects) ----------------
// Объекты 3MF, которые касаются других (общие вершины — буквы-вкладка в
// кармане стенки), не сливаются с главным телом: в одной сетке они сварились
// бы по общим вершинам, покраска растекалась бы на стенку, а стык давал
// загибы. Такая деталь — своя сетка и свой филамент {name, mesh, f}: видна,
// красится целиком (paint_face body: true), уходит в 3MF своим объектом и в
// STL вместе со всеми. Правки сетки (выдавливание, булевы…) — только по
// главному телу; положить на стол (lay_flat) поворачивает и детали

/// деталь: имя, треугольники, филамент (1 — основной)
pub struct SideObj {
    pub name: String,
    pub mesh: Vec<f32>,
    pub f: f64,
}
fn objects_of(d: &Doc) -> Vec<SideObj> {
    let Some(Json::Arr(l)) = d.get("objects") else { return Vec::new() };
    l.iter()
        .map(|x| SideObj {
            name: x.get("name").and_then(Json::as_str).unwrap_or("").to_string(),
            mesh: x.get("mesh").and_then(Json::as_str).map(b64_f32).unwrap_or_default(),
            f: { let f = num(x.get("f")); if (1.0..=8.0).contains(&f) { f } else { 1.0 } },
        })
        .collect()
}
fn objects_json(l: &[SideObj]) -> Json {
    Json::Arr(l.iter().map(|o| Json::obj(vec![("name", Json::Str(o.name.clone())), ("mesh", Json::Str(f32_b64(&o.mesh))), ("f", Json::Num(o.f))])).collect())
}
/// все треугольники: главное тело и детали подряд (STL, сверка проекта в 3MF)
fn all_tris(d: &Doc) -> Vec<f32> {
    let mut out = d.mesh.clone();
    for o in objects_of(d) {
        out.extend_from_slice(&o.mesh);
    }
    out
}
/// Разложить детали 3MF: группы касающихся (общая вершина по ключу 0.001)
/// — в каждой самая крупная (больше треугольников, при равенстве первая)
/// идёт в главное тело, остальные — отдельными деталями. Не касающиеся
/// никого — в главное тело, как раньше
pub fn split_parts(parts: &[(String, Vec<f32>)]) -> (Vec<f32>, Vec<SideObj>) {
    let q = |x: f32| (js_round(x as f64 * 1000.0) / 1000.0) as f32;
    let n = parts.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut owner: std::collections::HashMap<(i64, i64, i64), usize> = std::collections::HashMap::new();
    for (i, (_, m)) in parts.iter().enumerate() {
        for v in m.chunks_exact(3) {
            let k = zc_core::key_of(q(v[0]) as f64, q(v[1]) as f64, q(v[2]) as f64);
            match owner.get(&k) {
                None => {
                    owner.insert(k, i);
                }
                Some(&j) => {
                    let (a, b) = (find(&mut parent, j), find(&mut parent, i));
                    if a != b {
                        parent[a.max(b)] = a.min(b);
                    }
                }
            }
        }
    }
    let root: Vec<usize> = (0..n).map(|i| find(&mut parent, i)).collect();
    let mut main_of: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for i in 0..n {
        let e = main_of.entry(root[i]).or_insert(i);
        if parts[i].1.len() > parts[*e].1.len() {
            *e = i;
        }
    }
    let (mut main, mut objs) = (Vec::new(), Vec::new());
    for (i, (name, m)) in parts.iter().enumerate() {
        if main_of[&root[i]] == i {
            main.extend_from_slice(m);
        } else {
            let name = if name.is_empty() { format!("object {}", i + 1) } else { name.clone() };
            objs.push(SideObj { name, mesh: m.iter().map(|&x| q(x)).collect(), f: 1.0 });
        }
    }
    (main, objs)
}
/// деталь под точкой: ближайшая к точке не дальше 0.05 мм и ближе главного
/// тела (буква-вкладка заподлицо со стенкой: на её лице стенки нет)
fn object_at(d: &Doc, p: V3) -> Option<usize> {
    let objs = objects_of(d);
    let mut best: Option<(usize, f64)> = None;
    for (i, o) in objs.iter().enumerate() {
        let (t, dist) = crate::export::nearest_tri(&o.mesh, p);
        if t.is_some() && dist <= 0.05 && best.map_or(true, |(_, b)| dist < b) {
            best = Some((i, dist));
        }
    }
    let (i, dist) = best?;
    let (_, dm) = crate::export::nearest_tri(&d.mesh, p);
    if dm < dist { None } else { Some(i) }
}

fn no_pattern(_a: &Json) -> Result<(), String> {
    Ok(()) // pattern разбирает call() (zcExec), до команды
}

/// zcPatternFrom(p): матрицы копий по кругу
fn pattern_from(p: &Json) -> Result<Vec<crate::xform::M4>, String> {
    if !matches!(p, Json::Obj(_)) {
        return Err("pattern must be {count, axis_point, axis, angle}".into());
    }
    let cnt = js_round(num(p.get("count")));
    if !(cnt >= 2.0 && cnt <= 360.0) {
        return Err("pattern.count must be 2…360".into());
    }
    let c = v3_arg(p, "axis_point").map_err(|_| "pattern.axis_point must be [x, y, z] in mm".to_string())?;
    let n = if matches!(p.get("axis"), None | Some(Json::Null)) { [0.0, 0.0, 1.0] } else { v3_arg(p, "axis").map_err(|_| "pattern.axis must be [x, y, z] in mm".to_string())? };
    if length(n) < 1e-9 {
        return Err("pattern.axis must not be zero".into());
    }
    let total = if matches!(p.get("angle"), None | Some(Json::Null)) { 360.0 } else { num(p.get("angle")) };
    if !(total >= 1.0 && total <= 360.0) {
        return Err("pattern.angle must be 1…360".into());
    }
    Ok(crate::xform::polar_matrices(c, n, &crate::xform::polar_angles(cnt, total)))
}

/// Box3 треугольника и коробка набора
fn tri_box(t: &[V3; 3]) -> crate::xform::Bx {
    let mut b = crate::xform::Bx::empty();
    for v in t {
        b.add(*v);
    }
    b
}

/// meshBooleanAuto(a, b, 'union') выбранным движком; ответ — треугольники
fn union_tris(a: &[[V3; 3]], b: &[[V3; 3]]) -> Result<Vec<[V3; 3]>, String> {
    let fa: Vec<f64> = a.iter().flat_map(|t| t.iter().flat_map(|v| v.iter().copied())).collect();
    let fb: Vec<f64> = b.iter().flat_map(|t| t.iter().flat_map(|v| v.iter().copied())).collect();
    let (arr, _) = zc_core::bool_auto(&fa, &fb, zc_core::Op::Union).map_err(|_| "could not triangulate an intersected triangle".to_string())?;
    Ok(arr.chunks_exact(9).map(|c| {
        let v = |o: usize| [c[o] as f64, c[o + 1] as f64, c[o + 2] as f64];
        [v(0), v(3), v(6)]
    }).collect())
}

/// patternTool(tris, mats): копии по кругу, касающиеся — объединяются
fn pattern_tool(tris: &[[V3; 3]], mats: &[crate::xform::M4]) -> Result<Vec<[V3; 3]>, String> {
    let mut cur: Vec<[V3; 3]> = tris.to_vec();
    for m in mats {
        let piece: Vec<[V3; 3]> = tris.iter().map(|t| t.map(|v| crate::xform::apply(m, v))).collect();
        let mut pb = crate::xform::Bx::empty();
        for t in &piece {
            for v in t {
                pb.add(*v);
            }
        }
        pb.expand(0.01);
        let touches = cur.iter().any(|t| tri_box(t).intersects(&pb));
        if !touches {
            cur.extend(piece);
            continue;
        }
        cur = union_tris(&cur, &piece)?;
    }
    Ok(cur)
}

/// zcApplySolid(tris, op): тело — в модель (new — заменяет, join/cut/
/// intersect — точная булева и ремонт). Ответ — поля результата и признак
/// «считала булева» (у zcExec это поле boolean)
fn apply_solid(d: &mut Doc, tris: Vec<[V3; 3]>, op: &str) -> Result<(Vec<(&'static str, Json)>, bool), String> {
    apply_solid_r(d, tris, op, true)
}
/// то же; round = false — инструмент без округления до 0.001 мм
/// Хвост булевой, не трогающий тело вдали от инструмента (рамка `tool`) —
/// как solidBoolMesh во вкладке
fn bool_finish_local(out: &[f32], body: &[f32], tool: &[f64], lock: &zc_core::Lock) -> Result<Vec<f32>, zc_core::NeedJs> {
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in tool.chunks_exact(3) {
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    zc_core::solid_bool_finish_local(out, body, lo, hi, lock)
}

fn apply_solid_r(d: &mut Doc, mut tris: Vec<[V3; 3]>, op: &str, round: bool) -> Result<(Vec<(&'static str, Json)>, bool), String> {
    // zcSolidPrep: обход по знаку объёма, затем копии pattern
    let mut vol = 0.0;
    for t in &tris {
        vol += dot(t[0], cross(t[1], t[2])) / 6.0;
    }
    if vol < 0.0 {
        for t in tris.iter_mut() {
            t.swap(1, 2);
        }
    }
    if let Some(mats) = d.pattern.clone() {
        tris = pattern_tool(&tris, &mats)?;
        vol = 0.0;
        for t in &tris {
            vol += dot(t[0], cross(t[1], t[2])) / 6.0;
        }
    }
    let v0 = mesh_volume(&d.mesh);
    let snap = d.snap();
    let new_mesh: Vec<f32>;
    let mut engine = false;
    if op == "new" {
        // zcSolidNewArr
        let mut out = Vec::new();
        for t in &tris {
            if length(cross(sub(t[1], t[0]), sub(t[2], t[0]))) < 1e-6 {
                continue;
            }
            for v in t {
                out.extend_from_slice(&[q3(v[0]) as f32, q3(v[1]) as f32, q3(v[2]) as f32]);
            }
        }
        if out.is_empty() {
            return Err("the result is empty".into());
        }
        new_mesh = out;
    } else {
        // solidBoolMesh: булева выбранным движком (boolmesh, запасной exact) и ремонт
        let bop = match op {
            "cut" => zc_core::Op::Subtract,
            "intersect" => zc_core::Op::Intersect,
            _ => zc_core::Op::Union,
        };
        let body: Vec<f64> = d.mesh.iter().map(|&x| x as f64).collect();
        let mut tool = Vec::with_capacity(tris.len() * 9);
        for t in &tris {
            for v in t {
                if round {
                    tool.extend_from_slice(&[q3(v[0]), q3(v[1]), q3(v[2])]);
                } else {
                    tool.extend_from_slice(v);
                }
            }
        }
        let (out, used) = zc_core::bool_auto(&body, &tool, bop).map_err(|_| "could not triangulate an intersected triangle".to_string())?;
        if out.is_empty() {
            return Err("the result is empty".into());
        }
        new_mesh = bool_finish_local(&out, &d.mesh, &tool, &d.lock()).map_err(|_| "the repair after the boolean failed".to_string())?;
        engine = true;
        d.last_bool = used;
    }
    // zcSolidFinish
    d.push_undo(snap);
    if op == "new" {
        d.guides = arr();
        d.paints = arr();
        d.set("surfs", arr());
    }
    d.mesh = new_mesh;
    if op != "new" {
        add_hard(d, &snap_mesh_of(&d.undo), false);
    }
    let mut res = vec![
        ("solid_volume_mm3", Json::Num(fixed(vol.abs(), 3))),
        ("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3))),
    ];
    res.extend(summary(d));
    Ok((res, engine))
}

/// сетка последнего снимка отмены (до операции)
fn snap_mesh_of(u: &[Snap]) -> Vec<f32> {
    u.last().map(|s| s.mesh.clone()).unwrap_or_default()
}
/// markNewFoldEdges(prev, allNew): новые пологие изломы — в жёсткие рёбра
fn add_hard(d: &mut Doc, prev: &[f32], all_new: bool) {
    let found = crate::face::new_fold_edges(prev, &d.mesh, all_new);
    if found.is_empty() {
        return;
    }
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    let mut list = if let Json::Arr(a) = &d.hard { a.clone() } else { Vec::new() };
    for (a, b) in found {
        list.push(Json::obj(vec![("a", pt(a)), ("b", pt(b))]));
    }
    d.hard = Json::Arr(list);
}

/// ответ команды: поля и, если считала булева, boolean в конце (как zcExec)
fn with_engine((res, _engine): (Vec<(&'static str, Json)>, bool)) -> Json {
    Json::obj(res) // boolean допишет call() — как zcExec по lastBoolPath
}

fn op_arg(a: &Json) -> String {
    if truthy(a.get("operation")) { str_arg(a, "operation").unwrap_or_default() } else { "join".into() }
}

/// Math.max(lo, Math.min(hi, Math.round(+x || dflt)))
fn seg_arg(a: &Json, k: &str, dflt: f64, hi: f64) -> usize {
    let s0 = num(a.get(k));
    let s0 = if s0 == 0.0 || s0.is_nan() { dflt } else { s0 };
    3f64.max(hi.min(js_round(s0))) as usize
}

/// sameSurf: o — та же круглая поверхность, что s (тот же вид, радиус,
/// центр и ось, участок вдоль оси)
fn same_surf(o: &Json, s: &Json) -> bool {
    let near = |a: Option<&Json>, b: Option<&Json>| -> bool {
        let (p, q) = (v3_nan(a), v3_nan(b));
        (p[0] - q[0]).abs() + (p[1] - q[1]).abs() + (p[2] - q[2]).abs() < 1e-4
    };
    let close = |a: Option<&Json>, b: Option<&Json>| (num(a) - num(b)).abs() < 1e-6;
    let k = s.get("k").and_then(Json::as_str).unwrap_or("");
    let round = k == "cyl" || k == "cone";
    o.get("k").and_then(Json::as_str) == Some(k)
        && close(o.get("r"), s.get("r"))
        && near(o.get("c"), s.get("c"))
        && (s.get("e").is_none() || near(o.get("e"), s.get("e")))
        && (!round || (close(o.get("t0"), s.get("t0")) && close(o.get("t1"), s.get("t1"))))
        && (k != "cone" || close(o.get("r2"), s.get("r2")))
        && (k != "tor" || (close(o.get("R"), s.get("R")) && close(o.get("h"), s.get("h"))))
}

/// rememberSurf: запись круглой поверхности в surfs (без дублей — повтор
/// истории строит те же тела)
fn remember_surf(d: &mut Doc, s: Json) {
    let mut list = match d.get("surfs") {
        Some(Json::Arr(l)) => l.clone(),
        _ => Vec::new(),
    };
    let dup = list.iter().any(|o| same_surf(o, &s));
    if !dup {
        list.push(s);
        d.set("surfs", Json::Arr(list));
    }
}

/// rememberRevolveSurfs: круглые грани тела вращения — по участкам профиля
/// (радиус, высота вдоль оси): ровный радиус — цилиндр, наклон — конус;
/// плоские кольца и участки на оси — мимо
fn remember_revolve_surfs(d: &mut Doc, base: V3, ax: V3, prof: &[[f64; 2]], seg: usize) {
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    let cs = 1.0 - js_cos(std::f64::consts::PI / seg as f64);
    // с аргументом pattern — и у каждой копии по кругу (как transform_body двигает c и e)
    let mut at: Vec<(V3, V3)> = vec![(base, ax)];
    if let Some(mats) = &d.pattern {
        at.extend(mats.iter().map(|m| (crate::xform::apply(m, base), crate::xform::direction(m, ax))));
    }
    for w in prof.windows(2) {
        let ([r0, h0], [r1, h1]) = (w[0], w[1]);
        if (r0 < 1e-6 && r1 < 1e-6) || (h1 - h0).abs() < 1e-6 {
            continue;
        }
        let sag = r0.max(r1) * cs;
        for &(c, e) in &at {
            let s = if (r1 - r0).abs() < 1e-6 {
                Json::obj(vec![("k", Json::str("cyl")), ("c", pt(c)), ("e", pt(e)), ("r", Json::Num(r0)),
                               ("t0", Json::Num(h0.min(h1))), ("t1", Json::Num(h0.max(h1))), ("sag", Json::Num(sag))])
            } else {
                let (t0, ra, t1, rb) = if h0 < h1 { (h0, r0, h1, r1) } else { (h1, r1, h0, r0) };
                Json::obj(vec![("k", Json::str("cone")), ("c", pt(c)), ("e", pt(e)), ("t0", Json::Num(t0)), ("t1", Json::Num(t1)),
                               ("r", Json::Num(ra)), ("r2", Json::Num(rb)), ("sag", Json::Num(sag))])
            };
            remember_surf(d, s);
        }
    }
}

fn add_frustum(d: &mut Doc, a: &Json) -> Result<Json, String> {
    no_pattern(a)?;
    let pa = v3_arg(a, "from")?;
    let pb = v3_arg(a, "to")?;
    let (r1, r2) = (num(a.get("r1")), num(a.get("r2")));
    let op = op_arg(a);
    if !(r1 >= 0.0) || !(r2 >= 0.0) || r1 + r2 < 0.1 {
        return Err("radii must be ≥ 0 mm, not both zero".into());
    }
    if length(sub(pa, pb)) < 0.1 {
        return Err("from and to must be at least 0.1 mm apart".into());
    }
    let seg = seg_arg(a, "segments", 48.0, 256.0);
    let tris = frustum_tris(pa, pb, r1, r2, seg);
    let mut r = apply_solid(d, tris.clone(), &op)?;
    // торец конуса лёг почти вплотную на грань тела (ось наклонена на
    // 0.0012 мм, final --seed 98 --first 9: 6 загибов в плоскости торца) —
    // сдвиг на 0.001 мм, как у тел из профиля
    if op != "new" {
        if let Some(r2) = nudge_solid(d, &tris, &op) {
            r = r2;
        }
    }
    let ax = crate::solids::normalize(sub(pb, pa));
    remember_revolve_surfs(d, pa, ax, &[[r1, 0.0], [r2, length(sub(pb, pa))]], seg);
    Ok(with_engine(r))
}

/// откат последней правки без ветки повтора (undo(true) во вкладке)
fn drop_last(d: &mut Doc) {
    if let Some(s) = d.undo.pop() {
        restore_snap(d, s);
    }
}
/// снимок обратно в документ (сам снимок со стопки отмены не снимается)
fn restore_snap(d: &mut Doc, s: Snap) {
    d.mesh = s.mesh;
    d.guides = s.guides;
    d.hard = s.hard;
    d.anchors = s.anchors;
    d.sketches = s.sketches;
    d.paints = s.paints;
    d.set("surfs", s.surfs);
    d.hist = s.hist;
    d.set("objects", s.objects);
}
/// Команды, после которых тело обязано остаться целым (см. `exec` ниже):
/// открытых и немногообразных рёбер не больше, чем было. Загибы считаются
/// только у правок граней и рёбер (`FOLD_GUARD`) — у `transform_body`
/// загибы другого происхождения, это открытый баг №2, и запрет его бы
/// спрятал, а не вылечил
/// `bevel_edges` — с 19.12.2026: прижатие торца вогнутой добавки
/// (`flush_caps`) переводит вершину через диагональ соседней грани, и
/// треугольник выворачивается (полка --seed 30 --first 19, --seed 37
/// --first 2: по 2 загиба); лестница снимает их первыми двумя свечами
/// тела-инструменты (конус, вращение, заметание, отверстие, лофт) — с
/// 21.12.2026: хвост булевой оставлял загибы молча (plate --seed 96
/// --first 15, final --seed 98 --first 9); теперь лестница и, если не
/// взяла, отказ
/// `bevel_outline` — с 22.12.2026: фаска дна цилиндра с отверстием в
/// стенке поднимает низ веера отверстия, 3 загиба молча (cylinder --seed
/// 154 --first 10); лестница их снимает
const HEALTH_GUARD: [&str; 16] = ["extrude_face", "cut_through", "cut_plane", "add_text", "shell_body", "move_edge", "mirror_body", "bevel_edges", "bevel_outline",
    "add_frustum", "add_revolve", "add_sweep", "add_hole", "loft_profiles", "revolve_profile", "sweep_profile"];
const FOLD_GUARD: [&str; 15] = ["extrude_face", "cut_through", "cut_plane", "add_text", "shell_body", "move_edge", "bevel_edges", "bevel_outline",
    "add_frustum", "add_revolve", "add_sweep", "add_hole", "loft_profiles", "revolve_profile", "sweep_profile"];

/// Числа в ответе — заново после лечилки загибов (`retell` в `exec`):
/// все ключи `summary` (треугольники, объём, рёбра, загибы) и
/// `volume_change_mm3` — у всех команд это объём после минус объём до.
/// Остальные ключи (`face_area_mm2`, `solid_volume_mm3`, `depth_mm`)
/// лечилка не меняет. Бит в бит с `zcRetell` в app.js
fn retell(d: &Doc, r: Json, v0: f64) -> Json {
    let mut kv = match r {
        Json::Obj(kv) => kv,
        other => return other,
    };
    let mut fresh: Vec<(&'static str, Json)> = summary(d);
    fresh.push(("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3))));
    for (k, v) in kv.iter_mut() {
        if let Some((_, nv)) = fresh.iter().find(|(fk, _)| fk == k) {
            *v = nv.clone();
        }
    }
    Json::Obj(kv)
}

fn change_of(res: &[(&'static str, Json)]) -> f64 {
    res.iter().find(|(k, _)| *k == "volume_change_mm3").and_then(|(_, v)| v.as_f64()).unwrap_or(0.0)
}

/// applyProfileSolid(tris, op, null): ничего не изменилось — откат и ошибка
fn apply_profile_solid(d: &mut Doc, tris: Vec<[V3; 3]>, op: &str) -> Result<Json, String> {
    let mut r = apply_solid(d, tris.clone(), op)?;
    if change_of(&r.0).abs() < 1e-3 {
        drop_last(d);
        return Err(if op == "cut" { "nothing to cut — the solid is outside the body" } else { "nothing to add — the body is already there" }.into());
    }
    if op != "new" {
        if let Some(r2) = nudge_solid(d, &tris, op) {
            r = r2;
        }
    }
    Ok(with_engine(r))
}

/// Стенка тела из профиля легла на грань тела почти вплотную: квадрат,
/// заметённый вдоль грани цилиндра, параллелен ей и отстоит на 0.5 мкм —
/// булева оставляет вперемешку куски обеих граней, загиб, которого не берёт
/// ни одна лечилка (cylinder --seed 5 --first 19). Как сдвиг плоскости у
/// зеркала: если булева прибавила загибов, инструмент сдвигается на 0.001 мм
/// по нормали первого загнутого треугольника (в обе стороны, нормаль
/// округлена до 1e-6 — одна и та же в JS и Rust) и булева повторяется.
/// Берётся, только если загибов стало меньше, а дыр не прибавилось
fn nudge_solid(d: &mut Doc, tris: &[[V3; 3]], op: &str) -> Option<(Vec<(&'static str, Json)>, bool)> {
    let f1 = zc_core::fold_kinds(&d.mesh).0;
    if f1 == 0 {
        return None;
    }
    let m0 = d.undo.last()?.mesh.clone();
    if f1 <= zc_core::fold_kinds(&m0).0 {
        return None;
    }
    let t = zc_core::fold_tris(&d.mesh).iter().position(|&x| x)?;
    let n = crate::solids::tri_normal(&d.mesh, t).map(|x| js_round(x * 1e6) / 1e6);
    let bad = |m: &[f32]| zc_core::open_edge_count(m) + zc_core::non_manifold_edge_count(m);
    let mut best: Option<(usize, Doc, (Vec<(&'static str, Json)>, bool))> = None;
    for sg in [1.0, -1.0] {
        let s = [sg * 0.001 * n[0], sg * 0.001 * n[1], sg * 0.001 * n[2]];
        let moved: Vec<[V3; 3]> = tris.iter().map(|t| t.map(|v| add_v(v, s))).collect();
        let mut d2 = d.clone();
        drop_last(&mut d2);
        d2.pushes -= 1;
        let Ok(r2) = apply_solid(&mut d2, moved, op) else { continue };
        if change_of(&r2.0).abs() < 1e-3 {
            continue;
        }
        let f2 = zc_core::fold_kinds(&d2.mesh).0;
        if f2 < best.as_ref().map_or(f1, |b| b.0) && bad(&d2.mesh) <= bad(&d.mesh) {
            best = Some((f2, d2, r2));
            if f2 == 0 {
                break; // вторую сторону не считаем
            }
        }
    }
    let (_, d2, r2) = best?;
    *d = d2;
    Some(r2)
}

/// точки [[x, y, z], ...] (zcV3 у каждой)
fn pts_arg(v: &Json, name: &str) -> Result<Vec<V3>, String> {
    let Json::Arr(list) = v else { return Err(format!("{name} must be [x, y, z] in mm")) };
    list.iter().map(|q| v3_of(q, name)).collect()
}

fn v3_of(q: &Json, name: &str) -> Result<V3, String> {
    match q {
        Json::Arr(v) if v.len() == 3 && v.iter().all(|x| num(Some(x)).is_finite()) => Ok([num(v.first()), num(v.get(1)), num(v.get(2))]),
        _ => Err(format!("{name} must be [x, y, z] in mm")),
    }
}

fn arr_len(a: &Json, k: &str) -> Option<usize> {
    if let Some(Json::Arr(v)) = a.get(k) { Some(v.len()) } else { None }
}

fn add_revolve(d: &mut Doc, a: &Json) -> Result<Json, String> {
    no_pattern(a)?;
    let base = if truthy(a.get("base")) { v3_arg(a, "base")? } else { [0.0; 3] };
    let ax = if truthy(a.get("axis")) { v3_arg(a, "axis")? } else { [0.0, 0.0, 1.0] };
    if length(ax) < 1e-9 {
        return Err("axis must not be zero".into());
    }
    let ax = crate::solids::normalize(ax);
    let seg = seg_arg(a, "segments", 64.0, 256.0);
    let Some(Json::Arr(profile)) = a.get("profile") else { return Err("profile must be [[r, h], ...]".into()) };
    let mut prof: Vec<[f64; 2]> = Vec::new();
    for q in profile {
        let ok = matches!(q, Json::Arr(v) if v.len() == 2 && num(v.first()).is_finite() && num(v.get(1)).is_finite());
        if !ok {
            return Err("profile points must be [r, h]".into());
        }
        let Json::Arr(v) = q else { unreachable!() };
        let (r, h) = (num(v.first()), num(v.get(1)));
        if r < -1e-9 {
            return Err("profile r must be ≥ 0".into());
        }
        if let Some(last) = prof.last() {
            if zc_core::js_hypot2(last[0] - r, last[1] - h) < 1e-4 {
                continue;
            }
        }
        prof.push([r.max(0.0), h]);
    }
    if prof.len() < 3 {
        return Err("profile needs at least 3 distinct points".into());
    }
    if prof[0][0] > 1e-6 || prof[prof.len() - 1][0] > 1e-6 {
        return Err("profile must start and end on the axis (r = 0) so the solid is closed".into());
    }
    let u = crate::solids::normalize(cross(if ax[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }, ax));
    let v = cross(ax, u);
    // ряды: полюс (точка на оси) или кольцо
    let rows: Vec<Result<V3, Vec<V3>>> = prof
        .iter()
        .map(|&[r, h]| {
            let c = crate::solids::adds(base, ax, h);
            if r < 1e-6 {
                return Ok(c);
            }
            Err((0..seg)
                .map(|i| {
                    let t = i as f64 / seg as f64 * std::f64::consts::PI * 2.0;
                    crate::solids::adds(crate::solids::adds(c, u, r * js_cos(t)), v, r * js_sin(t))
                })
                .collect())
        })
        .collect();
    let mut tris = Vec::new();
    for k in 0..rows.len() - 1 {
        match (&rows[k], &rows[k + 1]) {
            (Ok(_), Ok(_)) => return Err(format!("profile runs along the axis between points {} and {}", k, k + 1)),
            (Ok(pa), Err(rc)) => {
                for i in 0..seg {
                    tris.push([*pa, rc[(i + 1) % seg], rc[i]]);
                }
            }
            (Err(ra), Ok(pc)) => {
                for i in 0..seg {
                    tris.push([ra[i], ra[(i + 1) % seg], *pc]);
                }
            }
            (Err(ra), Err(rc)) => {
                for i in 0..seg {
                    let j = (i + 1) % seg;
                    tris.push([ra[i], ra[j], rc[j]]);
                    tris.push([ra[i], rc[j], rc[i]]);
                }
            }
        }
    }
    let r = apply_solid(d, tris, &op_arg(a))?;
    remember_revolve_surfs(d, base, ax, &prof, seg);
    Ok(with_engine(r))
}

fn add_sweep(d: &mut Doc, a: &Json) -> Result<Json, String> {
    no_pattern(a)?;
    let Some(Json::Arr(path)) = a.get("path") else { return Err("path must be [[x, y, z], ...]".into()) };
    let (mut pp, mut idx): (Vec<V3>, Vec<usize>) = (Vec::new(), Vec::new());
    for (k, q) in path.iter().enumerate() {
        let x = v3_of(q, "path point")?;
        if let Some(last) = pp.last() {
            if crate::solids::dist(*last, x) < 1e-4 {
                continue;
            }
        }
        pp.push(x);
        idx.push(k);
    }
    if pp.len() < 2 {
        return Err("path needs at least 2 distinct points".into());
    }
    let per = |val: Option<&Json>, name: &str| -> Result<Vec<f64>, String> {
        if let Some(Json::Arr(v)) = val {
            if v.len() != path.len() {
                return Err(format!("{name} array must have one value per path point"));
            }
            return Ok(idx.iter().map(|&k| num(v.get(k))).collect());
        }
        Ok(pp.iter().map(|_| num(val)).collect())
    };
    let rr = per(a.get("radius"), "radius")?;
    let ss = if matches!(a.get("side_radius"), None | Some(Json::Null)) { rr.clone() } else { per(a.get("side_radius"), "side_radius")? };
    if rr.iter().chain(ss.iter()).any(|&x| !(x > 0.0)) {
        return Err("radii must be > 0 mm".into());
    }
    let seg = seg_arg(a, "segments", 24.0, 128.0);
    let n = pp.len();
    let tt: Vec<V3> = (0..n).map(|k| crate::solids::normalize(sub(pp[(k + 1).min(n - 1)], pp[k.saturating_sub(1)]))).collect();
    let mut side = if truthy(a.get("side")) { v3_arg(a, "side")? } else if tt[0][2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] };
    side = crate::solids::adds(side, tt[0], -dot(side, tt[0]));
    if length(side) < 1e-6 {
        return Err("side must not be parallel to the start of the path".into());
    }
    side = crate::solids::normalize(side);
    let mut rings: Vec<Vec<V3>> = Vec::with_capacity(n);
    for k in 0..n {
        if k > 0 {
            side = crate::solids::rotate_between(side, tt[k - 1], tt[k]);
            side = crate::solids::normalize(crate::solids::adds(side, tt[k], -dot(side, tt[k])));
        }
        let up = cross(tt[k], side);
        rings.push(
            (0..seg)
                .map(|i| {
                    let t = i as f64 / seg as f64 * std::f64::consts::PI * 2.0;
                    crate::solids::adds(crate::solids::adds(pp[k], side, ss[k] * js_cos(t)), up, rr[k] * js_sin(t))
                })
                .collect(),
        );
    }
    let mut tris = Vec::new();
    for k in 0..n - 1 {
        for i in 0..seg {
            let j = (i + 1) % seg;
            tris.push([rings[k][i], rings[k][j], rings[k + 1][j]]);
            tris.push([rings[k][i], rings[k + 1][j], rings[k + 1][i]]);
        }
    }
    for i in 0..seg {
        let j = (i + 1) % seg;
        tris.push([pp[0], rings[0][j], rings[0][i]]);
        tris.push([pp[n - 1], rings[n - 1][i], rings[n - 1][j]]);
    }
    // круглый прямой участок, у которого оба кольца поперёк него — цилиндр
    // или конус (как add_sweep во вкладке)
    for k in 0..n - 1 {
        let dv = sub(pp[k + 1], pp[k]);
        let l = length(dv);
        let dn = crate::solids::normalize(dv);
        if crate::solids::dist(tt[k], dn) < 1e-9 && crate::solids::dist(tt[k + 1], dn) < 1e-9 && rr[k] == ss[k] && rr[k + 1] == ss[k + 1] {
            remember_revolve_surfs(d, pp[k], dn, &[[rr[k], 0.0], [rr[k + 1], l]], seg);
        }
    }
    Ok(with_engine(apply_solid(d, tris, &op_arg(a))?))
}

fn profile_arg(a: &Json, k: &str, name: &str) -> Result<Vec<V3>, String> {
    if arr_len(a, k).is_none_or(|n| n < 3) {
        return Err(format!("{name} must be [[x, y, z], ...] with at least 3 points"));
    }
    let pts = pts_arg(a.get(k).unwrap(), &format!("{name} point"))?;
    crate::solids::profile_from_loop(&pts)
}

fn loft_profiles(d: &mut Doc, a: &Json) -> Result<Json, String> {
    no_pattern(a)?;
    let la = profile_arg(a, "profile_a", "profile_a")?;
    let lb = profile_arg(a, "profile_b", "profile_b")?;
    let tris = crate::solids::loft_loop_tris(&la, &lb)?;
    apply_profile_solid(d, tris, &op_arg(a))
}

fn revolve_profile(d: &mut Doc, a: &Json) -> Result<Json, String> {
    no_pattern(a)?;
    let prof = profile_arg(a, "profile", "profile")?;
    let dir = v3_arg(a, "axis_direction")?;
    if length(dir) < 1e-9 {
        return Err("axis_direction must not be zero".into());
    }
    let angle = if matches!(a.get("angle"), None | Some(Json::Null)) { 360.0 } else { num(a.get("angle")) };
    if !(angle.abs() >= 0.1 && angle.abs() <= 360.0) {
        return Err("angle must be 0.1…360 degrees, negative — the other way".into());
    }
    let seg = seg_arg(a, "segments", 64.0, 256.0);
    let ap = v3_arg(a, "axis_point")?;
    let tris = crate::solids::revolve_loop_tris(&prof, ap, dir, angle, seg)?;
    let r = apply_profile_solid(d, tris, &op_arg(a))?;
    // круглые грани (как revolveLoopSurfs во вкладке)
    if let Some((ax, rh)) = crate::solids::revolve_loop_rh(&prof, ap, dir, angle) {
        remember_revolve_surfs(d, ap, ax, &rh, seg);
    }
    Ok(r)
}

fn sweep_profile(d: &mut Doc, a: &Json) -> Result<Json, String> {
    no_pattern(a)?;
    if arr_len(a, "profile").is_none_or(|n| n < 3) {
        return Err("profile must be [[x, y, z], ...] with at least 3 points".into());
    }
    if arr_len(a, "path").is_none_or(|n| n < 2) {
        return Err("path must be [[x, y, z], ...] with at least 2 points".into());
    }
    let prof = crate::solids::profile_from_loop(&pts_arg(a.get("profile").unwrap(), "profile point")?)?;
    let closed = truthy(a.get("closed"));
    let all = pts_arg(a.get("path").unwrap(), "path point")?;
    // filter((p, i, arr) => !i || p.distanceTo(arr[i-1]) > 1e-4) — с исходной соседней
    let pts: Vec<V3> = all.iter().enumerate().filter(|(i, p)| *i == 0 || crate::solids::dist(**p, all[i - 1]) > 1e-4).map(|(_, p)| *p).collect();
    let path = crate::solids::orient_path_to_profile(&pts, closed, &prof);
    let tris = crate::solids::sweep_loop_tris(&prof, &path, closed)?;
    apply_profile_solid(d, tris, &op_arg(a))
}

/// holeWallDepth: глухое отверстие, у которого дно легло бы на обратную
/// сторону стенки (глубина отличается от толщины меньше чем на 0.01 мм),
/// идёт сквозь эту стенку — до середины зазора за ней, но не дальше 0.5 мм.
/// Иначе от дна оставалась плёнка нулевой толщины: отверстие глубиной 2 мм
/// в стенке FINAL толщиной 2 мм — 16 загибов (заход 70, final --seed 9
/// --first 10). Толщина — по лучу из центра вглубь по −n
fn hole_wall_depth(mesh: &[f32], p: V3, n: V3, depth: f64) -> f64 {
    let dir = crate::solids::scale(n, -1.0);
    let o = crate::solids::adds(p, n, -1e-3);
    let mut ts: Vec<f64> = Vec::new();
    for t in mesh.chunks_exact(9) {
        let f = |i: usize| [t[i] as f64, t[i + 1] as f64, t[i + 2] as f64];
        if let Some(tt) = crate::face::ray_tri(o, dir, f(0), f(3), f(6)) {
            ts.push(tt + 1e-3);
        }
    }
    ts.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let Some(&t1) = ts.first() else { return depth };
    if (depth - t1).abs() >= 0.01 {
        return depth;
    }
    let gap = ts.iter().find(|&&t| t > t1 + 1e-6).map_or(1.0, |&t2| (t2 - t1) / 2.0);
    t1 + gap.min(0.5)
}

fn add_hole(d: &mut Doc, a: &Json) -> Result<Json, String> {
    no_pattern(a)?;
    let p = v3_arg(a, "point")?;
    let n = if truthy(a.get("normal")) { Some(v3_arg(a, "normal")?) } else { None };
    let tri = crate::solids::face_at(&d.mesh, p, n.map(crate::solids::normalize)).ok_or("no face at this point")?;
    let nn = match n {
        Some(v) if length(v) > 1e-9 => crate::solids::normalize(v),
        _ => crate::solids::normalize(crate::solids::tri_normal(&d.mesh, tri)),
    };
    let kind = if truthy(a.get("type")) { str_arg(a, "type").unwrap_or_default() } else { "simple".into() };
    if !["simple", "counterbore", "countersink"].contains(&kind.as_str()) {
        return Err("type must be simple, counterbore or countersink".into());
    }
    let or0 = |k: &str| { let v = num(a.get(k)); if v == 0.0 || v.is_nan() { 0.0 } else { v } };
    let mut o = crate::solids::Hole {
        kind,
        d: num(a.get("diameter")),
        head: or0("head_diameter"),
        head_depth: or0("head_depth"),
        angle: if matches!(a.get("angle"), None | Some(Json::Null)) { 90.0 } else { num(a.get("angle")) },
        tip: truthy(a.get("tip")),
        through: truthy(a.get("through")),
        depth: 0.0,
        segments: if truthy(a.get("segments")) { 3f64.max(256f64.min(js_round(num(a.get("segments"))))) as usize } else { 0 },
    };
    if !(o.d >= 0.2) {
        return Err("diameter must be at least 0.2 mm".into());
    }
    o.depth = if o.through { crate::solids::hole_through_depth(&d.mesh, p, nn) } else { num(a.get("depth")) };
    if !o.through && !(o.depth >= 0.1) {
        return Err("give depth in mm or through: true".into());
    }
    if !o.through && !o.tip {
        o.depth = hole_wall_depth(&d.mesh, p, nn, o.depth);
    }
    let tris = crate::solids::hole_cut_tris(p, nn, &o, auto_circ_segs)?;
    let (res, _) = apply_solid(d, tris, "cut")?;
    if change_of(&res).abs() < 1e-3 {
        drop_last(d);
        return Err("nothing to drill here — the hole is outside the body".into());
    }
    let (rh, seg) = crate::solids::hole_profile_seg(&o, auto_circ_segs)?;
    remember_revolve_surfs(d, p, crate::solids::normalize(nn), &rh, seg);
    // Object.assign({boolean: lastBoolPath}, r): boolean — первым полем
    let mut out = vec![("boolean", Json::str(d.last_bool))];
    out.extend(res);
    Ok(Json::obj(out))
}

/// линии (guides) и жёсткие рёбра: точки a, b из JSON
fn seg_pts(j: &Json) -> Option<(V3, V3)> {
    let v3 = |x: Option<&Json>| -> Option<V3> {
        match x {
            Some(Json::Arr(a)) if a.len() == 3 => Some([num(a.first()), num(a.get(1)), num(a.get(2))]),
            _ => None,
        }
    };
    Some((v3(j.get("a"))?, v3(j.get("b"))?))
}
/// тот же отрезок с новыми концами (остальные поля — как были)
fn seg_with(j: &Json, a: V3, b: V3) -> Json {
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    match j {
        Json::Obj(kv) => Json::Obj(kv.iter().map(|(k, v)| (k.clone(), match k.as_str() { "a" => pt(a), "b" => pt(b), _ => v.clone() })).collect()),
        _ => j.clone(),
    }
}

/// zcBodyAt(point): треугольники тела под точкой; None — вся модель
fn body_at(d: &Doc, a: &Json) -> Result<Option<Vec<usize>>, String> {
    if matches!(a.get("body_point"), None | Some(Json::Null)) {
        return Ok(None);
    }
    let p = v3_arg(a, "body_point")?;
    let t = crate::solids::face_at(&d.mesh, p, None).ok_or("body_point is not on the surface of the model")?;
    let comp = crate::xform::body_components(&d.mesh);
    Ok(Some((0..comp.len()).filter(|&i| comp[i] == comp[t]).collect()))
}

/// applyBodyTransform(tris, mats, keep): копии тела по матрицам; касающиеся —
/// объединяются; линии и жёсткие рёбра на теле едут вместе с ним
/// Ремонт пар загибов после булевой на пути apply_body_transform (зеркало,
/// перенос, массив): главный путь булевых делает это в solid_bool_finish, а
/// сюда он не доходил. Зеркало полки давало 33 загиба сразу из булевой,
/// tidy_after_bool снимал 31, последние два оставались до экспорта.
/// Результат берём, только если сетка не открылась и загибов стало меньше
fn fix_fold_pairs(m: &mut Vec<f32>) {
    let f0 = zc_core::fold_kinds(m).0;
    if f0 == 0 {
        return;
    }
    let Ok(r) = zc_core::repair_fold_pairs(m, 4) else { return };
    let c = zc_core::cleanup_mesh(&r).unwrap_or(r);
    if zc_core::open_edge_count(&c) == 0 && zc_core::non_manifold_edge_count(&c) == 0 && zc_core::fold_kinds(&c).0 < f0 {
        *m = c;
    }
}

/// открытые и немногообразные рёбра
fn tears(m: &[f32]) -> usize {
    let (open, over) = zc_core::edge_defects(m);
    open + over
}

/// Хвост лечилок после переноса, зеркала и массива: из нескольких путей
/// берётся тот, где меньше разрывов, при равенстве — загибов.
/// `used_bool` — тело вышло из булевой (щепки по линии стыка)
fn settle(m2: Vec<f32>, used_bool: bool, lock: &zc_core::Lock) -> Vec<f32> {
    // Хвост после булевой считается дважды — с лечилкой и без, — и берётся
    // тот, у кого меньше открытых и немногообразных рёбер (при равенстве —
    // загибов). `heal_all` бралась без всякой проверки, а она не всегда
    // лечит: на зеркале FINAL (`final --seed 2 --first 13`) булева отдавала
    // 6 открытых рёбер при нуле немногообразных, а лечилка выменивала
    // 3 открытых на 21 немногообразное и 89 загибов — и `tidy_after_bool`
    // из такого уже не выбирался, хотя без лечилки он закрывает всё.
    // Но и выбросить её нельзя: на переносе копией (`final --seed 3
    // --first 11`) она сама открытых рёбер не убирает (3 до и 3 после),
    // зато после неё `tidy_after_bool` убирает все три. Поэтому решает
    // не она сама, а итог хвоста
    // копии срослись — щепки по линии стыка (линии ещё прежние, как во вкладке)
    let finish = |mut m: Vec<f32>| -> Vec<f32> {
        if used_bool {
            if let Some(t) = zc_core::tidy_after_bool(&m, lock) {
                m = t;
            }
            fix_fold_pairs(&mut m);
        }
        m
    };
    let score = |m: &[f32]| (zc_core::open_edge_count(m) + zc_core::non_manifold_edge_count(m), zc_core::fold_kinds(m).0);
    // И только если объём тот же: на массиве полого цилиндра (cylinder
    // --wide 51100002) она закрывала 6 дыр ценой внутренних стенок —
    // 147668 → 216223 мм³, 179566 → 16414 треугольников. Такой итог
    // отклоняли уже после хвостов (mend, apply_body_transform), а Т-стыки и
    // иглы, которые закрывают те же дыры при верном объёме, не запускались:
    // дыр будто бы уже не было
    let v0 = mesh_volume(&m2);
    let whole = |h: &Vec<f32>| same_volume(v0, mesh_volume(h));
    // Хвост с лечилкой дочищается, только если она не прибавила открытых и
    // немногообразных рёбер: на 35/07 её heal_coplanar_overlaps делал из 3
    // открытых 1279, и tidy_after_bool с fix_fold_pairs секунды тратились
    // на заведомо проигрышный хвост. По всем хвостам MCP-тестов, стресса
    // 1…3 и прежних повторов (8 случаев) такой хвост ни разу не выиграл;
    // выигрывал он, только когда лечилка рёбер не прибавляла (3 → 3, и
    // чистка после неё закрывала все)
    let heal = |m2: &[f32]| if zc_core::open_edge_count(m2) > 0 {
        let t0 = tears(m2);
        zc_core::heal_all(m2).filter(|h| tears(h) <= t0 && whole(h)).map(&finish)
    } else {
        None
    };
    // та же лечилка без сокращения встречных копланарных граней — только
    // когда обычная оставила тело порванным: у стенки бывает законный
    // встречный треугольник в той же плоскости, и они уничтожали друг
    // друга (поворот после среза, final --seed 103 --first 18: дыра 1.3 мм²)
    let heal2 = |m2: &[f32], healed: &Option<Vec<f32>>| if zc_core::open_edge_count(m2) > 0 && healed.as_ref().map_or(true, |h| tears(h) > 0) {
        let t0 = tears(m2);
        zc_core::heal_all_keep_coplanar(m2).filter(|h| tears(h) <= t0 && whole(h)).map(&finish)
    } else {
        None
    };
    // третий хвост — сшивка Т-стыков: поворот на 180° округлил до сетки две
    // вершины булевой в 0.7 мкм друг от друга в одну точку, полоска между
    // ними схлопнулась, и осталось длинное ребро против трёх коротких на той
    // же прямой — 4 открытых ребра; heal_all делала из них 67, а
    // heal_tj_loop зашивает (final --seed 13 --first 8)
    // — только когда два прежних хвоста оставили тело порванным (иначе он
    // выигрывал на загибах там, где всё и так цело, и стоил секунды)
    // сама булева без чистки — тоже хвост: чистка после булевой бывает хуже
    // самой булевой (перенос копией после конуса на FINAL, final --seed 94
    // --first 14: булева чистая, после tidy_after_bool и fix_fold_pairs —
    // 3 загиба, которых лестница не снимает)
    let raw = if used_bool { Some(m2.clone()) } else { None };
    let torn = if zc_core::open_edge_count(&m2) > 0 { Some(m2.clone()) } else { None };
    // хвосты с лечилками и без друг от друга не зависят — считаем разом
    let (healed, healed2, mut best) = if torn.is_some() {
        std::thread::scope(|s| {
            let hs = s.spawn(|| { let h = heal(&m2); let h2 = heal2(&m2, &h); (h, h2) });
            let best = finish(m2.clone());
            let (h, h2) = hs.join().unwrap_or((None, None));
            (h, h2, best)
        })
    } else {
        (None, None, finish(m2))
    };
    if let Some(h) = healed {
        if score(&h) < score(&best) {
            best = h;
        }
    }
    // поверх лучшего, уже вычищенного хвоста: второй tidy_after_bool на
    // FINAL — секунды
    if score(&best).0 > 0 && zc_core::open_edge_count(&best) > 0 {
        if let Some(t) = zc_core::heal_tj_loop(&best, 42).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)) {
            if score(&t) < score(&best) {
                best = t;
            }
        }
    }
    // четвёртый — сварка краёв дыр ближе 1.1 мкм: поворот на 30° тела из
    // двух копий FINAL (final --seed 60 --first 15) клал на одну прямую
    // вершины щепки, лежавшие в микроне друг от друга, — щепка становилась
    // плоской (не грань), и оставались дыры-треугольники из ребра 1.99 мм
    // против 1.989 + 0.001; Т-стыки их не берут (точка у самого конца), а
    // сварка двух вершин закрывает (6 открытых → 0, объём тот же)
    if score(&best).0 > 0 && zc_core::open_edge_count(&best) > 0 {
        if let (Some(w), _) = zc_core::weld_open_vertices(&best, 0.0011) {
            let w = zc_core::cleanup_mesh(&w).unwrap_or(w);
            if score(&w) < score(&best) {
                best = w;
            }
        }
    }
    // пятый — игла у края дыры: булева оставила иглу длиной 8 мм и шириной
    // в микрон, к которой с другой стороны Т-стыком сходятся три
    // треугольника (перенос копией после переноса, final --seed 89 --first
    // 11): Т-стыки делили саму иглу, и 4 открытых ребра оставались.
    // Режется сосед иглы, игла уходит, и Т-стык зашивается (4 → 0)
    if score(&best).0 > 0 && zc_core::open_edge_count(&best) > 0 {
        if let Some(r) = zc_core::resolve_needles(&best) {
            let r = zc_core::cleanup_mesh(&r).unwrap_or(r);
            let r = zc_core::heal_tj_loop(&r, 42).unwrap_or(r);
            if score(&r) < score(&best) {
                best = r;
            }
        }
    }
    // шестой — гроздь игл у дыры долой: по ребру, где сходятся три
    // поверхности, иглы шумом f32 считались гранями и затыкали Т-стыки
    // (перенос копией FINAL, final --seed 103 --first 11: 3 открытых → 0)
    if score(&best).0 > 0 && zc_core::open_edge_count(&best) > 0 {
        if let Some(r) = zc_core::drop_hole_needles(&best) {
            let r = zc_core::cleanup_mesh(&r).unwrap_or(r);
            let r = zc_core::heal_tj_loop(&r, 42).unwrap_or(r);
            if score(&r) < score(&best) {
                best = r;
            }
        }
    }
    // лечилка без копланарного шага — тоже против итога всех хвостов и
    // только если дыр у неё строго меньше: по загибам до лестницы её не
    // судить (поворот тела из двух копий FINAL, final --seed 60 --first 15:
    // у неё 76 загибов против 100 у хвостов, но лестница после неё
    // оставляла 10, а после хвостов — ни одного)
    if let Some(h) = healed2 {
        if score(&h).0 < score(&best).0 {
            best = h;
        }
    }
    // сетка до лечилок, края дыр сварены шире (2.5 мкм), и Т-стыки: поворот
    // копии FINAL на 90° (final --seed 171 --first 13) округлил вершины вдоль
    // острого ребра, и у дыр они разошлись на 1.8–2.4 мкм — сварка на
    // 1.1 мкм их не брала, а лечилка закрывала дыры ребром на четырёх
    // треугольниках. Только когда все хвосты оставили тело порванным, и
    // только если разрывов стало строго меньше
    if score(&best).0 > 0 {
        if let Some(w) = torn.and_then(|m| zc_core::weld_open_vertices(&m, 0.0025).0) {
            let w = zc_core::cleanup_mesh(&w).unwrap_or(w);
            let w = zc_core::heal_tj_loop(&w, 42).unwrap_or(w);
            let w = finish(zc_core::cleanup_mesh(&w).unwrap_or(w));
            if score(&w).0 < score(&best).0 {
                best = w;
            }
        }
    }
    // голая булева — последней, против итога всех хвостов, и только
    // безупречная (без дыр и загибов), когда хвосты такой не дали. С
    // загибами она выигрывала на копии FINAL (2 загиба против 4 у чистки;
    // тест a_rotate_after_a_copy_leaves_no_folds_on_final), лестница
    // снимала загибы у обеих, но тело из голой булевой следующий поворот на
    // 90° рвал (21 дыра, после лечилок 1 открытое + 2 немногообразных)
    if let Some(r) = raw {
        if score(&r) == (0, 0) && score(&best) != (0, 0) {
            best = r;
        }
    }
    best
}

fn flat_of(t: &[[V3; 3]]) -> Vec<f32> {
    t.iter().flat_map(|t| t.iter().flat_map(|q| [q[0] as f32, q[1] as f32, q[2] as f32])).collect()
}
fn tris_of(m: &[f32]) -> Vec<[V3; 3]> {
    m.chunks_exact(9).map(|c| { let v = |o: usize| [c[o] as f64, c[o + 1] as f64, c[o + 2] as f64]; [v(0), v(3), v(6)] }).collect()
}

/// объём тот же с точностью до починки: 0.1% и 0.5 мм³
fn same_volume(a: f64, b: f64) -> bool {
    (a - b).abs() <= 0.5f64.max(a.abs() * 1e-3)
}

/// починить промежуточное тело массива; целое возвращается как есть. Объём
/// меняться не вправе: полому куполу лечилки снимали внутреннюю оболочку, и
/// сплошное тело сходило за целое (dome --wide 17200000: 66198 → 147386 мм³)
/// `check` — верно ли собрано тело (см. fix_tips); None — сверить не с чем
fn mend(m: Vec<f32>, used_bool: bool, d: &Doc, check: Option<&dyn Fn(&[f32]) -> bool>) -> Vec<f32> {
    let score = |m: &[f32]| (tears(m), zc_core::fold_kinds(m).0);
    let s0 = score(&m);
    if s0 == (0, 0) {
        return m;
    }
    let c = zc_core::cleanup_mesh(&m).unwrap_or_else(|| m.clone());
    let mut d2 = d.clone();
    d2.mesh = settle(c, used_bool, &d.lock());
    if zc_core::fold_kinds(&d2.mesh).0 > 0 {
        fix_folds(&mut d2);
        if let Some(c) = check {
            fix_tips(&mut d2, false, c);
        }
    }
    // −0 → 0: лечилки вкладки и сервера расходились знаком нуля
    if score(&d2.mesh) < s0 && same_volume(mesh_volume(&m), mesh_volume(&d2.mesh)) { d2.mesh.iter().map(|x| x + 0.0).collect() } else { m }
}

/// сдвиги копии массива, мм: по осям и по диагонали. Дальше 1 мкм — когда
/// ближе не вышло (pyramid --wide --seed 20 --first 2: общая плоскость,
/// хорда проведена в ней дважды при любом сдвиге на 1 мкм)
const NUDGES: [V3; 20] = [
    [0.001, 0.0, 0.0], [0.0, 0.001, 0.0], [0.0, 0.0, 0.001], [-0.001, 0.0, 0.0], [0.0, -0.001, 0.0], [0.0, 0.0, -0.001],
    [0.001, 0.001, 0.001], [-0.001, -0.001, -0.001],
    [0.002, 0.0, 0.0], [0.0, 0.002, 0.0], [0.0, 0.0, 0.002], [-0.002, 0.0, 0.0], [0.0, -0.002, 0.0], [0.0, 0.0, -0.002],
    [0.005, 0.0, 0.0], [0.0, 0.005, 0.0], [0.0, 0.0, 0.005], [-0.005, 0.0, 0.0], [0.0, -0.005, 0.0], [0.0, 0.0, -0.005],
];
/// на тяжёлом теле (треугольников) — только первые восемь: попытка — секунды
const NUDGE_HEAVY: usize = 20000;
/// больше загибов после округления до 0.001 — тело берётся без сетки
const JOIN_GRID_FOLDS: usize = 20;
/// Плёнка — стенка копии легла на стенку тела с разницей в микрон — уходит,
/// если сдвинуть копию в другую сторону, а в какую, заранее не известно:
/// plate --wide 21200002 — 9 направлений из 16, 22700002 — два (17 и 19).
/// Пробуются, только если у первых попыток осталось не больше
/// JOIN_EXTRA_BAD дефектов: где их десятки, не помогло ни одно (22400000)
const JOIN_EXTRA: [[u32; 5]; 2] = [[5, 7, 9, 17, 19], [4, 8, 11, 14, 18]];
const JOIN_EXTRA_BAD: usize = 10;
/// Последние попытки — копия дальше, на 0.02 и 0.05 мм: грань копии легла на
/// грань тела под углом в сотые доли градуса, и на длине в десятки мм зазор
/// больше любого сдвига из JOIN_EXTRA (gear --wide 69400016). Только когда
/// тело иначе остаётся с дефектами, и их не больше JOIN_EXTRA_BAD
const JOIN_FAR: [[u32; 4]; 4] = [[20, 21, 22, 23], [24, 25, 26, 27], [28, 29, 30, 31], [32, 33, 34, 35]];

/// все копии массива разом (zc_core::join_copies); None — копии ничего не
/// касаются (булева не нужна) или тело вышло с дырами либо загибами.
/// `first` — первые четыре попытки, `extra` — дополнительные направления:
/// у массива сразу за первыми, у зеркала отдельно и последними (сдвиг
/// плоскости помогает чаще; plate --wide 24400000: 31 с → 54, когда они шли
/// перед ним).
/// Ни того, ни другого — только далёкие сдвиги JOIN_FAR.
/// `grid` — нужно тело на сетке 0.001: без сетки его рвёт следующий поворот
/// (тест a_rotate_after_a_copy_leaves_no_folds_on_final). Целое, но не
/// легшее на сетку берётся, только если ни одна попытка на неё не легла:
/// лучше рваного (shelf --wide 30600017: 8 разрывов и 16 загибов)
fn join_whole(pos: &[f32], body: &[usize], cur: &[[V3; 3]], mats: &[crate::xform::M4], grid: bool, first: bool, extra: bool, d: &Doc) -> Option<Vec<f32>> {
    let part: Vec<[V3; 3]> = body.iter().map(|&t| [0, 3, 6].map(|k| { let o = t * 9 + k; [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64] })).collect();
    let mut seen: Vec<crate::xform::Bx> = cur.iter().map(tri_box).collect();
    let touch = mats.iter().any(|m| {
        let bs: Vec<crate::xform::Bx> = part.iter().map(|t| tri_box(&t.map(|v| crate::xform::apply(m, v)))).collect();
        let mut pb = crate::xform::Bx::empty();
        for t in &part {
            for &v in t {
                pb.add(crate::xform::apply(m, v));
            }
        }
        pb.expand(0.01);
        let hit = seen.iter().any(|b| b.intersects(&pb));
        seen.extend(bs);
        hit
    });
    if !touch {
        return None;
    }
    let fl = |t: &[[V3; 3]]| t.iter().flatten().flatten().copied().collect::<Vec<f64>>();
    let m: Vec<f64> = mats.iter().flatten().copied().collect();
    let (base, part) = (fl(cur), fl(&part));
    // Ok(Err(n)) — попытка не годится, n дефектов; Err — вход не годится
    // вовсе. Объём сверяется с первой попыткой
    // Второе у готового тела — легло ли оно на сетку, если её просили
    // плёнка между копией и телом: копия встала гранью к грани
    let film0 = std::cell::OnceCell::new();
    let film = |u: &[f32]| zc_core::has_film(u) && !*film0.get_or_init(|| zc_core::has_film(pos));
    // `done` — раньше стоящая попытка уже взята, эту не досчитываем
    let done = std::sync::atomic::AtomicBool::new(false);
    let attempt = |k: u32, v0: Option<f64>, made: Option<Vec<f32>>| -> (f64, Result<Result<(Vec<f32>, bool), usize>, ()>) {
        let Some(u) = made.or_else(|| zc_core::join_copies(&base, &part, &m, k)) else { return (0.0, Err(())) };
        if k > 0 && done.load(std::sync::atomic::Ordering::Relaxed) { return (0.0, Err(())); }
        let v = mesh_volume(&u);
        if v0.is_some_and(|v0| !same_volume(v0, v)) {
            return (v, Ok(Err(usize::MAX)));
        }
        let good = |u: Vec<f32>| {
            let u = mend(u, true, d, Some(&|u| zc_core::joined_ray_misses(u) <= zc_core::JOIN_RAY_MISSES));
            let bad = tears(&u) + zc_core::fold_kinds(&u).0;
            if bad > 0 {
                Err(bad)
            } else if zc_core::joined_ray_misses(&u) > zc_core::JOIN_RAY_MISSES {
                Err(usize::MAX)
            } else {
                Ok(u)
            }
        };
        let u = match good(u) {
            Ok(u) => u,
            Err(n) => return (v, Ok(Err(n))),
        };
        {
            // то же тело на сетке 0.001, если и оно безупречно: вершины без
            // округления стоят ближе микрона, и следующий перенос сдвигал их
            // друг на друга (FINAL: копия, потом поворот на 90° — 19 загибов).
            // Не безупречно — массив и зеркало берут без сетки: целое лучше загибов
            // (shelf --wide 23200000). Больше JOIN_GRID_FOLDS загибов лечилки
            // не снимали ни разу, а стоили до 90 с
            let g: Vec<f32> = u.iter().map(|&x| q3(x as f64) as f32 + 0.0).collect();
            let g = if zc_core::fold_kinds(&g).0 > JOIN_GRID_FOLDS { None } else { good(g).ok() };
            return (v, Ok(Ok(match g { Some(g) => (g, true), None => (u, !grid) })));
        }
    };
    // целое, но с плёнкой: берётся, если без неё не вышло ни у одной попытки
    let mut filmed = None;
    // тяжёлое тело, у которого и первая попытка вышла рваной, чинится десятки
    // секунд и чаще всего зря: остальные три идут рядом, а берётся по-прежнему
    // первая по порядку (зеркало shelf --wide 8110000000014)
    let mut early: Option<Vec<_>> = None;
    let (v0, mut least) = if first {
        let u0 = zc_core::join_copies(&base, &part, &m, 0)?;
        let v = mesh_volume(&u0);
        let (v0, r) = if base.len() / 9 > NUDGE_HEAVY && zc_core::fold_kinds(&u0).0 > JOIN_GRID_FOLDS {
            std::thread::scope(|s| {
                let hs: Vec<_> = [1u32, 2, 3].iter().map(|&k| { let a = &attempt; s.spawn(move || a(k, Some(v), None).1) }).collect();
                let r = attempt(0, None, Some(u0));
                if matches!(&r.1, Ok(Ok((u, _))) if !film(u)) { done.store(true, std::sync::atomic::Ordering::Relaxed); }
                early = Some(hs.into_iter().map(|h| h.join().unwrap_or(Err(()))).collect());
                r
            })
        } else {
            attempt(0, None, Some(u0))
        };
        match r.ok()? {
            Ok((u, _)) if !film(&u) => return Some(u),
            Ok((u, _)) => {
                filmed = Some(u);
                (v0, 0)
            }
            Err(n) => (v0, n),
        }
    } else {
        (mesh_volume(&zc_core::join_copies(&base, &part, &m, 0)?), 0)
    };
    // остальные — параллельно; берётся первая по порядку, как и подряд
    let wave = |ks: &[u32]| -> Vec<_> {
        std::thread::scope(|s| {
            let hs: Vec<_> = ks.iter().map(|&k| { let a = &attempt; s.spawn(move || a(k, Some(v0), None).1) }).collect();
            hs.into_iter().map(|h| h.join().unwrap_or(Err(()))).collect()
        })
    };
    let mut spare = None;
    for r in if let Some(e) = early { e } else if first { wave(&[1, 2, 3]) } else { Vec::new() } {
        // отказ при округлении копий — не конец: остальным оно не мешает
        match r {
            Ok(Ok((u, _))) if film(&u) => { filmed.get_or_insert(u); }
            Ok(Ok((u, true))) => return Some(u),
            Ok(Ok((u, false))) => { spare.get_or_insert(u); }
            Ok(Err(n)) => least = least.min(n),
            Err(()) => {}
        }
    }
    if !first && !extra {
        return JOIN_FAR.iter().find_map(|ks| wave(ks).into_iter().find_map(|r| Some(r.ok()?.ok()?.0).filter(|u| !film(u))));
    }
    if !extra || grid || least > JOIN_EXTRA_BAD {
        return spare.or(filmed);
    }
    JOIN_EXTRA.iter().find_map(|ks| wave(ks).into_iter().find_map(|r| Some(r.ok()?.ok()?.0).filter(|u| !film(u)))).or(filmed)
}

/// шаг ключа вершины (`key_of`), мм, и куда отводить вершину, если место занято
const KEY_STEP: f64 = 1e-3;
const APART: [[i32; 3]; 13] = [[0, 0, 0], [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1],
    [2, 0, 0], [-2, 0, 0], [0, 2, 0], [0, -2, 0], [0, 0, 2], [0, 0, -2]];

/// шаг, на который отводит вершину `lift_slivers`: соседнее число f32 у
/// координат 128…256 мм
const LIFT_STEP: f64 = 1.0 / 65536.0;

/// Щепка у порога площади (1e-6 у `edge_counts`) после поворота округляется
/// до f32 и перестаёт быть гранью: каждая открывает три ребра (shelf --wide
/// 30600017, поворот на 90°: 11 щепок, 31 ребро). Одна её вершина отходит на
/// доли микрона, ключ прежний, все грани вокруг остаются гранями и смотрят
/// туда же. `exact` — те же углы до округления. None — отводить нечего
fn lift_slivers(out: &[f32], exact: &[V3]) -> Option<Vec<f32>> {
    let mut out = out.to_vec();
    let at = |m: &[f32], c: usize| [m[c * 3] as f64, m[c * 3 + 1] as f64, m[c * 3 + 2] as f64];
    let crs = |a: V3, b: V3, c: V3| {
        let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
        [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
    };
    let flat = |n: V3| zc_core::js_hypot3(n[0], n[1], n[2]) < 1e-6;
    let was = |t: usize| crs(exact[t * 3], exact[t * 3 + 1], exact[t * 3 + 2]);
    let now = |m: &[f32], t: usize| crs(at(m, t * 3), at(m, t * 3 + 1), at(m, t * 3 + 2));
    let key = |m: &[f32], c: usize| { let p = at(m, c); zc_core::key_of(p[0], p[1], p[2]) };
    let bad: Vec<usize> = (0..out.len() / 9).filter(|&t| flat(now(&out, t)) && !flat(was(t))).collect();
    if bad.is_empty() {
        return None;
    }
    let mut on: std::collections::HashMap<(i64, i64, i64), Vec<usize>> = bad.iter().flat_map(|&t| [0, 1, 2].map(|j| (key(&out, t * 3 + j), Vec::new()))).collect();
    for c in 0..out.len() / 3 {
        if let Some(l) = on.get_mut(&key(&out, c)) {
            l.push(c);
        }
    }
    for t in bad {
        if !flat(now(&out, t)) {
            continue; // уже поднята вместе с соседкой
        }
        'lift: for j in 0..3 {
            let p = at(&out, t * 3 + j);
            let k = key(&out, t * 3 + j);
            let around = &on[&k];
            let old: Vec<f32> = around.iter().flat_map(|&c| [out[c * 3], out[c * 3 + 1], out[c * 3 + 2]]).collect();
            for n in 1..=4 {
                for s in &APART[1..7] {
                    let q = [0, 1, 2].map(|i| (p[i] + (s[i] * n) as f64 * LIFT_STEP) as f32);
                    if zc_core::key_of(q[0] as f64, q[1] as f64, q[2] as f64) != k {
                        continue;
                    }
                    for &c in around {
                        out[c * 3..c * 3 + 3].copy_from_slice(&q);
                    }
                    let good = around.iter().all(|&c| {
                        let (a, b) = (was(c / 3), now(&out, c / 3));
                        flat(a) || (!flat(b) && a[0] * b[0] + a[1] * b[1] + a[2] * b[2] > 0.0)
                    });
                    if good {
                        break 'lift;
                    }
                }
            }
            for (i, &c) in around.iter().enumerate() {
                out[c * 3..c * 3 + 3].copy_from_slice(&old[i * 3..i * 3 + 3]);
            }
        }
    }
    Some(out)
}

/// перенесённое тело без единого дефекта — первое из трёх (см. вызов), а нет
/// такого — перенесённое без округления и починенное (mend, объём прежний:
/// shelf --wide 22900003); None — не вышло ничего.
/// Между ними — `apart`: разные вершины остаются разными. Две в доле микрона
/// друг от друга после поворота попадали в один ключ, и сетка рвалась
/// (shelf --wide 26100001, поворот на 90°); вторая отходит на шаг ключа.
/// Щепка у порога площади после поворота перестаёт быть гранью и оставляет
/// три открытых ребра — её поднимает `lift_slivers`, а последней попыткой
/// иглы режутся до всякой чистки
fn moved_whole(pos: &[f32], m: &crate::xform::M4, d: &Doc) -> Option<Vec<f32>> {
    let flip = crate::xform::det(m) < 0.0;
    let at = |o: usize| [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64];
    let mut one = std::collections::HashMap::new();
    for o in (0..pos.len()).step_by(3) {
        let p = at(o);
        one.entry(zc_core::key_of(p[0], p[1], p[2])).or_insert(p);
    }
    let whole = |m: &[f32]| tears(m) == 0 && zc_core::fold_kinds(m).0 == 0;
    let moved = |same: bool, round: bool| {
        let mut out = Vec::with_capacity(pos.len());
        for t in (0..pos.len()).step_by(9) {
            for k in if flip { [0, 6, 3] } else { [0, 3, 6] } {
                let p = at(t + k);
                let p = if same { one[&zc_core::key_of(p[0], p[1], p[2])] } else { p };
                out.extend(crate::xform::apply(m, p).map(|x| (if round { q3(x) } else { x }) as f32 + 0.0));
            }
        }
        out
    };
    let apart = || {
        let (mut to, mut busy) = (std::collections::HashMap::new(), std::collections::HashSet::new());
        let mut out = Vec::with_capacity(pos.len());
        for t in (0..pos.len()).step_by(9) {
            for k in if flip { [0, 6, 3] } else { [0, 3, 6] } {
                let p = at(t + k);
                let key = zc_core::key_of(p[0], p[1], p[2]);
                let q: [f32; 3] = *to.entry(key).or_insert_with(|| {
                    let q = crate::xform::apply(m, one[&key]);
                    let f = |s: [i32; 3]| [0, 1, 2].map(|i| (q[i] + s[i] as f64 * KEY_STEP) as f32 + 0.0);
                    let free = |c: &[f32; 3], busy: &std::collections::HashSet<_>| !busy.contains(&zc_core::key_of(c[0] as f64, c[1] as f64, c[2] as f64));
                    let r = APART.iter().map(|&s| f(s)).find(|c| free(c, &busy)).unwrap_or(f([0; 3]));
                    busy.insert(zc_core::key_of(r[0] as f64, r[1] as f64, r[2] as f64));
                    r
                });
                out.extend(q);
            }
        }
        out
    };
    let lifted = |ap: &[f32]| {
        let exact: Vec<V3> = (0..pos.len()).step_by(9).flat_map(|t| (if flip { [0, 6, 3] } else { [0, 3, 6] }).map(|k| {
            let p = at(t + k);
            crate::xform::apply(m, one[&zc_core::key_of(p[0], p[1], p[2])])
        })).collect();
        lift_slivers(ap, &exact)
    };
    let score = |m: &[f32]| (tears(m), zc_core::fold_kinds(m).0);
    // целого не вышло — лучшее из починенных, если оно лучше нынешнего
    let mut best: Option<((usize, usize), Vec<f32>)> = None;
    let mut mended = |m: Vec<f32>| {
        let m = mend(m, true, d, None);
        let s = score(&m);
        if s == (0, 0) {
            return Some(m);
        }
        if best.as_ref().map_or(true, |b| s < b.0) {
            best = Some((s, m));
        }
        None
    };
    let r = [(false, false), (true, false), (true, true)].into_iter().map(|(s, r)| moved(s, r)).find(|m| whole(m))
        .or_else(|| { let ap = apart(); if whole(&ap) { return Some(ap); } let l = lifted(&ap)?; if whole(&l) { Some(l) } else { mended(l) } })
        .or_else(|| mended(moved(false, false)))
        .or_else(|| mended(zc_core::resolve_needles(&apart())?))
        // веер игл нулевой высоты вдоль сгиба. Только здесь, у переноса целого
        // тела, а не свечой лестницы: у неудачной попытки соединить копию
        // загибы — признак беды, и без них сошло тело без 1235 мм³ (shelf
        // --wide 1300002)
        .or_else(|| mended(zc_core::drop_fold_fans(&moved(false, false))?))
        // веер игл тоньше микрона на плоской грани: на сетке 0.001 мм они
        // схлопываются, и лечилки его зашивают (shelf --wide 90400000
        // --first 10)
        .or_else(|| mended(moved(true, true)));
    r.or_else(|| best.filter(|b| b.0 < score(&d.mesh)).map(|b| b.1))
}

/// тело с копией осталось с дефектами — соединить без промежуточного
/// округления (join_whole); true — вышло целым и принято. Массив (`many`)
/// это уже пробовал — ему только далёкие сдвиги
fn join_tail(d: &mut Doc, pos: &[f32], body: &[usize], mats: &[crate::xform::M4], many: bool) -> bool {
    let bad = tears(&d.mesh) + zc_core::fold_kinds(&d.mesh).0;
    if zc_core::bool_engine() != "boolmesh" || bad == 0 {
        return false;
    }
    let cur = tris_of(pos);
    let turn = crate::xform::det(&mats[0]) > 0.0;
    // зеркалу далёкий сдвиг не годится: половины разошлись бы от плоскости
    let near = if many { None } else { join_whole(pos, body, &cur, mats, turn, true, false, d) };
    let Some(w) = near.or_else(|| if turn && bad <= JOIN_EXTRA_BAD { join_whole(pos, body, &cur, mats, false, false, false, d) } else { None }) else { return false };
    d.mesh = w;
    d.fold_gap0 = None;
    zc_core::note_boolmesh();
    true
}

/// когда соединять без округления (join_tail) тело, оставшееся с дефектами:
/// никогда; после лестницы; только порванное, до лестницы (остальное
/// зеркало решает само — mirror_tail); порванное — отказ (TORN), без лечения
#[derive(Clone, Copy, PartialEq)]
enum Join { Never, After, Torn, Stop }
const TORN: &str = "the joined body is torn";
type Moved = (Doc, Vec<(&'static str, Json)>);

/// join_tail для готового ответа apply_body_transform (зеркало с копией)
fn mirror_tail(d: &mut Doc, body: &Option<Vec<usize>>, m: &crate::xform::M4, r: &mut Vec<(&'static str, Json)>) {
    if d.last_bool.is_empty() || tears(&d.mesh) + zc_core::fold_kinds(&d.mesh).0 == 0 {
        return;
    }
    let Some(m0) = d.undo.last().map(|s| s.mesh.clone()) else { return };
    let nt = m0.len() / 9;
    // тело то же, что и там: утопленные друг в друга — одним целым
    let one = if body.as_ref().map_or(true, |b| b.len() == nt) && zc_core::bool_engine() == "boolmesh" { zc_core::unite_shells(&m0) } else { None };
    let (pos, tris) = match one {
        Some(u) => { let n = u.len() / 9; (u, (0..n).collect()) }
        None => (m0.clone(), body.clone().unwrap_or_else(|| (0..nt).collect())),
    };
    if join_tail(d, &pos, &tris, std::slice::from_ref(m), false) {
        d.last_bool = zc_core::last_bool_engine();
        *r = vec![("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - mesh_volume(&m0), 3)))];
        r.extend(summary(d));
    }
}


/// `many` — массив: тело чинится после каждой копии (mend, NUDGES).
/// `pin` — грани на плоскости зеркала остаются где были.
/// `join` — тело с дефектами соединить заново целиком (join_tail)
fn apply_body_transform(d: &mut Doc, tris: Option<Vec<usize>>, mats: &[crate::xform::M4], keep: bool, many: bool, pin: bool, extra: bool, join: Join) -> Result<Vec<(&'static str, Json)>, String> {
    apply_body_or(d, tris, mats, keep, many, pin, extra, join, &|_| None)
}
/// `quick` — чем заменить тяжёлое порванное зеркало до соединения заново
fn apply_body_or(d: &mut Doc, tris: Option<Vec<usize>>, mats: &[crate::xform::M4], keep: bool, many: bool, pin: bool, extra: bool, join: Join, quick: &dyn Fn(&Doc) -> Option<Moved>) -> Result<Vec<(&'static str, Json)>, String> {
    let pos = d.mesh.clone();
    let nt = pos.len() / 9;
    if nt == 0 {
        return Err("the model is empty".into());
    }
    let body: Vec<usize> = tris.unwrap_or_else(|| (0..nt).collect());
    let mut in_body = vec![false; nt];
    for &t in &body {
        in_body[t] = true;
    }
    // копия всей модели из утопленных друг в друга тел: копируется и
    // соединяется цельное тело (unite_shells). Линии, краски и поверхности
    // ниже ищутся на прежней сетке — pos0, body0, in_body0
    let (pos0, body0, in_body0) = (pos, body, in_body);
    let one = if keep && body0.len() == nt && zc_core::bool_engine() == "boolmesh" { zc_core::unite_shells(&pos0) } else { None };
    let (pos, body, in_body) = match one {
        Some(u) => { let n = u.len() / 9; (u, (0..n).collect(), vec![true; n]) }
        None => (pos0.clone(), body0.clone(), in_body0.clone()),
    };
    let nt = pos.len() / 9;
    let v = |o: usize| [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64];
    let mut cur: Vec<[V3; 3]> = (0..nt).filter(|&t| keep || !in_body[t]).map(|t| [v(t * 9), v(t * 9 + 3), v(t * 9 + 6)]).collect();
    let v0 = mesh_volume(&pos0);
    let snap = d.snap();
    let mut used_bool = false;
    // тело и копии до булевой — с ними сверяется итог (fix_tips)
    let mut parts: Vec<f64> = if keep { cur.iter().flatten().flatten().copied().collect() } else { Vec::new() };
    // массив: сначала все копии разом, с одним округлением в конце
    // (join_copies); берём, только если тело вышло безупречным, иначе —
    // копии по одной, как ниже. Зеркалу (pin = false) первые попытки
    // уже не помогли в обычном проходе — ему только дополнительные
    let whole = if many && (pin || extra) && zc_core::bool_engine() == "boolmesh" { join_whole(&pos, &body, &cur, mats, false, pin, extra, d) } else { None };
    if let Some(w) = &whole {
        cur = tris_of(w);
        used_bool = true;
        zc_core::note_boolmesh();
    }
    for m in if whole.is_some() { &[] } else { mats } {
        // bodyTrisTransformed: через матрицу, до 0.001 мм и во float32, как
        // сама модель (копия на оригинале иначе расходилась с ним на 2e-7 мм —
        // двойные грани и щели); зеркало — обход наоборот
        let flip = crate::xform::det(m) < 0.0;
        let f = |x: f64| q3(x) as f32 as f64;
        // заход 70: грань, лежащая на плоскости зеркала (все три вершины
        // сдвигаются отражением меньше чем на 0.01 мм), остаётся где была —
        // её отражение ложится на неё вершина в вершину, и булева склеивает.
        // Иначе вершины грани, округлённые до 0.001 мм и не лежащие в одной
        // плоскости, отражались с округлением мимо себя на 1…2 мкм, и вместо
        // склейки выходила плёнка (final --seed 11 --first 18). Только
        // такие грани: держать на месте любую вершину у плоскости нельзя —
        // перекошенные рёбра, пересекающие плоскость, ломали булеву
        // (зеркало FINAL по z = 26.3668: 6 открытых рёбер)
        let key = |p: V3| ((p[0] + 0.0).to_bits(), (p[1] + 0.0).to_bits(), (p[2] + 0.0).to_bits());
        let mut fixed: std::collections::HashSet<(u64, u64, u64)> = std::collections::HashSet::new();
        if flip && pin {
            for &t in &body {
                let on = (0..3).all(|k| { let o = v(t * 9 + k * 3); let q = crate::xform::apply(m, o);
                    let (dx, dy, dz) = (q[0] - o[0], q[1] - o[1], q[2] - o[2]); dx * dx + dy * dy + dz * dz < 1e-4 });
                if on {
                    for k in 0..3 { fixed.insert(key(v(t * 9 + k * 3))); }
                }
            }
        }
        let piece_at = |s: V3| -> Vec<[V3; 3]> { body.iter().map(|&t| {
            let p: Vec<V3> = (0..3).map(|k| { let o = v(t * 9 + k * 3);
                if fixed.contains(&key(o)) { return o; }
                let q = crate::xform::apply(m, o); [f(q[0] + s[0]), f(q[1] + s[1]), f(q[2] + s[2])] }).collect();
            if flip { [p[0], p[2], p[1]] } else { [p[0], p[1], p[2]] }
        }).collect() };
        let piece = piece_at([0.0; 3]);
        // копию массива порвало округление до 0.001 при повороте (plate
        // --wide --seed 19 --first 1: 20 разрывов) — тоже сначала починить
        let piece = if many { tris_of(&mend(flat_of(&piece), false, d, None)) } else { piece };
        if keep {
            parts.extend(piece.iter().flatten().flatten());
        }
        let mut pb = crate::xform::Bx::empty();
        for t in &piece {
            for q in t {
                pb.add(*q);
            }
        }
        pb.expand(0.01);
        if cur.iter().any(|t| tri_box(t).intersects(&pb)) {
            used_bool = true;
            if !many {
                cur = union_tris(&cur, &piece)?;
                continue;
            }
            // массив: следующую копию — только к целому телу. Булева
            // оставляла 1–3 разрыва, следующая из-за них шла запасным
            // движком, и к пятой копии рвалось всё (cylinder --wide
            // --seed 9 --first 4: 0, 2, 16, 252 разрыва). Целое не трогаем
            let score = |m: &[f32]| (tears(m), zc_core::fold_kinds(m).0);
            let sure = |p: &[[V3; 3]], u: &[f32]| is_union(&cur.iter().chain(p).flatten().flatten().copied().collect::<Vec<f64>>(), u);
            let mut best = mend(flat_of(&union_tris(&cur, &piece)?), true, d, Some(&|u| sure(&piece, u)));
            let mut bs = score(&best);
            // не починилось — копия коснулась тела ровно по ребру (на нём
            // четыре грани, pyramid --wide --seed 16 --first 2) или легла
            // гранью на грань: как у зеркала, сдвиг копии на микроны
            let tries = if cur.len() + piece.len() > NUDGE_HEAVY { 8 } else { NUDGES.len() };
            for (i, &s) in NUDGES[..tries].iter().enumerate() {
                // зеркалу: восемь сдвигов не приблизили к целому — остальные
                // не помогут (ring --wide --seed 28 --first 0: 20 с впустую)
                if bs == (0, 0) || (!pin && i == 8 && bs.0 + bs.1 > 5) {
                    break;
                }
                let p2 = tris_of(&mend(flat_of(&piece_at(s)), false, d, None));
                let Ok(u) = union_tris(&cur, &p2) else { continue };
                let u = mend(flat_of(&u), true, d, Some(&|u| sure(&p2, u)));
                let us = score(&u);
                if us < bs {
                    (best, bs) = (u, us);
                }
            }
            cur = tris_of(&best);
        } else {
            cur.extend(piece);
        }
    }
    if cur.is_empty() {
        return Err("the result is empty".into());
    }
    // линии и жёсткие рёбра на теле: концы и середина лежат на его треугольниках
    let mut bbox = crate::xform::body_box(&pos0, &body0);
    bbox.expand(0.05);
    let near = std::cell::OnceCell::new();
    let on_body = |p: V3| bbox.contains(p) && near.get_or_init(|| crate::xform::OnTris::new(&pos0, &mut body0.iter().copied())).has(p);
    let seg_on = |a: V3, b: V3| on_body(a) && on_body(b) && on_body(scale_v(add_v(a, b), 0.5));
    let move_segs = |list: &Json| -> Json {
        let Json::Arr(items) = list else { return list.clone() };
        let mut out = Vec::new();
        for s in items {
            let Some((a, b)) = seg_pts(s) else {
                out.push(s.clone());
                continue;
            };
            let on = seg_on(a, b);
            if !on || keep {
                out.push(s.clone());
            }
            if on {
                for m in if keep { mats } else { &mats[..1] } {
                    out.push(seg_with(s, crate::xform::apply(m, a), crate::xform::apply(m, b)));
                }
            }
        }
        Json::Arr(out)
    };
    let new_guides = move_segs(&d.guides);
    let new_hard = move_segs(&d.hard);
    let (new_paints, new_surfs) = move_paints_surfs(d, &pos0, &body0, &in_body0, mats, keep);
    let arr: Vec<f32> = cur.iter().flat_map(|t| t.iter().flat_map(|q| [q[0] as f32, q[1] as f32, q[2] as f32])).collect();
    d.push_undo(snap);
    let mut m2 = arr.clone();
    if let Some(c) = zc_core::cleanup_mesh(&m2) {
        m2 = c;
    }
    let lock = d.lock();
    m2 = settle(m2, used_bool, &lock);
    d.mesh = m2;
    // Загибы, которых до команды не было, — та же лестница лечилок, что у
    // импорта и выдавливания. Поворот на произвольный угол округляет точки
    // до 0.001, и щепка высотой в доли микрона выворачивается (FINAL на 30°
    // вокруг x: щепка 0.00007 мм² в плоскости x = 108.3, 3 загиба — их
    // снимает переворот ребра)
    // (загибы «до» считаем, только если после они вообще есть: на теле в
    // 110 тысяч треугольников каждый подсчёт — секунды)
    let folds1 = zc_core::fold_kinds(&d.mesh).0;
    d.fold_gap0 = None;
    d.tail_tried = false;
    let mut joined = false;
    if folds1 > 0 && folds1 > zc_core::fold_kinds(&pos).0 {
        d.fold_gap0 = zc_core::fold_gap(&d.mesh);
        // тело порвано, и загибов десятки: лестница такое не собирает, а на
        // тяжёлом стоит минуту — сначала соединение без округления
        // (зеркало shelf --wide 8110000000014)
        if matches!(join, Join::Torn | Join::Stop) && keep && used_bool && !many && folds1 > JOIN_GRID_FOLDS && tears(&d.mesh) > 0 {
            if join == Join::Stop {
                return Err(TORN.into());
            }
            // тяжёлое: соединение и лестница — полторы минуты, а сдвиг
            // плоскости на микрон даёт целое тело за секунды (зеркало
            // shelf --wide 8780000000001)
            if nt > NUDGE_HEAVY {
                if let Some((d2, r2)) = quick(d) {
                    *d = d2;
                    return Ok(r2);
                }
            }
            joined = join_tail(d, &pos, &body, mats, many);
            d.tail_tried = !joined;
        }
    }
    if !joined && folds1 > 0 && folds1 > zc_core::fold_kinds(&pos).0 {
        // зеркало с копией: стенки, легшие друг на друга поперёк плоскости,
        // её сдвиг не разводит (plate --wide 67700013: 172 с попыток
        // впустую) — лестница ещё раз, и плёнку между ними можно оставить
        // плёнка, бывшая в теле до копии, свечам не помеха: лезвие после
        // move_edge (копия final --wide 8970000000008)
        let film = zc_core::has_film(&pos);
        let was = if keep && !film && crate::xform::det(&mats[0]) < 0.0 { Some(d.mesh.clone()) } else { None };
        fix_folds_film(d, film);
        if keep && used_bool && whole.is_none() {
            fix_tips(d, film, &|m| is_union(&parts, m));
        }
        if let Some(was) = was.filter(|_| zc_core::fold_kinds(&d.mesh).0 > 0) {
            let m = std::mem::replace(&mut d.mesh, was);
            fix_folds_film(d, true);
            if zc_core::fold_kinds(&d.mesh).0 > 0 {
                d.mesh = m;
            }
        }
        // и чистка с мелкой сваркой: обычная закрывает настоящие щели уже
        // 0.01 мм (копия final --wide 8090000000002)
        if keep && used_bool && zc_core::fold_kinds(&d.mesh).0 > 0 {
            let c = zc_core::cleanup_mesh(&arr).unwrap_or_else(|| arr.clone());
            if tears(&c) == 0 {
                let mut f = zc_core::tidy_after_bool_fine(&c, &lock).unwrap_or(c);
                fix_fold_pairs(&mut f);
                let m = std::mem::replace(&mut d.mesh, f);
                fix_folds(d);
                if tears(&d.mesh) > 0 || zc_core::fold_kinds(&d.mesh).0 > 0 || !same_volume(mesh_volume(&arr), mesh_volume(&d.mesh)) {
                    d.mesh = m;
                }
            }
        }
    }
    // лечилки не вправе менять объём: shelf --wide теряла большую часть тела,
    // а сетка без дыр сходила за целую. Лучше честные разрывы (их видит
    // проверка после команды), чем другое тело
    if !joined && !same_volume(mesh_volume(&arr), mesh_volume(&d.mesh)) {
        d.mesh = arr;
        d.fold_gap0 = None;
    }
    // простой перенос всего тела порвал его, хвосты не справились — везём
    // иначе: без округления; точки одного ключа как одну (для сетки это одна
    // вершина, а координаты у них чуть разные, и ключи после сдвига
    // расходились); то же с округлением (grid --wide 17200002: 31 разрыв)
    if !many && !keep && !used_bool && mats.len() == 1 && body.len() == nt && (tears(&d.mesh) > 0 || zc_core::fold_kinds(&d.mesh).0 > 0) {
        if let Some(w) = moved_whole(&pos, &mats[0], d) {
            d.mesh = w;
            d.fold_gap0 = None;
        }
    }
    // перенос или зеркало с копией так и остались с дефектами — соединить
    // без промежуточного округления, как массив. Раньше их «лечили» ценой
    // тела (sphere --wide 22500003: 50115 → 79502 мм³). Только когда хвосты
    // не справились: такое тело хуже переносит следующий поворот (тест
    // a_rotate_after_a_copy_leaves_no_folds_on_final)
    if join == Join::After && keep && used_bool {
        join_tail(d, &pos, &body, mats, many);
    }
    d.hard = new_hard;
    d.guides = new_guides;
    d.paints = new_paints;
    if let Some(sf) = new_surfs {
        d.set("surfs", sf);
    }
    d.last_bool = if used_bool { zc_core::last_bool_engine() } else { "" };
    let mut res = vec![("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3)))];
    res.extend(summary(d));
    Ok(res)
}

/// покраска и поверхности скруглений тела переезжают вместе с ним (копии —
/// тоже); решаем по старой сетке, как applyBodyTransform. Поверхностей не
/// было вовсе — None (curvedSurfs вкладки так и остаётся пустым)
fn move_paints_surfs(d: &Doc, pos: &[f32], body: &[usize], in_body: &[bool], mats: &[crate::xform::M4], keep: bool) -> (Json, Option<Json>) {
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    let targets = if keep { mats } else { &mats[..1] };
    let mut new_paints = Vec::new();
    if let Json::Arr(items) = &d.paints {
        let list = crate::paint::Paint::list(&d.paints);
        let probe = crate::paint::Finder::default();
        for (j, p) in items.iter().zip(list.iter()) {
            let (pp, nn) = p.pn();
            let mine = crate::paint::face_of(pos, &probe, pp, nn).is_some_and(|u| in_body[u]);
            if !mine || keep {
                new_paints.push(j.clone());
            }
            if mine {
                for m in targets {
                    let f = j.get("f").cloned().unwrap_or(Json::Null);
                    new_paints.push(p.json(pt(crate::xform::apply(m, pp)), pt(crate::xform::normal_dir(m, nn)), f));
                }
            }
        }
    }
    let new_surfs = match d.get("surfs") {
        Some(Json::Arr(items)) => {
            // равномерный масштаб: длины столбцов матрицы равны
            let uni = |m: &crate::xform::M4| {
                let a = zc_core::js_hypot3(m[0], m[1], m[2]);
                let b = zc_core::js_hypot3(m[4], m[5], m[6]);
                let c = zc_core::js_hypot3(m[8], m[9], m[10]);
                if (a - b).abs() < 1e-6 && (a - c).abs() < 1e-6 { a } else { 0.0 }
            };
            let mut out = Vec::new();
            for j in items {
                let sf = crate::paint::Surf::from_json(j);
                let v = |o: usize| (pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64);
                let has = |o: usize| { let (x, y, z) = v(o); sf.has(x, y, z) };
                let mine = body.iter().any(|&t| has(t * 9) && has(t * 9 + 3) && has(t * 9 + 6));
                if !mine || keep {
                    out.push(j.clone());
                }
                if !mine {
                    continue;
                }
                for m in targets {
                    let k = uni(m);
                    if k == 0.0 {
                        continue; // растянули неравномерно — уже не цилиндр
                    }
                    let n = |key: &str| num(j.get(key));
                    let mut t = j.clone();
                    let c = v3_nan(j.get("c"));
                    set_key(&mut t, "c", pt(crate::xform::apply(m, c)));
                    set_key(&mut t, "r", Json::Num(n("r") * k));
                    set_key(&mut t, "sag", Json::Num(n("sag") * k));
                    if j.get("e").is_some_and(|e| !matches!(e, Json::Null)) {
                        set_key(&mut t, "e", pt(crate::xform::direction(m, v3_nan(j.get("e")))));
                        match j.get("k").and_then(Json::as_str) {
                            Some("cyl") => {
                                set_key(&mut t, "t0", Json::Num(n("t0") * k));
                                set_key(&mut t, "t1", Json::Num(n("t1") * k));
                            }
                            Some("cone") => {
                                set_key(&mut t, "t0", Json::Num(n("t0") * k));
                                set_key(&mut t, "t1", Json::Num(n("t1") * k));
                                set_key(&mut t, "r2", Json::Num(n("r2") * k));
                            }
                            Some("tor") => {
                                set_key(&mut t, "R", Json::Num(n("R") * k));
                                set_key(&mut t, "h", Json::Num(n("h") * k));
                            }
                            _ => {}
                        }
                    }
                    out.push(t);
                }
            }
            // без дублей: в старом проекте (снимок base без surfs) повтор
            // истории оставляет поверхности конца истории, и тело, сдвинутое
            // заново, ложится своей поверхностью на прежнюю сдвинутую
            let mut uniq: Vec<Json> = Vec::new();
            for t in out {
                if !uniq.iter().any(|o| same_surf(o, &t)) {
                    uniq.push(t);
                }
            }
            Some(Json::Arr(uniq))
        }
        _ => None,
    };
    (Json::Arr(new_paints), new_surfs)
}

/// S.c[0] у отсутствующего поля — NaN (во вкладке — исключение)
fn v3_nan(j: Option<&Json>) -> V3 {
    match j {
        Some(Json::Arr(a)) => [num(a.first()), num(a.get(1)), num(a.get(2))],
        _ => [f64::NAN; 3],
    }
}

/// Object.assign: ключ на своём месте, новый — в конец
fn set_key(j: &mut Json, key: &str, v: Json) {
    if let Json::Obj(kv) = j {
        if let Some(e) = kv.iter_mut().find(|(k, _)| k == key) {
            e.1 = v;
        } else {
            kv.push((key.to_string(), v));
        }
    }
}

fn add_v(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale_v(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

/// {boolean: lastBoolPath || 'none', …r}
fn bool_first(d: &Doc, r: Vec<(&'static str, Json)>) -> Json {
    let mut out = vec![("boolean", Json::str(if d.last_bool.is_empty() { "none" } else { d.last_bool }))];
    out.extend(r);
    Json::obj(out)
}

/// snapAxisPlane: зеркало по осевой плоскости (нормаль вдоль x, y или z) —
/// её смещение округляется до 0.0005 мм. Тогда 2c кратно 0.001, и точки
/// сетки модели отражаются точно в точки сетки, без округления. Плоскость
/// x = 5.4849 давала x' = 10.9698 − x, округление до 0.001 сдвигало
/// отражение до 0.5 мкм, точки на одной прямой становились зигзагом, и
/// булева выворачивала в нём иглы — 10 загибов (заход 70, final --seed 16
/// --first 11). Сдвиг плоскости — не больше 0.25 мкм. Срез по осевой
/// плоскости — до 0.001 мм (`per_mm` = 1000): грань среза ложится на сетку
/// модели. Срез по x = 102.5051 оставлял грань вне сетки, зеркало по z
/// округляло её отражение до 102.505 — на 0.1 мкм от исходной, и на
/// перекрытии выходила плёнка (final --seed 19 --first 17)
fn snap_axis_plane(p: V3, n: V3, per_mm: f64) -> V3 {
    let mut q = p;
    for k in 0..3 {
        if n[(k + 1) % 3] == 0.0 && n[(k + 2) % 3] == 0.0 && n[k] != 0.0 {
            q[k] = js_round(p[k] * per_mm) / per_mm;
        }
    }
    q
}

fn mirror_body(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let n = v3_arg(a, "plane_normal")?;
    if length(n) < 1e-9 {
        return Err("plane_normal must not be zero".into());
    }
    let mode = if truthy(a.get("mode")) { str_arg(a, "mode").unwrap_or_default() } else { "join".into() };
    if mode != "join" && mode != "flip" {
        return Err("mode must be join or flip".into());
    }
    let body = body_at(d, a)?;
    let n = crate::solids::normalize(n);
    let p = snap_axis_plane(v3_arg(a, "plane_point")?, n, 2000.0);
    let m = crate::xform::mirror(p, n);
    // половины с плоскостью, сдвинутой на 0.001 мм в обе стороны, — разом
    let two = |d: &Doc, join: Join| -> Vec<(crate::xform::M4, Doc, Vec<(&'static str, Json)>)> {
        let shift = |sg: f64| {
            let p2 = [p[0] + sg * 0.001 * n[0], p[1] + sg * 0.001 * n[1], p[2] + sg * 0.001 * n[2]];
            let m2 = crate::xform::mirror(p2, n);
            let mut d2 = d.clone();
            drop_last(&mut d2);
            d2.pushes -= 1;
            let r2 = apply_body_transform(&mut d2, body.clone(), &[m2], true, false, true, false, join).ok()?;
            Some((m2, d2, r2))
        };
        std::thread::scope(|s| {
            let h = s.spawn(|| shift(-1.0));
            let a = shift(1.0);
            [a, h.join().unwrap_or(None)].into_iter().flatten().collect()
        })
    };
    // сдвиг мог оставить между половинами плёнку — такое не берём
    let clean = |d2: &Doc, m0: &[f32]| zc_core::fold_kinds(&d2.mesh).0 == 0 && tears(&d2.mesh) == 0 && (!zc_core::has_film(&d2.mesh) || zc_core::has_film(m0));
    let quick = |d: &Doc| {
        let m0 = d.undo.last()?.mesh.clone();
        two(d, Join::Stop).into_iter().find(|(_, d2, _)| clean(d2, &m0)).map(|(_, d2, r2)| (d2, r2))
    };
    let mut r = apply_body_or(d, body.clone(), &[m], mode == "join", false, true, false, Join::Torn, &quick)?;
    // Копия легла гранью на грань оригинала (наклонная канавка FINAL,
    // плоскость под 30°: её стенки отражаются друг в друга). На наклонной
    // плоскости точки сетки 0.001 лежат вразброс ±0.5 мкм, булева оставляет
    // вперемешку куски обеих граней — загибы, которых не берёт ни одна
    // лечилка (final --seed 14 --first 1, 5 загибов). Как сварка у переноса:
    // плоскость сдвигается на 0.001 мм по нормали (в обе стороны, копия
    // уходит на 2 мкм), грани больше не касаются, и булева сливает тела
    // чисто. Берётся, только если загибов стало меньше, а дыр не прибавилось
    if mode == "join" {
        let before = d.undo.last().map(|s| s.mesh.clone());
        let bad = |m: &[f32]| zc_core::open_edge_count(m) + zc_core::non_manifold_edge_count(m);
        let mut f1 = zc_core::fold_kinds(&d.mesh).0;
        // Сначала сдвиги без соединения заново (join_tail): безупречное тело
        // выходит за секунды, а соединение заново на FINAL — полминуты на
        // каждую сторону (final --wide 8070000000006: 101 с)
        let mut sides: Vec<(crate::xform::M4, Doc, Vec<(&'static str, Json)>)> = Vec::new();
        if let (true, Some(m0)) = (f1 > 0, &before) {
            if f1 > zc_core::fold_kinds(m0).0 {
                // обе стороны разом; берётся та же, что и подряд
                sides = two(d, Join::Never);
                if let Some(i) = sides.iter().position(|(_, d2, _)| clean(d2, m0)) {
                    let (_, d2, r2) = sides.swap_remove(i);
                    *d = d2;
                    return Ok(bool_first(d, r2));
                }
            }
        }
        if !d.tail_tried {
            mirror_tail(d, &body, &m, &mut r);
            f1 = zc_core::fold_kinds(&d.mesh).0;
        }
        if let (true, Some(m0)) = (f1 > 0, before) {
            if f1 > zc_core::fold_kinds(&m0).0 {
                let mut best: Option<(usize, Doc, Vec<(&'static str, Json)>)> = None;
                std::thread::scope(|s| {
                    for (m2, d2, r2) in sides.iter_mut() {
                        let body = &body;
                        s.spawn(move || mirror_tail(d2, body, m2, r2));
                    }
                });
                for (_, d2, r2) in sides {
                    let f2 = zc_core::fold_kinds(&d2.mesh).0;
                    if f2 < best.as_ref().map_or(f1, |b| b.0) && bad(&d2.mesh) <= bad(&d.mesh) {
                        best = Some((f2, d2, r2));
                        if f2 == 0 {
                            break;
                        }
                    }
                }
                if let Some((_, d2, r2)) = best {
                    *d = d2;
                    r = r2;
                }
                // загибы остались — половины чинятся до и после булевой, как
                // копии массива, и грани на плоскости отражаются вместе со
                // всеми: закреплённые точки перекашивали соседние грани
                // копии (pyramid --wide --seed 4 --first 0)
                let f1 = zc_core::fold_kinds(&d.mesh).0;
                if f1 > zc_core::fold_kinds(&m0).0 {
                    let mut d2 = d.clone();
                    drop_last(&mut d2);
                    d2.pushes -= 1;
                    if let Ok(r2) = apply_body_transform(&mut d2, body.clone(), &[m], true, true, false, f1 <= JOIN_EXTRA_BAD, Join::After) {
                        if zc_core::fold_kinds(&d2.mesh).0 < f1 && bad(&d2.mesh) <= bad(&d.mesh) {
                            *d = d2;
                            r = r2;
                        }
                    }
                }
            }
        }
    }
    Ok(bool_first(d, r))
}

fn transform_body(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let body = body_at(d, a)?;
    let c0 = num(a.get("copies"));
    let copies = js_round(if c0 == 0.0 || c0.is_nan() { 0.0 } else { c0 });
    if copies < 0.0 || copies > 100.0 {
        return Err("copies must be 0…100".into());
    }
    let given = |k: &str| !matches!(a.get(k), None | Some(Json::Null));
    if ["move", "scale", "rotate"].iter().filter(|k| given(k)).count() > 1 {
        return Err("give one of move, scale or rotate".into());
    }
    let all: Vec<usize> = (0..d.mesh.len() / 9).collect();
    let bb = || crate::xform::body_box(&d.mesh, body.as_deref().unwrap_or(&all));
    let n_copies = (copies.max(1.0)) as usize;
    let mats: Vec<crate::xform::M4> = if given("move") {
        let dv = v3_arg(a, "move")?;
        if length(dv) < 1e-4 {
            return Err("move must not be zero".into());
        }
        (0..n_copies).map(|k| { let f = (k + 1) as f64; crate::xform::translation(dv[0] * f, dv[1] * f, dv[2] * f) }).collect()
    } else if given("scale") {
        let s = if matches!(a.get("scale"), Some(Json::Arr(_))) { v3_arg(a, "scale")? } else { let x = num(a.get("scale")); [x, x, x] };
        if !s.iter().all(|&x| x > 0.0) {
            return Err("scale factors must be > 0".into());
        }
        let c = if given("pivot") { v3_arg(a, "pivot")? } else { let b = bb(); let mut c = b.center(); c[2] = b.min[2]; c };
        if copies > 1.0 {
            return Err("scale makes at most one copy".into());
        }
        vec![crate::xform::about(c, &crate::xform::scaling(s[0], s[1], s[2]))]
    } else if given("rotate") {
        let rot = a.get("rotate").unwrap();
        let ax = v3_arg(rot, "axis").map_err(|_| "rotate.axis must be [x, y, z] in mm".to_string())?;
        let ang = num(rot.get("angle"));
        if length(ax) < 1e-9 {
            return Err("rotate.axis must not be zero".into());
        }
        if !ang.is_finite() || ang.abs() < 1e-6 {
            return Err("rotate.angle must be a non-zero number of degrees".into());
        }
        let ax = crate::solids::normalize(ax);
        // центр габарита — на сетку 0.001 (как во вкладке): иначе поворот на
        // 90° уводит точки на полшага и округление кладёт щепки загибами
        let c = if given("pivot") { v3_arg(a, "pivot")? } else { bb().center().map(|x| js_round(x * 1000.0) / 1000.0) };
        (0..n_copies).map(|k| crate::xform::about(c, &crate::xform::rotation_axis(ax, ang * (k + 1) as f64 * std::f64::consts::PI / 180.0))).collect()
    } else {
        return Err("give move [dx, dy, dz], scale or rotate {axis, angle}".into());
    };
    // перенос копией: сдвиг на щель (ниже) дешевле, чем соединять заново, и
    // чаще помогает — join_tail после него и один раз. Раньше он шёл первым и
    // повторялся в каждом сдвиге (gear --wide 22800003: 44 с, все впустую)
    let slit = given("move") && copies == 1.0;
    let g0 = d.guides.clone();
    let mut r = apply_body_transform(d, body.clone(), &mats, copies > 0.0, mats.len() > 1, true, true, if slit { Join::Never } else { Join::After })?;
    // Копия легла гранью ближе 0.01 мм к грани оригинала (конус и перенос
    // копией на FINAL: z 27.453 и 27.461): булева отдаёт тонкую воздушную
    // щель, и ступенька с мостиком между уровнями смотрят навстречу — загиб,
    // которого не берёт ни одна лечилка (сведённые грани — плёнка, а снять
    // перекрытие встречных граней в одной плоскости умеет только булева).
    // Сварка: копия сдвигается на эту щель (в обе стороны, округлено до
    // 0.001) и объединяется заново — грани совпадают, булева сливает их сама.
    // Берётся, только если загибов стало меньше, а дыр не прибавилось
    if slit {
        let f1 = zc_core::fold_kinds(&d.mesh).0;
        let before = d.undo.last().map(|s| s.mesh.clone());
        // загибов нет, а дыры есть — лестница сняла загибы, но не дыры
        // булевой: щель берётся та, что была до лестницы (35/07)
        let holes = |m: &[f32]| zc_core::open_edge_count(m) + zc_core::non_manifold_edge_count(m);
        if let Some(m0) = before {
            let g = if f1 > 0 {
                if f1 > zc_core::fold_kinds(&m0).0 { zc_core::fold_gap(&d.mesh) } else { None }
            } else if d.fold_gap0.is_some() && holes(&d.mesh) > 0 {
                d.fold_gap0
            } else {
                None
            };
            {
                if let Some(g) = g {
                    let dv = v3_arg(a, "move")?;
                    let bad = |m: &[f32]| zc_core::open_edge_count(m) + zc_core::non_manifold_edge_count(m);
                    // лучшая — меньше дыр, при равных — меньше загибов: с
                    // одиннадцатой свечой первая попытка на 35/07 даёт 0 загибов
                    // при 3 открытых рёбрах, а дыры хуже загибов
                    let b1 = bad(&d.mesh);
                    let mut best: Option<(usize, usize, Doc, Vec<(&'static str, Json)>)> = None;
                    // Щель бывает неровной: наклонная стенка FINAL, округлённая
                    // до 0.001, гуляет по своей плоскости на 6 мкм, и после
                    // переноса копией (final --seed 21 --first 8) копия лежит
                    // на внутренней грани оригинала с зазором 0…11 мкм. Сдвиг
                    // на щель первого загиба совмещает грани только местами —
                    // 13 загибов остаются. Тогда копия заходит в стенку на
                    // 0.01 мм дальше совпадения: перекрытие булева сливает
                    // целиком (0 загибов). Сторону знаем заранее: копия лежит
                    // по ходу сдвига, значит, к оригиналу — против проекции
                    // сдвига на щель (другая сторона раскрыла бы щель в 10 мкм
                    // воздуха без единого загиба). Эта попытка первая: каждая
                    // булева на FINAL — секунды, а она снимает и ровную щель
                    let gl = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
                    let dg = dv[0] * g[0] + dv[1] * g[1] + dv[2] * g[2];
                    let over = (gl + 0.01) / gl;
                    let s = if dg > 0.0 { -1.0 } else { 1.0 };
                    let mut tries: Vec<(f64, f64)> = Vec::new();
                    if gl > 1e-9 && dg != 0.0 {
                        tries.push((s, over));
                    }
                    tries.extend([(1.0, 1.0), (-1.0, 1.0)]);
                    // последней — перекрытие в другую сторону: на теле из двух
                    // копий первый загиб бывает не между копией и оригиналом,
                    // и угадать сторону нельзя (final --seed 35 --first 7: только
                    // она снимает 3 открытых ребра)
                    if gl > 1e-9 && dg != 0.0 {
                        tries.push((-s, over));
                    }
                    for &(sg, mk) in &tries {
                        let q = |k: usize| js_round((dv[k] + sg * (g[k] * mk)) * 1000.0) / 1000.0;
                        let m2 = crate::xform::translation(q(0), q(1), q(2));
                        let mut d2 = d.clone();
                        drop_last(&mut d2);
                        d2.pushes -= 1;
                        let Ok(r2) = apply_body_transform(&mut d2, body.clone(), &[m2], true, false, true, false, Join::Never) else { continue };
                        let (b2, f2) = (bad(&d2.mesh), zc_core::fold_kinds(&d2.mesh).0);
                        let (bb, bf) = best.as_ref().map_or((b1, f1), |b| (b.0, b.1));
                        if b2 < bb || (b2 == bb && f2 < bf) {
                            best = Some((b2, f2, d2, r2));
                            if f2 == 0 && b2 == 0 {
                                break; // вторую сторону не считаем — каждая булева на FINAL секунды
                            }
                        }
                    }
                    if let Some((_, _, d2, r2)) = best {
                        *d = d2;
                        r = r2;
                    }
                }
            }
            let list = body.unwrap_or(all);
            // лечилки держатся линий исходной модели, как в apply_body_transform
            // (и как во вкладке: там линии переезжают последними)
            let moved = std::mem::replace(&mut d.guides, g0);
            let whole = !d.last_bool.is_empty() && join_tail(d, &m0, &list, &mats, false);
            d.guides = moved;
            if whole {
                d.last_bool = zc_core::last_bool_engine();
                r = vec![("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - mesh_volume(&m0), 3)))];
                r.extend(summary(d));
            }
        }
    }
    Ok(bool_first(d, r))
}

fn pattern_body(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let cnt = js_round(num(a.get("count")));
    if !(cnt >= 2.0 && cnt <= 360.0) {
        return Err("count must be 2…360".into());
    }
    let total = if matches!(a.get("angle"), None | Some(Json::Null)) { 360.0 } else { num(a.get("angle")) };
    if !(total >= 1.0 && total <= 360.0) {
        return Err("angle must be 1…360".into());
    }
    let n = if matches!(a.get("axis"), None | Some(Json::Null)) { [0.0, 0.0, 1.0] } else { v3_arg(a, "axis")? };
    if length(n) < 1e-9 {
        return Err("axis must not be zero".into());
    }
    let mats = crate::xform::polar_matrices(v3_arg(a, "axis_point")?, n, &crate::xform::polar_angles(cnt, total));
    let body = body_at(d, a)?;
    let r = apply_body_transform(d, body, &mats, true, true, true, true, Join::After)?;
    Ok(bool_first(d, r))
}

fn lay_flat(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let p = v3_arg(a, "point")?;
    let nn = if truthy(a.get("normal")) { Some(crate::solids::normalize(v3_arg(a, "normal")?)) } else { None };
    let t = crate::solids::face_at(&d.mesh, p, nn).ok_or("no face at this point")?;
    let n = crate::solids::tri_normal(&d.mesh, t);
    if length(n) < 1e-9 {
        return Err("face normal is zero".into());
    }
    let n = crate::solids::normalize(n);
    if n[2] < -0.99999 {
        return Err("this face already lies on the bed".into());
    }
    // layFlatMatrix: поворот нормали грани вниз вокруг центра габарита, на стол
    let mut bx = crate::xform::Bx::empty();
    for v in d.mesh.chunks_exact(3) {
        bx.add([v[0] as f64, v[1] as f64, v[2] as f64]);
    }
    let c = bx.center();
    // layFlatMatrix нормирует ещё раз — последний бит поворота от этого зависит
    let q = crate::solids::quat_between(crate::solids::normalize(n), [0.0, 0.0, -1.0]);
    let m = crate::xform::about(c, &crate::xform::rotation_quat(q[0], q[1], q[2], q[3]));
    let mut min_z = f64::INFINITY;
    // детали лежат на столе вместе с телом: низ — по всем
    let mut objs = objects_of(d);
    for v in d.mesh.chunks_exact(3).chain(objs.iter().flat_map(|o| o.mesh.chunks_exact(3))) {
        let z = crate::xform::apply(&m, [v[0] as f64, v[1] as f64, v[2] as f64])[2];
        min_z = if min_z.is_nan() || z.is_nan() { f64::NAN } else if z < min_z { z } else { min_z };
    }
    let m = crate::xform::mul(&crate::xform::translation(0.0, 0.0, -min_z), &m);
    let snap = d.snap();
    let out: Vec<f32> = d.mesh.chunks_exact(3).flat_map(|v| { let q = crate::xform::apply(&m, [v[0] as f64, v[1] as f64, v[2] as f64]); [q[0] as f32, q[1] as f32, q[2] as f32] }).collect();
    let tr = |list: &Json| -> Json {
        let Json::Arr(items) = list else { return list.clone() };
        Json::Arr(items.iter().map(|s| match seg_pts(s) { Some((a, b)) => seg_with(s, crate::xform::apply(&m, a), crate::xform::apply(&m, b)), None => s.clone() }).collect())
    };
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    let v3j = |j: Option<&Json>| -> Option<V3> { match j { Some(Json::Arr(a)) if a.len() == 3 => Some([num(a.first()), num(a.get(1)), num(a.get(2))]), _ => None } };
    let map_obj = |j: &Json, f: &dyn Fn(&str, &Json) -> Option<Json>| -> Json {
        match j { Json::Obj(kv) => Json::Obj(kv.iter().map(|(k, v)| (k.clone(), f(k, v).unwrap_or_else(|| v.clone()))).collect()), _ => j.clone() }
    };
    d.push_undo(snap);
    let pos = std::mem::replace(&mut d.mesh, out);
    // поворот порвал тело: вершины в доле микрона друг от друга сошлись или
    // разошлись — везём бережно, как transform_body (stress --wide: 16
    // случаев за ночь, ring 46800014 — 19 рваных рёбер)
    let bad = |m: &[f32]| (tears(m), zc_core::fold_kinds(m).0);
    let now = bad(&d.mesh);
    if now != (0, 0) && now > bad(&pos) {
        if let Some(w) = moved_whole(&pos, &m, d) {
            d.mesh = w;
        }
    }
    if !objs.is_empty() {
        for o in objs.iter_mut() {
            o.mesh = o.mesh.chunks_exact(3).flat_map(|v| { let q = crate::xform::apply(&m, [v[0] as f64, v[1] as f64, v[2] as f64]); [q[0] as f32, q[1] as f32, q[2] as f32] }).collect();
        }
        d.set("objects", objects_json(&objs));
    }
    d.hard = tr(&d.hard);
    d.guides = tr(&d.guides);
    if let Json::Arr(items) = &d.anchors {
        d.anchors = Json::Arr(items.iter().map(|x| map_obj(x, &|k, v| if k == "pos" { v3j(Some(v)).map(|p| pt(crate::xform::apply(&m, p))) } else if k == "bend" { Some(Json::Null) } else { None })).collect());
    }
    for key in ["measures", "surfs"] {
        if let Some(Json::Arr(items)) = d.get(key).cloned() {
            let moved = items.iter().map(|x| map_obj(x, &|k, v| match (key, k) {
                ("measures", "a") | ("measures", "b") | ("surfs", "c") => v3j(Some(v)).map(|p| pt(crate::xform::apply(&m, p))),
                ("surfs", "e") => v3j(Some(v)).map(|e| pt(crate::xform::direction(&m, e))),
                _ => None,
            })).collect();
            d.set(key, Json::Arr(moved));
        }
    }
    if let Json::Arr(items) = &d.paints {
        d.paints = Json::Arr(items.iter().map(|x| map_obj(x, &|k, v| match k {
            "p" => v3j(Some(v)).map(|p| pt(crate::xform::apply(&m, p))),
            "n" => v3j(Some(v)).map(|e| pt(crate::xform::direction(&m, e))),
            _ => None,
        })).collect());
    }
    Ok(Json::obj(summary(d)))
}

fn cut_plane(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let p = v3_arg(a, "point")?;
    let n = v3_arg(a, "normal")?;
    if length(n) < 1e-9 {
        return Err("normal must not be zero".into());
    }
    let n = crate::solids::normalize(n);
    let p = snap_axis_plane(p, n, 1000.0);
    // applySlice
    let pos = d.mesh.clone();
    let v0 = mesh_volume(&pos);
    let out = crate::xform::slice_plane_array(&pos, p, n, false)?;
    if out.is_empty() {
        return Err("the plane removes the whole body".into());
    }
    if mesh_volume(&out) - v0 > -1e-6 {
        return Err("the plane does not cut the body — nothing to remove on this side".into());
    }
    let snap = d.snap();
    d.push_undo(snap);
    let lock = d.lock();
    let finish = |mut m2: Vec<f32>| -> (Vec<f32>, usize, usize) {
        if let Some(w) = zc_core::weld_vertices(&m2, 0.0015) {
            m2 = w;
        }
        if let Some(c) = zc_core::cleanup_mesh(&m2) {
            m2 = c;
        }
        if zc_core::open_edge_count(&m2) > 0 || zc_core::non_manifold_edge_count(&m2) > 0 {
            if let Some(h) = zc_core::heal_all(&m2) {
                m2 = h;
            }
        }
        // tidyAfterBool: точки среза у вершин — рёбра короче 0.05 мм
        if let Some(t) = zc_core::tidy_after_bool(&m2, &lock) {
            m2 = t;
        }
        let bad = zc_core::open_edge_count(&m2) + zc_core::non_manifold_edge_count(&m2);
        let f = zc_core::fold_kinds(&m2).0;
        (m2, bad, f)
    };
    // plane_cut режет сетку сам; плоскость по уже существующей грани оставляла
    // дыры — тогда тот же срез вычитанием коробки точной булевой, если лучше.
    // Загибы считаем наравне с дырами: плоскость, легшая на существующую
    // грань, у plane_cut оставляла грань отрезанной стороны на месте, и срез
    // выходил двуслойной плёнкой — у полки shelf_crookstown_FINAL 1844 загиба
    // на замкнутой сетке (срез по x = 108.3). Дыр при этом нет, так что
    // запасной путь не включался вовсе
    let f0 = zc_core::fold_kinds(&pos).0;
    let (mut m2, bad, folds) = finish(out);
    if bad > 0 || folds > f0 {
        if let Ok(out2) = crate::xform::slice_plane_array(&pos, p, n, true) {
            if !out2.is_empty() {
                let (m3, bad3, folds3) = finish(out2);
                if (bad3, folds3) < (bad, folds) {
                    m2 = m3;
                }
            }
        }
    }
    d.mesh = m2;
    drop_air_guides(d, &pos);
    let mut res = vec![("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3)))];
    res.extend(summary(d));
    Ok(Json::obj(res))
}

/// dropAirGuides(prev): линия, лежавшая на старой сетке и повисшая в воздухе, — прочь
fn drop_air_guides(d: &mut Doc, prev: &[f32]) {
    drop_air_guides_also(d, prev, &std::collections::HashSet::new());
}
/// dropAirGuides(prev, also): also — номера линий, ехавших со сгибом
fn drop_air_guides_also(d: &mut Doc, prev: &[f32], also: &std::collections::HashSet<usize>) {
    if let Json::Arr(items) = d.guides.clone() {
        let was = crate::xform::FaceTester::new(prev);
        let mesh = d.mesh.clone();
        let nt = mesh.len() / 9;
        let near = std::cell::OnceCell::new();
        let on_mesh = |q: V3| near.get_or_init(|| crate::xform::OnTris::new(&mesh, &mut (0..nt))).has(q);
        let mut keep = items.clone();
        for i in (0..items.len()).rev() {
            let Some((ga, gb)) = seg_pts(&items[i]) else { continue };
            if ga[2].abs() < 0.01 && gb[2].abs() < 0.01 {
                continue;
            }
            let mid = scale_v(add_v(ga, gb), 0.5);
            if !also.contains(&i) && !(was.test(mid) && was.test(ga) && was.test(gb)) {
                continue;
            }
            if on_mesh(mid) && on_mesh(ga) && on_mesh(gb) {
                continue;
            }
            keep.remove(i);
        }
        d.guides = Json::Arr(keep);
    }
}

// ---------------- выдавливание грани ----------------

/// tidyAfterEdit: чистка щепок и линий в воздухе (снимок — вершина отмены)
fn tidy_after_edit(d: &mut Doc) {
    let lock = d.lock();
    if let Some(m) = zc_core::tidy_slivers(&d.mesh, 0.05, &lock) {
        d.mesh = m;
    }
    if let Some(prev) = d.undo.last().map(|s| s.mesh.clone()) {
        drop_air_guides(d, &prev);
    }
}
/// fixFolds: треугольник, сложенный на соседа в той же плоскости, — лестница
/// лечилок по порядку: переворот ребра (`flip_folds`), ремонт пары
/// щепка-на-грани (`repair_fold_pairs`, им в заходе 50 вылечилось зеркало),
/// аннигиляция копланарных слоёв (`heal_coplanar_overlaps`), переворот щепки
/// высотой до 0.05 мм (`flip_needles`) и сварка вершин ближе 3 мкм
/// (`weld_vertices`). Каждая берётся только если загибов стало строго
/// меньше, а открытых, немногообразных рёбер и объёма не хуже; после каждой
/// удачи пробуем остальные снова.
/// Было только `flip_folds` — на сложенной плёнке от среза, правки шага и
/// сдвига ребра он отдаёт None, и загибы доезжали до экспорта.
///
/// Последние две свечи — из захода 67, обе по зондам стресса:
/// * `flip_needles` с порогом 0.05 мм: дно кармана после `shell_body` на
///   шестерне (`gear --seed 2 --first 16`) — в плоскости z = 0.025 лежат 316
///   треугольников одной ориентации и один обратной площадью 0.16 мм², это
///   щепка длиной 17 мм и высотой 18 мкм. В `tidy_slivers` переворот зовётся
///   с порогом 0.01 мм и такую щепку пропускает;
/// * `weld_vertices` с порогом 3 мкм: грань z = 70 после `extrude_face`
///   (`final --seed 2 --first 2`) — два треугольника на одной площади
///   1.28 мм² навстречу друг другу, потому что их третьи вершины
///   (1.9990, 47.0010) и (2.0010, 46.9990) разъехались на 2.8 мкм. Сварка
///   в `heal_all` идёт с порогом 1.5 мкм и этой пары не видит.
///
/// Шестая свеча — из захода 69: `retile_folds` замащивает заново весь кусок
/// плоскости, в котором есть загиб (границу куска сохраняет дословно, внутрь
/// кладёт earcut с дырами), а за ней идёт `heal_tj_loop` — earcut пропускает
/// вершины на прямой, и без него на их месте остаются Т-стыки. Это лечит
/// плёнку, которой не берут ни переворот, ни пара: вершина, поехавшая внутри
/// плоской грани, перешла хорду её веера, и две дольки веера оказались
/// навстречу (`shelf --seed 3 --first 12`, 5 загибов → 0;
/// `plate --seed 3 --first 12`, 2 → 0). Там, где контур куска сам себя
/// пересекает (вершина уехала за дальнее ребро стенки толщиной 0.4 мм),
/// `retile_folds` кусок не трогает — порчена геометрия, а не разбивка,
/// и команда честно отказывает.
///
/// Побочно эта свеча закрыла открытый баг №3 — зеркало с объединением на
/// четырёх перекрытых копиях полки (`final --seed 2 --first 0`). Булева
/// по-прежнему отдаёт там 12 открытых рёбер, но перепланировка снимает
/// загибы, а `heal_tj_loop` и `cleanup_mesh` за ней зашивают и рёбра:
/// 192066 треугольников, 294911.177 мм³, открытых 0. Корень в
/// `manifold_bool.rs` никуда не делся — просто тело теперь выходит
/// замкнутым, и команда работает вместо отказа.
///
/// Седьмая свеча — из захода 70: `retile_folds_local` замащивает местно
/// кусок, который целиком не замостить или замостить только с вырожденными
/// дольками (срез FINAL после зеркала, `final --seed 19 --first 17`).
/// Восьмая — `flip_fold_needles`: вывернутая игла вдоль ребра стыка двух
/// граней (`final --seed 16 --first 11`).
///
/// Зовут импорт, выдавливание, правки граней и рёбер (список `FOLD_GUARD`
/// в `exec`) и переносы тела
/// Лестница лечилок. Сначала — на окне вокруг загибов (fold_window: загибы
/// и 3 кольца соседей): каждая свеча обходит всё тело, и на копии копии
/// FINAL (110 тысяч треугольников, 33–48 запусков) лестница стоила 11–14 с
/// на попытку (final --seed 35 --first 7), на окне — доли секунды. Окно не
/// сняло всех загибов — прежняя лестница по всему телу продолжает с того,
/// что оставило окно (у края окна свеча видит открытые рёбра). Не с
/// исходной сетки: на копиях FINAL (21/08, 26/14) лестница по телу с
/// начала шла той же дорогой, что окно (26 → 22 → … → 11), и во вкладке
/// стоила 53 с впустую; продолжение в тупике — один проход
fn fix_folds(d: &mut Doc) {
    fix_folds_film(d, false);
}
fn fix_folds_film(d: &mut Doc, film: bool) {
    fold_ladder(d, true, film);
    if zc_core::fold_kinds(&d.mesh).0 > 0 {
        fold_ladder(d, false, film);
    }
}
/// Последнее средство, когда лестница не помогла, а тело цело: подрезать
/// торчащие кончики лезвий (trim_fold_tips; копии final --wide
/// 8970000000008, gear 8950000000019). Загиб бывает и признаком того, что
/// тело собрано неверно, поэтому подрезанное
/// берётся, только если его признаёт `check` — лучи против тела и копий.
/// `film` — плёнка была и до команды
fn fix_tips(d: &mut Doc, film: bool, check: &dyn Fn(&[f32]) -> bool) {
    if zc_core::fold_kinds(&d.mesh).0 == 0 || tears(&d.mesh) > 0 {
        return;
    }
    let Some(m) = zc_core::trim_fold_tips(&d.mesh) else { return };
    let m = zc_core::cleanup_mesh(&m).unwrap_or(m);
    if zc_core::fold_kinds(&m).0 == 0 && tears(&m) == 0 && (film || !zc_core::has_film(&m)) && check(&m) {
        d.mesh = m;
    }
}
/// сошлось ли тело `m` с объединением `parts` (тело и копии подряд)
fn is_union(parts: &[f64], m: &[f32]) -> bool {
    let out: Vec<f64> = m.iter().map(|&x| x as f64).collect();
    zc_core::union_ray_misses(parts, &out) <= zc_core::JOIN_RAY_MISSES
}
/// Проходы лестницы: local — свечи на окне (все свечи на каждом проходе),
/// иначе — по всему телу, как до окна
/// `film` — тринадцатой свече можно оставить плёнку
fn fold_ladder(d: &mut Doc, local: bool, film: bool) {
    // каждый проход обязан убавить загибы (заход 70: на зеркале
    // final --seed 16 --first 11 три прохода давали 15 → 8 → 6 → 3, а
    // последние три снимает только восьмая свеча на четвёртом)
    // Счёт принятой свечи — счёт сетки следующего прохода (не пересчитываем:
    // на зеркале FINAL в 235 тысяч треугольников это полсекунды на проход)
    // Проходов до двенадцати. На окне — все свечи на каждом: ранние снимают
    // по 1–3 загиба за проход (копия копии final --seed 35 --first 7: 71 →
    // 26 → 20 → 16 → 12 → 5 → 2 → 1 → 0). По телу после шестого прохода —
    // только одиннадцатая свеча (дешёвая; там же 12 → 3, потом 3 → 1 → 0)
    let mut got: Option<(usize, usize, usize, f64)> = None;
    for pass in 0..12 {
        let f0 = got.map_or_else(|| zc_core::fold_kinds(&d.mesh).0, |g| g.0);
        if f0 == 0 {
            return;
        }
        let (o0, n0, v0) = match got {
            Some(g) => (g.1, g.2, g.3),
            None => (zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh), mesh_volume(&d.mesh)),
        };
        let tol = if 0.05 > v0.abs() * 1e-5 { 0.05 } else { v0.abs() * 1e-5 };
        let mut best: Option<Vec<f32>> = None;
        // свечи по одной, до первой годной (как cands в fixFolds): следующие
        // не считаются — раньше считались все, и годная шестая всё равно
        // ждала седьмую
        let cands: [fn(&[f32]) -> Option<Vec<f32>>; 14] = [
            |m| zc_core::flip_folds(m),
            |m| zc_core::repair_fold_pairs(m, 4).ok().map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            |m| zc_core::heal_coplanar_overlaps(m).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            |m| zc_core::flip_needles(m, 0.05, 12).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            |m| zc_core::weld_vertices(m, 0.003).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            |m| {
                zc_core::retile_folds(m).map(|r| {
                    let r = zc_core::heal_tj_loop(&r, 42).unwrap_or(r);
                    zc_core::cleanup_mesh(&r).unwrap_or(r)
                })
            },
            |m| {
                zc_core::retile_folds_local(m).map(|r| {
                    let r = zc_core::heal_tj_loop(&r, 42).unwrap_or(r);
                    zc_core::cleanup_mesh(&r).unwrap_or(r)
                })
            },
            |m| zc_core::flip_fold_needles(m).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            // девятая: сварка вершин загибов — щель объединения (final --seed 5 --first 9)
            |m| zc_core::weld_fold_vertices(m, 0.003).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            // десятая: та же сварка на 0.006 — игла у вершины на сгибе, отошедшей
            // от соседней на 4.5–5 мкм (перенос копией, final --seed 32 --first 14)
            |m| zc_core::weld_fold_vertices(m, 0.006).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            // одиннадцатая: стягивание ребра пары — кромка лезвия, перекошенная
            // округлением до сетки 0.001 мм (копия копии final --seed 35 --first 7)
            |m| zc_core::collapse_fold_ridges(m).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            // двенадцатая: разрезка полосы игл вдоль острого ребра (зеркало с
            // Join на FINAL, final --seed 37 --first 19)
            |m| zc_core::refan_sliver_strips(m).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            // тринадцатая: загиб «бантиком» у стыка копии с телом грань к
            // грани (копия final --wide 65300000). Только если плёнки между
            // стенками не осталось (ниже): её снимает повтор со сдвигом, а
            // без загибов он не запустился бы (join_tail)
            |m| zc_core::cut_folds(m).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
            // четырнадцатая: копия встала стенкой на стенку тела лишь частью,
            // и нахлёст остался двойной стенкой (зеркало plate --wide
            // 8620000000018). Плёнки после неё тоже быть не должно
            |m| zc_core::cancel_fold_walls(m).map(|r| zc_core::cleanup_mesh(&r).unwrap_or(r)),
        ];
        let win = if local { zc_core::fold_window(&d.mesh, FOLD_RINGS) } else { None };
        let (src, rest): (&[f32], &[f32]) = match &win {
            Some((sw, r)) if !r.is_empty() => (sw, r),
            _ => (&d.mesh, &[]),
        };
        for (ci, c) in cands.iter().enumerate() {
            if !local && pass >= 6 && ci != 10 {
                continue;
            }
            let Some(m) = c(src) else { continue };
            // пара загиба — оба треугольника помечены, и оба в окне: вне
            // окна загибов нет, и в склеенном теле их не меньше, чем в окне.
            // Окно не убавило загибов — не склеиваем (тело в 110 тысяч
            // треугольников склеивать и считать — доли секунды на свечу)
            if !rest.is_empty() && zc_core::fold_kinds(&m).0 >= f0 {
                continue;
            }
            let m = if rest.is_empty() {
                m
            } else {
                let mut x = Vec::with_capacity(rest.len() + m.len());
                x.extend_from_slice(rest);
                x.extend_from_slice(&m);
                x
            };
            let f = zc_core::fold_kinds(&m).0;
            if f >= f0 {
                continue;
            }
            let o = zc_core::open_edge_count(&m);
            if o > o0 {
                continue;
            }
            let n = zc_core::non_manifold_edge_count(&m);
            if n > n0 {
                continue;
            }
            // свеча вправе убрать загиб, но не вывернуть вместо него
            // треугольник: число граней у рёбер то же, а массив такого тела
            // дал 105 разрывов (bracket --wide 30900017)
            let t = zc_core::turned_edge_count(&m);
            if t > 0 && t > zc_core::turned_edge_count(&d.mesh) {
                continue;
            }
            if ci >= 12 && !film && zc_core::has_film(&m) {
                continue;
            }
            let v = mesh_volume(&m);
            if (v - v0).abs() <= tol {
                got = Some((f, o, n, v));
                best = Some(m);
                break;
            }
        }
        match best {
            Some(m) => d.mesh = m,
            None => return,
        }
    }
}
/// Колец соседей вокруг загибов в окне лестницы (FOLD_RINGS во вкладке)
const FOLD_RINGS: usize = 3;
/// healAfterBool: чистка, и лечилки — только если остались щели
fn heal_after_bool(d: &mut Doc) {
    cleanup(d);
    if zc_core::open_edge_count(&d.mesh) == 0 && zc_core::non_manifold_edge_count(&d.mesh) == 0 {
        return;
    }
    heal_all(d);
}
fn heal_all(d: &mut Doc) {
    if let Some(m) = zc_core::heal_all(&d.mesh) {
        d.mesh = m;
    }
}
/// csgUnion/csgSubtract: точная булева, отказала — запасной BSP (src/bsp.rs)
fn csg(d: &mut Doc, a: &[[V3; 3]], b: &[[V3; 3]], op: zc_core::Op) -> Result<Vec<[V3; 3]>, String> {
    let (t, path) = crate::bsp::csg(a, b, op);
    d.last_bool = path;
    Ok(t)
}
/// extrudeLooksClean: сетка замкнута, объём изменился ровно на площадь × высоту
fn extrude_looks_clean(d: &Doc, snap: &[f32], applied: f64, area: f64) -> bool {
    if !(area > 0.0) {
        return false;
    }
    if crate::face::count_boundary_edges(&d.mesh) != 0 {
        return false;
    }
    let want = mesh_volume(snap) + applied * area;
    if want <= 0.5 {
        return false;
    }
    let got = mesh_volume(&d.mesh);
    (got - want).abs() < 0.5f64.max(applied.abs() * area * 0.002)
}

/// Больше треугольников — поднятие грани считается без булевой (PAD_MAX во
/// вкладке). Порог 80 000 остался от BSP: на теле с копиями грань проходила
/// сквозь соседнюю копию, и 11 580 мм³ материала оказывались внутри дважды, а
/// следующая копия давала 400 загибов (final --wide 8500000000006)
const PAD_MAX: usize = 400_000;
fn extrude_face(d: &mut Doc, a: &Json) -> Result<Json, String> {
    use crate::face;
    let dist = num(a.get("distance"));
    if !dist.is_finite() || dist.abs() < 0.05 {
        return Err("distance must be a number of mm".into());
    }
    let p = v3_arg(a, "point")?;
    let nn = if truthy(a.get("normal")) { Some(crate::solids::normalize(v3_arg(a, "normal")?)) } else { None };
    let t = crate::solids::face_at(&d.mesh, p, nn).ok_or("no face at this point")?;
    let k = if matches!(a.get("end_scale"), None | Some(Json::Null)) { 1.0 } else { num(a.get("end_scale")) };
    if !(k >= 0.05 && k <= 5.0) {
        return Err("end_scale must be between 0.05 and 5".into());
    }
    let v0 = mesh_volume(&d.mesh);
    let gs = guides_vec(d);
    let patch = face::face_patch_at(&d.mesh, &gs, t);
    let area = face::patch_area(&d.mesh, &patch.tris);
    let tris = patch.tris.clone();
    let n = patch.normal;
    // openExtrude
    let pre = d.snap();
    d.push_undo(pre);
    let snap_pos = d.mesh.clone();
    let mut c = [0.0f64; 3];
    let mut cn = 0usize;
    for &t in &tris {
        for k in (0..9).step_by(3) {
            for j in 0..3 {
                c[j] += snap_pos[t * 9 + k + j] as f64;
            }
            cn += 1;
        }
    }
    if cn > 0 {
        c = scale_v(c, 1.0 / cn as f64);
    }
    let (arr, idx, fac) = face::begin_patch_extrude(&snap_pos, &tris);
    d.mesh = arr;
    let sheet = face::patch_is_sheet(&snap_pos, &tris);
    let step = 1usize.max(tris.len() / 12);
    let samples: Vec<V3> = (0..tris.len())
        .step_by(step)
        .map(|i| {
            let o = tris[i] * 9;
            let f = |j: usize| snap_pos[o + j] as f64;
            [(f(0) + f(3) + f(6)) / 3.0, (f(1) + f(4) + f(7)) / 3.0, (f(2) + f(5) + f(8)) / 3.0]
        })
        .collect();
    let base: Vec<f32> = idx.iter().flat_map(|&i| [d.mesh[i], d.mesh[i + 1], d.mesh[i + 2]]).collect();
    let center = match face::patch_outline_loop(&snap_pos, &tris) {
        Some(lp) => {
            let mut acc = [0.0f64; 3];
            for q in &lp {
                acc = add_v(acc, *q);
            }
            scale_v(acc, 1.0 / lp.len() as f64)
        }
        None => c,
    };
    let manual = match a.get("operation").and_then(Json::as_str) {
        Some("join") => Some("join"),
        Some("cut") => Some("cut"),
        _ => None,
    };
    // applyExtrudeLive(snapMM(d))
    let snap_mm = |v: f64| js_round(v / 0.1) * 0.1;
    let applied = js_round(snap_mm(dist) * 10.0) / 10.0;
    for (j, &i) in idx.iter().enumerate() {
        let f = fac[j];
        let sc = (k - 1.0) * f;
        for q in 0..3 {
            let b = base[j * 3 + q] as f64;
            d.mesh[i + q] = (b + n[q] * applied * f + (b - center[q]) * sc) as f32;
        }
    }
    let op = manual.unwrap_or(if !sheet && applied < 0.0 { "cut" } else { "join" });
    // зонд: точка внутри тела до выдавливания?
    let probe = std::cell::OnceCell::new();
    let inside = |q: V3| probe.get_or_init(|| face::Probe::new(&snap_pos)).inside(q);
    let nothing = |d: &mut Doc| -> String {
        drop_last(d); // closeExtrude
        format!("nothing to {} here", if manual == Some("cut") { "cut" } else { "add" })
    };
    // exNoOp
    if applied != 0.0 {
        if sheet {
            if op == "cut" {
                return Err(nothing(d));
            }
        } else {
            let (mut ins, mut total) = (0, 0);
            for s in &samples {
                for f in [0.25, 0.5, 0.75] {
                    total += 1;
                    if inside(crate::solids::adds(*s, n, applied * f)) {
                        ins += 1;
                    }
                }
            }
            if (op == "cut" && ins == 0) || (op == "join" && ins == total) {
                return Err(nothing(d));
            }
        }
    }
    let reply = |d: &Doc| {
        let mut res = vec![("face_area_mm2", Json::Num(fixed(area, 3))), ("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3)))];
        res.extend(summary(d));
        Ok(Json::obj(res))
    };
    // End size ≠ 100 %: призма с масштабированным торцом — точной булевой
    if (k - 1.0).abs() > 1e-6 && applied != 0.0 && !sheet {
        let nn = crate::solids::normalize(n);
        drop_last(d);
        let pos = d.mesh.clone();
        let vv = |o: usize| -> V3 { [pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64] };
        let top = |q: V3| -> V3 {
            let m = crate::solids::adds(q, nn, applied);
            [m[0] + (q[0] - center[0]) * (k - 1.0), m[1] + (q[1] - center[1]) * (k - 1.0), m[2] + (q[2] - center[2]) * (k - 1.0)]
        };
        let mut ptris: Vec<[V3; 3]> = Vec::new();
        let mut cnt: std::collections::HashMap<((i64, i64, i64), (i64, i64, i64)), usize> = std::collections::HashMap::new();
        let mut recs: Vec<(u32, V3, V3)> = Vec::new();
        for &t in &tris {
            let (pa, pb, pc) = (vv(t * 9), vv(t * 9 + 3), vv(t * 9 + 6));
            ptris.push([pa, pc, pb]);
            ptris.push([top(pa), top(pb), top(pc)]);
            for (pp, qq) in [(pa, pb), (pb, pc), (pc, pa)] {
                let (ka, kb) = (zc_core::key_of(pp[0], pp[1], pp[2]), zc_core::key_of(qq[0], qq[1], qq[2]));
                let key = if ka <= kb { (ka, kb) } else { (kb, ka) };
                match cnt.get(&key) {
                    Some(&i) => recs[i].0 += 1,
                    None => {
                        cnt.insert(key, recs.len());
                        recs.push((1, pp, qq));
                    }
                }
            }
        }
        for (cn, pp, qq) in recs {
            if cn == 1 {
                ptris.push([pp, qq, top(qq)]);
                ptris.push([pp, top(qq), top(pp)]);
            }
        }
        let failed = || format!("extrude with end_scale failed here (nothing to {}, or the solid did not close)", if dist < 0.0 { "cut" } else { "add" });
        let (r, _) = apply_solid_r(d, ptris, if op == "cut" { "cut" } else { "join" }, false).map_err(|_| failed())?;
        let g = |key: &str| r.iter().find(|(n, _)| *n == key).map(|(_, v)| num(Some(v))).unwrap_or(0.0);
        if g("open_edges") != 0.0 || g("nonmanifold_edges") != 0.0 || g("volume_change_mm3") == 0.0 {
            drop_last(d);
            return Err(failed());
        }
        return reply(d);
    }
    // exPrismClear(applied)
    let prism_clear = applied != 0.0 && {
        let ins = applied < 0.0;
        samples.iter().all(|s| {
            [0.1, 0.35, 0.6, 0.85, 1.0].iter().all(|&f| {
                let tt = if f == 1.0 { applied + applied.signum() * 0.05 } else { applied * f };
                inside(crate::solids::adds(*s, n, tt)) == ins
            })
        }) && !face::patch_walls_lean(&snap_pos, &tris, n, applied)
    };
    if applied == 0.0 {
        drop_last(d);
        return reply(d);
    }
    let tri_list = |pos: &[f32]| face::tris_of(pos);
    // вытянутая грань прошла стенкой сквозь соседа: объём сходится, дыр нет,
    // а тело пересекает себя (pyramid --wide 36000018, 44300013: на 2.6 и
    // 4.2 мм) — такое считает булева
    let went_through = |d: &Doc| crate::shell::self_cross(&tris_of(&d.mesh)) && !crate::shell::self_cross(&tris_of(&snap_pos));
    if sheet || (op == "join" && applied < 0.0) || (op == "cut" && applied > 0.0) {
        let (lo, hi) = (applied.min(0.0), applied.max(0.0));
        if sheet && op == "cut" {
            drop_last(d); // лист не тело: вычитать не из чего (вкладка — только подсказка)
            return reply(d);
        }
        let (base_pos, prism, bop) = if sheet {
            let only = face::sheet_tris_of(&snap_pos, &tris);
            let own = if only.is_empty() { tris.clone() } else { only };
            let drop: std::collections::HashSet<usize> = own.iter().copied().collect();
            let mut keep = Vec::new();
            for t in 0..snap_pos.len() / 9 {
                if !drop.contains(&t) {
                    keep.extend_from_slice(&snap_pos[t * 9..t * 9 + 9]);
                }
            }
            (keep, face::prism_range(&snap_pos, &own, n, lo, hi), "join")
        } else {
            (snap_pos.clone(), face::prism_range(&snap_pos, &tris, n, lo, hi), op)
        };
        // extrudeCSG
        let (closed, aside) = face::split_closed_parts(&base_pos);
        let body = tri_list(&closed);
        let res = if bop == "cut" {
            if body.is_empty() { Vec::new() } else { csg(d, &body, &prism, zc_core::Op::Subtract).inspect_err(|_| drop_last(d))? }
        } else if body.is_empty() {
            prism
        } else {
            csg(d, &body, &prism, zc_core::Op::Union).inspect_err(|_| drop_last(d))?
        };
        let mut out = aside;
        face::q_tris(&res, &mut out);
        d.mesh = out;
        heal_after_bool(d);
        tidy_after_edit(d);
    } else if applied < 0.0 {
        cleanup(d);
        // extrudeAddedFolds: грань куба, вдавленная целиком, — боковые стенки
        // ложились на соседние грани плёнкой нулевой толщины (4 загиба)
        let added_folds = |d: &Doc| zc_core::folded_edge_count(&d.mesh) > zc_core::folded_edge_count(&snap_pos);
        let mut done = prism_clear && extrude_looks_clean(d, &snap_pos, applied, area) && !added_folds(d) && !went_through(d);
        if !done && prism_clear {
            heal_all(d);
            done = extrude_looks_clean(d, &snap_pos, applied, area) && !added_folds(d) && !went_through(d);
        }
        if !done {
            // commitPocketCSG: тело минус призма лоскута
            d.mesh = snap_pos.clone();
            let depth = -applied;
            // за контуром воздух — стенки призмы чуть наружу (не в стенку тела)
            let widen = face::patch_air_widen(&snap_pos, &tris, n, 0.01);
            let prism = face::prism_range_moved(&snap_pos, &tris, n, -depth, 1.0, &widen);
            let body = tri_list(&snap_pos);
            let res = csg(d, &body, &prism, zc_core::Op::Subtract).inspect_err(|_| drop_last(d))?;
            let mut out = Vec::new();
            face::q_tris(&res, &mut out);
            d.mesh = out;
            heal_after_bool(d);
        }
        tidy_after_edit(d);
    } else {
        cleanup(d);
        let clean = prism_clear
            && extrude_looks_clean(d, &snap_pos, applied, area)
            && zc_core::folded_edge_count(&d.mesh) <= zc_core::folded_edge_count(&snap_pos)
            && !went_through(d);
        if !clean {
            // Pad: тело до операции плюс призма поднятия
            let mut padded = false;
            let ntri = d.mesh.len() / 9;
            let big = ntri > 6000;
            if ntri <= PAD_MAX {
                let before = d.mesh.clone();
                // Дно кармана: стенки призмы ложились ровно на стенки кармана,
                // и булева оставляла плёнку (загибы, final --seed 2 --first 6
                // и 8). До верха стенок призма заходит в них на 0.01 мм, выше —
                // обычная: иначе над стенкой остаётся уступ в 0.01 мм
                let wall = face::patch_wall_widen(&snap_pos, &tris, n, 0.01);
                let plain = |lo: f64, hi: f64| face::prism_range(&snap_pos, &tris, n, lo, hi);
                let stages = if wall.is_empty() {
                    vec![plain(0.0, applied)]
                } else {
                    // уровень верха стенок; дно чуть неплоское (вершины разнятся
                    // на 0.013 мм у FINAL), поэтому граница ступеней — плоскость
                    // dot(p, n) = top, а не отступ от каждой вершины
                    let top = face::patch_wall_top(&snap_pos, &tris, n);
                    // fl — самая высокая вершина дна, mid — средний по площади уровень
                    let (mut fl, mut hs, mut ar) = (f64::NEG_INFINITY, 0.0f64, 0.0f64);
                    for &t in &tris {
                        let v = |k: usize| [snap_pos[t * 9 + k * 3] as f64, snap_pos[t * 9 + k * 3 + 1] as f64, snap_pos[t * 9 + k * 3 + 2] as f64];
                        let (p0, p1, p2) = (v(0), v(1), v(2));
                        for p in [p0, p1, p2] {
                            let h = dot(n, p);
                            fl = if h > fl { h } else { fl };
                        }
                        let c = crate::solids::cross(sub(p1, p0), sub(p2, p0));
                        let a2 = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
                        hs += a2 * (dot(n, p0) + dot(n, p1) + dot(n, p2)) / 3.0;
                        ar += a2;
                    }
                    let mid = if ar > 0.0 { hs / ar } else { fl };
                    match top {
                        Some(top) if top < fl + applied - 1e-6 => {
                            if top > fl + 0.05 {
                                vec![face::prism_levels(&snap_pos, &tris, n, face::Lv::Off(0.0), face::Lv::At(top), &wall),
                                     face::prism_levels(&snap_pos, &tris, n, face::Lv::At(top), face::Lv::At(mid + applied), &std::collections::HashMap::new())]
                            } else {
                                vec![plain(0.0, applied)]
                            }
                        }
                        _ => vec![face::prism_range_moved(&snap_pos, &tris, n, 0.0, applied, &wall)],
                    }
                };
                let mut body = tri_list(&snap_pos);
                let mut out: Option<Vec<f32>> = None;
                for prism in &stages {
                    let res = if big { face::exact_bool(&body, prism, zc_core::Op::Union) } else { Some(csg(d, &body, prism, zc_core::Op::Union).inspect_err(|_| drop_last(d))?) };
                    match res {
                        Some(res) => {
                            let mut o = Vec::new();
                            face::q_tris(&res, &mut o);
                            body = tri_list(&o);
                            out = Some(o);
                        }
                        None => {
                            out = None;
                            break;
                        }
                    }
                }
                match out {
                    Some(o) => {
                        d.mesh = o;
                        heal_after_bool(d);
                        padded = true;
                    }
                    None => d.mesh = before,
                }
                // призма легла на соседнюю стенку точь-в-точь и не срослась —
                // между ними щель нулевой толщины, на которой спотыкается
                // следующая булева (shelf --wide 69200006). Ещё раз: призма
                // заходит в стенки и в саму грань на 0.01 мм
                if padded && !wall.is_empty() && zc_core::has_film(&d.mesh) && !zc_core::has_film(&snap_pos) {
                    let old = d.mesh.clone();
                    let engine = d.last_bool;
                    let prism = face::prism_range_moved(&snap_pos, &tris, n, -0.01, applied, &wall);
                    let body = tri_list(&snap_pos);
                    let res = if big { face::exact_bool(&body, &prism, zc_core::Op::Union) } else { csg(d, &body, &prism, zc_core::Op::Union).ok() };
                    let whole = res.is_some_and(|res| {
                        let mut o = Vec::new();
                        face::q_tris(&res, &mut o);
                        d.mesh = o;
                        heal_after_bool(d);
                        tears(&d.mesh) == 0 && zc_core::fold_kinds(&d.mesh).0 == 0 && !zc_core::has_film(&d.mesh) && same_volume(mesh_volume(&old), mesh_volume(&d.mesh))
                    });
                    if !whole {
                        d.mesh = old;
                        d.last_bool = engine;
                    }
                }
            }
            if !padded {
                heal_all(d);
            }
        }
        tidy_after_edit(d);
    }
    // загиб из контура модели (три точки почти на прямой, карман насквозь
    // стенки FINAL) — тот же ремонт, что при импорте, если загибов прибавилось
    if zc_core::fold_kinds(&d.mesh).0 > zc_core::fold_kinds(&snap_pos).0 {
        fix_folds(d);
    }
    // commitExtrude: стало хуже, чем было, — откат и ошибка
    let (o0, n0) = face::mesh_health(&snap_pos);
    let (o1, n1) = face::mesh_health(&d.mesh);
    if o1 > o0 || n1 > n0 {
        drop_last(d);
        let mut what = Vec::new();
        if o1 > o0 {
            what.push(format!("{} open edges", o1 - o0));
        }
        if n1 > n0 {
            what.push(format!("{} edges on three faces", n1 - n0));
        }
        return Err(format!("extrude would break the body ({}) — undone. The face is probably too thin here", what.join(", ")));
    }
    reply(d)
}

// ---------------- сквозной вырез области ----------------

fn cut_through(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let p = v3_arg(a, "point")?;
    let nn = if truthy(a.get("normal")) { Some(crate::solids::normalize(v3_arg(a, "normal")?)) } else { None };
    let t = crate::solids::face_at(&d.mesh, p, nn).ok_or("no face at this point")?;
    match cut_through_csg(d, t) {
        Ok(r) => Ok(r),
        // «вырез убрал бы всё тело» — тоже ответ: хирургия на целой грани
        // куба давала рёбра на три грани
        Err(e) if e.contains("nothing below") || e.contains("whole body") => Err(e),
        Err(_) => cut_through_surgery(d, t), // запасной путь: хирургия без булевых
    }
}

/// zcCutThroughCSG: тело минус призма области до дна тела и на 1 мм выше
fn cut_through_csg(d: &mut Doc, tri: usize) -> Result<Json, String> {
    let pos = d.mesh.clone();
    let n = crate::solids::normalize(crate::solids::tri_normal(&pos, tri));
    let gs = guides_vec(d);
    let patch = crate::face::face_patch_at(&pos, &gs, tri);
    let area = crate::face::patch_area(&pos, &patch.tris);
    let d0 = dot(n, [pos[tri * 9] as f64, pos[tri * 9 + 1] as f64, pos[tri * 9 + 2] as f64]);
    let mut dmin = 0.0f64;
    for v in pos.chunks_exact(3) {
        let x = n[0] * v[0] as f64 + n[1] * v[1] as f64 + n[2] * v[2] as f64 - d0;
        dmin = if x.is_nan() || dmin.is_nan() { f64::NAN } else { dmin.min(x) };
    }
    if dmin > -0.01 {
        return Err("nothing below this region to cut through".into());
    }
    // за контуром воздух — стенки инструмента чуть наружу, чтобы не легли
    // в стенки тела (иначе булева оставляет плёнку нулевой толщины)
    let widen = crate::face::patch_air_widen(&pos, &patch.tris, n, 0.01);
    let prism = crate::face::prism_range_moved(&pos, &patch.tris, n, dmin - 1.0, 1.0, &widen);
    // булева вернула пустоту — вырез убрал бы всё тело (целая грань куба)
    let (mut r, _) = apply_solid_r(d, prism, "cut", false)
        .map_err(|e| if e == "the result is empty" { "cut through would remove the whole body".to_string() } else { e })?;
    let g = |r: &[(&'static str, Json)], key: &str| r.iter().find(|(n, _)| *n == key).map(|(_, v)| num(Some(v))).unwrap_or(0.0);
    if !(g(&r, "volume_change_mm3") < 0.0) {
        drop_last(d);
        return Err("cut through removed nothing here".into());
    }
    if d.mesh.is_empty() || mesh_volume(&d.mesh).abs() < 1e-3 {
        // вырез съел всё тело (область — вся грань с отверстиями или целая
        // грань куба; булева может оставить и сплющенный остаток нулевого
        // объёма): не наш случай
        drop_last(d);
        return Err("cut through would remove the whole body".into());
    }
    if g(&r, "open_edges") != 0.0 || g(&r, "nonmanifold_edges") != 0.0 {
        drop_last(d);
        return Err("cut through did not close the body here".into());
    }
    r.retain(|(k, _)| *k != "solid_volume_mm3");
    drop_air_guides(d, &pos);
    let lines = Doc::len_of(&d.guides) as f64;
    for e in r.iter_mut() {
        if e.0 == "lines" {
            e.1 = Json::Num(lines);
        }
    }
    let mut res = vec![("face_area_mm2", Json::Num(fixed(area, 3)))];
    res.extend(r);
    Ok(Json::obj(res))
}

fn newell(l: &[V3]) -> V3 {
    let mut w = [0.0f64; 3];
    for i in 0..l.len() {
        let (p, q) = (l[i], l[(i + 1) % l.len()]);
        w[0] += (p[1] - q[1]) * (p[2] + q[2]);
        w[1] += (p[2] - q[2]) * (p[0] + q[0]);
        w[2] += (p[0] - q[0]) * (p[1] + q[1]);
    }
    w
}

/// zcCutThrough: контур врезается в параллельную обратную грань, обе
/// области убираются, между контурами — стенки «молнией»
fn cut_through_surgery(d: &mut Doc, tri: usize) -> Result<Json, String> {
    use crate::solids::{adds, normalize, tri_normal};
    let pos = d.mesh.clone();
    let gs = guides_vec(d);
    let patch_top = crate::face::face_patch_at(&pos, &gs, tri);
    let area = crate::face::patch_area(&pos, &patch_top.tris);
    let n = normalize(tri_normal(&pos, tri));
    let mut top = crate::face::patch_outline_loop(&pos, &patch_top.tris).ok_or("the face region must have one outline without holes")?;
    if dot(newell(&top), n) < 0.0 {
        top.reverse();
    }
    let mut c = [0.0f64; 3];
    for q in &top {
        c = add_v(c, *q);
    }
    let c = scale_v(c, 1.0 / top.len() as f64);
    // толщина: ближайшая грань ниже по -n
    let origin = adds(c, n, -1e-3);
    let dir = [-n[0], -n[1], -n[2]];
    let (mut depth, mut exit) = (f64::INFINITY, None);
    for (t, w) in pos.chunks_exact(9).enumerate() {
        let f = |o: usize| [w[o] as f64, w[o + 1] as f64, w[o + 2] as f64];
        let Some(tt) = crate::face::ray_tri(origin, dir, f(0), f(3), f(6)) else { continue };
        let hit = [dir[0] * tt + origin[0], dir[1] * tt + origin[1], dir[2] * tt + origin[2]];
        let dd = length(sub(hit, c));
        if dd > 1e-3 && dd < depth {
            depth = dd;
            exit = Some(t);
        }
    }
    let exit = exit.ok_or("nothing below this region to cut through")?;
    if dot(tri_normal(&pos, exit), n) > -0.999 {
        return Err("the opposite face is not parallel to this one".into());
    }
    let bot: Vec<V3> = top.iter().map(|q| adds(*q, n, -depth)).collect();
    {
        let test = crate::xform::FaceTester::new(&pos);
        for i in 0..bot.len() {
            let (pa, pb) = (bot[i], bot[(i + 1) % bot.len()]);
            let mid = [pa[0] + (pb[0] - pa[0]) * 0.5, pa[1] + (pb[1] - pa[1]) * 0.5, pa[2] + (pb[2] - pa[2]) * 0.5];
            if !test.test(pa) || !test.test(mid) {
                return Err("the opposite face does not cover the whole outline".into());
            }
        }
    }
    let v0 = mesh_volume(&pos);
    let snap = d.snap();
    d.push_undo(snap);
    let mut gs2 = gs;
    let mut chords = Vec::new();
    for i in 0..bot.len() {
        let (pa, pb) = (bot[i], bot[(i + 1) % bot.len()]);
        if crate::solids::dist(pa, pb) < 1e-6 {
            continue;
        }
        crate::sketch::add_guide(&mut gs2, pa, pb, true, 0.0);
        chords.push((pa, pb));
    }
    set_guides(d, &gs2);
    split_seq(d, &chords, 3);
    cleanup(d);
    let pos = d.mesh.clone();
    let nneg = [-n[0], -n[1], -n[2]];
    let tb = crate::solids::face_at(&pos, adds(c, n, -depth), Some(nneg));
    let tt = crate::solids::face_at(&pos, c, Some(n));
    let (Some(tb), Some(tt)) = (tb, tt) else {
        drop_last(d);
        return Err("could not find the regions after cutting the outline".into());
    };
    let p_top = crate::face::face_patch_at(&pos, &gs2, tt);
    let p_bot = crate::face::face_patch_at(&pos, &gs2, tb);
    let (Some(mut loop_t), Some(mut loop_b)) =
        (crate::face::patch_outline_loop(&pos, &p_top.tris), crate::face::patch_outline_loop(&pos, &p_bot.tris))
    else {
        drop_last(d);
        return Err("the outline on the opposite face did not close".into());
    };
    if dot(newell(&loop_t), n) < 0.0 {
        loop_t.reverse();
    }
    if dot(newell(&loop_b), n) < 0.0 {
        loop_b.reverse();
    }
    let lt = loop_t.len();
    let mut cum = vec![0.0f64];
    for i in 0..lt {
        cum.push(cum[i] + crate::solids::dist(loop_t[i], loop_t[(i + 1) % lt]));
    }
    let per = cum[lt];
    let param = |pp: V3| -> f64 {
        let qq = adds(pp, n, dot(n, sub(loop_t[0], pp)));
        let (mut best, mut bd) = (0.0f64, f64::INFINITY);
        for i in 0..lt {
            let (a, b) = (loop_t[i], loop_t[(i + 1) % lt]);
            let ab = sub(b, a);
            let l2 = dot(ab, ab);
            if l2 < 1e-12 {
                continue;
            }
            let t = 0f64.max(1f64.min(dot(sub(qq, a), ab) / l2));
            let dd = crate::solids::dist(adds(a, ab, t), qq);
            if dd < bd {
                bd = dd;
                best = cum[i] + t * l2.sqrt();
            }
        }
        best % per
    };
    let s_t: Vec<(V3, f64)> = loop_t.iter().enumerate().map(|(i, &q)| (q, cum[i])).collect();
    let s_b: Vec<(V3, f64)> = loop_b.iter().map(|&q| (q, param(q))).collect();
    let mut b0 = 0;
    for j in 1..s_b.len() {
        let dj = s_b[j].1.min(per - s_b[j].1);
        let db = s_b[b0].1.min(per - s_b[b0].1);
        if dj < db {
            b0 = j;
        }
    }
    let mut b2: Vec<(V3, f64)> = s_b[b0..]
        .iter()
        .chain(s_b[..b0].iter())
        .enumerate()
        .map(|(k, x)| (x.0, if k == 0 && x.1 > per / 2.0 { x.1 - per } else { x.1 }))
        .collect();
    for k in 1..b2.len() {
        if b2[k].1 < b2[k - 1].1 - per / 2.0 {
            b2[k].1 += per;
        }
    }
    let mut t2 = s_t.clone();
    t2.push((s_t[0].0, per));
    b2.push((b2[0].0, b2[0].1 + per));
    let drop: std::collections::HashSet<usize> = p_top.tris.iter().chain(p_bot.tris.iter()).copied().collect();
    let mut out: Vec<f64> = Vec::new();
    for t in 0..pos.len() / 9 {
        if !drop.contains(&t) {
            out.extend(pos[t * 9..t * 9 + 9].iter().map(|&x| x as f64));
        }
    }
    let mut walls: Vec<[V3; 3]> = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < t2.len() - 1 || j < b2.len() - 1 {
        let next_t = if i < t2.len() - 1 { t2[i + 1].1 } else { f64::INFINITY };
        let next_b = if j < b2.len() - 1 { b2[j + 1].1 } else { f64::INFINITY };
        if next_t <= next_b {
            walls.push([t2[i].0, t2[i + 1].0, b2[j].0]);
            i += 1;
        } else {
            walls.push([t2[i].0, b2[j + 1].0, b2[j].0]);
            j += 1;
        }
    }
    let w0 = walls[0];
    let wn = cross(sub(w0[1], w0[0]), sub(w0[2], w0[0]));
    let mid = scale_v(add_v(add_v(w0[0], w0[1]), w0[2]), 1.0 / 3.0);
    let mut to_axis = sub(c, mid);
    to_axis = adds(to_axis, n, -dot(to_axis, n));
    let flip = dot(wn, to_axis) < 0.0;
    for [pa, pb, pc] in walls {
        let tri = if flip { [pa, pc, pb] } else { [pa, pb, pc] };
        for v in tri {
            out.extend_from_slice(&v);
        }
    }
    d.mesh = out.iter().map(|&x| x as f32).collect();
    cleanup(d);
    let dv = mesh_volume(&d.mesh) - v0;
    if dv >= 0.0 || zc_core::open_edge_count(&d.mesh) > 0 {
        drop_last(d);
        return Err("cut through did not close the body here".into());
    }
    let mut res = vec![
        ("face_area_mm2", Json::Num(fixed(area, 3))),
        ("depth_mm", Json::Num(fixed(depth, 3))),
        ("volume_change_mm3", Json::Num(fixed(dv, 3))),
    ];
    res.extend(summary(d));
    Ok(Json::obj(res))
}

// ---------------- текст на грани ----------------

/// wrap: {axis_point, axis} — точка и направление оси
fn wrap_args(w: Option<&Json>) -> Result<(V3, V3), String> {
    let w = w.filter(|w| matches!(w, Json::Obj(_) | Json::Arr(_)) && truthy(Some(w))).ok_or("wrap must be {axis_point, axis}")?;
    let a0 = v3_of(w.get("axis_point").unwrap_or(&Json::Null), "wrap.axis_point")?;
    let ax = match w.get("axis") {
        None | Some(Json::Null) => [0.0, 0.0, 1.0],
        Some(q) => v3_of(q, "wrap.axis")?,
    };
    Ok((a0, ax))
}

/// zcTextureSurface: дробление и сдвиг вершин по нормали (шаг истории)
fn texture_surface(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let out = crate::texture::texture_surface(&d.mesh, a)?;
    let v0 = mesh_volume(&d.mesh);
    let snap = d.snap();
    d.push_undo(snap);
    d.mesh = out.mesh;
    let mut r = out.info;
    r.push(("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3))));
    r.extend(summary(d));
    Ok(Json::obj(r))
}

/// String(x) у аргумента-строки (null/undefined — None)
fn js_str_of(v: Option<&Json>) -> Option<String> {
    match v {
        None | Some(Json::Null) => None,
        Some(Json::Str(s)) => Some(s.clone()),
        Some(Json::Num(n)) => Some(crate::export::js_num_str(*n)),
        Some(Json::Bool(b)) => Some(b.to_string()),
        Some(x) => Some(x.dump()),
    }
}

/// patternBuild + zcAddPattern: узор полосой на плоскости, по цилиндру или проекцией
fn add_pattern(d: &mut Doc, a: &Json) -> Result<Json, String> {
    use crate::solids::adds;
    use crate::pattern as pt;
    let kind = if truthy(a.get("kind")) { js_str_of(a.get("kind")).unwrap_or_default() } else { String::new() };
    let c = v3_arg(a, "center")?;
    let n0 = v3_arg(a, "normal")?;
    if length(n0) < 1e-9 {
        return Err("normal must not be zero".into());
    }
    let n = crate::solids::normalize(n0);
    let knurl = kind == "knurl";
    let l = num(a.get("length"));
    let h = num(a.get("height"));
    let cell = num(a.get("cell"));
    let dep0 = num(a.get("depth"));
    // snapMM(+a.depth || 0)
    let dp = js_round((if dep0.is_nan() || dep0 == 0.0 { 0.0 } else { dep0 }) / 0.1) * 0.1;
    let null = |k: &str| matches!(a.get(k), None | Some(Json::Null));
    let line = if knurl && null("line") { cell / 4.0 } else { num(a.get("line")) };
    let ring = truthy(a.get("ring"));
    if !((ring || l >= 2.0) && h >= 2.0) {
        return Err("length and height must be at least 2 mm".into());
    }
    if !(cell >= 1.0) {
        return Err("cell must be at least 1 mm".into());
    }
    if !knurl && !(line >= 0.4 && line < cell) {
        return Err("line must be 0.4 mm … less than cell".into());
    }
    if kind == "meander" && line > 2.0 * cell * 0.9 {
        return Err("meander: line must be thinner than 1.8 × cell".into());
    }
    if dp == 0.0 {
        return Err("depth: + raised or − engraved".into());
    }
    if knurl && dp < 0.0 {
        return Err("knurl is raised only: depth must be +".into());
    }
    let tilt = match a.get("tilt") {
        None | Some(Json::Null) => None,
        Some(Json::Str(t)) if ["random", "down", "up", "left", "right"].contains(&t.as_str()) => Some(t.clone()),
        Some(_) => return Err("tilt must be random, down, up, left or right".into()),
    };
    if tilt.is_some() && kind != "honeycomb_relief" {
        return Err("tilt works with honeycomb_relief".into());
    }
    let project = truthy(a.get("project"));
    if !null("wrap") && project {
        return Err("give wrap or project, not both".into());
    }
    let mode = if !null("wrap") { "wrap" } else if project { "project" } else { "plane" };
    let fill = js_str_of(a.get("fill")).unwrap_or_else(|| "walls".into());
    if fill != "walls" && fill != "cells" {
        return Err("fill must be walls or cells".into());
    }
    if fill == "cells" && kind != "honeycomb" {
        return Err("fill cells works with honeycomb".into());
    }
    let (mut lr, mut cell_r) = (l, cell);
    if ring {
        if mode != "wrap" {
            return Err("ring needs wrap (a round wall)".into());
        }
        if kind == "meander" || kind == "triskele" || kind == "symbol" || knurl {
            return Err("ring works with honeycomb and honeycomb_relief".into());
        }
        let w = a.get("wrap").cloned().unwrap_or(Json::Null);
        let a0 = v3_of(w.get("axis_point").unwrap_or(&Json::Null), "wrap.axis_point")?;
        let ax = match w.get("axis") {
            None | Some(Json::Null) => [0.0, 0.0, 1.0],
            Some(q) => crate::solids::normalize(v3_of(q, "wrap.axis")?),
        };
        let mut wv = sub(c, a0);
        wv = adds(wv, ax, -dot(wv, ax));
        lr = 2.0 * std::f64::consts::PI * length(wv);
        let k = js_round(lr / cell);
        cell_r = lr / if k > 3.0 { k } else { 3.0 };
    }
    let num_opt = |k: &str| if null(k) { None } else { Some(num(a.get(k))) };
    let opt = pt::Opt {
        ring,
        fill: fill.clone(),
        angle: num_opt("angle"),
        style: js_str_of(a.get("style")),
        turns: num_opt("turns"),
        tilt: tilt.clone(),
        symbol: if truthy(a.get("symbol")) { js_str_of(a.get("symbol")).unwrap_or_default() } else { String::new() },
        spin: js_str_of(a.get("spin")),
    };
    let seed = if null("seed") { 1.0 } else { num(a.get("seed")) };
    let pf = pt::field(&kind, lr, h, cell_r, line, seed, &opt)?;
    let above = if dp > 0.0 { dp } else { 1.0 };
    let below = if dp > 0.0 { 0.5 } else { -dp };
    let rotate = {
        let r = num(a.get("rotate"));
        if r.is_nan() || r == 0.0 { 0.0 } else { r }
    };
    let mut m = match mode {
        "plane" => {
            let (u, v) = crate::text::basis(n);
            let p0 = adds(adds(c, u, -lr / 2.0), v, -h / 2.0);
            crate::textsurf::Mapped::plane(u, v, p0)
        }
        "wrap" => {
            let (a0, ax) = wrap_args(a.get("wrap"))?;
            crate::textsurf::wrap_mapper_band(c, n, lr, h, a0, ax, if ring { 2 } else { 1 })?
        }
        _ => {
            let only = if null("onto_point") { None } else { Some(pt::smooth_region_at(&d.mesh, v3_arg(a, "onto_point")?)?) };
            crate::textsurf::project_mapper_only(c, n, lr, h, rotate, &d.mesh, only.as_ref())?
        }
    };
    let g = if knurl { (cell / 8.0).min(0.25) } else { (line / 2.5).min(0.5) };
    let mg = line * 0.75;
    let skip = mode == "project" && truthy(a.get("skip_missing"));
    let top = |x: f64, y: f64| if dp > 0.0 { pf.height_at(x, y, above) } else { above };
    let fval = |x: f64, y: f64| pf.f(x, y);
    let flat0 = {
        let mut outside = |x: f64, y: f64| {
            let (xc, yc) = (x - l / 2.0, y - h / 2.0);
            !m.hits(xc, yc) || !m.hits(xc + mg, yc) || !m.hits(xc - mg, yc) || !m.hits(xc, yc + mg) || !m.hits(xc, yc - mg)
        };
        let oa: Option<&mut dyn FnMut(f64, f64) -> bool> = if skip { Some(&mut outside) } else { None };
        pt::solid(lr, h, g, &fval, &top, below, oa, ring, pf.frame)
    };
    let flat: Vec<[V3; 3]> = flat0.iter().map(|t| t.map(|p| adds(adds(adds(m.p0, m.u, p[0]), m.v, p[1]), n, p[2]))).collect();
    if flat.is_empty() {
        return Err("the pattern is empty — make the band bigger or the line thicker".into());
    }
    let tris = m.map_all(&flat)?;
    let mut info: Vec<(&'static str, Json)> = vec![("pattern", Json::Str(kind.clone()))];
    if knurl {
        let style = if truthy(a.get("style")) { a.get("style").cloned().unwrap_or(Json::Null) } else { Json::str("diamond") };
        let is = |s: &str| matches!(&style, Json::Str(x) if x == s);
        let not_cross = !is("cross");
        let ang = if null("angle") { if is("diamond") { 30.0 } else { 0.0 } } else { num(a.get("angle")) };
        info.push(("style", style.clone()));
        if not_cross {
            info.push(("angle_deg", Json::Num(ang)));
        }
    } else {
        info.push(("fill", Json::Str(fill)));
    }
    info.push(("tool_triangles", Json::Num(flat.len() as f64)));
    if ring {
        info.push(("ring", Json::Bool(true)));
        info.push(("cell_used_mm", Json::Num(fixed(cell_r, 4))));
        info.push(("cells_around", Json::Num(js_round(lr / cell_r))));
    }
    info.extend(m.info.iter().map(|(k, x)| (*k, Json::Num(*x))));
    let (r, _) = apply_solid(d, tris, if dp < 0.0 { "cut" } else { "join" })?;
    let dv = r.iter().find(|(k, _)| *k == "volume_change_mm3").map(|(_, v)| num(Some(v))).unwrap_or(0.0);
    if dv.abs() < 1e-6 {
        drop_last(d);
        return Err("the pattern could not be placed here".into());
    }
    info.extend(r);
    Ok(Json::obj(info))
}

/// zcTextOnSurface: тело букв (все или только cells) на поверхность и в модель
#[allow(clippy::too_many_arguments)]
fn text_on_surface(d: &mut Doc, m: &mut crate::textsurf::Mapped, n: V3, st: &str, h: f64, dep: f64, width: f64,
                   cells: Option<&crate::text::Cells>) -> Result<Vec<(&'static str, Json)>, String> {
    let above = if dep > 0.0 { dep } else { 1.0 };
    let below = if dep > 0.0 { 0.5 } else { -dep };
    let flat = match cells {
        Some(c) => crate::textsurf::text_solid_cells(m.p0, m.u, m.v, n, c, h, above, below),
        None => crate::textsurf::text_solid_flat(m.p0, m.u, m.v, n, st, h, above, below),
    };
    let mapped = m.map_all(&flat)?;
    let (r, _) = apply_solid(d, mapped, if dep < 0.0 { "cut" } else { "join" })?;
    let dv = r.iter().find(|(k, _)| *k == "volume_change_mm3").map(|(_, v)| num(Some(v))).unwrap_or(0.0);
    if dv.abs() < 1e-6 {
        drop_last(d);
        return Err("text could not be placed here".into());
    }
    let mut res = Vec::new();
    if let Some(np) = m.points() {
        res.push(("projected_points", Json::Num(np as f64)));
    }
    res.extend(m.info.iter().map(|(k, x)| (*k, Json::Num(*x))));
    res.push(("text_width_mm", Json::Num(fixed(width, 3))));
    res.extend(r);
    Ok(res)
}

/// zcExtrudeText: буква (или вся строка) чертёжного текста на кривой — выдавить/вдавить
fn extrude_text(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let dist = js_round(num(a.get("distance")) / 0.1) * 0.1;
    if !dist.is_finite() || dist.abs() < 0.05 {
        return Err("distance must be a number of mm (+ raised, − engraved)".into());
    }
    let sks = if let Json::Arr(l) = &d.sketches { l.clone() } else { Vec::new() };
    if sks.is_empty() {
        return Err("no text sketch — draw one with add_text, depth 0 and wrap or project".into());
    }
    let p = v3_arg(a, "point")?;
    let whole = truthy(a.get("whole"));
    for i in (0..sks.len()).rev() {
        let sk = &sks[i];
        let v3 = |k: &str| -> V3 {
            match sk.get(k) {
                Some(Json::Arr(v)) => [num(v.first()), num(v.get(1)), num(v.get(2))],
                _ => [f64::NAN; 3],
            }
        };
        let c = v3("center");
        let n = crate::solids::normalize(v3("normal"));
        let st = sk.get("text").and_then(Json::as_str).unwrap_or("").to_string();
        let h = num(sk.get("height"));
        let Ok((_, adv)) = crate::text::layout(&st) else { continue };
        let width = (adv - 1) as f64 * (h / 7.0);
        let mode = sk.get("mode").and_then(Json::as_str).unwrap_or("");
        let made = if mode == "wrap" {
            wrap_args(sk.get("wrap")).and_then(|(a0, ax)| crate::textsurf::wrap_mapper(c, n, width, h, a0, ax))
        } else {
            let r = num(sk.get("rotate"));
            crate::textsurf::project_mapper(c, n, width, h, if r.is_nan() { 0.0 } else { r }, &d.mesh)
        };
        let Ok(mut m) = made else { continue };
        let (px, py, depth) = m.plan(p);
        if !(depth.abs() < 1.5) {
            continue;
        }
        let s = h / 14.0;
        let (w0, h0) = (-width / 2.0, -h / 2.0);
        let (gx, gy) = (((px - w0) / s).floor() as i64, ((py - h0) / s).floor() as i64);
        let cells = crate::text::cells_fine(&st);
        let pick = if whole {
            Some(cells)
        } else {
            let mut found = None;
            for (dx, dy) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                if cells.has(gx + dx, gy + dy) {
                    found = crate::text::letter_group_list(&cells).into_iter().find(|g| g.has(gx + dx, gy + dy));
                    break;
                }
            }
            found
        };
        let Some(pick) = pick else { continue };
        // zcTextOnSurface строит отображатель заново
        let mut m2 = if mode == "wrap" {
            let (a0, ax) = wrap_args(sk.get("wrap"))?;
            crate::textsurf::wrap_mapper(c, n, width, h, a0, ax)?
        } else {
            let r = num(sk.get("rotate"));
            crate::textsurf::project_mapper(c, n, width, h, if r.is_nan() { 0.0 } else { r }, &d.mesh)?
        };
        let r = text_on_surface(d, &mut m2, n, &st, h, dist, width, Some(&pick))?;
        let mut res = vec![("sketch", Json::Num(i as f64)), ("cells", Json::Num(pick.len() as f64)), ("whole", Json::Bool(whole))];
        res.extend(r);
        return Ok(Json::obj(res));
    }
    Err("the point is not on a letter of a text sketch".into())
}

fn add_text(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let n = v3_arg(a, "normal")?;
    if length(n) < 1e-9 {
        return Err("normal must not be zero".into());
    }
    let n = crate::solids::normalize(n);
    let c = v3_arg(a, "center")?;
    let raw = match a.get("text") {
        Some(Json::Str(t)) => t.clone(),
        Some(v) if truthy(Some(v)) => match v {
            Json::Num(_) => v.dump(),
            Json::Bool(_) => "true".into(),
            _ => return Err("text must be a string".into()),
        },
        _ => String::new(),
    };
    let sp = match a.get("spacing") {
        None | Some(Json::Null) => "mono".to_string(),
        Some(Json::Str(t)) => t.clone(),
        Some(v) => v.dump(),
    };
    if sp != "mono" && sp != "proportional" {
        return Err("spacing must be \"mono\" or \"proportional\"".into());
    }
    let st = if sp == "proportional" { "{PROP}".to_string() } else { String::new() } + &raw.to_uppercase();
    crate::text::layout(&st)?; // неизвестный {знак} — ошибка с именами известных
    if !crate::text::has_ink(&st) {
        return Err("no printable letters (A–Z, 0–9) or {symbols}".into());
    }
    let h0 = num(a.get("height"));
    let h = 3f64.max(if h0 == 0.0 || h0.is_nan() { 10.0 } else { h0 });
    let d0 = num(a.get("depth"));
    // глубина — до 0.01 мм (было 0.1: вкладка 0.84 становилась 0.8)
    let dep = js_round((if d0.is_nan() { 0.0 } else { d0 }) / 0.01) * 0.01;
    let has = |k: &str| !matches!(a.get(k), None | Some(Json::Null));
    if has("wrap") && truthy(a.get("project")) {
        return Err("give wrap or project, not both".into());
    }
    let rot = if has("rotate") { num(a.get("rotate")) } else { 0.0 };
    if !rot.is_finite() {
        return Err("rotate must be a number of degrees".into());
    }
    if rot != 0.0 && !truthy(a.get("project")) {
        return Err("rotate works with project for now".into());
    }
    let (items, adv) = crate::text::layout(&st)?;
    let width = (adv - 1) as f64 * (h / 7.0);
    let project = truthy(a.get("project"));
    if has("wrap") || project {
        if dep == 0.0 && crate::text::has_symbols(&st) {
            return Err("symbols need depth + or − (the outline sketch is for letters for now)".into());
        }
        let mut m = if has("wrap") {
            let (a0, ax) = wrap_args(a.get("wrap"))?;
            crate::textsurf::wrap_mapper(c, n, width, h, a0, ax)?
        } else {
            crate::textsurf::project_mapper(c, n, width, h, rot, &d.mesh)?
        };
        let info: Vec<(&'static str, Json)> = m.info.iter().map(|(k, x)| (*k, Json::Num(*x))).collect();
        if dep == 0.0 {
            // zcTextOutline: контур букв линиями по поверхности, объёма нет
            let s = h / 14.0;
            let cells = crate::text::cells_fine(&st);
            let mut segs: Vec<[V3; 3]> = Vec::new();
            for (x0, y0, x1, y1) in crate::text::cell_runs(&cells) {
                let pa = crate::text::cell_pt(m.p0, m.u, m.v, s, x0, y0);
                let pb = crate::text::cell_pt(m.p0, m.u, m.v, s, x1, y1);
                let k = 1f64.max((crate::solids::dist(pa, pb) / 0.6).ceil()) as usize;
                let lerp = |t: f64| [pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t, pa[2] + (pb[2] - pa[2]) * t];
                for i in 0..k {
                    let (t0, t1) = (i as f64 / k as f64, (i + 1) as f64 / k as f64);
                    segs.push([lerp(t0), lerp(t1), lerp(t1)]);
                }
            }
            let mapped = m.map_all(&segs)?;
            let snap = d.snap();
            d.push_undo(snap);
            let mut gs = guides_vec(d);
            for t in &mapped {
                crate::sketch::add_guide(&mut gs, t[0], t[1], true, 0.0);
            }
            set_guides(d, &gs);
            let r6 = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(fixed(x, 6))).collect());
            let sk = Json::obj(vec![
                ("mode", Json::str(if project { "project" } else { "wrap" })),
                ("center", r6(c)),
                ("normal", r6(n)),
                ("text", Json::Str(st.clone())),
                ("height", Json::Num(h)),
                ("rotate", Json::Num(if project { rot } else { 0.0 })),
                ("wrap", if project { Json::Null } else { a.get("wrap").cloned().unwrap_or(Json::Null) }),
            ]);
            let mut list = if let Json::Arr(l) = &d.sketches { l.clone() } else { Vec::new() };
            list.push(sk);
            let idx = list.len() - 1;
            d.sketches = Json::Arr(list);
            let mut res = vec![
                ("sketch", Json::Num(idx as f64)),
                ("outline_segments", Json::Num(mapped.len() as f64)),
                ("letters", Json::Num(crate::text::letter_groups(&cells) as f64)),
            ];
            res.extend(info);
            res.extend(summary(d));
            return Ok(Json::obj(res));
        }
        return text_on_surface(d, &mut m, n, &st, h, dep, width, None).map(Json::obj);
    }
    if crate::solids::face_at(&d.mesh, c, Some(n)).is_none() {
        return Err("no face with this normal at the centre point".into());
    }
    if crate::text::has_symbols(&st) {
        if dep == 0.0 {
            return Err("text could not be placed here".into());
        }
        // строка целиком (буквы + штрихи знаков) — одной булевой
        let v0 = mesh_volume(&d.mesh);
        let u0 = d.pushes;
        let (u, v) = crate::text::basis(n);
        let p0 = crate::solids::adds(crate::solids::adds(c, u, -width / 2.0), v, -h / 2.0);
        let above = if dep > 0.0 { dep } else { 1.0 };
        let below = if dep > 0.0 { 0.5 } else { -dep };
        let tris = crate::textsurf::text_solid_flat(p0, u, v, n, &st, h, above, below);
        let _ = apply_solid(d, tris, if dep < 0.0 { "cut" } else { "join" });
        if d.pushes == u0 || (mesh_volume(&d.mesh) - v0).abs() < 1e-6 {
            return Err("text could not be placed here".into());
        }
        let syms: Vec<Json> = items.iter().filter_map(|it| it.sym.clone().map(Json::Str)).collect();
        let mut res = vec![
            ("text_width_mm", Json::Num(fixed(width, 3))),
            ("symbols", Json::Arr(syms)),
            ("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3))),
        ];
        res.extend(summary(d));
        return Ok(Json::obj(res));
    }
    let v0 = mesh_volume(&d.mesh);
    let u0 = d.pushes;
    // txLeftFromAnchor: левый нижний угол первой буквы
    let (u, v) = crate::text::basis(n);
    let p0 = {
        let q = crate::solids::adds(c, u, -width / 2.0);
        crate::solids::adds(q, v, -h / 2.0)
    };
    // placeTextAt
    let s = h / 14.0;
    let cells = crate::text::cells_fine(&st);
    if cells.len() > 0 {
        let snap = d.snap();
        d.push_undo(snap);
        let carve = |d: &mut Doc| {
            let segs = crate::text::outline_segs(&cells, p0, u, v, s);
            let mut gs = guides_vec(d);
            for (pa, pb) in &segs {
                crate::sketch::add_guide(&mut gs, *pa, *pb, true, 0.0);
            }
            set_guides(d, &gs);
            let lock = d.lock();
            zc_core::text_carve(&d.mesh, &segs, &lock)
        };
        if dep == 0.0 {
            if let Some(m) = carve(d) {
                d.mesh = m;
            }
        } else {
            let above = if dep > 0.0 { dep } else { 1.0 };
            let below = if dep > 0.0 { 0.5 } else { -dep };
            let letters = crate::text::build_solid(p0, u, v, n, &cells, s, above, below);
            if dep > 0.0 {
                // Буквы объединяются с телом булевой; контур — только линиями
                // (часть записи истории), в сетку он не врезается: линию
                // основания проводит сама булева, а врезка клала на грань
                // точки вне сетки 0.001 мм в долях микрона от округлённых
                // стенок букв. До захода 70 оболочки букв просто дописывались
                // в сетку, вросшими на 0.5 мм: тело замкнуто, но пересекает
                // само себя (600…1500 проколов), и следующая булева (зеркало,
                // отверстие) на таком входе разбивала грани букв с обратным
                // обходом — плёнка, до 36 загибов (cylinder --seed 9
                // --first 14). И объём был с вросшей частью: на 0.5 мм больше
                let segs = crate::text::outline_segs(&cells, p0, u, v, s);
                let mut gs = guides_vec(d);
                for (pa, pb) in &segs {
                    crate::sketch::add_guide(&mut gs, *pa, *pb, true, 0.0);
                }
                set_guides(d, &gs);
                let body: Vec<f64> = d.mesh.iter().map(|&x| x as f64).collect();
                let tool: Vec<f64> = letters.iter().flat_map(|t| t.iter().flat_map(|vv| [q3(vv[0]), q3(vv[1]), q3(vv[2])])).collect();
                // булева не удалась — операция отменяется целиком, с врезкой
                // контура (как catch → undo(true) у placeTextAt)
                let joined = zc_core::bool_auto(&body, &tool, zc_core::Op::Union)
                    .map_err(|_| "could not triangulate an intersected triangle".to_string())
                    .and_then(|(out, used)| bool_finish_local(&out, &d.mesh, &tool, &d.lock()).map(|m| (m, used)).map_err(|_| "the repair after the boolean failed".to_string()));
                match joined {
                    Ok((m, used)) => {
                        d.mesh = m;
                        d.last_bool = used;
                    }
                    Err(e) => {
                        drop_last(d);
                        d.pushes -= 1;
                        return Err(e);
                    }
                }
            } else {
                let body = crate::face::tris_of(&d.mesh);
                // csgSubtract: точная булева, отказала — запасной BSP. Точную
                // вкладка считает в потоке (lastBoolPath не трогает), BSP — на
                // странице через csgSubtract, и ответ получает boolean: 'bsp'
                let (res, path) = crate::bsp::csg(&body, &letters, zc_core::Op::Subtract);
                if path == "bsp" {
                    d.last_bool = path;
                }
                // textEngraveFinish
                let mut out = Vec::new();
                crate::face::q_tris(&res, &mut out);
                d.mesh = out;
                cleanup(d);
                if zc_core::open_edge_count(&d.mesh) > 0 || zc_core::non_manifold_edge_count(&d.mesh) > 0 {
                    for _ in 0..80 {
                        let len0 = d.mesh.len();
                        cleanup(d);
                        if let Some(m) = zc_core::heal_coplanar_overlaps(&d.mesh) {
                            d.mesh = m;
                        }
                        if let Some(m) = zc_core::heal_t_junctions(&d.mesh) {
                            d.mesh = m;
                        }
                        if d.mesh.len() == len0 {
                            break;
                        }
                    }
                    if let Some(m) = zc_core::heal_cracks(&d.mesh) {
                        d.mesh = m;
                    }
                    if let Some(m) = zc_core::remove_inverted_shells(&d.mesh) {
                        d.mesh = m;
                    }
                }
                // tidyAfterBool
                if let Some(t) = zc_core::tidy_after_bool(&d.mesh, &d.lock()) {
                    d.mesh = t;
                }
            }
        }
    }
    if d.pushes == u0 || (dep != 0.0 && (mesh_volume(&d.mesh) - v0).abs() < 1e-6) {
        return Err("text could not be placed here".into());
    }
    let mut res = vec![
        ("letter_area_mm2", Json::Num(fixed(cells.len() as f64 * s * s, 3))),
        ("text_width_mm", Json::Num(fixed(width, 3))),
        ("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3))),
    ];
    res.extend(summary(d));
    Ok(Json::obj(res))
}

// ---------------- фаска по контуру грани ----------------

fn bevel_outline(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let size = num(a.get("size"));
    if !(size >= 0.1) {
        return Err("size must be at least 0.1 mm".into());
    }
    let s0 = if matches!(a.get("segments"), None | Some(Json::Null)) { 1.0 } else { num(a.get("segments")) };
    let segs = 1f64.max(32f64.min(js_round(s0)));
    if segs.is_nan() {
        return Err("segments must be a number".into());
    }
    let segs = segs as usize;
    let p = v3_arg(a, "point")?;
    let nn = if truthy(a.get("normal")) { Some(crate::solids::normalize(v3_arg(a, "normal")?)) } else { None };
    let t = crate::solids::face_at(&d.mesh, p, nn).ok_or("no face at this point")?;
    let which = if truthy(a.get("outlines")) { str_arg(a, "outlines").unwrap_or_default() } else { "outer".into() };
    if !["outer", "holes", "all"].contains(&which.as_str()) {
        return Err("outlines must be outer, holes or all".into());
    }
    let rounds = outline_round_surfs(d, t, size, segs);
    // bevelFaceOutlines
    let mut r: Option<Vec<(&'static str, Json)>> = None;
    if which == "outer" {
        match bevel_face_loop(d, t, size, segs) {
            Ok(x) => r = Some(x),
            Err(e) => {
                if ["sharper", "bigger than", "taller", "no closed outline"].iter().any(|w| e.contains(w)) {
                    return Err(e);
                }
            }
        }
    }
    let r = match r {
        Some(x) => x,
        None => bevel_loops_csg(d, t, size, segs, &which)?,
    };
    for s in rounds {
        remember_surf(d, s);
    }
    let mut res = vec![("kind", Json::str(if segs == 1 { "chamfer" } else { "round" }))];
    for (k, v) in r {
        if !res.iter().any(|(q, _)| *q == k) {
            res.push((k, v));
        }
    }
    for (k, v) in summary(d) {
        match res.iter_mut().find(|(q, _)| *q == k) {
            Some(e) => e.1 = v,
            None => res.push((k, v)),
        }
    }
    Ok(Json::obj(res))
}

/// zcOutlineRoundSurfs: круглые кромки грани до bevel_outline — записанные
/// цилиндры с осью вдоль нормали грани, чья окружность на высоте грани
/// лежит на её краю (не меньше трёх треугольников грани касаются её двумя
/// вершинами). Материал к центру (верх цилиндра) или наружу (край
/// отверстия) — по центрам этих треугольников. Скругление — тор (средняя
/// окружность трубки на size внутрь материала и на size ниже грани),
/// фаска — конус между теми же точками кромки
fn outline_round_surfs(d: &Doc, tri: usize, size: f64, segs: usize) -> Vec<Json> {
    use crate::solids::{normalize, tri_normal};
    let pos = &d.mesh;
    let Some(Json::Arr(list)) = d.get("surfs") else { return Vec::new() };
    let n = normalize(tri_normal(pos, tri));
    let gs = guides_vec(d);
    let patch = crate::face::face_patch_at(pos, &gs, tri).tris;
    let vtx = |u: usize, j: usize| -> V3 { [pos[u * 9 + j * 3] as f64, pos[u * 9 + j * 3 + 1] as f64, pos[u * 9 + j * 3 + 2] as f64] };
    let p0 = vtx(tri, 0);
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    let mut out = Vec::new();
    for s in list {
        if s.get("k").and_then(Json::as_str) != Some("cyl") {
            continue;
        }
        let (c, e) = (v3_nan(s.get("c")), v3_nan(s.get("e")));
        let (r, t0, t1, sag) = (num(s.get("r")), num(s.get("t0")), num(s.get("t1")), num(s.get("sag")));
        let en = dot(e, n);
        if en.abs() < 1.0 - 1e-9 {
            continue;
        }
        let tp = dot(sub(p0, c), e);
        if tp < t0 - 1e-6 || tp > t1 + 1e-6 {
            continue;
        }
        let rad = |w: V3| -> (f64, f64) {
            let tt = dot(w, e);
            (tt, zc_core::js_hypot3(w[0] - tt * e[0], w[1] - tt * e[1], w[2] - tt * e[2]))
        };
        let (mut on, mut inside) = (0usize, 0usize);
        for &u in &patch {
            let mut k = 0;
            for j in 0..3 {
                let (tt, rr) = rad(sub(vtx(u, j), c));
                if (tt - tp).abs() < 0.01 && (rr - r).abs() < sag + 0.01 {
                    k += 1;
                }
            }
            if k >= 2 {
                on += 1;
                let (a, b, cc) = (vtx(u, 0), vtx(u, 1), vtx(u, 2));
                let m = [(a[0] + b[0] + cc[0]) / 3.0, (a[1] + b[1] + cc[1]) / 3.0, (a[2] + b[2] + cc[2]) / 3.0];
                if rad(sub(m, c)).1 < r {
                    inside += 1;
                }
            }
        }
        if on < 3 {
            continue;
        }
        let side = if inside * 2 >= on { -1.0 } else { 1.0 }; // материал к оси — внутрь
        let cc = [c[0] + e[0] * tp, c[1] + e[1] * tp, c[2] + e[2] * tp];
        let down = if en > 0.0 { -1.0 } else { 1.0 }; // «ниже грани» вдоль e
        if segs >= 2 {
            let sg = size * (1.0 - js_cos(std::f64::consts::PI / 4.0 / segs as f64)) * 1.5; // как у тора Ctrl+B
            out.push(Json::obj(vec![("k", Json::str("tor")), ("c", pt(cc)), ("e", pt(e)), ("R", Json::Num(r + side * size)),
                                    ("h", Json::Num(down * size)), ("r", Json::Num(size)), ("sag", Json::Num(sg))]));
        } else {
            let (ta, ra, tb, rb) = (down * size, r, 0.0, r + side * size);
            let (t0, r0, t1, r1) = if ta < tb { (ta, ra, tb, rb) } else { (tb, rb, ta, ra) };
            out.push(Json::obj(vec![("k", Json::str("cone")), ("c", pt(cc)), ("e", pt(e)), ("t0", Json::Num(t0)), ("t1", Json::Num(t1)),
                                    ("r", Json::Num(r0)), ("r2", Json::Num(r1)), ("sag", Json::Num(sag))]));
        }
    }
    out
}

/// zcBevelFaceLoop: внешний контур грани без булевых
fn bevel_face_loop(d: &mut Doc, tri: usize, size: f64, segs: usize) -> Result<Vec<(&'static str, Json)>, String> {
    use crate::bevel::{adds, chain_loops, in_poly, newell, prof};
    use crate::solids::{normalize, tri_normal};
    let pos = d.mesh.clone();
    let n = normalize(tri_normal(&pos, tri));
    let d0 = dot(n, [pos[tri * 9] as f64, pos[tri * 9 + 1] as f64, pos[tri * 9 + 2] as f64]);
    let gs = guides_vec(d);
    let patch = crate::face::face_patch_at(&pos, &gs, tri);
    let kp = |arr: &[f32], o: usize| zc_core::key_of(arr[o] as f64, arr[o + 1] as f64, arr[o + 2] as f64);
    let mut loops = chain_loops(&patch.tris, &pos, None);
    if loops.is_empty() {
        return Err("the face region has no closed outline".into());
    }
    loops.sort_by(|x, y| newell(y, n).abs().partial_cmp(&newell(x, n).abs()).unwrap_or(std::cmp::Ordering::Equal));
    let mut pp = loops[0].clone();
    if newell(&pp, n) < 0.0 {
        pp.reverse();
    }
    let m = pp.len();
    let ins: Vec<Option<V3>> = (0..m)
        .map(|i| {
            let e = sub(pp[(i + 1) % m], pp[i]);
            if length(e) < 1e-9 { None } else { Some(cross(n, normalize(e))) }
        })
        .collect();
    let mut miter = Vec::with_capacity(m);
    for i in 0..m {
        let (mut a, mut b) = (ins[(i + m - 1) % m], ins[i]);
        if a.is_none() {
            a = b;
        }
        if b.is_none() {
            b = a;
        }
        let (Some(a), Some(b)) = (a, b) else { return Err("degenerate outline".into()) };
        let bis = add_v(a, b);
        if length(bis) < 1e-6 {
            return Err("the outline turns back on itself".into());
        }
        let bis = normalize(bis);
        let c = dot(bis, a);
        if c < 0.35 {
            return Err("the outline has a corner sharper than 40° — too sharp to bevel".into());
        }
        miter.push(scale_v(bis, size / c));
    }
    let ii: Vec<V3> = (0..m).map(|i| add_v(pp[i], miter[i])).collect();
    let u = normalize(cross(if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] }, n));
    let v = cross(n, u);
    let to2 = |x: V3| [dot(x, u), dot(x, v)];
    let p2: Vec<[f64; 2]> = pp.iter().map(|&x| to2(x)).collect();
    let i2: Vec<[f64; 2]> = ii.iter().map(|&x| to2(x)).collect();
    let sz = Json::Num(size).dump();
    for i in 0..m {
        if dot(sub(ii[(i + 1) % m], ii[i]), sub(pp[(i + 1) % m], pp[i])) < 0.0 {
            return Err(format!("size {sz} mm is bigger than the rounded corners of the outline"));
        }
    }
    for h in &loops[1..] {
        for q in h {
            if !in_poly(&i2, to2(*q)) {
                return Err(format!("size {sz} mm reaches a hole in the face"));
            }
        }
    }
    let mut outline_keys: std::collections::HashMap<(i64, i64, i64), usize> = std::collections::HashMap::new();
    for (i, q) in pp.iter().enumerate() {
        outline_keys.insert(zc_core::key_of(q[0], q[1], q[2]), i);
    }
    let in_patch: std::collections::HashSet<usize> = patch.tris.iter().copied().collect();
    let mut depth = vec![0.0f64; m];
    // ступенька в стенке ниже фаски (дно выемки у края): хирургия вывернула бы
    // стенку через неё — такой контур делает булева
    let mut low_step = false;
    for t in 0..pos.len() / 9 {
        if in_patch.contains(&t) {
            continue;
        }
        let mut hit = false;
        for j in 0..3 {
            if outline_keys.contains_key(&kp(&pos, t * 9 + j * 3)) {
                hit = true;
            }
        }
        if !hit {
            continue;
        }
        let tn = tri_normal(&pos, t);
        if dot(tn, tn) < 1e-12 {
            continue;
        }
        if dot(tn, n).abs() > 0.02 {
            return Err("the walls along the outline are not perpendicular to the face".into());
        }
        for j in 0..3 {
            let Some(&i) = outline_keys.get(&kp(&pos, t * 9 + j * 3)) else { continue };
            for jj in 0..3 {
                let o = t * 9 + jj * 3;
                let dd = -dot(sub([pos[o] as f64, pos[o + 1] as f64, pos[o + 2] as f64], pp[i]), n);
                if dd > depth[i] {
                    depth[i] = dd;
                }
                if !outline_keys.contains_key(&kp(&pos, o)) && dd < size + 0.05 {
                    low_step = true;
                }
            }
        }
    }
    if depth.iter().any(|&x| x < size + 0.05) {
        return Err(format!("size {sz} mm is taller than the walls along the outline"));
    }
    if low_step {
        return Err("a wall along the outline has a step lower than the bevel".into());
    }
    let v0 = mesh_volume(&pos);
    let snap = d.snap();
    d.push_undo(snap);
    // 1) врезать контур отступа в грань
    let chords: Vec<(V3, V3)> = (0..m).map(|i| (ii[i], ii[(i + 1) % m])).filter(|(x, y)| crate::solids::dist(*x, *y) > 1e-6).collect();
    split_seq(d, &chords, 3);
    cleanup(d);
    let pos = d.mesh.clone();
    // 2) полоса грани между краем и отступом — снять
    let on_plane = |o: usize| (n[0] * pos[o] as f64 + n[1] * pos[o + 1] as f64 + n[2] * pos[o + 2] as f64 - d0).abs() < 0.02;
    let mut strip = std::collections::HashSet::new();
    let mut inner = Vec::new();
    for t in 0..pos.len() / 9 {
        let o = t * 9;
        if !on_plane(o) || !on_plane(o + 3) || !on_plane(o + 6) || dot(tri_normal(&pos, t), n) < 0.99 {
            continue;
        }
        let f = |k: usize| pos[o + k] as f64;
        let c = [(f(0) + f(3) + f(6)) / 3.0, (f(1) + f(4) + f(7)) / 3.0, (f(2) + f(5) + f(8)) / 3.0];
        let c2 = to2(c);
        if !in_poly(&p2, c2) {
            continue;
        }
        if in_poly(&i2, c2) {
            inner.push(t);
        } else {
            strip.insert(t);
        }
    }
    let on_inset = |a: V3, b: V3| -> bool {
        let mid = scale_v(add_v(a, b), 0.5);
        for i in 0..m {
            let (q, ab) = (ii[i], sub(ii[(i + 1) % m], ii[i]));
            let l2 = dot(ab, ab);
            if l2 < 1e-12 {
                continue;
            }
            let t = 0f64.max(1f64.min(dot(sub(mid, q), ab) / l2));
            if crate::solids::dist(adds(q, ab, t), mid) < 0.01 {
                return true;
            }
        }
        false
    };
    let inner_loops = chain_loops(&inner, &pos, Some(&on_inset));
    if inner_loops.len() != 1 {
        drop_last(d);
        return Err("the inset outline did not cut cleanly into the face".into());
    }
    let mut qq = inner_loops[0].clone();
    if newell(&qq, n) < 0.0 {
        qq.reverse();
    }
    let param_i = |x: V3| -> f64 {
        let (mut best, mut bd) = (0.0f64, f64::INFINITY);
        for i in 0..m {
            let (q, ab) = (ii[i], sub(ii[(i + 1) % m], ii[i]));
            let l2 = dot(ab, ab);
            let t = if l2 < 1e-12 { 0.0 } else { 0f64.max(1f64.min(dot(sub(x, q), ab) / l2)) };
            let dd = crate::solids::dist(adds(q, ab, t), x);
            if dd < bd {
                bd = dd;
                best = i as f64 + t;
            }
        }
        best
    };
    let pf = |i: usize, k: usize| prof(pp[i], miter[i], n, size, segs, k);
    let mut out: Vec<f64> = Vec::new();
    for t in 0..pos.len() / 9 {
        if !strip.contains(&t) {
            out.extend(pos[t * 9..t * 9 + 9].iter().map(|&x| x as f64));
        }
    }
    for o in (0..out.len()).step_by(3) {
        let Some(&i) = outline_keys.get(&zc_core::key_of(out[o], out[o + 1], out[o + 2])) else { continue };
        let wp = pf(i, 0);
        out[o] = wp[0];
        out[o + 1] = wp[1];
        out[o + 2] = wp[2];
    }
    let mut band: Vec<[V3; 3]> = Vec::new();
    for k in 0..segs.saturating_sub(1) {
        for i in 0..m {
            let j = (i + 1) % m;
            band.push([pf(i, k), pf(j, k), pf(j, k + 1)]);
            band.push([pf(i, k), pf(j, k + 1), pf(i, k + 1)]);
        }
    }
    let last: Vec<(V3, f64)> = (0..=m).map(|i| (pf(i % m, segs - 1), i as f64)).collect();
    let qs: Vec<(V3, f64)> = qq.iter().map(|&q| (q, param_i(q))).collect();
    let mf = m as f64;
    let mut q0 = 0;
    for k in 1..qs.len() {
        if qs[k].1.min(mf - qs[k].1) < qs[q0].1.min(mf - qs[q0].1) {
            q0 = k;
        }
    }
    let mut qz: Vec<(V3, f64)> = qs[q0..].iter().chain(qs[..q0].iter()).copied().collect();
    if qz[0].1 > mf / 2.0 {
        qz[0].1 -= mf;
    }
    for k in 1..qz.len() {
        while qz[k].1 < qz[k - 1].1 - mf / 2.0 {
            qz[k].1 += mf;
        }
    }
    qz.push((qz[0].0, qz[0].1 + mf));
    let (mut ia, mut ib) = (0usize, 0usize);
    while ia < last.len() - 1 || ib < qz.len() - 1 {
        let na = if ia < last.len() - 1 { last[ia + 1].1 } else { f64::INFINITY };
        let nb = if ib < qz.len() - 1 { qz[ib + 1].1 } else { f64::INFINITY };
        if na <= nb {
            band.push([last[ia].0, last[ia + 1].0, qz[ib].0]);
            ia += 1;
        } else {
            band.push([last[ia].0, qz[ib + 1].0, qz[ib].0]);
            ib += 1;
        }
    }
    let area2 = |t: &[V3; 3]| {
        let c = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        dot(c, c)
    };
    let tb = *band.iter().find(|t| area2(t) > 1e-12).unwrap_or(&band[0]);
    let bn = cross(sub(tb[1], tb[0]), sub(tb[2], tb[0]));
    let i0 = ins[0].or_else(|| ins.iter().flatten().next().copied()).unwrap_or([f64::NAN; 3]);
    let bodyward = add_v([-n[0], -n[1], -n[2]], i0);
    let flip = dot(bn, bodyward) > 0.0;
    for [pa, pb, pc] in band {
        let q = if flip { [pa, pc, pb] } else { [pa, pb, pc] };
        for x in q {
            out.extend_from_slice(&x);
        }
    }
    d.mesh = out.iter().map(|&x| x as f32).collect();
    cleanup(d);
    let dv = mesh_volume(&d.mesh) - v0;
    if dv >= 0.0 || zc_core::open_edge_count(&d.mesh) > 0 || zc_core::non_manifold_edge_count(&d.mesh) > 0 {
        drop_last(d);
        return Err("the bevel did not close the body here".into());
    }
    Ok(vec![("outline_points", Json::Num(m as f64)), ("volume_change_mm3", Json::Num(fixed(dv, 3)))])
}

/// zcBevelLoopsCSG: кольцевое тело профиля вдоль контуров — точной булевой
fn bevel_loops_csg(d: &mut Doc, tri: usize, size: f64, segs: usize, which: &str) -> Result<Vec<(&'static str, Json)>, String> {
    use crate::bevel::{chain_loops, newell, seg_dist};
    use crate::solids::{normalize, tri_normal};
    let pos = d.mesh.clone();
    let n = normalize(tri_normal(&pos, tri));
    let gs = guides_vec(d);
    let patch = crate::face::face_patch_at(&pos, &gs, tri);
    let loops = chain_loops(&patch.tris, &pos, None);
    if loops.is_empty() {
        return Err("the face region has no closed outline".into());
    }
    let mut pos_loops: Vec<usize> = (0..loops.len()).filter(|&i| newell(&loops[i], n) > 0.0).collect();
    pos_loops.sort_by(|&x, &y| newell(&loops[y], n).partial_cmp(&newell(&loops[x], n)).unwrap_or(std::cmp::Ordering::Equal));
    let outer = pos_loops.first().copied();
    let pick: Vec<usize> = (0..loops.len())
        .filter(|&i| which == "all" || if which == "holes" { newell(&loops[i], n) < 0.0 } else { Some(i) == outer })
        .collect();
    if pick.is_empty() {
        return Err(if which == "holes" { "this face has no holes" } else { "the face region has no outer outline" }.into());
    }
    let sz = Json::Num(size).dump();
    for &ai in &pick {
        for (bi, b) in loops.iter().enumerate() {
            if ai == bi {
                continue;
            }
            for q in &loops[ai] {
                for j in 0..b.len() {
                    if seg_dist(*q, b[j], b[(j + 1) % b.len()]) < 2.0 * size + 0.05 {
                        return Err(format!("size {sz} mm reaches another outline of the face"));
                    }
                }
            }
        }
    }
    let e_up = 0.5f64.max(size * 0.5);
    let mut ring = Vec::new();
    for &ai in &pick {
        crate::bevel::ring_for_loop(&loops[ai], n, size, segs, e_up, &mut ring)?;
    }
    let (mut r, _) = apply_solid_r(d, ring, "cut", false)?;
    let g = |r: &[(&'static str, Json)], key: &str| r.iter().find(|(n, _)| *n == key).map(|(_, v)| num(Some(v))).unwrap_or(0.0);
    if !(g(&r, "volume_change_mm3") < 0.0) {
        drop_last(d);
        return Err("the bevel removed nothing here".into());
    }
    if g(&r, "open_edges") != 0.0 || g(&r, "nonmanifold_edges") != 0.0 {
        drop_last(d);
        return Err("the bevel did not close the body here".into());
    }
    r.retain(|(k, _)| *k != "solid_volume_mm3");
    drop_air_guides(d, &pos);
    let lines = Doc::len_of(&d.guides) as f64;
    for e in r.iter_mut() {
        if e.0 == "lines" {
            e.1 = Json::Num(lines);
        }
    }
    let mut res = vec![
        ("outlines", Json::Num(pick.len() as f64)),
        ("outline_points", Json::Num(pick.iter().map(|&i| loops[i].len()).sum::<usize>() as f64)),
    ];
    res.extend(r);
    Ok(res)
}

// ---------------- фаска и скругление рёбер ----------------

fn pt_of(j: Option<&Json>) -> Option<V3> {
    match j {
        Some(Json::Arr(a)) if a.len() == 3 => Some([num(a.first()), num(a.get(1)), num(a.get(2))]),
        _ => None,
    }
}
fn guide_pairs(d: &Doc) -> Vec<(V3, V3)> {
    guides_vec(d).iter().map(|g| (g.a, g.b)).collect()
}
fn anchors_vec(d: &Doc) -> Vec<V3> {
    if let Json::Arr(l) = &d.anchors { l.iter().filter_map(|x| pt_of(x.get("pos"))).collect() } else { Vec::new() }
}
fn hard_vec(d: &Doc) -> Vec<(V3, V3)> {
    if let Json::Arr(l) = &d.hard { l.iter().filter_map(|x| Some((pt_of(x.get("a"))?, pt_of(x.get("b"))?))).collect() } else { Vec::new() }
}
/// концы линий и точки — для уборки после булевой (geomCoreGuides → Protect)
fn protect_of(d: &Doc) -> zc_core::Protect {
    let mut pts = Vec::new();
    for (a, b) in guide_pairs(d) {
        pts.push(a);
        pts.push(b);
    }
    pts.extend(anchors_vec(d));
    zc_core::Protect::new(&pts)
}

enum BevFail {
    /// исключение во вкладке: окно показывает «Bevel failed», размер не берётся
    Js,
}

/// окно Bevel по рёбрам: исходная сетка, рёбра, предел, точки вершин
struct BevTool {
    base: Vec<f32>,
    edges: Vec<crate::bevel_edges::Ed>,
    fit: f64,
    vert_pts: Option<Vec<V3>>,
    guides: Vec<(V3, V3)>,
    anchors: Vec<V3>,
    hard: Vec<(V3, V3)>,
    prot: zc_core::Protect,
    /// замок линий для чистки щепок после булевой
    lock: zc_core::Lock,
    /// lastBoolPath последней булевой фаски
    path: &'static str,
}

/// roundOn: одна попытка по сетке base; Ok(Ok) — целое тело и новый порядок рёбер
#[allow(clippy::type_complexity)]
fn bev_round_on(base: &[f32], snap: &[f32], edges: &mut [crate::bevel_edges::Ed], size: f64, segs: usize, searching: bool, prot: &zc_core::Protect, lock: &zc_core::Lock,
                path: &mut &'static str)
    -> Result<Result<(Vec<f32>, Vec<crate::bevel_edges::Ed>), (Vec<f32>, String)>, BevFail> {
    use crate::bevel_edges as be;
    let n = edges.len();
    let idx: Vec<usize> = (0..n).collect();
    let conc: Vec<usize> = (0..n).filter(|&i| edges[i].concave).collect();
    let conv: Vec<usize> = (0..n).filter(|&i| !edges[i].concave).collect();
    let rev: Vec<usize> = idx.iter().rev().copied().collect();
    let orders: Vec<Vec<usize>> = if searching {
        vec![idx.clone(), rev]
    } else {
        vec![idx.clone(), rev, conc.iter().chain(conv.iter()).copied().collect(), conv.iter().chain(conc.iter()).copied().collect()]
    };
    let cs = be::corners(edges);
    let mut tools = Vec::with_capacity(n);
    for ed in edges.iter_mut() {
        let t = be::prism(ed, size, segs).map_err(|_| BevFail::Js)?;
        tools.push((t, ed.concave));
    }
    let ctools: Vec<(Vec<[V3; 3]>, bool)> = cs
        .iter()
        .map(|(c, concave)| {
            let t = match c {
                be::Corner::Mixed { v, dc, d1, d2 } => be::torus_tris(*v, *dc, *d1, *d2, size, segs),
                be::Corner::Ball { v, d } => be::ball_tris(*v, *d, size, segs),
            };
            (t, c.union(*concave))
        })
        .collect();
    let (m, broken, oi) = match be::round_core(base, &tools, &ctools, &orders, prot, lock) {
        Ok(r) => {
            *path = zc_core::last_bool_engine();
            r
        }
        // точная булева отказала — roundOnPage: булевы с запасным BSP
        Err(()) => bev_round_page(base, snap, edges, size, segs, &orders, prot, lock, path)?,
    };
    if !broken.is_empty() {
        return Ok(Err((m, broken)));
    }
    Ok(Ok((m, orders[oi].iter().map(|&i| edges[i].clone()).collect())))
}

/// roundOnPage: каждый порядок рёбер заново — углы по рёбрам этого порядка,
/// булевы csgUnion/csgSubtract (точная, отказала — BSP), та же уборка
/// (bevelFinish); целость — против снимка до фаски. path — lastBoolPath
#[allow(clippy::too_many_arguments)]
fn bev_round_page(base: &[f32], snap: &[f32], edges: &[crate::bevel_edges::Ed], size: f64, segs: usize, orders: &[Vec<usize>],
                  prot: &zc_core::Protect, lock: &zc_core::Lock, path: &mut &'static str) -> Result<(Vec<f32>, String, usize), BevFail> {
    use crate::bevel_edges as be;
    let h0 = crate::face::mesh_health(snap);
    let big = |t: &[V3; 3]| length(cross(sub(t[1], t[0]), sub(t[2], t[0]))) > 1e-6;
    let mut broken = String::new();
    let mut last = Vec::new();
    for (oi, ord) in orders.iter().enumerate() {
        let mut eds: Vec<be::Ed> = ord.iter().map(|&i| edges[i].clone()).collect();
        let mut body = crate::face::tris_of(base);
        let cs = be::corners(&mut eds);
        for ed in eds.iter_mut() {
            let tool = be::prism(ed, size, segs).map_err(|_| BevFail::Js)?;
            let op = if ed.concave { zc_core::Op::Union } else { zc_core::Op::Subtract };
            let (r, p) = crate::bsp::csg(&body, &tool, op);
            *path = p;
            body = r.into_iter().filter(|t| big(t)).collect();
        }
        for (c, concave) in &cs {
            let tool = match c {
                be::Corner::Mixed { v, dc, d1, d2 } => be::torus_tris(*v, *dc, *d1, *d2, size, segs),
                be::Corner::Ball { v, d } => be::ball_tris(*v, *d, size, segs),
            };
            let op = if c.union(*concave) { zc_core::Op::Union } else { zc_core::Op::Subtract };
            let (r, p) = crate::bsp::csg(&body, &tool, op);
            *path = p;
            body = r.into_iter().filter(|t| big(t)).collect();
        }
        let q = |x: f64| (crate::jsnum::js_round(x * 1000.0) / 1000.0) as f32;
        let mut arr = Vec::with_capacity(body.len() * 9);
        for t in &body {
            for v in t {
                arr.extend_from_slice(&[q(v[0]), q(v[1]), q(v[2])]);
            }
        }
        let m = zc_core::bevel_finish(&arr, prot, lock);
        let h1 = crate::face::mesh_health(&m);
        broken = if h1.0 > h0.0 || h1.1 > h0.1 {
            let mut w = Vec::new();
            if h1.0 > h0.0 {
                w.push(format!("{} open edges", h1.0 - h0.0));
            }
            if h1.1 > h0.1 {
                w.push(format!("{} edges on three faces", h1.1 - h0.1));
            }
            w.join(", ")
        } else {
            String::new()
        };
        if broken.is_empty() {
            return Ok((m, broken, oi));
        }
        last = m;
    }
    Ok((last, broken, orders.len() - 1))
}

/// roundSplit: углы делятся пополам по самой длинной оси, две группы по очереди
#[allow(clippy::type_complexity)]
fn bev_round_split(t: &mut BevTool, size: f64, segs: usize) -> Result<Option<(Vec<f32>, Vec<crate::bevel_edges::Ed>)>, BevFail> {
    use crate::bevel_edges as be;
    let Some(pts) = t.vert_pts.as_ref().filter(|p| p.len() >= 2) else { return Ok(None) };
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in pts {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let ext = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    let ax = if ext[0] >= ext[1] && ext[0] >= ext[2] { 0 } else if ext[1] >= ext[2] { 1 } else { 2 };
    let mid = (lo[ax] + hi[ax]) / 2.0;
    let g1: Vec<V3> = pts.iter().copied().filter(|p| p[ax] <= mid).collect();
    let g2: Vec<V3> = pts.iter().copied().filter(|p| p[ax] > mid).collect();
    if g1.is_empty() || g2.is_empty() {
        return Ok(None);
    }
    let ex1 = crate::edges::extract(&t.base, &t.guides, &t.anchors, &t.hard);
    let Ok(mut e1) = be::ball_corner_edges(&g1, 1e-3, &ex1.chains, &t.base, &ex1.vert_tris) else { return Ok(None) };
    let in_g2 = |p: V3| g2.iter().any(|q| crate::solids::dist(*q, p) < 1e-3);
    for ed in e1.iter_mut() {
        for end_a in [true, false] {
            if !in_g2(if end_a { ed.a } else { ed.b }) {
                continue;
            }
            let m = [ed.a[0] + (ed.b[0] - ed.a[0]) * 0.5, ed.a[1] + (ed.b[1] - ed.a[1]) * 0.5, ed.a[2] + (ed.b[2] - ed.a[2]) * 0.5];
            if end_a {
                ed.a = m;
                ed.planes_a.clear();
                ed.open_a = true;
            } else {
                ed.b = m;
                ed.planes_b.clear();
                ed.open_b = true;
            }
            ed.l /= 2.0;
            ed.ext.clear();
        }
    }
    let (after1, r1) = match bev_round_on(&t.base, &t.base, &mut e1, size, segs, false, &t.prot, &t.lock, &mut t.path)? {
        Ok(x) => x,
        Err(_) => return Ok(None),
    };
    let ex2 = crate::edges::extract(&after1, &t.guides, &t.anchors, &t.hard);
    let Ok(mut e2) = be::ball_corner_edges(&g2, 1e-3, &ex2.chains, &after1, &ex2.vert_tris) else { return Ok(None) };
    let (m2, r2) = match bev_round_on(&after1, &t.base, &mut e2, size, segs, false, &t.prot, &t.lock, &mut t.path)? {
        Ok(x) => x,
        Err(_) => return Ok(None),
    };
    let mut all = r1;
    all.extend(r2);
    Ok(Some((m2, all)))
}

/// applyNow (по рёбрам): Ok((целое?, сетка, дуги-жёсткие рёбра)); Err — нужен BSP
#[allow(clippy::type_complexity)]
fn bev_apply(t: &mut BevTool, size: f64, segs: usize, searching: bool) -> Result<(bool, Vec<f32>, Vec<(V3, V3)>), String> {
    use crate::bevel_edges as be;
    if size > t.fit + 1e-6 {
        return Ok((false, t.base.clone(), Vec::new()));
    }
    let base = t.base.clone();
    let mut mesh;
    let mut broken;
    match bev_round_on(&base, &t.base, &mut t.edges, size, segs, searching, &t.prot, &t.lock, &mut t.path) {
        Err(BevFail::Js) => return Ok((false, base, Vec::new())),
        Ok(Ok((m, e))) => {
            mesh = m;
            broken = String::new();
            t.edges = e;
        }
        Ok(Err((m, b))) => {
            mesh = m;
            broken = b;
            if !searching && t.vert_pts.as_ref().is_some_and(|p| p.len() >= 2) {
                match bev_round_split(t, size, segs) {
                    Err(BevFail::Js) => return Ok((false, base, Vec::new())),
                    Ok(Some((m2, e))) => {
                        broken.clear();
                        t.edges = e;
                        mesh = m2;
                    }
                    Ok(None) => {}
                }
            }
        }
    }
    if broken.is_empty() {
        if let Some(m) = be::flush_caps(&t.edges, size, &mesh) {
            mesh = m;
        }
    }
    let mut arcs = Vec::new();
    if segs >= 2 {
        for ed in t.edges.iter_mut() {
            let ea = be::ext(ed, size, true);
            let eb = be::ext(ed, size, false);
            let p0 = crate::bevel::adds(ed.a, ed.e, -ea);
            let p1 = crate::bevel::adds(ed.b, ed.e, eb);
            let a0 = be::profile(ed, p0, size, segs).0;
            let a1 = be::profile(ed, p1, size, segs).0;
            for k in 0..a0.len() {
                arcs.push((a0[k], a1[k]));
            }
        }
    }
    Ok((broken.is_empty(), mesh, arcs))
}

/// findWorkingSize: самый большой размер, который не ломает тело
fn bev_find_size(t: &mut BevTool, size: f64, segs: usize) -> Result<f64, String> {
    let step = if size > 2.0 { 0.5 } else { 0.1 };
    let grid = |x: f64| (x / step + 1e-6).floor() * step;
    let snap = |v: f64| 0.1f64.max(js_round(v / 0.1) * 0.1);
    let test = |t: &mut BevTool, s: f64| -> Result<bool, String> {
        let sz = snap(fixed(s, 2));
        Ok(s <= t.fit + 1e-6 && bev_apply(t, sz, segs, true)?.0)
    };
    let (mut lo, mut hi, mut best) = (0.0f64, size, 0.0f64);
    if !test(t, step)? {
        hi = 0.0;
    } else {
        best = step;
        lo = step;
    }
    let first = if hi > 0.0 { grid(t.fit.min(size - step)) } else { 0.0 };
    if first > 0.0 {
        if test(t, first)? {
            best = first;
            lo = first;
        } else {
            hi = first;
        }
    }
    while hi - lo > step + 1e-9 {
        let mid = grid((lo + hi) / 2.0);
        if mid <= lo + 1e-9 {
            break;
        }
        if test(t, mid)? {
            best = mid;
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Ok(best)
}

/// rememberBevelSurfs: поверхности скруглений (цилиндры, торы, шары) — в surfs
fn remember_bevel_surfs(d: &mut Doc, edges: &mut [crate::bevel_edges::Ed], size: f64, segs: usize) {
    use crate::bevel::adds;
    use crate::bevel_edges as be;
    if segs < 2 {
        return;
    }
    let mut list = match d.get("surfs") {
        Some(Json::Arr(l)) => l.clone(),
        _ => Vec::new(),
    };
    let arr3 = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    let near = |a: Option<V3>, b: V3| a.is_some_and(|a| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs() < 1e-4);
    let push = |list: &mut Vec<Json>, k: &str, c: V3, e: Option<V3>, r: f64, rest: Vec<(&'static str, Json)>| {
        let dup = list.iter().any(|o| {
            o.get("k").and_then(Json::as_str) == Some(k) && (num(o.get("r")) - r).abs() < 1e-6 && near(pt_of(o.get("c")), c)
                && e.is_none_or(|e| near(pt_of(o.get("e")), e))
        });
        if dup {
            return;
        }
        let mut f = vec![("k", Json::str(k)), ("c", arr3(c))];
        if let Some(e) = e {
            f.push(("e", arr3(e)));
        }
        f.extend(rest);
        list.push(Json::obj(f));
    };
    let pi = std::f64::consts::PI;
    for ed in edges.iter() {
        let r = size * zc_core::jsmath::js_tan(ed.alpha / 2.0);
        let c = adds(adds(ed.a, ed.t1, size), ed.n1, if ed.concave { r } else { -r });
        let phi = pi - ed.alpha;
        let sag = r * (1.0 - zc_core::jsmath::js_cos(phi / segs as f64 / 2.0));
        push(&mut list, "cyl", c, Some(ed.e), r, vec![("r", Json::Num(r)), ("t0", Json::Num(-size - 0.05)), ("t1", Json::Num(ed.l + size + 0.05)), ("sag", Json::Num(sag))]);
    }
    for (c, _) in be::corners(edges) {
        let sag = size * (1.0 - zc_core::jsmath::js_cos(pi / 4.0 / segs as f64)) * 1.5;
        match c {
            be::Corner::Mixed { v, dc, d1, d2 } => {
                let a0 = adds(adds(v, d1, size), d2, size);
                push(&mut list, "tor", a0, Some(dc), size, vec![("R", Json::Num(2.0 * size)), ("h", Json::Num(size)), ("r", Json::Num(size)), ("sag", Json::Num(sag))]);
            }
            be::Corner::Ball { v, d } => {
                let cc = adds(adds(adds(v, d[0], size), d[1], size), d[2], size);
                push(&mut list, "sph", cc, None, size, vec![("r", Json::Num(size)), ("sag", Json::Num(sag))]);
            }
        }
    }
    d.set("surfs", Json::Arr(list));
}

fn bevel_edges(d: &mut Doc, a: &Json) -> Result<Json, String> {
    use crate::bevel_edges as be;
    let vlist: Vec<Json> = if let Some(Json::Arr(v)) = a.get("vertices") { v.clone() } else { Vec::new() };
    let plist: Vec<Json> = if let Some(Json::Arr(v)) = a.get("points") { v.clone() } else { Vec::new() };
    if plist.is_empty() && vlist.is_empty() {
        return Err("points must list at least one point on an edge (or vertices — corner points)".into());
    }
    let size = num(a.get("size"));
    if !(size >= 0.1) {
        return Err("size must be at least 0.1 mm".into());
    }
    let s0 = if matches!(a.get("segments"), None | Some(Json::Null)) { 8.0 } else { num(a.get("segments")) };
    let segs = 1f64.max(32f64.min(js_round(s0)));
    if segs.is_nan() {
        return Err("segments must be a number".into());
    }
    let segs = segs as usize;
    let pos = d.mesh.clone();
    let (gl, an, hard) = (guide_pairs(d), anchors_vec(d), hard_vec(d));
    let ex = crate::edges::extract(&pos, &gl, &an, &hard);
    let mut found: Vec<(Option<usize>, be::Ed)> = Vec::new();
    let mut info: Vec<Json> = Vec::new();
    let sz = Json::Num(size).dump();
    let take = |found: &mut Vec<(Option<usize>, be::Ed)>, info: &mut Vec<Json>, ch: Option<usize>, label: &str, ed: be::Ed| -> Result<(), String> {
        if ch.is_some() && found.iter().any(|f| f.0 == ch) {
            return Ok(());
        }
        let m = [ed.a[0] + (ed.b[0] - ed.a[0]) * 0.5, ed.a[1] + (ed.b[1] - ed.a[1]) * 0.5, ed.a[2] + (ed.b[2] - ed.a[2]) * 0.5];
        for (t, n) in [(ed.t1, ed.n1), (ed.t2, ed.n2)] {
            if crate::solids::face_at(&pos, crate::bevel::adds(m, t, size), Some(n)).is_none() {
                return Err(format!("{label}: size {sz} mm does not fit on the faces of this edge"));
            }
        }
        let deg = ed.alpha * 180.0 / std::f64::consts::PI;
        let mut f = vec![("edge_length_mm", Json::Num(fixed(ed.l, 3))), ("angle_deg", Json::Num(fixed(deg, 2)))];
        if segs == 1 {
            f.push(("chamfer_face_width_mm", Json::Num(fixed(2.0 * size * zc_core::jsmath::js_sin(ed.alpha / 2.0), 3))));
        } else {
            f.push(("radius_mm", Json::Num(fixed(size * zc_core::jsmath::js_tan(ed.alpha / 2.0), 3))));
        }
        info.push(Json::obj(f));
        found.push((ch, ed));
        Ok(())
    };
    let mut vs: Vec<V3> = Vec::new();
    if !vlist.is_empty() {
        for (i, q) in vlist.iter().enumerate() {
            vs.push(v3_of(q, &format!("vertices[{i}]"))?);
        }
        let eds = be::ball_corner_edges(&vs, 0.05, &ex.chains, &pos, &ex.vert_tris).map_err(|e| format!("vertices: {e}"))?;
        for ed in eds {
            take(&mut found, &mut info, None, "vertices", ed)?;
        }
    }
    for (i, q) in plist.iter().enumerate() {
        let p = v3_of(q, &format!("points[{i}]"))?;
        let (mut best, mut bd, mut second) = (None, 0.05f64, f64::INFINITY);
        for (ci, ch) in ex.chains.iter().enumerate() {
            if ch.guide || ch.closed {
                continue;
            }
            let mut dd = f64::INFINITY;
            for k in 0..ch.pts.len().saturating_sub(1) {
                let (pa, ab) = (ch.pts[k], sub(ch.pts[k + 1], ch.pts[k]));
                let l2 = dot(ab, ab);
                if l2 < 1e-12 {
                    continue;
                }
                let t = 0f64.max(1f64.min(dot(sub(p, pa), ab) / l2));
                dd = dd.min(crate::solids::dist(crate::bevel::adds(pa, ab, t), p));
            }
            if dd < bd {
                second = bd;
                bd = dd;
                best = Some(ci);
            } else if dd < second {
                second = dd;
            }
        }
        let Some(ci) = best else {
            // замкнутый контур (обод цилиндра, край отверстия) — не ребро
            // от угла до угла: его скругляет bevel_outline
            let on_loop = ex.chains.iter().any(|ch| {
                !ch.guide && ch.closed && (0..ch.pts.len()).any(|k| {
                    let (pa, pb) = (ch.pts[k], ch.pts[(k + 1) % ch.pts.len()]);
                    let ab = sub(pb, pa);
                    let l2 = dot(ab, ab);
                    l2 >= 1e-12 && {
                        let t = 0f64.max(1f64.min(dot(sub(p, pa), ab) / l2));
                        crate::solids::dist(crate::bevel::adds(pa, ab, t), p) < 0.05
                    }
                })
            });
            return Err(if on_loop {
                format!("points[{i}] is on a closed outline (a round rim or a loop of edges) — bevel it with bevel_outline")
            } else {
                format!("no edge of the body at points[{i}]")
            });
        };
        if second < 0.05 && second - bd < 1e-6 {
            return Err(format!("points[{i}] is at a corner — pick a point along the edge"));
        }
        if found.iter().any(|f| f.0 == Some(ci)) {
            continue;
        }
        let ed = be::analyze(&ex.chains[ci].pts, &pos, &ex.vert_tris).map_err(|e| format!("points[{i}]: {e}"))?;
        take(&mut found, &mut info, Some(ci), &format!("points[{i}]"), ed)?;
    }
    let mut eds: Vec<be::Ed> = found.into_iter().map(|f| f.1).collect();
    let nc = be::corners(&mut eds).len();
    let v0 = mesh_volume(&pos);
    let u0 = d.pushes;
    // окно Bevel: размер по полю (шаг 0.1 мм), сегменты, предел граней
    let size_t = 0.1f64.max(js_round(size / 0.1) * 0.1);
    let fit = be::fit_max(&mut eds, &pos);
    let mut tool = BevTool {
        base: pos.clone(),
        edges: eds,
        fit,
        vert_pts: if vs.is_empty() { None } else { Some(vs) },
        guides: gl,
        anchors: an,
        hard: hard.clone(),
        prot: protect_of(d),
        lock: d.lock(),
        path: "exact",
    };
    let (ok, mesh, arcs) = bev_apply(&mut tool, size_t, segs, false)?;
    if !ok {
        let best = bev_find_size(&mut tool, size_t, segs)?;
        return Err(format!(
            "bevel would break the body at {sz} mm{}",
            if best > 0.0 { format!("; the largest working size for these edges is {} mm", Json::Num(best).dump()) } else { "; no size works for all these edges — use fewer".into() }
        ));
    }
    let snap = d.snap();
    d.push_undo(snap);
    d.mesh = mesh;
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    let mut hl: Vec<Json> = if let Json::Arr(l) = &d.hard { l.clone() } else { Vec::new() };
    for (x, y) in arcs {
        hl.push(Json::obj(vec![("a", pt(x)), ("b", pt(y))]));
    }
    d.hard = Json::Arr(hl);
    let mut final_edges = std::mem::take(&mut tool.edges);
    remember_bevel_surfs(d, &mut final_edges, size_t, segs);
    d.last_bool = tool.path;
    if d.pushes == u0 {
        return Err("bevel did not change the body".into());
    }
    let mut res = vec![
        ("kind", Json::str(if segs == 1 { "chamfer" } else { "round" })),
        ("edges", Json::Arr(info)),
        ("ball_corners", Json::Num(nc as f64)),
        ("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3))),
    ];
    res.extend(summary(d));
    Ok(Json::obj(res))
}

// ---------------- оболочка ----------------

fn shell_body(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let t = num(a.get("thickness"));
    if !(t >= 0.1) {
        return Err("thickness must be at least 0.1 mm".into());
    }
    let tris = body_at(d, a)?;
    let pos = d.mesh.clone();
    let mut open: Vec<usize> = Vec::new();
    if let Some(Json::Arr(list)) = a.get("open_faces") {
        for f in list {
            let pj = f.get("point").cloned().unwrap_or(Json::Null);
            let p = v3_of(&pj, "open face point")?;
            let n = if truthy(f.get("normal")) {
                Some(crate::solids::normalize(v3_of(f.get("normal").unwrap(), "open face normal")?))
            } else {
                None
            };
            let tri = crate::solids::face_at(&pos, p, n).ok_or_else(|| format!("no face at open face point {}", pj.dump()))?;
            if let Some(b) = &tris {
                if !b.contains(&tri) {
                    return Err(format!("open face {} is not on the body", pj.dump()));
                }
            }
            let list: Vec<usize> = match &tris {
                Some(b) => b.clone(),
                None => (0..pos.len() / 9).collect(),
            };
            let (patch_of, patches) = crate::shell::planar_patches(&pos, &list);
            open.extend_from_slice(&patches[patch_of[&tri]].tris);
        }
    }
    // applyShell
    let body: Vec<usize> = match &tris {
        Some(b) => b.clone(),
        None => (0..pos.len() / 9).collect(),
    };
    let inner = crate::shell::inner_tris(&pos, &body, &open, t, 1f64.max(t))?;
    let (r, _) = apply_solid(d, inner, "cut")?;
    let g = |key: &str| r.iter().find(|(n, _)| *n == key).map(|(_, v)| num(Some(v))).unwrap_or(0.0);
    let dv = g("volume_change_mm3");
    if g("open_edges") > 0.0 || g("nonmanifold_edges") > 0.0 || !(dv < -1e-3) {
        drop_last(d);
        return Err(if dv < -1e-3 { "the shell came out broken here — try another wall thickness" } else { "nothing was hollowed out" }.into());
    }
    let mut res = vec![
        ("thickness_mm", Json::Num(t)),
        ("open_faces", Json::Num(open.len() as f64)),
        ("boolean", Json::str(d.last_bool)),
    ];
    res.extend(r);
    Ok(Json::obj(res))
}

// ---------------- сдвиг ребра или линии ----------------

fn move_edge(d: &mut Doc, a: &Json) -> Result<Json, String> {
    use crate::edgemove as em;
    let p = v3_arg(a, "point")?;
    let dist = num(a.get("distance"));
    if !dist.is_finite() || dist.abs() < 0.05 {
        return Err("distance must be a number of mm".into());
    }
    let pos = d.mesh.clone();
    let gs = guides_vec(d);
    let gl: Vec<(V3, V3)> = gs.iter().map(|g| (g.a, g.b)).collect();
    let ex = crate::edges::extract(&pos, &gl, &anchors_vec(d), &hard_vec(d));
    let near = |ch: &crate::edges::Chain, q: V3| {
        (1..ch.pts.len()).any(|i| {
            let (pa, ab) = (ch.pts[i - 1], sub(ch.pts[i], ch.pts[i - 1]));
            let l2 = dot(ab, ab);
            if l2 < 1e-12 {
                return false;
            }
            let t = 0f64.max(1f64.min(dot(sub(q, pa), ab) / l2));
            crate::solids::dist(crate::bevel::adds(pa, ab, t), q) < 0.05
        })
    };
    let ch = ex.chains.iter().find(|c| c.guide && near(c, p)).or_else(|| ex.chains.iter().find(|c| near(c, p))).ok_or("no line or edge at this point")?;
    let v0 = mesh_volume(&pos);
    let u0 = d.pushes;
    // startEdgeMove
    let mut pts: Vec<V3> = ch.pts.clone();
    let base = ch.pts.clone();
    let mut idx: Vec<Vec<usize>> = pts.iter().map(|_| Vec::new()).collect();
    {
        let mut extra: std::collections::HashMap<(i64, i64, i64), usize> = std::collections::HashMap::new();
        for i in (0..pos.len() / 3 * 3).step_by(3) {
            let q = [pos[i] as f64, pos[i + 1] as f64, pos[i + 2] as f64];
            if let Some(j) = (0..base.len()).find(|&j| { let w = sub(base[j], q); dot(w, w) < 0.012 * 0.012 }) {
                idx[j].push(i);
                continue;
            }
            for j in 0..base.len().saturating_sub(1) {
                let dd = sub(base[j + 1], base[j]);
                let l2 = dot(dd, dd);
                if l2 < 1e-12 {
                    continue;
                }
                let t = dot(sub(q, base[j]), dd) / l2;
                if t <= 0.0 || t >= 1.0 {
                    continue;
                }
                if crate::solids::dist(crate::bevel::adds(base[j], dd, t), q) < 0.012 {
                    let k = zc_core::key_of(q[0], q[1], q[2]);
                    let e = *extra.entry(k).or_insert_with(|| {
                        pts.push(q);
                        idx.push(Vec::new());
                        idx.len() - 1
                    });
                    idx[e].push(i);
                    break;
                }
            }
        }
    }
    let snap = d.snap();
    let normal = em::face_normal(&pos, &gs, pts[0], if pts.len() > 1 { pts[1] } else { pts[0] });
    let base_end = *base.last().unwrap();
    let moving: std::collections::HashSet<usize> = idx.iter().flatten().copied().collect();
    let (fold, fold_w) = match normal {
        Some(n) => em::fold_info(&pos, &gs, n, pts[0], base_end, &moving),
        None => (None, std::collections::HashMap::new()),
    };
    // линии, которые поедут с ребром
    let on_chain = |q: V3| {
        for j in 0..base.len().saturating_sub(1) {
            let dd = sub(base[j + 1], base[j]);
            let l2 = dot(dd, dd);
            if l2 < 1e-12 {
                continue;
            }
            let t = 0f64.max(1f64.min(dot(sub(q, base[j]), dd) / l2));
            if crate::solids::dist(crate::bevel::adds(base[j], dd, t), q) < 0.012 {
                return true;
            }
        }
        false
    };
    struct GM {
        gi: usize,
        a0: V3,
        b0: V3,
        on_a: bool,
        on_b: bool,
        ka: (i64, i64, i64),
        kb: (i64, i64, i64),
    }
    let mut moves: Vec<GM> = Vec::new();
    for (gi, g) in gs.iter().enumerate() {
        let (ka, kb) = (zc_core::key_of(g.a[0], g.a[1], g.a[2]), zc_core::key_of(g.b[0], g.b[1], g.b[2]));
        let (on_a, on_b) = (on_chain(g.a), on_chain(g.b));
        if on_a || on_b || fold_w.contains_key(&ka) || fold_w.contains_key(&kb) {
            moves.push(GM { gi, a0: g.a, b0: g.b, on_a, on_b, ka, kb });
        }
    }
    let Some(n) = normal else { return Err("the line does not lie on a face — nothing to move it perpendicular to".into()) };
    let end = if truthy(a.get("end")) { str_arg(a, "end").unwrap_or_default() } else { "face".into() };
    if end != "face" && end != "straight" {
        return Err("end must be face or straight".into());
    }
    // applyEdgeTyped → applyEdgeDelta(N · |d| со знаком)
    let v = dist.abs() * if dist < 0.0 { -1.0 } else { 1.0 };
    let dvec = [n[0] * v, n[1] * v, n[2] * v];
    d.push_undo(snap);
    let slide = em::slide_info(&pos, n, pts[0], base_end, end == "straight");
    let mut also = std::collections::HashSet::new();
    for r in &moves {
        also.insert(r.gi);
    }
    // сетка и линии после сдвига при заданном скольжении концов (applyEdgeDelta)
    let displace = |ka: f64, kb: f64| -> (Vec<f32>, Vec<crate::sketch::Guide>) {
        let disp = |q: V3, w: f64| -> V3 {
            let Some(sl) = &slide else { return [dvec[0] * w, dvec[1] * w, dvec[2] * w] };
            let t = 0f64.max(1f64.min(dot(sub(q, sl.a), sl.u) / sl.l));
            let s = dot(dvec, sl.n);
            let k = ka + (kb - ka) * t;
            crate::bevel::adds([sl.n[0] * (s * w), sl.n[1] * (s * w), sl.n[2] * (s * w)], sl.u, s * k * w)
        };
        let mut mesh = pos.clone();
        if let Some(f) = &fold {
            for &(o, p0, w) in &f.offs {
                let np = add_v(p0, disp(p0, w));
                mesh[o] = np[0] as f32;
                mesh[o + 1] = np[1] as f32;
                mesh[o + 2] = np[2] as f32;
            }
        }
        let mut gs2 = gs.clone();
        for r in &moves {
            let w_of = |on: bool, k: &(i64, i64, i64)| if on { 1.0 } else { fold_w.get(k).copied().unwrap_or(0.0) };
            let (wa, wb) = (w_of(r.on_a, &r.ka), w_of(r.on_b, &r.kb));
            gs2[r.gi].a = add_v(r.a0, disp(r.a0, wa));
            gs2[r.gi].b = add_v(r.b0, disp(r.b0, wb));
        }
        for i in 0..pts.len() {
            let np = add_v(pts[i], disp(pts[i], 1.0));
            for &bi in &idx[i] {
                mesh[bi] = np[0] as f32;
                mesh[bi + 1] = np[1] as f32;
                mesh[bi + 2] = np[2] as f32;
            }
        }
        (mesh, gs2)
    };
    let (ka0, kb0) = slide.as_ref().map(|s| (s.ka, s.kb)).unwrap_or((0.0, 0.0));
    let (mut mesh, mut gs_new) = displace(ka0, kb0);
    // Заход 68: скольжение концов (end: "face") уводит конец ребра вдоль линии,
    // чтобы он остался в плоскости соседней грани. Если сосед — узкая полоска
    // (фаска шириной 0.72 мм, а сдвиг 1.67 мм), конец уезжает за её дальнее
    // ребро, и полоска сшивается «бантиком»: два треугольника навстречу, загиб.
    // Тогда пробуем сбросить скольжение — у одного конца, у другого, у обоих —
    // и берём вариант с меньшим числом загибов, не открывая дыр и рёбер на трёх
    // гранях. Конец выходит из плоскости соседа (полоска перестаёт быть
    // плоской), зато тело цело, и команда работает вместо отказа
    if ka0 != 0.0 || kb0 != 0.0 {
        let folds = |m: &[f32]| zc_core::fold_kinds(m).0;
        let mut bf = folds(&mesh);
        if bf > folds(&pos) {
            let (o0, m0) = (zc_core::open_edge_count(&mesh), zc_core::non_manifold_edge_count(&mesh));
            for (ka, kb) in [(0.0, kb0), (ka0, 0.0), (0.0, 0.0)] {
                if ka == ka0 && kb == kb0 {
                    continue;
                }
                let (m2, g2) = displace(ka, kb);
                if folds(&m2) < bf && zc_core::open_edge_count(&m2) <= o0 && zc_core::non_manifold_edge_count(&m2) <= m0 {
                    bf = folds(&m2);
                    (mesh, gs_new) = (m2, g2);
                }
            }
        }
    }
    let s_n = dot(dvec, n);
    if s_n < -0.01 && end == "straight" {
        mesh = pos.clone();
    }
    d.mesh = mesh;
    set_guides(d, &gs_new);
    // finishEdgeMove: внутрь — вырез клина точной булевой, иначе остаётся сгиб
    let s = dot(dvec, n);
    let moved = d.mesh.clone();
    let (v_snap, v_fold) = (mesh_volume(&pos), mesh_volume(&moved));
    for extra in [0.0, 0.05, 0.2] {
        let Some(prism) = em::cut_prism(fold.as_ref(), slide.as_ref(), &pos, s, extra) else { break };
        let mut v_prism = 0.0;
        for [p, q, r] in &prism {
            v_prism += dot(*p, cross(*q, *r)) / 6.0;
        }
        let v_prism = v_prism.abs();
        let attempt = (|| -> Option<()> {
            let body = crate::face::tris_of(&pos);
            let res = crate::face::exact_bool(&body, &prism, zc_core::Op::Subtract)?;
            let q = |x: f64| (js_round(x * 1000.0) / 1000.0) as f32;
            let mut arr = Vec::new();
            for t in &res {
                let k: Vec<_> = t.iter().map(|v| zc_core::key_of(v[0], v[1], v[2])).collect();
                if k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
                    continue;
                }
                for v in t {
                    arr.extend_from_slice(&[q(v[0]), q(v[1]), q(v[2])]);
                }
            }
            d.mesh = arr;
            heal_after_bool(d);
            if zc_core::open_edge_count(&d.mesh) > 0 || zc_core::non_manifold_edge_count(&d.mesh) > 0 {
                return None;
            }
            let v_cut = mesh_volume(&d.mesh);
            if v_fold - v_snap < -1.0 && v_cut - v_snap > (v_fold - v_snap) * 0.5 {
                return None;
            }
            if v_cut - v_snap > -0.02 * v_prism {
                return None;
            }
            Some(())
        })();
        match attempt {
            Some(()) => {
                d.last_bool = zc_core::last_bool_engine();
                let lock = d.lock();
                if let Some(m) = zc_core::tidy_slivers(&d.mesh, 0.05, &lock) {
                    d.mesh = m;
                }
                add_hard(d, &pos, true);
                drop_air_guides_also(d, &pos, &also);
                break;
            }
            None => {
                d.mesh = moved.clone();
                d.last_bool = "";
            }
        }
    }
    // ребро встало на соседнюю точку — треугольники между ними схлопнулись в
    // линию и дают рёбра на трёх гранях: чистка, если она их убирает и не
    // открывает щелей (как finishEdgeMove во вкладке)
    let nm1 = zc_core::non_manifold_edge_count(&d.mesh);
    if nm1 > 0 {
        let o1 = zc_core::open_edge_count(&d.mesh);
        if let Some(c) = zc_core::cleanup_mesh(&d.mesh) {
            if zc_core::non_manifold_edge_count(&c) < nm1 && zc_core::open_edge_count(&c) <= o1 {
                d.mesh = c;
            }
        }
    }
    let mut res = vec![
        ("volume_change_mm3", Json::Num(fixed(mesh_volume(&d.mesh) - v0, 3))),
        ("history_steps", Json::Num((d.pushes - u0) as f64)),
    ];
    res.extend(summary(d));
    Ok(Json::obj(res))
}

// ---------------- эскиз: линии, круги, кривые, изгиб ----------------

/// линии проекта как список (guides)
fn guides_vec(d: &Doc) -> Vec<crate::sketch::Guide> {
    let Json::Arr(items) = &d.guides else { return Vec::new() };
    items
        .iter()
        .filter_map(|g| {
            let (a, b) = seg_pts(g)?;
            let c = num(g.get("curve"));
            Some(crate::sketch::Guide { a, b, no_ext: truthy(g.get("noExt")), curve: if c == 0.0 || c.is_nan() { 0.0 } else { c } })
        })
        .collect()
}
/// список линий — обратно в проект ({a, b, noExt, curve}, как projectData)
fn set_guides(d: &mut Doc, gs: &[crate::sketch::Guide]) {
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    d.guides = Json::Arr(gs.iter().map(|g| Json::obj(vec![("a", pt(g.a)), ("b", pt(g.b)), ("noExt", Json::Bool(g.no_ext)), ("curve", Json::Num(g.curve))])).collect());
}
/// ++curveSeq
fn next_curve(d: &mut Doc) -> f64 {
    let c = d.get("curveSeq").map(|v| num(Some(v))).filter(|x| x.is_finite()).unwrap_or(0.0) + 1.0;
    d.set("curveSeq", Json::Num(c));
    c
}
/// врезка хорд подряд (splitMeshByChord по каждой)
fn split_seq(d: &mut Doc, segs: &[(V3, V3)], mode: u32) {
    let mut flat = Vec::with_capacity(segs.len() * 7);
    for (a, b) in segs {
        flat.extend_from_slice(&[a[0], a[1], a[2], b[0], b[1], b[2], mode as f64]);
    }
    if let Some(m) = zc_core::split_chords(&d.mesh, &flat) {
        d.mesh = m;
    }
}
fn cleanup(d: &mut Doc) {
    if let Some(m) = zc_core::cleanup_mesh(&d.mesh) {
        d.mesh = m;
    }
}

fn draw_line(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let pa = v3_arg(a, "from")?;
    let pb = v3_arg(a, "to")?;
    let on_face = crate::sketch::segment_on_some_face(&d.mesh, pa, pb);
    // commitLinePoint(B): короче 0.05 мм — ничего не рисуем
    if crate::solids::dist(pa, pb) >= 0.05 {
        let snap = d.snap();
        d.push_undo(snap);
        let mut gs = guides_vec(d);
        crate::sketch::add_guide(&mut gs, pa, pb, false, 0.0);
        set_guides(d, &gs);
        if on_face {
            split_seq(d, &[(pa, pb)], 0);
            // healChordCut
            if d.mesh.len() <= 9 * 60000 {
                if let Some(m) = zc_core::weld_vertices(&d.mesh, 0.0015) {
                    d.mesh = m;
                }
                cleanup(d);
                for _ in 0..60 {
                    let n0 = d.mesh.len();
                    if let Some(m) = zc_core::heal_t_junctions(&d.mesh) {
                        d.mesh = m;
                    }
                    cleanup(d);
                    if d.mesh.len() == n0 {
                        break;
                    }
                }
            }
        }
    }
    let mut res = vec![("cuts_face", Json::Bool(on_face))];
    res.extend(summary(d));
    Ok(Json::obj(res))
}

fn draw_circle(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let r = num(a.get("radius"));
    if !(r >= 0.3) {
        return Err("radius must be at least 0.3 mm".into());
    }
    let n = v3_arg(a, "normal")?;
    if length(n) < 1e-9 {
        return Err("normal must not be zero".into());
    }
    let c = v3_arg(a, "center")?;
    let n = crate::solids::normalize(n);
    let segs = if truthy(a.get("segments")) { 3f64.max(360f64.min(js_round(num(a.get("segments"))))) as usize } else { auto_circ_segs(r) };
    // commitCircle
    let snap = d.snap();
    d.push_undo(snap);
    let rr = js_round(r * 1000.0) / 1000.0;
    let pts = crate::sketch::circle_points(c, n, rr, segs);
    let cid = next_curve(d);
    let mut gs = guides_vec(d);
    let mut chords = Vec::with_capacity(pts.len());
    for i in 0..pts.len() {
        let (pa, pb) = (pts[i], pts[(i + 1) % pts.len()]);
        crate::sketch::add_guide(&mut gs, pa, pb, false, cid);
        chords.push((pa, pb));
    }
    set_guides(d, &gs);
    split_seq(d, &chords, 3);
    // стенка будущего выдавливания или выреза — цилиндр вдоль нормали в обе
    // стороны (как commitCircle)
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    remember_surf(d, Json::obj(vec![("k", Json::str("cyl")), ("c", pt(c)), ("e", pt(n)), ("r", Json::Num(rr)),
        ("t0", Json::Num(-CIRCLE_SURF_LEN)), ("t1", Json::Num(CIRCLE_SURF_LEN)),
        ("sag", Json::Num(rr * (1.0 - js_cos(std::f64::consts::PI / pts.len() as f64))))]));
    cleanup(d);
    Ok(Json::obj(summary(d)))
}

/// CIRCLE_SURF_LEN: запись круга — на столько мм в каждую сторону
const CIRCLE_SURF_LEN: f64 = 1000.0;

fn draw_curve(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let Some(Json::Arr(list)) = a.get("points").filter(|v| matches!(v, Json::Arr(x) if x.len() >= 2)) else {
        return Err("points must list at least two [x, y, z]".into());
    };
    let mut pts = Vec::with_capacity(list.len());
    for (i, q) in list.iter().enumerate() {
        pts.push(v3_of(q, &format!("points[{i}]"))?);
    }
    let closed = truthy(a.get("closed"));
    let anchors: Vec<crate::sketch::Anchor> = if matches!(a.get("smooth"), Some(Json::Bool(false))) {
        pts.iter().map(|&p| crate::sketch::Anchor { p, h_in: None, h_out: None }).collect()
    } else {
        let t = if matches!(a.get("tension"), None | Some(Json::Null)) { 1.0 / 3.0 } else { num(a.get("tension")) };
        crate::sketch::smooth_anchors(&pts, closed, t)
    };
    let tol = if matches!(a.get("tolerance"), None | Some(Json::Null)) {
        0.4
    } else {
        let t = num(a.get("tolerance"));
        if t.is_nan() { f64::NAN } else if t > 0.05 { t } else { 0.05 }
    };
    let chord = crate::sketch::curve_chord_points(&anchors, closed, tol);
    let snap = d.snap();
    d.push_undo(snap);
    // layCurve(chord, closed, on_face !== false)
    let on_face = !matches!(a.get("on_face"), Some(Json::Bool(false)));
    let mut made = 0usize;
    if chord.len() >= 2 {
        let cid = next_curve(d);
        let mut list = chord.clone();
        if closed {
            list.push(chord[0]);
        }
        let mut gs = guides_vec(d);
        let mut cuts = Vec::new();
        for i in 0..list.len() - 1 {
            let (pa, pb) = (list[i], list[i + 1]);
            if crate::solids::dist(pa, pb) < 1e-4 {
                continue;
            }
            crate::sketch::add_guide(&mut gs, pa, pb, true, cid);
            if on_face {
                cuts.push((pa, pb));
            }
            made += 1;
        }
        set_guides(d, &gs);
        if on_face {
            split_seq(d, &cuts, 3);
            cleanup(d);
        }
    }
    let mut res = vec![("segments", Json::Num(made as f64)), ("points", Json::Num(chord.len() as f64))];
    res.extend(summary(d));
    Ok(Json::obj(res))
}

fn bend_line(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let p = v3_arg(a, "point")?;
    let gs0 = guides_vec(d);
    let line = crate::sketch::guide_line_through(&gs0, p, 0.2).ok_or("no drawn line through this point")?;
    let h = v3_arg(a, "through")?;
    let pts = crate::sketch::arc_bend_points(line.a, line.b, h);
    if pts.len() < 3 {
        return Err("the handle lies on the line — there is nothing to bend".into());
    }
    let snap = d.snap();
    d.push_undo(snap);
    let mut gs = gs0;
    crate::sketch::erase_guide_segment(&mut gs, line.a, line.b);
    let cid = if line.curve != 0.0 { line.curve } else { next_curve(d) };
    let mut cuts = Vec::new();
    for i in 0..pts.len() - 1 {
        crate::sketch::add_guide(&mut gs, pts[i], pts[i + 1], true, cid);
        cuts.push((pts[i], pts[i + 1]));
    }
    set_guides(d, &gs);
    split_seq(d, &cuts, 3);
    cleanup(d);
    let lock = d.lock();
    if let Some(m) = zc_core::tidy_slivers(&d.mesh, 0.05, &lock) {
        d.mesh = m;
    }
    let f = crate::sketch::arc_sampler(line.a, line.b, h);
    let r3 = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(fixed(x, 3))).collect());
    let mut res = vec![
        ("chords", Json::Num((pts.len() - 1) as f64)),
        ("radius_mm", Json::Num(if f.r != 0.0 && !f.r.is_nan() { fixed(f.r, 3) } else { 0.0 })),
        ("ends", Json::Arr(vec![r3(line.a), r3(line.b)])),
    ];
    res.extend(summary(d));
    Ok(Json::obj(res))
}

/// 3MF модели: главное тело с покраской и отдельные детали своими объектами
fn write_3mf(d: &Doc, proj: &str, st: Option<&[u8]>) -> Vec<u8> {
    let objs = objects_of(d);
    let side: Vec<(&str, &[f32], u8)> = objs.iter().map(|o| (o.name.as_str(), o.mesh.as_slice(), o.f as u8)).collect();
    crate::threemf::write_with(&d.mesh, Some(proj.as_bytes()), st, &side)
}

fn undo(d: &mut Doc) -> Result<Json, String> {
    let s = d.undo.pop().ok_or("nothing to undo")?;
    d.mesh = s.mesh;
    d.guides = s.guides;
    d.hard = s.hard;
    d.anchors = s.anchors;
    d.sketches = s.sketches;
    d.paints = s.paints;
    d.set("surfs", s.surfs);
    d.hist = s.hist;
    d.set("objects", s.objects);
    Ok(Json::obj(summary(d)))
}

/// buildSTL(): заголовок из нулей, нормаль — как у three (f64, потом float32)
fn stl_bytes(p: &[f32]) -> Vec<u8> {
    let n = p.len() / 9;
    let mut out = vec![0u8; 80];
    out.extend_from_slice(&(n as u32).to_le_bytes());
    for t in p.chunks_exact(9) {
        let v = |i: usize| [t[i] as f64, t[i + 1] as f64, t[i + 2] as f64];
        let nn = normalize(cross(sub(v(3), v(0)), sub(v(6), v(0))));
        for x in nn {
            out.extend_from_slice(&(x as f32).to_le_bytes());
        }
        for x in t {
            out.extend_from_slice(&x.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out
}

fn file_result(d: &Doc, a: &Json, bytes: &[u8], ext: &str, extra: Vec<(&'static str, Json)>) -> Json {
    let name = if truthy(a.get("name")) { str_arg(a, "name").unwrap_or_default() } else { d.name.clone() };
    let name = if name.is_empty() { "zerocad".to_string() } else { name };
    let mut out = vec![("file_base64", Json::Str(base64_encode(bytes))), ("ext", Json::str(ext)), ("name", Json::Str(name)),
                       ("bytes", Json::Num(bytes.len() as f64))];
    out.extend(extra);
    out.extend(summary(d));
    Json::obj(out)
}

/// стандартные имена деталей и хотспотов (контракт с IEGarage)
const PART_NAMES: [&str; 30] = ["body-main", "hood", "roof", "trunk", "door-front-l", "door-front-r",
    "door-rear-l", "door-rear-r", "door-sliding", "windshield", "window-rear",
    "window-side-l", "window-side-r", "wheel-fl", "wheel-fr", "wheel-rl", "wheel-rr",
    "headlight-l", "headlight-r", "taillight-l", "taillight-r", "turnsignal-l", "turnsignal-r",
    "bumper-front", "bumper-rear", "mirror-l", "mirror-r", "wipers", "fuel-cap-l", "fuel-cap-r"];
const HOTSPOT_NAMES: [&str; 7] = ["hotspot-engine", "hotspot-battery", "hotspot-oil-fill",
    "hotspot-air-filter", "hotspot-brakes-front", "hotspot-brakes-rear", "hotspot-wipers"];

/// exportGLB: детали по именам, хотспоты — пустые узлы
fn glb_bytes(d: &Doc) -> Result<Vec<u8>, String> {
    let parts = crate::export::glb_parts(&d.mesh, &crate::export::named_list(d.get("parts")));
    let hs = crate::export::named_list(d.get("hotspots"));
    let root = if d.name.is_empty() { "car" } else { &d.name };
    crate::export::glb(&parts, &hs, root, crate::BUILD)
}
/// glbParts().map(p => p.name)
fn glb_part_names(d: &Doc) -> Vec<Json> {
    crate::export::glb_parts(&d.mesh, &crate::export::named_list(d.get("parts"))).into_iter().map(|(n, _)| Json::Str(n)).collect()
}

/// name_part: имя детали под точкой (точка — первая вершина ближайшей грани)
/// или хотспот в самой точке; поздний — вместо прежнего с тем же именем
fn name_part(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let name = match a.get("name") {
        Some(Json::Str(s)) => s.clone(),
        Some(v) if truthy(Some(v)) => crate::export::js_num_str(num(Some(v))),
        _ => String::new(),
    };
    if !PART_NAMES.contains(&name.as_str()) && !HOTSPOT_NAMES.contains(&name.as_str()) {
        return Err("name must be one of the standard part or hotspot names".into());
    }
    let p = v3_arg(a, "point")?;
    let pt = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(x)).collect());
    let entry = |p: V3| Json::obj(vec![("name", Json::Str(name.clone())), ("p", pt(p))]);
    let replace = |list: Option<&Json>, e: Json| -> Json {
        let mut l: Vec<Json> = match list { Some(Json::Arr(l)) => l.iter().filter(|x| x.get("name").and_then(Json::as_str) != Some(name.as_str())).cloned().collect(), _ => Vec::new() };
        l.push(e);
        Json::Arr(l)
    };
    if name.starts_with("hotspot-") {
        let l = replace(d.get("hotspots"), entry(p));
        d.set("hotspots", l);
    } else {
        let (best, dist) = crate::export::nearest_tri(&d.mesh, p);
        let Some(t) = best.filter(|_| !(dist > 20.0)) else {
            return Err("no face of the body within 20 mm of this point".into());
        };
        let o = t * 9;
        let q = [d.mesh[o] as f64, d.mesh[o + 1] as f64, d.mesh[o + 2] as f64];
        let l = replace(d.get("parts"), entry(q));
        d.set("parts", l);
    }
    let names = |k: &str| Json::Arr(crate::export::named_list(d.get(k)).into_iter().map(|x| Json::Str(x.name)).collect());
    Ok(Json::obj(vec![("parts", names("parts")), ("hotspots", names("hotspots")), ("glb_nodes", Json::Arr(glb_part_names(d)))]))
}

fn history_info(d: &Doc) -> Json {
    let hist: Vec<Json> = if d.hist.is_empty() && !d.mesh.is_empty() { vec![d.base_step("model without a recipe")] } else { d.hist.clone() };
    let mut steps = Vec::new();
    let mut failed = Vec::new();
    for (i, s) in hist.iter().enumerate() {
        let cmd = s.get("command").and_then(Json::as_str).unwrap_or("");
        if cmd == "base" {
            let tris = s.get("snap").and_then(|x| x.get("pos")).and_then(Json::as_str).map(|p| b64_f32(p).len() / 9).unwrap_or(0);
            steps.push(Json::obj(vec![("index", Json::Num(i as f64)), ("command", Json::str("base")),
                ("note", s.get("note").cloned().unwrap_or(Json::Null)), ("triangles", Json::Num(tris as f64)), ("status", Json::str("ok"))]));
            continue;
        }
        let status = s.get("status").and_then(Json::as_str).filter(|x| !x.is_empty()).unwrap_or("ok").to_string();
        let mut o = vec![("index", Json::Num(i as f64)), ("command", Json::str(cmd)), ("args", s.get("args").cloned().unwrap_or(Json::Null)),
                         ("status", Json::Str(status.clone()))];
        if let Some(by) = s.get("by") {
            o.push(("by", by.clone()));
        }
        if let Some(c) = s.get("change").filter(|c| !matches!(c, Json::Null)) {
            o.push(("volume_change_mm3", c.clone()));
        }
        if status != "ok" {
            failed.push(Json::Num(i as f64));
        }
        steps.push(Json::obj(o));
    }
    Json::obj(vec![("steps", Json::Arr(steps)), ("failed", Json::Arr(failed))])
}

// ---------------- правка истории: edit_step, delete_step ----------------

/// zcStepInfo(s, i)
fn step_info(s: &Json, i: usize) -> (Json, bool) {
    let cmd = s.get("command").and_then(Json::as_str).unwrap_or("");
    if cmd == "base" {
        let tris = s.get("snap").and_then(|x| x.get("pos")).and_then(Json::as_str).map(|p| b64_f32(p).len() / 9).unwrap_or(0);
        return (Json::obj(vec![("index", Json::Num(i as f64)), ("command", Json::str("base")),
            ("note", s.get("note").cloned().unwrap_or(Json::Null)), ("triangles", Json::Num(tris as f64)), ("status", Json::str("ok"))]), false);
    }
    let status = s.get("status").and_then(Json::as_str).filter(|x| !x.is_empty()).unwrap_or("ok").to_string();
    let mut o = vec![("index", Json::Num(i as f64)), ("command", Json::str(cmd)), ("args", s.get("args").cloned().unwrap_or(Json::Null)),
                     ("status", Json::Str(status.clone()))];
    if let Some(by) = s.get("by") {
        o.push(("by", by.clone()));
    }
    if let Some(c) = s.get("change").filter(|c| !matches!(c, Json::Null)) {
        o.push(("volume_change_mm3", c.clone()));
    }
    (Json::obj(o), status != "ok")
}

/// поле объекта: есть — на своём месте, нет — в конец (как присваивание в JS)
fn obj_set(o: &mut Json, k: &str, v: Json) {
    if let Json::Obj(kv) = o {
        match kv.iter_mut().find(|(n, _)| n == k) {
            Some(e) => e.1 = v,
            None => kv.push((k.to_string(), v)),
        }
    }
}

/// applySnapshot(base): модель, линии, жёсткие рёбра, точки, эскизы, краски
fn apply_base(d: &mut Doc, s: &Json) {
    let snap = s.get("snap");
    let f = |k: &str| snap.and_then(|x| x.get(k)).filter(|v| !matches!(v, Json::Null)).cloned().unwrap_or_else(arr);
    d.mesh = snap.and_then(|x| x.get("pos")).and_then(Json::as_str).map(b64_f32).unwrap_or_default();
    d.guides = f("guides");
    d.hard = f("hard");
    d.anchors = f("anchors");
    d.sketches = f("sketches");
    d.paints = f("paints");
    // круглые поверхности того же снимка; в старых проектах их нет — текущие остаются
    if let Some(sf) = snap.and_then(|x| x.get("surfs")).filter(|v| matches!(v, Json::Arr(_))) {
        d.set("surfs", sf.clone());
    }
}

/// zcReplay: все шаги с нуля; шаг, который не прошёл, — failed и мимо.
/// Одна отмена возвращает модель до повтора (before — снимок с прежней
/// историей). Err — шаг считается только во вкладке (команда вкладки или
/// булева BSP): документ не меняется
fn replay(d: &mut Doc, before: Snap) -> Result<(), String> {
    let saved_undo = d.undo.clone();
    for i in 0..d.hist.len() {
        let s = d.hist[i].clone();
        let cmd = s.get("command").and_then(Json::as_str).unwrap_or("").to_string();
        if cmd == "base" {
            apply_base(d, &s);
            continue;
        }
        if !RECORDED.contains(&cmd.as_str()) {
            return Err(format!("step {i} ({cmd}) needs the editor open in a browser to rebuild"));
        }
        // JSON.parse(JSON.stringify(s.args)): нет аргументов — пустой объект
        let args = match s.get("args") {
            Some(a @ Json::Obj(_)) => a.clone(),
            _ => Json::obj(vec![]),
        };
        // new_shape в документе сам начинает историю заново (как zcRun) —
        // при повторе история остаётся своей
        let hist = d.hist.clone();
        let res = exec(d, &cmd, &args);
        d.hist = hist;
        match res {
            Ok(r) => {
                obj_set(&mut d.hist[i], "status", Json::str("ok"));
                obj_set(&mut d.hist[i], "change", r.get("volume_change_mm3").cloned().unwrap_or(Json::Null));
            }
            Err(e) if e.contains("the editor") => return Err(format!("step {i} ({cmd}): {e}")),
            Err(e) => obj_set(&mut d.hist[i], "status", Json::Str(format!("failed: {e}"))),
        }
    }
    d.undo = saved_undo;
    d.push_undo(before);
    Ok(())
}

/// zcStepIndex
fn step_index(d: &Doc, v: Option<&Json>) -> Result<usize, String> {
    let k = js_round(num(v));
    if !(k >= 0.0 && k < d.hist.len() as f64) {
        return Err(format!("index must be 0…{}", d.hist.len() as i64 - 1));
    }
    Ok(k as usize)
}

/// zcHistSync: у модели без рецепта история — снимок base
fn hist_sync(d: &mut Doc) {
    if d.hist.is_empty() && !d.mesh.is_empty() {
        let b = d.base_step("model without a recipe");
        d.hist.push(b);
    }
}

fn after_rebuild(d: &mut Doc, extra: Vec<(&'static str, Json)>) -> Json {
    d.save();
    let mut out: Vec<(&'static str, Json)> = Vec::new();
    let mut steps = Vec::new();
    let mut failed = Vec::new();
    for (i, s) in d.hist.iter().enumerate() {
        let (j, bad) = step_info(s, i);
        steps.push(j);
        if bad {
            failed.push(Json::Num(i as f64));
        }
    }
    out.push(("steps", Json::Arr(steps)));
    out.push(("failed", Json::Arr(failed)));
    out.extend(extra);
    out.extend(summary(d));
    Json::obj(out)
}

/// edit_step: переданные ключи заменяются, null — убирает ключ; модель
/// пересобирается повтором всех шагов
fn edit_step(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let pre = d.clone();
    let fail = |d: &mut Doc, pre: Doc, e: String| -> Result<Json, String> {
        *d = pre;
        Err(e)
    };
    hist_sync(d);
    let i = match step_index(d, a.get("index")) {
        Ok(i) => i,
        Err(e) => return fail(d, pre, e),
    };
    if d.hist[i].get("command").and_then(Json::as_str) == Some("base") {
        return fail(d, pre, format!("step {i} is a snapshot without parameters"));
    }
    let Some(Json::Obj(changes)) = a.get("args") else {
        return fail(d, pre, "args must be an object of parameters to change".into());
    };
    let old = d.hist[i].get("args").cloned();
    let mut next: Vec<(String, Json)> = match &old {
        Some(Json::Obj(kv)) => kv.clone(),
        _ => Vec::new(),
    };
    for (k, v) in changes {
        if matches!(v, Json::Null) {
            next.retain(|(n, _)| n != k);
        } else {
            match next.iter_mut().find(|(n, _)| n == k) {
                Some(e) => e.1 = v.clone(),
                None => next.push((k.clone(), v.clone())),
            }
        }
    }
    let before = d.snap();
    obj_set(&mut d.hist[i], "args", Json::Obj(next));
    if let Err(e) = replay(d, before) {
        return fail(d, pre, e);
    }
    let mut extra = vec![("edited", Json::Num(i as f64))];
    if let Some(o) = old {
        extra.push(("previous_args", o));
    }
    Ok(after_rebuild(d, extra))
}

/// delete_step: шаг (не нулевой) убирается, модель пересобирается
fn delete_step(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let pre = d.clone();
    hist_sync(d);
    let i = match step_index(d, a.get("index")) {
        Ok(i) => i,
        Err(e) => {
            *d = pre;
            return Err(e);
        }
    };
    if i == 0 {
        *d = pre;
        return Err("step 0 starts the model — begin a new one with new_shape instead".into());
    }
    let before = d.snap();
    let gone = d.hist.remove(i);
    if let Err(e) = replay(d, before) {
        *d = pre;
        return Err(e);
    }
    let (info, _) = step_info(&gone, i);
    Ok(after_rebuild(d, vec![("deleted", info)]))
}

// ---------------- замеры и покраска ----------------

/// MEASURE_COLORS: имя и русское имя цвета замера
const MEASURE_COLORS: [(&str, &str); 8] = [("yellow", "жёлтый"), ("red", "красный"), ("green", "зелёный"), ("blue", "синий"),
    ("silver", "серебристый"), ("purple", "фиолетовый"), ("lime", "салатовый"), ("orange", "оранжевый")];

fn measures_of(d: &Doc) -> Vec<Json> {
    match d.get("measures") {
        Some(Json::Arr(l)) => l.clone(),
        _ => Vec::new(),
    }
}
/// m.c % MEASURE_COLORS.length
fn measure_color(m: &Json) -> (&'static str, &'static str) {
    let c = num(m.get("c"));
    let i = if c.is_finite() { (c.trunc() as i64).rem_euclid(8) as usize } else { 0 };
    MEASURE_COLORS[i]
}
fn v3_raw(j: Option<&Json>) -> V3 {
    match j {
        Some(Json::Arr(a)) => [num(a.first()), num(a.get(1)), num(a.get(2))],
        _ => [f64::NAN; 3],
    }
}

/// measuresList()
fn measures_list(d: &Doc) -> Vec<Json> {
    measures_of(d)
        .iter()
        .map(|m| {
            let (a, b) = (v3_raw(m.get("a")), v3_raw(m.get("b")));
            let dv = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let (name, ru) = measure_color(m);
            Json::obj(vec![
                ("id", m.get("id").cloned().unwrap_or(Json::Null)),
                ("color", Json::str(name)),
                ("color_ru", Json::str(ru)),
                ("a", m.get("a").cloned().unwrap_or(Json::Null)),
                ("b", m.get("b").cloned().unwrap_or(Json::Null)),
                ("distance", Json::Num(fixed(crate::solids::length(dv), 3))),
                ("dx", Json::Num(fixed(dv[0], 3))),
                ("dy", Json::Num(fixed(dv[1], 3))),
                ("dz", Json::Num(fixed(dv[2], 3))),
            ])
        })
        .collect()
}

/// add_measurement: measurePin(a, b) — следующий свободный цвет
fn add_measurement(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let (Some(Json::Arr(_)), Some(Json::Arr(_))) = (a.get("a"), a.get("b")) else {
        return Err("a and b are points [x, y, z]".into());
    };
    let (pa, pb) = (v3_raw(a.get("a")), v3_raw(a.get("b")));
    let mut ms = measures_of(d);
    // measureNextColor: первый цвет, которого нет на модели; все заняты — по кругу
    let c = (0..MEASURE_COLORS.len())
        .find(|&i| !ms.iter().any(|m| num(m.get("c")) == i as f64))
        .unwrap_or(ms.len() % MEASURE_COLORS.len());
    d.measure_seq += 1.0;
    let v3a = |v: V3| Json::Arr(v.iter().map(|&x| Json::Num(fixed(x, 6))).collect());
    ms.push(Json::obj(vec![("id", Json::Num(d.measure_seq)), ("a", v3a(pa)), ("b", v3a(pb)), ("c", Json::Num(c as f64))]));
    d.set("measures", Json::Arr(ms));
    d.save();
    let (name, ru) = MEASURE_COLORS[c];
    Ok(Json::obj(vec![
        ("color", Json::str(name)),
        ("color_ru", Json::str(ru)),
        ("distance", Json::Num(fixed(crate::solids::dist(pa, pb), 3))),
    ]))
}

/// clear_measurements: все или один — по id или имени цвета
fn clear_measurements(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let which = a.get("which").filter(|w| !matches!(w, Json::Null));
    let ms = measures_of(d);
    let before = ms.len();
    let kept: Vec<Json> = match which {
        None => Vec::new(),
        Some(Json::Str(s)) if s == "all" => Vec::new(),
        Some(w) => {
            let id = num(Some(w));
            ms.into_iter()
                .filter(|m| {
                    let (name, ru) = measure_color(m);
                    let same_name = matches!(w, Json::Str(s) if s == name || s == ru);
                    num(m.get("id")) != id && !same_name
                })
                .collect()
        }
    };
    let removed = before - kept.len();
    let left = kept.len();
    if removed > 0 {
        d.set("measures", Json::Arr(kept));
        d.save();
    }
    Ok(Json::obj(vec![("removed", Json::Num(removed as f64)), ("left", Json::Num(left as f64))]))
}

/// paintsInfo(): краски с пометкой lost (грань больше не найдена)
fn paints_info(d: &Doc) -> (Json, Vec<u8>) {
    let gs = guides_vec(d);
    let hard = hard_vec(d);
    let ctx = crate::paint::Ctx::new(&d.mesh, &gs, d.get("surfs"), &hard);
    let list = crate::paint::Paint::list(&d.paints);
    let (st, lost) = if list.is_empty() { (vec![0u8; d.mesh.len() / 9], Vec::new()) } else { crate::paint::resolve(&ctx, &list) };
    let info = list
        .iter()
        .zip(lost.iter())
        .map(|(pt, &l)| {
            let mut kv = vec![("point", pt.p.clone()), ("normal", pt.n.clone()), ("filament", Json::Num(pt.f))];
            if pt.b {
                kv.push(("body", Json::Bool(true)));
            }
            kv.push(("lost", Json::Bool(l)));
            Json::obj(kv)
        })
        .collect();
    (Json::Arr(info), st)
}

/// филамент каждого треугольника для 3MF (null — красок нет)
fn paint_states(d: &Doc) -> Option<Vec<u8>> {
    if Doc::len_of(&d.paints) == 0 {
        return None;
    }
    Some(paints_info(d).1)
}

/// paint_face: то же, что Shift+1…8 по выбранным граням; body: true —
/// Ctrl+Shift+1…8, всё тело под точкой
fn paint_face(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let f = js_round(num(a.get("filament")));
    let body = truthy(a.get("body"));
    let single;
    let list: &[Json] = match a.get("faces") {
        Some(Json::Arr(l)) => l,
        _ => {
            single = vec![Json::obj(vec![("point", a.get("point").cloned().unwrap_or(Json::Null)),
                                         ("normal", a.get("normal").cloned().unwrap_or(Json::Null))])];
            &single
        }
    };
    if list.is_empty() {
        return Err("give point (and normal) or faces".into());
    }
    let mut faces: Vec<(V3, V3)> = Vec::new();
    // точки на отдельных деталях: деталь красится целиком (только body: true)
    let mut on_obj: Vec<(usize, usize)> = Vec::new(); // (номер в faces-ответе, деталь)
    for (i, fc) in list.iter().enumerate() {
        let empty = Json::obj(vec![]);
        let fc = if matches!(fc, Json::Obj(_)) { fc } else { &empty };
        let p = v3_arg(fc, "point").map_err(|_| format!("faces[{i}].point must be [x, y, z] in mm"))?;
        if let Some(k) = object_at(d, p) {
            if !body {
                return Err(format!("faces[{i}].point is on the separate part \"{}\" — paint it whole with body: true", objects_of(d)[k].name));
            }
            if !(f >= 1.0 && f <= 8.0) {
                return Err("filament must be 1…8".into());
            }
            on_obj.push((i, k));
            continue;
        }
        let mut n = if truthy(fc.get("normal")) {
            Some(crate::solids::normalize(v3_arg(fc, "normal").map_err(|_| format!("faces[{i}].normal must be [x, y, z] in mm"))?))
        } else {
            None
        };
        let t = crate::solids::face_at(&d.mesh, p, n).ok_or_else(|| format!("no face at faces[{i}].point"))?;
        if n.is_none() {
            n = Some(crate::solids::tri_normal(&d.mesh, t));
        }
        faces.push((p, n.unwrap()));
    }
    let snap = d.snap();
    let res = {
        let gs = guides_vec(d);
        let hard = hard_vec(d);
        let ctx = crate::paint::Ctx::new(&d.mesh, &gs, d.get("surfs"), &hard);
        let mut list = crate::paint::Paint::list(&d.paints);
        let r = if faces.is_empty() { Vec::new() } else { crate::paint::paint_faces(&ctx, &mut list, &faces, f, body)? };
        d.paints = crate::paint::Paint::to_json(&list);
        r
    };
    // ответ по порядку точек: деталь — {filament, triangles, part}
    let res = if on_obj.is_empty() {
        res
    } else {
        let mut objs = objects_of(d);
        let mut it = res.into_iter();
        let mut out = Vec::new();
        for i in 0..list.len() {
            match on_obj.iter().find(|(j, _)| *j == i) {
                Some(&(_, k)) => {
                    objs[k].f = f;
                    out.push(Json::obj(vec![("filament", Json::Num(f)), ("triangles", Json::Num((objs[k].mesh.len() / 9) as f64)),
                                            ("part", Json::Str(objs[k].name.clone()))]));
                }
                None => out.extend(it.next()),
            }
        }
        d.set("objects", objects_json(&objs));
        out
    };
    d.push_undo(snap);
    let (paints, _) = paints_info(d);
    let mut out = vec![("faces", Json::Arr(res)), ("paints", paints)];
    out.extend(summary(d));
    Ok(Json::obj(out))
}

// ---------------- открытие файлов: open_project, import_3mf ----------------

/// v3a(a3v(a)): точка с 6 знаками
fn v3a6(j: Option<&Json>) -> Json {
    Json::Arr(v3_raw(j).iter().map(|&x| Json::Num(fixed(x, 6))).collect())
}
/// x | 0
fn int32(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    (x.trunc().rem_euclid(4294967296.0) as u64 as u32) as i32 as f64
}
fn list_of(v: Option<&Json>) -> Vec<Json> {
    match v {
        Some(Json::Arr(l)) => l.clone(),
        _ => Vec::new(),
    }
}
/// v || [] — пустое значение даёт пустой список
fn or_arr(v: Option<&Json>) -> Json {
    v.filter(|x| truthy(Some(x))).cloned().unwrap_or_else(arr)
}
/// линии после restoreGuides, как их пишет projectData
fn norm_guides(v: Option<&Json>) -> Json {
    Json::Arr(list_of(v).iter().map(|g| {
        let curve = if truthy(g.get("curve")) { g.get("curve").cloned().unwrap() } else { Json::Num(0.0) };
        Json::obj(vec![("a", v3a6(g.get("a"))), ("b", v3a6(g.get("b"))), ("noExt", Json::Bool(truthy(g.get("noExt")))), ("curve", curve)])
    }).collect())
}
fn norm_hard(v: Option<&Json>) -> Json {
    Json::Arr(list_of(v).iter().map(|h| Json::obj(vec![("a", v3a6(h.get("a"))), ("b", v3a6(h.get("b")))])).collect())
}
fn norm_anchors(v: Option<&Json>) -> Json {
    Json::Arr(list_of(v).iter().map(|a| {
        let bend = match a.get("bend") {
            Some(b) if truthy(Some(b)) => {
                let mut o = vec![("pts0", Json::Arr(list_of(b.get("pts0")).iter().map(|p| v3a6(Some(p))).collect()))];
                if let Some(t) = b.get("t") {
                    o.push(("t", t.clone()));
                }
                if let Some(j) = b.get("j") {
                    o.push(("j", j.clone()));
                }
                Json::obj(o)
            }
            _ => Json::Null,
        };
        Json::obj(vec![("pos", v3a6(a.get("pos"))), ("bend", bend)])
    }).collect())
}
/// {name, p} у деталей и горячих точек
fn norm_named(v: Option<&Json>) -> Json {
    Json::Arr(list_of(v).iter().map(|x| {
        let mut o = Vec::new();
        if let Some(n) = x.get("name") {
            o.push(("name", n.clone()));
        }
        o.push(("p", x.get("p").cloned().unwrap_or(Json::Null)));
        Json::obj(o)
    }).collect())
}
/// zcHistFromJSON → zcHistToJSON: история проекта в том виде, как её пишет вкладка.
/// Битый снимок base — истории нет (как catch в loadProjectData)
fn norm_hist(v: Option<&Json>) -> Vec<Json> {
    let mut out = Vec::new();
    for s in list_of(v) {
        let cmd = s.get("command");
        if cmd.and_then(Json::as_str) == Some("base") {
            let Some(snap) = s.get("snap").filter(|x| matches!(x, Json::Obj(_))) else { return Vec::new() };
            let Some(pos) = snap.get("pos").and_then(Json::as_str) else { return Vec::new() };
            let mut o = vec![("command", Json::str("base"))];
            if let Some(n) = s.get("note") {
                o.push(("note", n.clone()));
            }
            let mut sn = vec![
                ("pos", Json::Str(f32_b64(&b64_f32(pos)))),
                ("guides", norm_guides(snap.get("guides"))),
                ("hard", norm_hard(snap.get("hard"))),
                ("anchors", norm_anchors(snap.get("anchors"))),
                ("sketches", or_arr(snap.get("sketches"))),
                ("paints", or_arr(snap.get("paints"))),
            ];
            // surfs — только если были (старые проекты без них: как undefined во вкладке)
            if let Some(sf) = snap.get("surfs").filter(|v| matches!(v, Json::Arr(_))) {
                sn.push(("surfs", sf.clone()));
            }
            o.push(("snap", Json::obj(sn)));
            out.push(Json::obj(o));
        } else {
            let mut o = vec![("command", cmd.cloned().unwrap_or(Json::Null))];
            if let Some(a) = s.get("args") {
                o.push(("args", a.clone()));
            }
            o.push(("status", s.get("status").filter(|x| truthy(Some(x))).cloned().unwrap_or_else(|| Json::str("ok"))));
            o.push(("change", s.get("change").cloned().unwrap_or(Json::Null)));
            if let Some(by) = s.get("by").filter(|x| truthy(Some(x))) {
                o.push(("by", by.clone()));
            }
            out.push(Json::obj(o));
        }
    }
    out
}
/// конец имени без учёта регистра (как /\.ext$/i)
fn strip_ext(name: &str, exts: &[&str]) -> String {
    let low = name.to_ascii_lowercase();
    for e in exts {
        if low.ends_with(e) {
            return name[..name.len() - e.len()].to_string();
        }
    }
    name.to_string()
}
/// Math.max по числам: NaN — NaN
fn js_max(vals: impl Iterator<Item = f64>) -> f64 {
    let mut m = f64::NEG_INFINITY;
    for v in vals {
        if v.is_nan() {
            return f64::NAN;
        }
        if v > m {
            m = v;
        }
    }
    m
}

/// loadProjectData: проект целиком — сетка, линии, точки, имена, замеры,
/// краски, камера и история шагов; отмена начинается заново
fn load_project(d: &mut Doc, p: &Json, name: &str) -> Result<(), String> {
    if p.get("format").and_then(Json::as_str) != Some("zerocad") {
        return Err("not a GraviCAD project".into());
    }
    if num(p.get("version")) > 1.0 {
        return Err("project from a newer GraviCAD".into());
    }
    if let Some(Json::Str(sh)) = p.get("shape") {
        if ["cube", "wheel", "sphere", "pyramid", "cylinder"].contains(&sh.as_str()) {
            d.set("shape", Json::Str(sh.clone()));
        }
    }
    if let Some(Json::Obj(kv)) = p.get("params") {
        let mut params = d.get("params").cloned().unwrap_or_else(|| default_params(40.0));
        for (k, v) in kv {
            if ["dia", "thk", "sh", "n", "dep", "w"].contains(&k.as_str()) {
                obj_set(&mut params, k, Json::Num(num(Some(v))));
            }
        }
        d.set("params", params);
    }
    d.mesh = p.get("mesh").and_then(Json::as_str).map(b64_f32).unwrap_or_default();
    d.hard = norm_hard(p.get("hard"));
    d.guides = norm_guides(p.get("guides"));
    d.anchors = norm_anchors(p.get("anchors"));
    let cs0 = if truthy(p.get("curveSeq")) { num(p.get("curveSeq")) } else { 0.0 };
    let curves: Vec<f64> = list_of(Some(&d.guides)).iter().map(|g| num(g.get("curve"))).collect();
    d.set("curveSeq", Json::Num(js_max(std::iter::once(cs0).chain(curves).chain(std::iter::once(0.0)))));
    d.sketches = or_arr(p.get("sketches"));
    d.set("parts", norm_named(p.get("parts")));
    // отдельные детали проекта: {name, mesh, f}
    let objs: Vec<SideObj> = list_of(p.get("objects")).iter().map(|x| SideObj {
        name: x.get("name").and_then(Json::as_str).unwrap_or("").to_string(),
        mesh: x.get("mesh").and_then(Json::as_str).map(b64_f32).unwrap_or_default(),
        f: { let f = int32(num(x.get("f"))); if (1.0..=8.0).contains(&f) { f } else { 1.0 } },
    }).filter(|o| !o.mesh.is_empty() && o.mesh.len() % 9 == 0).collect();
    d.set("objects", objects_json(&objs));
    d.set("hotspots", norm_named(p.get("hotspots")));
    d.set("trace", p.get("trace").cloned().unwrap_or(Json::Null));
    let ms: Vec<Json> = list_of(p.get("measures"))
        .iter()
        .map(|m| Json::obj(vec![("id", m.get("id").cloned().unwrap_or(Json::Null)), ("a", m.get("a").cloned().unwrap_or(Json::Null)),
                                ("b", m.get("b").cloned().unwrap_or(Json::Null)), ("c", Json::Num(int32(num(m.get("c")))))]))
        .collect();
    d.measure_seq = js_max(std::iter::once(0.0).chain(ms.iter().map(|m| num(m.get("id")))));
    d.set("measures", Json::Arr(ms));
    d.paints = Json::Arr(list_of(p.get("paints"))
        .iter()
        .map(|pt| (pt, int32(num(pt.get("f")))))
        // 1 — только поверх краски тела (грань вернули основному)
        .filter(|&(_, f)| (1.0..=8.0).contains(&f))
        .map(|(pt, f)| {
            let mut kv = vec![("p", pt.get("p").cloned().unwrap_or(Json::Null)), ("n", pt.get("n").cloned().unwrap_or(Json::Null)), ("f", Json::Num(f))];
            if matches!(pt.get("b"), Some(Json::Bool(true))) {
                kv.push(("b", Json::Bool(true)));
            }
            Json::obj(kv)
        })
        .collect());
    d.set("surfs", match p.get("surfs") {
        Some(Json::Arr(l)) => Json::Arr(l.clone()),
        _ => arr(),
    });
    if let Some(c) = p.get("camera").filter(|c| truthy(Some(c))) {
        let g = |k: &str| c.get(k).cloned().unwrap_or(Json::Null);
        d.set("camera", Json::obj(vec![("yaw", g("yaw")), ("pitch", g("pitch")), ("camDist", g("camDist")), ("target", v3a6(c.get("target")))]));
    }
    d.undo.clear();
    // щепки из старого файла отравляют следующие операции — чистка сразу;
    // история грузится после неё
    let lock = d.lock();
    if let Some(m) = zc_core::tidy_slivers(&d.mesh, 0.05, &lock) {
        d.mesh = m;
    }
    d.hist = norm_hist(p.get("history"));
    // старый проект: в снимке base нет круглых поверхностей — берём
    // поверхности файла. Без них повтор истории оставлял текущие, и после
    // правки глубины рядом с отверстием жила стенка прежнего
    let sf = d.get("surfs").cloned().unwrap_or_else(arr);
    if let Some(Json::Obj(kv)) = d.hist.first_mut() {
        if let Some((_, Json::Obj(sn))) = kv.iter_mut().find(|(k, _)| k == "snap") {
            if !sn.iter().any(|(k, _)| k == "surfs") {
                sn.push(("surfs".to_string(), sf));
            }
        }
    }
    d.name = strip_ext(name, &[".zcad"]);
    Ok(())
}

/// importMeshArray: чужая сетка — новая модель без линий и точек, отмена вернёт прежнюю
fn import_mesh(d: &mut Doc, raw: &[f32], name: &str) -> Result<(), String> {
    if raw.is_empty() || raw.len() % 9 != 0 || raw.iter().any(|v| !v.is_finite()) {
        return Err(format!("no valid triangles in {name}"));
    }
    // Импорт — новый документ, как open_project и new_shape: стек отмены
    // чистим. Было push_undo: один и тот же import_3mf отвечал undo_steps 0,
    // если свой проект внутри 3MF подошёл (load_project чистит стек), и 1,
    // если подошла только сетка. А отмена после импорта возвращала модель
    // прошлого файла при пустой истории — в стрессе прогоны становились
    // зависимыми: `undo` первым же шагом после import_3mf отдавал сетку
    // предыдущего прогона и считался сбоем (загибы 0 -> 1, 0 -> 13, 0 -> 1844)
    d.undo.clear();
    // та же сетка ключей, что у правок
    d.mesh = raw.iter().map(|&x| (js_round(x as f64 * 1000.0) / 1000.0) as f32).collect();
    d.guides = arr();
    d.anchors = arr();
    d.set("curveSeq", Json::Num(0.0));
    d.hard = arr();
    d.paints = arr();
    d.set("surfs", arr());
    clear_parts(d);
    cleanup(d);
    let lock = d.lock();
    if let Some(m) = zc_core::tidy_slivers(&d.mesh, 0.05, &lock) {
        d.mesh = m;
    }
    // healImportCracks: Т-стыки и трещины после округления (почти плоские
    // треугольники стали нулевыми и выброшены) — весь ремонт healAll;
    // не стало лучше — откат
    let bad0 = zc_core::open_edge_count(&d.mesh) + zc_core::non_manifold_edge_count(&d.mesh);
    if bad0 > 0 {
        if let Some(m) = zc_core::heal_all(&d.mesh) {
            if zc_core::open_edge_count(&m) + zc_core::non_manifold_edge_count(&m) < bad0 {
                d.mesh = m;
            }
        }
    }
    fix_folds(d);
    // камера на модель
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for v in d.mesh.chunks_exact(3) {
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
    let maxd = js_max([hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2], 1.0].into_iter());
    let target: Vec<Json> = (0..3).map(|k| Json::Num(fixed((lo[k] + hi[k]) * 0.5, 6))).collect();
    let mut cam = d.get("camera").cloned().unwrap_or_else(|| default_camera(40.0));
    obj_set(&mut cam, "camDist", Json::Num((maxd * 1.9).max(60.0)));
    obj_set(&mut cam, "target", Json::Arr(target));
    d.set("camera", cam);
    d.name = strip_ext(name, &[".stl", ".3mf", ".obj", ".glb"]);
    d.hist.clear(); // история — снимок base (допишет call)
    Ok(())
}

/// projectMatchesMesh: проект внутри 3MF годится, только если сетка та же
fn project_matches(p: &Json, tris: &[f32]) -> bool {
    if p.get("format").and_then(Json::as_str) != Some("zerocad") {
        return false;
    }
    let Some(m) = p.get("mesh").and_then(Json::as_str).filter(|s| !s.is_empty()) else { return false };
    // сетка 3MF — главное тело и отдельные детали подряд
    let mut pm = b64_f32(m);
    if let Some(Json::Arr(objs)) = p.get("objects") {
        for o in objs {
            pm.extend(o.get("mesh").and_then(Json::as_str).map(b64_f32).unwrap_or_default());
        }
    }
    let bbox = |a: &[f32]| {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for v in a.chunks_exact(3) {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k] as f64);
                hi[k] = hi[k].max(v[k] as f64);
            }
        }
        (lo, hi)
    };
    let ((l1, h1), (l2, h2)) = (bbox(&pm), bbox(tris));
    let (v1, v2) = (mesh_volume(&pm), mesh_volume(tris));
    (v1 - v2).abs() <= 0.01f64.max(v1.abs() * 1e-6) && crate::solids::dist(l1, l2) < 0.01 && crate::solids::dist(h1, h2) < 0.01
}

/// ответ открытия: свои поля, затем zcSummary (Object.assign — совпавшие ключи на своих местах)
fn opened_result(d: &Doc, head: Vec<(&'static str, Json)>) -> Json {
    let mut o = Json::obj(head);
    for (k, v) in summary(d) {
        obj_set(&mut o, k, v);
    }
    o
}

/// open_project: .zcad целиком — то же, что Open project
fn open_project(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let (bytes, name, _) = crate::agent::read_file(a, "open_project")?;
    let p = Json::parse(&String::from_utf8_lossy(&bytes)).ok_or("not a GraviCAD project (.zcad is JSON)")?;
    load_project(d, &p, &name)?;
    let steps = d.hist.len();
    Ok(opened_result(d, vec![("opened", Json::str("project")), ("history_steps", Json::Num(steps as f64)), ("lines", Json::Null)]))
}

/// import_3mf: свой 3MF с той же сеткой — проект целиком, чужой — только сетка
fn import_3mf(d: &mut Doc, a: &Json) -> Result<Json, String> {
    let (bytes, name, _) = crate::agent::read_file(a, "import_3mf")?;
    let parts = crate::threemf::read_parts(&bytes)?;
    let tris: Vec<f32> = parts.iter().flat_map(|(_, m)| m.iter().copied()).collect();
    let project = crate::threemf::read_project(&bytes).and_then(|t| Json::parse(&t));
    let opened = match project.filter(|p| project_matches(p, &tris)) {
        Some(p) => {
            load_project(d, &p, &strip_ext(&name, &[".3mf"]))?;
            "project"
        }
        None => {
            // касающиеся объекты — отдельными деталями, без сварки с телом
            let (main, objs) = split_parts(&parts);
            import_mesh(d, &main, &name)?;
            if !objs.is_empty() {
                d.set("objects", objects_json(&objs));
            }
            "mesh"
        }
    };
    Ok(opened_result(d, vec![("opened", Json::str(opened)), ("lines", Json::Null)]))
}

/// Выполнить команду документом. Ok — ответ, как `result` у вкладки.
/// Параметры inspect — бит в бит с zcInspectOpts (web/app.js)
fn inspect_opts(a: &Json) -> Result<zc_core::InspectOpts, String> {
    let num = |k: &str, d: f64| -> Result<f64, String> {
        match a.get(k) {
            None | Some(Json::Null) => Ok(d),
            Some(Json::Num(x)) if x.is_finite() => Ok(*x),
            _ => Err(format!("{k} must be a number")),
        }
    };
    let (mw, ov) = (num("min_wall", 0.8)?, num("max_overhang_deg", 45.0)?);
    if !(0.0..=20.0).contains(&mw) {
        return Err("min_wall must be 0…20 mm".into());
    }
    if !(0.0..=90.0).contains(&ov) {
        return Err("max_overhang_deg must be 0…90".into());
    }
    let bed = match a.get("bed") {
        None | Some(Json::Null) => None,
        Some(Json::Arr(v)) if v.len() == 3 && v.iter().all(|x| x.as_f64().is_some_and(|x| x > 0.0)) => {
            Some([v[0].as_f64().unwrap(), v[1].as_f64().unwrap(), v[2].as_f64().unwrap()])
        }
        _ => return Err("bed must be [x, y, z] in mm, all > 0".into()),
    };
    Ok(zc_core::InspectOpts { min_wall: mw, max_overhang_deg: ov, bed })
}

pub fn call(name: &str, args: &Json) -> Result<Json, String> {
    let (seq, data) = crate::session_snapshot();
    let mut g = DOC.lock().unwrap_or_else(|p| {
        // прошлая команда упала вне guarded: документ недоделан, взять из сеанса
        DOC.clear_poison();
        let mut g = p.into_inner();
        *g = None;
        g
    });
    // сеанс сменила вкладка (или документа ещё нет) — взять его заново
    if g.as_ref().map_or(true, |d| d.seq != seq) {
        *g = Some(match &data {
            Some(b) => Doc::from_session(seq, b),
            None => Doc::empty(seq),
        });
    }
    let d = g.as_mut().unwrap();
    let opens = name == "open_project" || name == "import_3mf";
    // пустое тело после шага (вычли всё) — undo его вернёт, как во вкладке
    let undoable = name == "undo" && !d.undo.is_empty();
    // и правка истории вернёт: шаг, стёрший тело, можно поправить обратно
    // (grid --wide 70400018: вырез глубже плиты, прежнюю глубину не вернуть)
    let editable = matches!(name, "edit_step" | "delete_step" | "get_history") && !d.hist.is_empty();
    if d.mesh.is_empty() && name != "new_shape" && !opens && !undoable && !editable {
        return Err("there is no model yet — start with new_shape".into());
    }
    let record = RECORDED.contains(&name);
    // модель без рецепта: история начинается со снимка (как zcHistSync)
    let pushed_base = record && name != "new_shape" && d.hist.is_empty();
    if pushed_base {
        let b = d.base_step("model without a recipe");
        d.hist.push(b);
    }
    let Some(res) = guarded(d, name, args) else {
        // модель могла остаться недоделанной — следующая команда возьмёт её
        // из сеанса, какой она была до этой
        *g = None;
        return Err(format!("{name}: internal error in the geometry engine — the command is undone, the model is as it was before it"));
    };
    match res {
        Ok(mut r) => {
            if record {
                let change = r.get("volume_change_mm3").cloned().unwrap_or(Json::Null);
                d.hist.push(Json::obj(vec![("command", Json::str(name)), ("args", args.clone()), ("status", Json::str("ok")), ("change", change)]));
                // как zcRun: номер записанного шага в истории
                if let Json::Obj(kv) = &mut r {
                    kv.push(("history_step".into(), Json::Num((d.hist.len() - 1) as f64)));
                }
                d.save();
            } else if opens {
                // проект несёт историю — она уже загружена; чужая сетка — base
                if d.hist.is_empty() {
                    let note = if name == "open_project" { "project without a recipe" } else { "imported 3MF" };
                    let b = d.base_step(note);
                    d.hist.push(b);
                }
                if let Json::Obj(kv) = &mut r {
                    kv.push(("history_step".into(), Json::Num((d.hist.len() - 1) as f64)));
                }
                d.save();
            } else if name == "undo" {
                d.save();
            }
            Ok(r)
        }
        Err(e) => {
            // неудачная команда историю не пишет; снимок «без рецепта», который
            // она же и завела, убираем (base импорта или проекта остаётся)
            if pushed_base && d.hist.len() == 1 && d.hist[0].get("command").and_then(Json::as_str) == Some("base") {
                d.hist.clear();
            }
            Err(e)
        }
    }
}

/// exec, но сбой внутри (паника) — None, а не упавший поток с запертым
/// документом: после него сервер не отвечал ни на одну команду
fn guarded(d: &mut Doc, name: &str, args: &Json) -> Option<Result<Json, String>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exec(d, name, args))).ok()
}

/// zcExec: команда без записи в историю (повтор шагов идёт через неё же)
fn exec(d: &mut Doc, name: &str, args: &Json) -> Result<Json, String> {
    // zcExec: lastBoolPath сбрасывается; pattern разбирается до команды
    #[cfg(test)]
    assert_ne!(name, "test_panic");
    d.last_bool = "";
    d.pattern = None;
    let pat = args.get("pattern").filter(|p| !matches!(p, Json::Null)).cloned();
    if let Some(pj) = &pat {
        if !PATTERN_COMMANDS.contains(&name) {
            return Err(format!("pattern is not supported by {name}"));
        }
        match pattern_from(pj) {
            Ok(m) => d.pattern = Some(m),
            Err(e) => return Err(e),
        }
    }
    // Выбор по смыслу (select.rs): face "top", edges "top_rim" — в точки до
    // команды; в историю (call) уходят сами слова
    let (sel_args, selected) = if d.mesh.is_empty() {
        (args.clone(), None)
    } else {
        let gs = guides_vec(d);
        let pos = d.mesh.clone();
        let (gl, an, hard) = (guide_pairs(d), anchors_vec(d), hard_vec(d));
        crate::select::resolve(name, args, &pos, &|t| crate::face::face_patch_at(&pos, &gs, t).tris, &|| crate::edges::extract(&pos, &gl, &an, &hard).chains)?
    };
    let args = &sel_args;
    // Тело после команды обязано остаться целым. Открытое или немногообразное
    // ребро — дыра, загиб (плёнка нулевой толщины: два треугольника лежат
    // друг на друге навстречу) — тоже дыра для слайсера. Команды из списков
    // отдавали такое тело молча: в стрессе это были 18 сбоев из 27 по загибам
    // и 3 BROKEN по дырам. Теперь счёт заново, и если стало хуже — полный
    // откат по стопке отмены и ошибка, как у выдавливания при открытых
    // рёбрах. Лечилки (`fix_folds`, ремонт внутри команды) к этому моменту
    // уже отработали
    let guard = HEALTH_GUARD.contains(&name);
    let folds_too = FOLD_GUARD.contains(&name);
    let (f0, o0, n0, u0) = if guard {
        (zc_core::fold_kinds(&d.mesh).0, zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh), d.undo.len())
    } else {
        (0, 0, 0, 0)
    };
    let snap0 = if guard { Some(d.snap()) } else { None };
    let res = match name {
        "inspect" => {
            let o = inspect_opts(args)?;
            Json::parse(&zc_core::inspect(&d.mesh, &o)).ok_or_else(|| "inspect: bad answer of the core".to_string())
        }
        "get_state" => {
            let mut r = summary(d);
            r.push(("round_faces", crate::paint::round_faces(&d.mesh, d.get("surfs"))));
            Ok(Json::obj(r))
        }
        "open_project" => open_project(d, args),
        "import_3mf" => import_3mf(d, args),
        "get_history" => Ok(history_info(d)),
        "new_shape" => new_shape(d, args),
        "add_frustum" => add_frustum(d, args),
        "add_revolve" => add_revolve(d, args),
        "add_sweep" => add_sweep(d, args),
        "add_hole" => add_hole(d, args),
        "loft_profiles" => loft_profiles(d, args),
        "revolve_profile" => revolve_profile(d, args),
        "sweep_profile" => sweep_profile(d, args),
        "mirror_body" => mirror_body(d, args),
        "transform_body" => transform_body(d, args),
        "pattern_body" => pattern_body(d, args),
        "lay_flat" => lay_flat(d, args),
        "cut_plane" => cut_plane(d, args),
        "extrude_face" => extrude_face(d, args),
        "cut_through" => cut_through(d, args),
        "add_text" => add_text(d, args),
        "extrude_text" => extrude_text(d, args),
        "bevel_outline" => bevel_outline(d, args),
        "bevel_edges" => bevel_edges(d, args),
        "shell_body" => shell_body(d, args),
        "move_edge" => move_edge(d, args),
        "draw_line" => draw_line(d, args),
        "draw_circle" => draw_circle(d, args),
        "draw_curve" => draw_curve(d, args),
        "bend_line" => bend_line(d, args),
        "undo" => undo(d),
        "edit_step" => edit_step(d, args),
        "delete_step" => delete_step(d, args),
        "get_measurements" => Ok(Json::obj(vec![("measurements", Json::Arr(measures_list(d)))])),
        "add_measurement" => add_measurement(d, args),
        "clear_measurements" => clear_measurements(d, args),
        "paint_face" => paint_face(d, args),
        "get_paints" => {
            let (paints, _) = paints_info(d);
            Ok(Json::obj(vec![("paints", paints), ("filament_colors", Json::Arr(crate::paint::FILAMENTS.iter().map(|c| Json::str(c)).collect()))]))
        }
        "export_stl" => {
            let b = stl_bytes(&all_tris(d));
            let name = if truthy(args.get("name")) { str_arg(args, "name").unwrap_or_default() } else { d.name.clone() };
            let mut out = vec![("stl_base64", Json::Str(base64_encode(&b))), ("name", Json::Str(name)), ("bytes", Json::Num(b.len() as f64))];
            out.extend(summary(d));
            Ok(Json::obj(out))
        }
        "export_3mf" => {
            let proj = d.project().dump();
            let st = paint_states(d);
            let b = write_3mf(d, &proj, st.as_deref());
            Ok(file_result(d, args, &b, "3mf", vec![("project_inside", Json::Bool(true))]))
        }
        "save_file" => {
            let fmt = str_arg(args, "format").unwrap_or_default().to_lowercase();
            let fmt = fmt.strip_prefix('.').unwrap_or(&fmt).to_string();
            match fmt.as_str() {
                "zcad" => Ok(file_result(d, args, d.project().dump().as_bytes(), "zcad", vec![])),
                "stl" => Ok(file_result(d, args, &stl_bytes(&all_tris(d)), "stl", vec![])),
                "3mf" => {
                    let proj = d.project().dump();
                    let st = paint_states(d);
                    Ok(file_result(d, args, &write_3mf(d, &proj, st.as_deref()), "3mf", vec![]))
                }
                "glb" => glb_bytes(d).map(|b| file_result(d, args, &b, "glb", vec![])),
                "obj" => Ok(file_result(d, args, crate::export::obj(&d.mesh, &d.name, crate::BUILD).as_bytes(), "obj", vec![])),
                "step" => {
                    // STEP описывает твёрдое тело: с дырой файл был бы неверным
                    if crate::face::count_boundary_edges(&d.mesh) != 0 {
                        Err("STEP needs a closed solid — the model has open edges".into())
                    } else {
                        let txt = crate::export::step(&d.mesh, &d.name, crate::BUILD, &crate::export::iso_now());
                        Ok(file_result(d, args, txt.as_bytes(), "step", vec![]))
                    }
                }
                _ => Err("format must be zcad, stl, 3mf, glb, obj or step".into()),
            }
        }
        "export_glb" => glb_bytes(d).map(|b| {
            let name = if truthy(args.get("name")) { str_arg(args, "name").unwrap_or_default() } else { d.name.clone() };
            let name = if name.is_empty() { "car".to_string() } else { name };
            let parts = glb_part_names(d);
            let hs: Vec<Json> = crate::export::named_list(d.get("hotspots")).into_iter().map(|h| Json::Str(h.name)).collect();
            let mut out = vec![("file_base64", Json::Str(base64_encode(&b))), ("ext", Json::str("glb")), ("name", Json::Str(name)),
                               ("bytes", Json::Num(b.len() as f64)), ("parts", Json::Arr(parts)), ("hotspots", Json::Arr(hs))];
            out.extend(summary(d));
            Json::obj(out)
        }),
        "name_part" => name_part(d, args),
        "add_pattern" => add_pattern(d, args),
        "texture_surface" => texture_surface(d, args),
        _ => Err(format!("unknown command {name}")),
    };
    let res = match res {
        Ok(r) if guard => {
            let mut r = r;
            // Лестница лечилок — здесь, а не в каждой команде: до захода 67
            // её звали только импорт, выдавливание и переносы тела, так что
            // сдвиг ребра, сквозной вырез, срез, текст и оболочка отказывали,
            // ни разу не попробовав починить. Чинить до приговора — и отказ
            // остаётся только там, где лечилки правда не берут
            if folds_too && zc_core::fold_kinds(&d.mesh).0 > f0 {
                let v0 = snap0.as_ref().map(|s| mesh_volume(&s.mesh)).unwrap_or(0.0);
                let before = d.mesh.clone();
                if let Ok(dir) = std::env::var("ZC_FOLD_DUMP") {
                    // сетка команды до лечилок — видно, что именно лестница не взяла
                    let _ = std::fs::write(format!("{dir}/raw_{name}.stl"), stl_bytes(&d.mesh));
                }
                fix_folds(d);
                if d.mesh != before {
                    r = retell(d, r, v0);
                }
            }
            let (o1, n1) = (zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh));
            let f1 = if folds_too { zc_core::fold_kinds(&d.mesh).0 } else { f0 };
            let mut what = Vec::new();
            if o1 > o0 {
                what.push(format!("{} open edges", o1 - o0));
            }
            if n1 > n0 {
                what.push(format!("{} edges on three faces", n1 - n0));
            }
            if f1 > f0 {
                what.push(format!("{} folded edges", f1 - f0));
            }
            // сдвиг ребра везёт грани без булевой, и они могли уйти сквозь
            // чужую стенку: сетка цела, дыр и загибов нет, а следующая булева
            // резала такое тело на плёнки (cylinder --wide 50200009: массив
            // давал 3 загиба при любом сдвиге копий)
            if name == "move_edge" && what.is_empty() && crate::shell::self_cross(&tris_of(&d.mesh))
                && !snap0.as_ref().is_some_and(|s| crate::shell::self_cross(&tris_of(&s.mesh))) {
                what.push("a face goes through another wall".into());
            }
            if what.is_empty() {
                Ok(r)
            } else {
                // Зонд для разбора отказов: ZC_FOLD_DUMP=<папка> у тестового
                // сервера кладёт туда пару STL на каждый отказ — сетку до
                // команды и ту, что отказ забраковал. Иначе её не достать
                // вовсе (откат уже прошёл), а по стрессу их разом восемь.
                // Так найдены все три плёнки захода 67. Дамп — до отката,
                // сетка документа тут ещё испорченная
                if let Ok(dir) = std::env::var("ZC_FOLD_DUMP") {
                    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                    let i = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let _ = std::fs::write(format!("{dir}/{i:02}_{name}_broken.stl"), stl_bytes(&d.mesh));
                    if let Some(s) = &snap0 {
                        let _ = std::fs::write(format!("{dir}/{i:02}_{name}_before.stl"), stl_bytes(&s.mesh));
                    }
                    eprintln!("ZC_FOLD_DUMP {i:02} {name}: {}", what.join(", "));
                }
                while d.undo.len() > u0 {
                    drop_last(d);
                }
                if let Some(s) = snap0 {
                    restore_snap(d, s);
                }
                Err(format!("{name} would break the body ({}) — undone. The face or the wall is probably too thin here", what.join(", ")))
            }
        }
        other => other,
    };
    d.pattern = None;
    // zcExec: pattern_copies, затем boolean по lastBoolPath (если был)
    let res = res.map(|mut r| {
        if let Json::Obj(kv) = &mut r {
            if let Some(pj) = &pat {
                let c = num(pj.get("count"));
                let ci = if c.is_finite() { (c.trunc().rem_euclid(4294967296.0) as u64 as u32) as i32 } else { 0 };
                kv.push(("pattern_copies".into(), Json::Num(ci as f64)));
            }
            if !d.last_bool.is_empty() {
                match kv.iter_mut().find(|(k, _)| k == "boolean") {
                    Some(e) => e.1 = Json::str(d.last_bool),
                    None => kv.push(("boolean".into(), Json::str(d.last_bool))),
                }
            }
            if let Some(sv) = &selected {
                kv.push(("selected".into(), sv.clone()));
            }
        }
        r
    });
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frustum_volume_and_numbers() {
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":20}"#).unwrap()).unwrap();
        let r = add_frustum(&mut d, &Json::parse(r#"{"from":[10,10,-5],"to":[10,10,25],"r1":6,"r2":6,"segments":24,"operation":"cut"}"#).unwrap()).unwrap();
        assert_eq!(r.get("open_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(d.last_bool, "boolmesh"); // движок по умолчанию; поле boolean допишет call(), как zcExec
        let v = r.get("volume_mm3").and_then(Json::as_f64).unwrap();
        assert!((v - 5763.661).abs() < 0.01, "{v}");
        assert_eq!(r.get("undo_steps").and_then(Json::as_f64), Some(1.0));
        let u = undo(&mut d).unwrap();
        assert_eq!(u.get("volume_mm3").and_then(Json::as_f64), Some(8000.0));
    }

    /// куб 40 мм: на ребре верх/перед — «крышка», вершина которой на 0.0003 мм
    /// от ребра (почти плоский треугольник из Blender). Как в parity_sliver.3mf
    fn sliver_cube() -> Vec<f32> {
        let mut v: Vec<[f32; 3]> = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]
            .iter()
            .map(|&(x, y, z)| [x as f32 * 40.0, y as f32 * 40.0, z as f32 * 40.0])
            .collect();
        v.push([20.0, -0.0003, 40.0003]);
        let t = [[0, 2, 1], [0, 3, 2], [4, 8, 6], [8, 5, 6], [4, 6, 7], [4, 5, 8], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]];
        t.iter().flat_map(|f| f.iter().flat_map(|&i| v[i])).collect()
    }

    #[test]
    fn import_heals_a_cap_flattened_by_rounding() {
        let raw = sliver_cube();
        assert_eq!(zc_core::open_edge_count(&raw), 0);
        // прежний путь: округление, чистка, щепки — крышка выброшена, Т-стык
        let mut m: Vec<f32> = raw.iter().map(|&x| (js_round(x as f64 * 1000.0) / 1000.0) as f32).collect();
        if let Some(c) = zc_core::cleanup_mesh(&m) {
            m = c;
        }
        if let Some(c) = zc_core::tidy_slivers(&m, 0.05, &zc_core::Lock::new(vec![], &[])) {
            m = c;
        }
        assert!(zc_core::open_edge_count(&m) > 0);
        let mut d = Doc::empty(0);
        import_mesh(&mut d, &raw, "sliver.stl").unwrap();
        assert_eq!(zc_core::open_edge_count(&d.mesh), 0);
        assert_eq!(zc_core::non_manifold_edge_count(&d.mesh), 0);
    }

    #[test]
    fn a_new_shape_forgets_the_part_names() {
        // Имена деталей переживали смену модели: MCP-прогон сразу после
        // стресса видел ['wheel-fl', 'hood', 'body-main'] от прошлых тестов
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        let r = name_part(&mut d, &Json::parse(r#"{"name":"body-main","point":[20,20,40]}"#).unwrap()).unwrap();
        assert_eq!(r.get("parts").map(Json::dump), Some("[\"body-main\"]".into()));
        new_shape(&mut d, &Json::parse(r#"{"shape":"sphere","size":30}"#).unwrap()).unwrap();
        let r = name_part(&mut d, &Json::parse(r#"{"name":"hood","point":[15,15,30]}"#).unwrap()).unwrap();
        assert_eq!(r.get("parts").map(Json::dump), Some("[\"hood\"]".into()));
        import_mesh(&mut d, &sliver_cube(), "sliver.stl").unwrap();
        assert_eq!(d.get("parts").map(Json::dump), Some("[]".into()));
        assert_eq!(d.get("hotspots").map(Json::dump), Some("[]".into()));
    }

    #[test]
    fn importing_a_mesh_clears_the_undo_stack() {
        // Импорт — новый документ: отмена не должна возвращать прежний файл.
        // Было: import_mesh делал push_undo, и undo первым шагом после
        // import_3mf отдавал модель прошлого прогона при пустой истории
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        add_hole(&mut d, &Json::parse(r#"{"point":[20,20,40],"diameter":10,"depth":12}"#).unwrap()).unwrap();
        assert_eq!(d.undo.len(), 1);
        let before = d.mesh.len();
        import_mesh(&mut d, &sliver_cube(), "sliver.stl").unwrap();
        assert!(d.undo.is_empty(), "стек отмены не очищен: {}", d.undo.len());
        assert!(d.hist.is_empty(), "история не очищена: {}", d.hist.len());
        assert_ne!(d.mesh.len(), before);
    }

    #[test]
    fn cut_plane_along_an_existing_face_stays_closed() {
        // полка после заливки ниши: срез по x = 109.1 совпадает с передней
        // стенкой — planeCut оставлял 3 открытых ребра, запасной путь
        // (коробка точной булевой) закрывает. Загибы считаются наравне с
        // дырами: на FINAL тот же случай давал замкнутую сетку с плёнкой во
        // всю площадь среза (1844 загиба) и запасной путь не включался
        let b = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/core/tests/fixtures_trim/body.stl")).unwrap();
        let n = u32::from_le_bytes(b[80..84].try_into().unwrap()) as usize;
        let mut d = Doc::empty(0);
        d.mesh = (0..n).flat_map(|i| (0..9).map(move |k| (i, k))).map(|(i, k)| {
            let o = 84 + i * 50 + 12 + k * 4;
            f32::from_le_bytes(b[o..o + 4].try_into().unwrap())
        }).collect();
        let r = cut_plane(&mut d, &Json::parse(r#"{"point":[109.1,136,22],"normal":[1,0,0]}"#).unwrap()).unwrap();
        assert_eq!(r.get("open_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(r.get("nonmanifold_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(r.get("folded_edges").and_then(Json::as_f64), Some(0.0));
        let dv = r.get("volume_change_mm3").and_then(Json::as_f64).unwrap();
        assert!((dv + 2688.0).abs() < 0.1, "{dv}");
    }

    #[test]
    fn an_edge_move_drops_the_end_slide_when_the_neighbour_is_too_narrow() {
        // стресс, зерно 300007: фаска по контуру дна куба, затем сдвиг ребра.
        // Было (заходы 52…67): сетка оставалась замкнутой, но с загибом —
        // плёнка нулевой толщины, слайсер даёт на ней дыру, — и команда
        // отказывала с полным откатом. Корень: `end: "face"` ведёт конец ребра
        // вдоль линии, чтобы он остался в плоскости соседней грани, а сосед
        // здесь — фасочная полоска шириной 0.72 мм при сдвиге 1.67 мм; конец
        // уезжал за её дальнее ребро, и полоска сшивалась «бантиком».
        // Теперь скольжение у этого конца сбрасывается: тело цело, загибов 0,
        // команда работает. Привес 54.403 мм³ — между «оба конца скользят»
        // (44.707, тот самый загиб) и «ни один не скользит» (57.305)
        let mut d = Doc::empty(0);
        exec(&mut d, "new_shape", &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        exec(&mut d, "bevel_outline", &Json::parse(r#"{"point":[14.3539,18.8312,0],"normal":[0,0,-1],"size":1.39,"segments":3}"#).unwrap()).unwrap();
        let before = d.mesh.clone();
        let steps = d.undo.len();
        let r = exec(&mut d, "move_edge", &Json::parse(r#"{"point":[20,0.186,0.695],"distance":1.67,"end":"face"}"#).unwrap()).unwrap();
        assert_eq!(r.get("folded_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(r.get("open_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(r.get("nonmanifold_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(r.get("triangles").and_then(Json::as_f64), Some(36.0));
        let dv = r.get("volume_change_mm3").and_then(Json::as_f64).unwrap();
        assert!((dv - 54.403).abs() < 0.001, "{dv}");
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!(d.undo.len(), steps + 1, "сдвиг ребра — один шаг отмены");
        exec(&mut d, "undo", &Json::parse("{}").unwrap()).unwrap();
        assert_eq!(d.mesh, before, "отмена не вернула сетку");
    }

    #[test]
    fn whole_face_of_a_cube_pushed_in_and_cut_through() {
        // стресс-прогон: грань куба целиком вдавлена — боковые стенки ложились
        // на соседние грани плёнкой (4 загиба); теперь булева, куб короче
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        let r = extrude_face(&mut d, &Json::parse(r#"{"point":[22.6,0,22.58],"normal":[0,-1,0],"distance":-3.89}"#).unwrap()).unwrap();
        assert_eq!(r.get("folded_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(r.get("volume_mm3").and_then(Json::as_f64), Some(57760.0));
        assert_eq!(zc_core::folded_edge_count(&d.mesh), 0);
        // сквозной вырез целой грани убрал бы всё тело — отказ, куб цел
        // (прежде хирургия давала рёбра на три грани)
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        let undo0 = d.undo.len();
        let e = cut_through(&mut d, &Json::parse(r#"{"point":[31.29,40,7.44],"normal":[0,1,0]}"#).unwrap()).unwrap_err();
        assert!(e.contains("whole body"), "{e}");
        assert!((mesh_volume(&d.mesh) - 64000.0).abs() < 1e-6);
        assert_eq!(d.undo.len(), undo0);
    }

    #[test]
    fn cut_through_walls_step_off_the_body_walls() {
        // стресс-прогон: стенки инструмента сквозного выреза лежали в стенках
        // тела — булева оставляла плёнку нулевой толщины (10 загибов у
        // цилиндра с конусом сбоку); теперь над воздухом контур на 0.01 мм шире
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cylinder","size":40}"#).unwrap()).unwrap();
        add_frustum(&mut d, &Json::parse(r#"{"from":[35.6272,24.8517,2.9498],"to":[42.4448,27.1657,2.9498],"r1":4.1,"r2":1.1,"segments":24,"operation":"add"}"#).unwrap()).unwrap();
        let r = cut_through(&mut d, &Json::parse(r#"{"point":[30.0158,21.1823,40],"normal":[0,0,1]}"#).unwrap()).unwrap();
        assert_eq!(r.get("folded_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(r.get("open_edges").and_then(Json::as_f64), Some(0.0));
        let v = mesh_volume(&d.mesh);
        assert!(v > 40.0 && v < 42.0, "{v}");
    }

    #[test]
    fn mirror_copy_lands_on_float32_grid() {
        // пластина с двумя выступами: зеркало кладёт отражение второго
        // вплотную к первому (x = 7.576). Копия в double (7.575999…) против
        // точки модели во float32 (7.57600021) — булева оставляла двойные
        // грани и щели (bench_plate: 20 открытых рёбер)
        let bx = |x0: f64, y0: f64, z0: f64, x1: f64, y1: f64, z1: f64| -> Vec<f64> {
            let v = |i: usize| [if i & 1 != 0 { x1 } else { x0 }, if i & 2 != 0 { y1 } else { y0 }, if i & 4 != 0 { z1 } else { z0 }];
            let f = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
            let mut out = Vec::new();
            for q in f {
                for t in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                    for i in t {
                        out.extend_from_slice(&v(i));
                    }
                }
            }
            out
        };
        let f = |v: Vec<f32>| v.iter().map(|&x| x as f64).collect::<Vec<f64>>();
        // штрихи «букв» на сетке шрифта (шаг 1.357, как у текста высотой 9.5)
        let mut m: Vec<f32> = bx(0.0, 0.0, 0.0, 23.0, 30.0, 0.6).iter().map(|&x| x as f32).collect();
        let s = 1.357;
        for (i, (y0, y1)) in [(2.0, 8.0), (4.714, 9.5), (2.0, 5.0), (12.0, 20.143), (3.0, 26.0), (6.0, 14.0), (2.0, 8.0), (10.0, 18.0), (15.0, 28.0), (2.0, 4.714)].iter().enumerate() {
            let x0 = 0.643 + 2.0 * s * i as f64;
            let (r, _) = zc_core::bool_auto(&f(m), &bx(x0, *y0, 0.6, x0 + s, *y1, 1.0), zc_core::Op::Union).unwrap();
            m = r;
        }
        let mut d = Doc::empty(0);
        d.mesh = m;
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
        mirror_body(&mut d, &Json::parse(r#"{"plane_point":[14.288,82.9127,0.6],"plane_normal":[1,0,0],"mode":"join"}"#).unwrap()).unwrap();
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn rotate_90_keeps_points_on_the_grid() {
        // центр габарита на полушаге (z 0.0015, у FINAL — 33.1825): поворот на
        // 90° уводил точки на полшага, округление 0.001 двигало их на 0.0005
        // в разные стороны — тонкие щепки ложились загибами
        // толщины k/1000 с нечётным k — центр на полушаге; у float32 ошибка
        // разного знака, и округление полушага уходит в разные стороны
        let ext = |top: f64, pivot: bool| {
            let mut d = Doc::empty(0);
            new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":10}"#).unwrap()).unwrap();
            let m: Vec<f32> = d.mesh.chunks_exact(3).flat_map(|p| [p[0], p[1], if p[2] > 1.0 { top as f32 } else { 0.0 }]).collect();
            d.mesh = m;
            let piv = if pivot { format!(r#","pivot":[5,5,{}]"#, top / 2.0) } else { String::new() };
            transform_body(&mut d, &Json::parse(&format!(r#"{{"rotate":{{"axis":[0,1,0],"angle":90}}{piv}}}"#)).unwrap()).unwrap();
            let xs: Vec<f64> = d.mesh.chunks_exact(3).map(|p| p[0] as f64).collect();
            xs.iter().cloned().fold(f64::MIN, f64::max) - xs.iter().cloned().fold(f64::MAX, f64::min)
        };
        let bad = |pivot: bool| (1..42).step_by(2).filter(|&k| (ext(k as f64 / 1000.0, pivot) - k as f64 / 1000.0).abs() > 1e-6).count();
        assert_eq!(bad(false), 0, "центр габарита не на сетке 0.001");
        // проверка самой проверки: центр на полушаге толщину портит
        assert!(bad(true) > 0);
    }

    #[test]
    fn a_copy_eight_microns_off_a_face_is_welded() {
        // конус, затем перенос копией: грань копии ложится на z 27.461, в
        // 8 мкм над ступенькой оригинала (27.453) — булева отдавала щель, и
        // мостик между уровнями ложился на ступеньку загибом. Сварка сдвигает
        // копию на щель и объединяет заново
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace(std::path::MAIN_SEPARATOR, "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        add_frustum(&mut d, &Json::parse(r#"{"from":[-1.6,219.7041,35.8837],"to":[5.6,219.7041,35.8837],"r1":3.4,"r2":1.2,"segments":24,"operation":"add"}"#).unwrap()).unwrap();
        let u0 = d.undo.len();
        transform_body(&mut d, &Json::parse(r#"{"move":[-0.08,-4.47,1.28],"copies":1}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
        assert_eq!(d.undo.len(), u0 + 1, "одна правка — один шаг отмены");
    }
    #[test]
    fn a_copy_on_an_uneven_gap_overlaps_the_wall() {
        // перенос копией на FINAL: наклонная стенка копии ложится на
        // внутреннюю грань оригинала с зазором 0…11 мкм (стенка гуляет по
        // плоскости на 6 мкм) — сдвиг на щель первого загиба оставлял 13
        // загибов; копия заходит в стенку на 0.01 мм дальше совпадения
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        transform_body(&mut d, &Json::parse(r#"{"move":[3.88,1.12,-3.77],"copies":1}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn a_needle_by_a_crease_vertex_is_welded() {
        // перенос копией на FINAL: вершина у сгиба отходит от соседней на
        // 4.5–5 мкм, и игла нулевой площади вдоль сгиба выворачивается —
        // 3 загиба; любая другая лечилка вскрывает 3 ребра, а сварка вершин
        // загибов на 0.006 мм снимает все (десятая свеча fix_folds)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        transform_body(&mut d, &Json::parse(r#"{"move":[-3.64,-0.46,-0.1],"copies":1}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn a_blade_tip_out_of_a_copy_is_collapsed() {
        // копия копии на FINAL: из-под второй копии на 20 мкм торчит кончик
        // клина ~5.5° длиной 10 мм; вершины кромки — на сетке 0.001 мм через
        // 12 мкм, и узкие треугольники у кромки перекошены округлением —
        // 10 пар меряются раствором меньше 3°, ещё одна — игла на стыке
        // грани x = −1.476. Было 11 загибов; одиннадцатая свеча fix_folds
        // стягивает рёбра пар
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        transform_body(&mut d, &Json::parse(r#"{"move":[0.35,2.02,-4.68],"copies":1}"#).unwrap()).unwrap();
        transform_body(&mut d, &Json::parse(r#"{"move":[-3.48,4.91,3.61],"copies":1}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn a_concave_bevel_on_the_shelf_leaves_no_folds() {
        // фаска вогнутого ребра полки: прижатие торца добавки (flush_caps)
        // переводит вершину через диагональ соседней грани — треугольник
        // выворачивается, 2 загиба (--seed 30 --first 19 и --seed 37
        // --first 2); лестница fix_folds в exec снимает их
        let path = format!("{}/tests/fixtures/bench_shelf.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        for args in [r#"{"points":[[22.877,43.0,49.9475]],"size":0.74,"segments":3}"#, r#"{"points":[[46.1025,33.0915,67.836]],"size":0.85,"segments":1}"#] {
            let mut d = Doc::empty(0);
            import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
            let v0 = mesh_volume(&d.mesh);
            exec(&mut d, "bevel_edges", &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
            assert!(mesh_volume(&d.mesh) > v0);
        }
    }
    #[test]
    fn a_sliver_strip_after_a_mirror_is_recut() {
        // зеркало с Join на FINAL после фаски и отверстия: вдоль острого
        // ребра стенки цепочка вершин против одного длинного ребра, щель
        // забита иглами, одна вершина отошла на 2 мкм — 2 загиба
        // (--seed 37 --first 19); снимает двенадцатая свеча
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        exec(&mut d, "bevel_edges", &Json::parse(r#"{"points":[[108.3,195.714,16.5745]],"size":0.68,"segments":1}"#).unwrap()).unwrap();
        exec(&mut d, "add_hole", &Json::parse(r#"{"point":[107.7399,150.49,10.4276],"normal":[0.0,1.0,0.0],"diameter":5.3,"depth":7.8}"#).unwrap()).unwrap();
        exec(&mut d, "mirror_body", &Json::parse(r#"{"plane_point":[70.8891,97.8824,2.0],"plane_normal":[1,0,0],"mode":"join"}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    /// Свеча fold_ladder выворачивала треугольник вместо загиба, boolmesh не
    /// брал такое тело, и массив рвался (bracket --wide 30900017: 105)
    #[test]
    fn an_edge_move_never_turns_a_triangle_inside_out() {
        let mut d = Doc::empty(0);
        for (tool, args) in [
            ("new_shape", r#"{"shape":"cube","size":40}"#),
            ("loft_profiles", r#"{"profile_a":[[8,-1,8],[41,-1,8],[41,41,8],[8,41,8]],"profile_b":[[8,-1,41],[41,-1,41],[41,41,41],[8,41,41]],"operation":"cut"}"#),
            ("add_hole", r#"{"point":[24,12,8],"normal":[0,0,1],"diameter":5,"depth":8}"#),
            ("add_hole", r#"{"point":[24,28,8],"normal":[0,0,1],"diameter":5,"depth":8}"#),
            ("bevel_edges", r#"{"points":[[8,20,8]],"size":3,"segments":6}"#),
            ("pattern_body", r#"{"axis_point": [12.6295, 19.6334, 8.0], "axis": [0, 1, 0], "count": 3, "angle": 360}"#),
            ("move_edge", r#"{"point": [21.867, 4.2745, 8.0], "distance": 0.69, "end": "straight"}"#),
            ("pattern_body", r#"{"axis_point": [34.0343, 7.5409, 10.2255], "axis": [0, 1, 0], "count": 4, "angle": 90}"#),
        ] {
            let r = exec(&mut d, tool, &Json::parse(args).unwrap());
            assert!(r.is_ok() || tool == "move_edge", "{tool}: {r:?}");
            assert_eq!(zc_core::turned_edge_count(&d.mesh), 0, "{tool}");
            assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0), "{tool}");
        }
    }
    /// Целое тело, не легшее на сетку 0.001, отбрасывалось, и оставалось
    /// рваное (shelf --wide 30600017: 8 разрывов, 16 загибов)
    #[test]
    fn a_shelf_copy_takes_the_whole_body_off_the_grid() {
        let path = format!("{}/tests/fixtures/bench_shelf.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (tool, args) in [
            ("loft_profiles", r#"{"profile_a": [[28.4643, 154.3051, 1.5], [28.4643, 161.2489, 1.5], [21.5205, 161.2489, 1.5], [21.5205, 154.3051, 1.5]], "profile_b": [[28.9215, 153.8479, 6.0826], [28.9215, 161.7061, 6.0826], [21.0633, 161.7061, 6.0826], [21.0633, 153.8479, 6.0826]], "operation": "join"}"#),
            ("pattern_body", r#"{"axis_point": [75.3524, 247.0, 15.7404], "axis": [0.0, 1.0, 0.0], "count": 5, "angle": 150}"#),
            ("mirror_body", r#"{"plane_point": [80.1347, 121.9195, 34.3675], "plane_normal": [1, 0, 0], "mode": "flip"}"#),
            ("mirror_body", r#"{"plane_point": [136.8968, 188.0391, 71.7782], "plane_normal": [0, 1, 0], "mode": "join"}"#),
            ("transform_body", r#"{"move": [0.95, 1.64, 0.8], "copies": 1}"#),
        ] {
            exec(&mut d, tool, &Json::parse(args).unwrap()).unwrap();
        }
        assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0));
        assert!((mesh_volume(&d.mesh) - 1259422.7).abs() < 700.0);
        // поворот: 11 щепок у порога площади переставали быть гранями — 688 разрывов
        exec(&mut d, "transform_body", &Json::parse(r#"{"rotate":{"axis":[0,0,1],"angle":90}}"#).unwrap()).unwrap();
        assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0));
    }
    #[test]
    fn a_rotate_after_a_copy_leaves_no_folds_on_final() {
        // копия, затем поворот: в стрессе (--seed 24 --first 6 и --seed 26
        // --first 14) поворот давал 1 загиб; на нынешней лестнице и повторе
        // копии (19.12.2026) — чисто. Цепочки целиком, как в отчёте
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let chains: [&[(&str, &str)]; 2] = [
            &[
                ("sweep_profile", r#"{"profile":[[107.55,96.5677,36.7298],[107.55,94.6677,36.7298],[105.65,94.6677,36.7298],[105.65,96.5677,36.7298]],"path":[[106.6,95.6177,36.7298],[106.6,95.6177,25.139],[106.6,86.1393,25.139]],"operation":"cut"}"#),
                ("transform_body", r#"{"move":[-2.16,-1.59,3.39],"copies":1}"#),
                ("transform_body", r#"{"rotate":{"axis":[0,1,0],"angle":30}}"#),
            ],
            &[
                ("transform_body", r#"{"move":[2.0,-3.86,3.62],"copies":1}"#),
                ("transform_body", r#"{"rotate":{"axis":[0,0,1],"angle":90}}"#),
                ("transform_body", r#"{"rotate":{"axis":[1,0,0],"angle":30}}"#),
            ],
        ];
        for chain in chains {
            let mut d = Doc::empty(0);
            import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
            for (tool, args) in chain {
                exec(&mut d, tool, &Json::parse(args).unwrap()).unwrap();
                assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{} {}", tool, args);
                assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{} {}", tool, args);
            }
        }
    }
    #[test]
    fn a_sweep_after_two_copies_leaves_far_seams_alone() {
        // final --seed 35 --first 7, шаг 2: хвост булевой заметания шёл по
        // всему телу и сплющивал щепки на стыках копий у y≈32 (200 мм от
        // инструмента) в 8 загибов; вклейка по рамке давала 26 открытых
        // рёбер. Теперь куски хвоста вдали от инструмента откатываются
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (tool, args) in [
            ("transform_body", r#"{"move":[0.35,2.02,-4.68],"copies":1}"#),
            ("transform_body", r#"{"move":[-3.48,4.91,3.61],"copies":1}"#),
            ("sweep_profile", r#"{"profile":[[63.6539,250.1111,62.9658],[62.5495,250.419,63.2098],[62.9423,251.2845,63.8958],[64.0467,250.9766,63.6518]],"path":[[63.2981,250.6978,63.4308],[63.2981,257.9047,54.3373],[53.9144,260.5203,56.4102]],"operation":"join"}"#),
        ] {
            exec(&mut d, tool, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{tool}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{tool}");
        }
    }
    #[test]
    fn a_sweep_after_two_copies_keeps_the_clean_boolean() {
        // final --seed 35 --first 7 после правки переноса: заметание на другой
        // грани; булева чистая, хвост — 23 загиба, откат кусков — 6, и
        // заметание откатывалось с отказом. Теперь берётся сама булева
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (tool, args) in [
            ("transform_body", r#"{"move":[0.35,2.02,-4.68],"copies":1}"#),
            ("transform_body", r#"{"move":[-3.48,4.91,3.61],"copies":1}"#),
            ("sweep_profile", r#"{"profile":[[68.1667,245.4766,60.9299],[67.0874,245.5232,61.3846],[66.6303,245.4132,60.3109],[67.7096,245.3666,59.8562]],"path":[[67.3985,245.4449,60.6204],[67.3985,233.9023,61.8036],[58.2277,234.2984,65.6677]],"operation":"join"}"#),
        ] {
            exec(&mut d, tool, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{tool}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{tool}");
        }
    }
    #[test]
    fn a_copy_by_a_three_face_edge_drops_the_needles() {
        // перенос копией FINAL (final --seed 103 --first 11): по ребру
        // x = 6.49, y = 45 сходятся три поверхности, иглы шумом f32 считались
        // гранями и затыкали Т-стыки — 3 открытых ребра
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        exec(&mut d, "transform_body", &Json::parse(r#"{"move":[3.51,4.98,-3.63],"copies":1}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn a_rotate_after_a_cut_keeps_the_coplanar_wall() {
        // срез и поворот FINAL на 30° (final --seed 103 --first 18): лечилка
        // уничтожала стенку с законным встречным треугольником в той же
        // плоскости — дыра 1.3 мм², 4 открытых ребра
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (tool, args) in [
            ("cut_plane", r#"{"point":[100.4872,30.8435,40.2671],"normal":[-1,0,0]}"#),
            ("transform_body", r#"{"rotate":{"axis":[0,0,1],"angle":30}}"#),
        ] {
            exec(&mut d, tool, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{tool}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{tool}");
        }
    }
    #[test]
    fn a_rotate_after_two_copies_welds_flat_slivers() {
        // поворот на 30° тела из двух копий FINAL: щепки ложились плоско, и
        // оставались 6 открытых рёбер (final --seed 60 --first 15)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for args in [r#"{"move":[-0.68,-2.72,0.27],"copies":1}"#, r#"{"move":[1.64,-4.6,3.12],"copies":1}"#, r#"{"rotate":{"axis":[0,1,0],"angle":30}}"#] {
            transform_body(&mut d, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{args}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{args}");
        }
    }
    #[test]
    fn a_copy_after_a_move_cuts_the_needle_by_the_hole() {
        // перенос копией после переноса FINAL: игла у Т-стыка оставляла
        // 4 открытых ребра (final --seed 89 --first 11)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for args in [r#"{"move":[3.55,-0.63,2.23]}"#, r#"{"move":[2.56,-2.24,-4.29],"copies":1}"#] {
            transform_body(&mut d, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{args}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{args}");
        }
    }
    #[test]
    fn a_mirror_cuts_the_crossed_folds_on_a_slope() {
        // стенки копии легли на наклонные стенки тела, и у краёв стыка
        // остались загибы «бантиком» (plate --wide 67700013, на dell)
        let path = format!("{}/tests/fixtures/bench_plate.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (t, a) in [
            ("pattern_body", r#"{"axis_point": [9.0602, 67.9357, 0.0], "axis": [0, 0, 1], "count": 2, "angle": 360}"#),
            ("pattern_body", r#"{"axis_point": [12.857, 190.5242, 9.2766], "axis": [0, 1, 0], "count": 5, "angle": 150}"#),
            ("mirror_body", r#"{"plane_point": [2.1451, 56.9995, 17.2751], "plane_normal": [0, 1, 0], "mode": "join"}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
            assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0), "{t}");
        }
        let v = mesh_volume(&d.mesh);
        assert!((v - 31935.8).abs() < 0.5, "{v}");
    }
    #[test]
    fn a_copy_keeps_a_real_thin_slit() {
        // в теле щель высотой 9 мкм; чистка схлопывала её торец, и пол с
        // потолком сходились клином — загиб (final --wide 8090000000002, на dell)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (t, a) in [
            ("mirror_body", r#"{"plane_point": [25.3703, 232.0256, 25.1], "plane_normal": [0, 0, -1], "mode": "join"}"#),
            ("transform_body", r#"{"rotate": {"axis": [0, 0, 1], "angle": 30}}"#),
            ("transform_body", r#"{"move": [-0.67, 0.62, -2.48], "copies": 1}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
            assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0), "{t}");
        }
    }
    #[test]
    fn a_mirror_half_standing_on_a_wall_leaves_no_double_wall() {
        // копия встала стенкой на стенку тела с нахлёстом 1.5 × 0.4 мм: он
        // оставался двойной стенкой, 2 загиба и 53 с попыток (plate --wide
        // 8620000000018)
        let path = format!("{}/tests/fixtures/bench_plate.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (t, a) in [
            ("pattern_body", r#"{"axis_point": [1.6487, 156.1519, 0.6], "axis": [0, 1, 0], "count": 5, "angle": 150}"#),
            ("mirror_body", r#"{"plane_point": [-14.7214, 103.0506, -8.1584], "plane_normal": [0, 1, 0], "mode": "join"}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
            assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0), "{t}");
        }
        assert!(!zc_core::has_film(&d.mesh));
        assert!((mesh_volume(&d.mesh) - 18949.85).abs() < 1.0);
    }
    #[test]
    fn a_blade_tip_under_a_copy_is_trimmed() {
        // тело срезает лезвие копии, и кончик тоньше 0.01 мм торчал загибом;
        // сдвиги копии его не убирали, а тело от них расходилось с
        // объединением на 41 мм³ (gear --wide 8950000000019)
        let mut d = Doc::empty(0);
        for (t, a) in [
            ("new_shape", r#"{"shape": "gear"}"#),
            ("pattern_body", r#"{"axis_point": [14.5664, 26.8062, 0.0], "axis": [0, 0, 1], "count": 4, "angle": 150}"#),
            ("move_edge", r#"{"point": [-55.896, 42.1205, 11.0], "distance": 1.36, "end": "face"}"#),
            ("extrude_face", r#"{"point": [-21.2539, 73.2612, 0.0], "normal": [0.0, 0.0, -1.0], "distance": -2.78}"#),
            ("transform_body", r#"{"move": [3.55, 1.81, 2.46], "copies": 1}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
            assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0), "{t}");
        }
        assert!((mesh_volume(&d.mesh) - 277197.02).abs() < 1.0);
    }
    #[test]
    fn a_face_pulled_through_a_copy_joins_it_on_a_big_body() {
        // тело с копией — 115 тысяч треугольников: дно вытягивалось сквозь
        // копию без булевой, 11 580 мм³ были внутри дважды, и следующая копия
        // давала 400 загибов (final --wide 8500000000006)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (t, a) in [
            ("transform_body", r#"{"move": [2.64, 4.16, -2.67], "copies": 1}"#),
            ("extrude_face", r#"{"point": [7.3509, 161.6761, 0.0], "normal": [0.0, 0.0, -1.0], "distance": 1.88}"#),
            ("transform_body", r#"{"move": [-3.88, -1.41, -1.75], "copies": 1}"#),
        ] {
            let v0 = mesh_volume(&d.mesh);
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
            assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0), "{t}");
            // без булевой прибавлялось 25 700
            if t == "extrude_face" {
                let dv = mesh_volume(&d.mesh) - v0;
                assert!(dv > 14000.0 && dv < 16000.0, "{dv}");
            }
        }
    }
    #[test]
    fn lay_flat_drops_a_fan_of_flat_needles_on_a_crease() {
        // cut_through оставил вдоль сгиба веер игл нулевой высоты, поворот
        // положил две навстречу (cylinder --wide 8360000000018)
        let mut d = Doc::empty(0);
        for (t, a) in [
            ("new_shape", r#"{"shape": "cylinder", "size": 40}"#),
            ("lay_flat", r#"{"point": [32.596, 35.4981, 0.042], "normal": [0.6593, 0.7518, 0.0]}"#),
            ("add_hole", r#"{"point": [28.357, 35.4329, 39.5741], "normal": [-0.0981, 0.0861, 0.9914], "diameter": 2.4, "depth": 5.5}"#),
            ("cut_through", r#"{"point": [26.2574, 14.5205, 1.8009], "normal": [0.2877, -0.2523, -0.9239]}"#),
            ("lay_flat", r#"{"point": [9.108, 3.2426, 9.6348], "normal": [0.6946, -0.6092, 0.3827]}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
        }
        assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0));
        let v = mesh_volume(&d.mesh);
        assert!((v - 45921.59).abs() < 0.05, "{v}");
    }
    #[test]
    fn a_mirror_tries_the_shifted_plane_before_rejoining() {
        // сдвиг плоскости на микрон даёт целое тело сразу, а соединение
        // заново шло перед ним и ничего не давало (final --wide
        // 8070000000006: 101 с → 39, тело то же)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (t, a) in [
            ("add_hole", r#"{"point": [1.0478, 41.9522, 68.0522], "normal": [-0.7071, -0.7071, 0.0], "diameter": 5.7, "depth": 4.8}"#),
            ("mirror_body", r#"{"plane_point": [88.8384, 119.6243, 1.2363], "plane_normal": [0.866, -0.5, 0.0004], "mode": "join"}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
        }
        assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0));
        let v = mesh_volume(&d.mesh);
        assert!((v - 187856.14).abs() < 0.5, "{v}");
        assert_eq!(d.undo.len(), 2, "одна команда — одна отмена");
    }
    #[test]
    fn a_fillet_in_a_short_neck_does_not_turn_the_wall() {
        // добавка в шейке 3 мм: дотянутый торец переходил через диагональ
        // большой грани, и та ложилась на саму себя (pyramid --wide
        // 7600000000000, на dell)
        let mut d = Doc::empty(0);
        for (t, a) in [
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("mirror_body", r#"{"plane_point": [21.5794, 19.7255, 36.8411], "plane_normal": [0, 0, 1], "mode": "join"}"#),
            ("bevel_edges", r#"{"edges": "along_x", "size": 1.05, "segments": 1}"#),
            ("pattern_body", r#"{"axis_point": [35.7309, 36.6106, 65.1435], "axis": [0, 0, 1], "count": 3, "angle": 90}"#),
            ("transform_body", r#"{"move": [1.23, -1.63, -1.91], "copies": 1}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
            assert!(!crate::shell::self_cross(&tris_of(&d.mesh)), "{t}");
            assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0), "{t}");
        }
    }
    #[test]
    fn a_pad_against_a_slope_leaves_no_slit() {
        // призма ложилась на наклонную стенку полки, и между ними оставалась
        // щель нулевой толщины; копия полки на ней давала загиб
        // (shelf --wide 69200006, на dell)
        let path = format!("{}/tests/fixtures/bench_shelf.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (t, a) in [
            ("add_hole", r#"{"point": [105.6037, 222.0025, 2.5037], "normal": [-0.7071, 0.0, 0.7071], "diameter": 3.4, "depth": 3.3}"#),
            ("cut_through", r#"{"point": [67.125, 67.9468, 2.0], "normal": [-0.0, 0.0, 1.0]}"#),
            ("extrude_face", r#"{"point": [49.6962, 245.0, 52.6455], "normal": [0.0, -1.0, 0.0], "distance": 1.11}"#),
            ("bevel_edges", r#"{"points": [[0.0, 36.0, 19.0]], "size": 0.41, "segments": 1}"#),
            ("transform_body", r#"{"move": [0.61, -4.38, 2.35], "copies": 1}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
            assert!(!zc_core::has_film(&d.mesh) || t == "transform_body", "{t}");
        }
        assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0));
    }
    #[test]
    fn a_half_turn_onto_the_own_face_leaves_no_folds() {
        // ось массива лежит в грани тела: копия встаёт гранью к грани под
        // углом в сотые доли градуса (gear --wide 69400016, на dell)
        let mut d = Doc::empty(0);
        for (t, a) in [
            ("new_shape", r#"{"shape": "gear"}"#),
            ("extrude_face", r#"{"point": [-35.5402, 11.2718, 11.0], "normal": [0.0, 0.0, 1.0], "distance": 5.69}"#),
            ("transform_body", r#"{"rotate": {"axis": [1, 0, 0], "angle": 30}}"#),
            ("lay_flat", r#"{"point": [18.3974, 5.9517, 2.1442], "normal": [-0.0001, 0.5006, -0.8657]}"#),
            ("loft_profiles", r#"{"profile_a": [[-27.4687, 63.864, 7.0866], [-27.4687, 63.8617, 4.0984], [-30.1765, 62.598, 4.0994], [-30.1765, 62.6003, 7.0876]], "profile_b": [[-29.8024, 70.5731, 7.8036], [-29.8024, 70.5697, 3.3709], [-33.8192, 68.6951, 3.3724], [-33.8192, 68.6985, 7.8051]], "operation": "cut"}"#),
            ("pattern_body", r#"{"axis_point": [53.5416, 25.2762, 16.7374], "axis": [0, 1, 0], "count": 2, "angle": 360}"#),
        ] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
        }
        assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0));
        assert!(!zc_core::has_film(&d.mesh));
    }
    #[test]
    fn a_copy_beside_a_frustum_keeps_the_clean_boolean() {
        // перенос копией FINAL с конусом: булева чистая, а чистка после неё
        // давала 3 загиба (final --seed 94 --first 14)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        add_frustum(&mut d, &Json::parse(r#"{"from":[-2.5,211.0718,30.3393],"to":[6.5,211.0718,30.3393],"r1":2.9,"r2":1.2,"segments":24,"operation":"add"}"#).unwrap()).unwrap();
        transform_body(&mut d, &Json::parse(r#"{"move":[0.22,4.28,-4.66],"copies":1}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn a_sweep_on_the_plate_keeps_the_clean_boolean() {
        // заметание на plate: булева чистая, хвост давал 1 загиб
        // (plate --seed 96 --first 15)
        let path = format!("{}/tests/fixtures/bench_plate.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (cmd, args) in [("extrude_face", r#"{"point":[2.0,167.1539,0.6666],"normal":[-1.0,0.0,0.0],"distance":-2.82}"#), ("sweep_profile", r#"{"profile":[[3.6508,150.0908,0.2114],[2.228,150.0908,0.2114],[2.228,150.0908,-1.2114],[3.6508,150.0908,-1.2114]],"path":[[2.9394,150.0908,-0.5],[2.9394,141.5198,-0.5],[-0.1644,141.5198,-0.5]],"operation":"cut"}"#), ("sweep_profile", r#"{"profile":[[13.9876,43.1753,-0.0424],[11.7028,43.1753,-0.0424],[11.7028,43.1753,2.2424],[13.9876,43.1753,2.2424]],"path":[[12.8452,43.1753,1.1],[12.8452,49.7101,1.1],[4.1695,49.7101,1.1]],"operation":"join"}"#)] {
            exec(&mut d, cmd, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{cmd}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{cmd}");
        }
    }
    #[test]
    fn a_frustum_cap_on_a_wall_is_nudged() {
        // торец конуса почти вплотную на грани FINAL: 6 загибов у булевой,
        // 20 у хвоста (final --seed 98 --first 9)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for (cmd, args) in [("bevel_edges", r#"{"points":[[109.1,91.869,8.1785]],"size":1.36,"segments":4}"#), ("add_frustum", r#"{"from":[77.2187,120.5009,0.6533],"to":[72.0227,117.5009,0.6545],"r1":3.5,"r2":4.1,"segments":24,"operation":"cut"}"#)] {
            exec(&mut d, cmd, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{cmd}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{cmd}");
        }
    }
    #[test]
    fn rotate_30_and_copy_leave_no_folds_on_final() {
        // поворот на 30° округляет точки до 0.001: щепка 0.00007 мм² в
        // плоскости x = 108.3 выворачивалась (3 загиба); перенос копией —
        // 1 загиб из булевой. Оба снимает лестница fix_folds
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace('\\', "/");
        for args in [r#"{"rotate":{"axis":[1,0,0],"angle":30}}"#, r#"{"move":[1.48,-4.74,-0.06],"copies":1}"#] {
            let mut d = Doc::empty(0);
            import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
            transform_body(&mut d, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{args}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{args}");
        }
    }
    #[test]
    fn pocket_beside_a_frustum_keeps_a_flat_floor() {
        // конус торчит из угла куба ниже дна; в грань x = 40 попадает щепка
        // дна у кольца (лежит в z = 0). Она наклоняла плоскость грани и
        // отменяла раздвижку контура: дно кармана вставало на 0.001 — загиб
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        add_frustum(&mut d, &Json::parse(r#"{"from":[36.9796,13.9774,3.6],"to":[36.9796,13.9774,-3.6],"r1":4.4,"r2":4.1,"segments":24,"operation":"add"}"#).unwrap()).unwrap();
        extrude_face(&mut d, &Json::parse(r#"{"point":[40,4.5041,2.3418],"normal":[1,0,0],"distance":-5.32}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh), (0, 0));
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn full_history_does_not_refuse_text_or_bevel() {
        // история держит 30 шагов, и у полной длина не растёт: «шага не было»
        // судили по длине — текст и фаска на FINAL (30 шагов) отказывали
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        for _ in 0..31 {
            let s = d.snap();
            d.push_undo(s);
        }
        assert_eq!(d.undo.len(), 30);
        let r = add_text(&mut d, &Json::parse(r#"{"text":"AB","center":[20,0,20],"normal":[0,-1,0],"height":8,"depth":0.6}"#).unwrap()).unwrap();
        assert!(r.get("volume_change_mm3").and_then(Json::as_f64).unwrap() > 1.0);
        let r = bevel_edges(&mut d, &Json::parse(r#"{"points":[[20,40,40]],"size":1,"segments":1}"#).unwrap()).unwrap();
        assert!(r.get("volume_change_mm3").and_then(Json::as_f64).unwrap() < -1.0);
    }
    #[test]
    fn round_faces_are_recorded_as_data() {
        // этап 4, фаза 1: отверстие, зенковка, конус, цилиндр — записями;
        // get_state знает диаметр и ось, покраска берёт всю круглую грань
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        add_hole(&mut d, &Json::parse(r#"{"point":[10,10,40],"normal":[0,0,1],"diameter":5,"depth":8}"#).unwrap()).unwrap();
        add_hole(&mut d, &Json::parse(r#"{"point":[30,10,40],"normal":[0,0,1],"type":"countersink","diameter":3.4,"head_diameter":6,"through":true}"#).unwrap()).unwrap();
        add_frustum(&mut d, &Json::parse(r#"{"from":[10,30,40],"to":[10,30,50],"r1":6,"r2":3,"operation":"join"}"#).unwrap()).unwrap();
        let Json::Arr(rf) = crate::paint::round_faces(&d.mesh, d.get("surfs")) else { panic!() };
        let f = |i: usize, k: &str| rf[i].get(k).and_then(Json::as_f64);
        assert_eq!(rf.len(), 4);
        assert_eq!(rf[0].get("kind").and_then(Json::as_str), Some("cylinder"));
        assert_eq!(rf[0].get("hole").and_then(Json::as_bool), Some(true));
        assert_eq!((f(0, "diameter"), f(0, "length")), (Some(5.0), Some(8.0)));
        assert_eq!((f(1, "diameter1"), f(1, "diameter2")), (Some(3.4), Some(6.0)));
        assert_eq!(f(2, "diameter"), Some(3.4));
        assert_eq!(rf[3].get("hole").and_then(Json::as_bool), Some(false));
        assert_eq!((f(3, "diameter1"), f(3, "diameter2"), f(3, "length")), (Some(12.0), Some(6.0), Some(10.0)));
        // бок цилиндра — без крышек, и красится целиком
        new_shape(&mut d, &Json::parse(r#"{"shape":"cylinder","size":30}"#).unwrap()).unwrap();
        let Json::Arr(rf) = crate::paint::round_faces(&d.mesh, d.get("surfs")) else { panic!() };
        assert_eq!(rf.len(), 1);
        assert_eq!(rf[0].get("triangles").and_then(Json::as_f64), Some(80.0));
        let r = paint_face(&mut d, &Json::parse(r#"{"point":[30,15,20],"normal":[1,0,0],"filament":3}"#).unwrap()).unwrap();
        let Some(Json::Arr(fc)) = r.get("faces") else { panic!() };
        assert_eq!(fc[0].get("triangles").and_then(Json::as_f64), Some(80.0));
    }

    #[test]
    fn paint_whole_body() {
        // два куба: body: true красит всё тело под точкой, второе не трогает
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":20}"#).unwrap()).unwrap();
        exec(&mut d, "transform_body", &Json::parse(r#"{"move":[40,0,0],"copies":1}"#).unwrap()).unwrap();
        let n = d.mesh.len() / 9;
        let r = paint_face(&mut d, &Json::parse(r#"{"point":[50,10,20],"normal":[0,0,1],"filament":4,"body":true}"#).unwrap()).unwrap();
        let Some(Json::Arr(fc)) = r.get("faces") else { panic!() };
        assert_eq!(fc[0].get("triangles").and_then(Json::as_f64), Some((n / 2) as f64));
        let Some(Json::Arr(ps)) = r.get("paints") else { panic!() };
        assert_eq!(ps[0].get("body").and_then(Json::as_bool), Some(true));
        assert_eq!(d.paints.dump().contains("\"b\":true"), true);
        let st = paint_states(&d).unwrap();
        assert_eq!(st.iter().filter(|&&f| f == 4).count(), n / 2);
        // грань поверх тела — поздняя краска сверху, тело остаётся
        paint_face(&mut d, &Json::parse(r#"{"point":[50,10,20],"normal":[0,0,1],"filament":2}"#).unwrap()).unwrap();
        let st = paint_states(&d).unwrap();
        assert_eq!((st.iter().filter(|&&f| f == 4).count(), st.iter().filter(|&&f| f == 2).count()), (n / 2 - 2, 2));
        // Shift+1 по грани тела — грань возвращается основному
        paint_face(&mut d, &Json::parse(r#"{"point":[50,10,0],"normal":[0,0,-1],"filament":1}"#).unwrap()).unwrap();
        let st = paint_states(&d).unwrap();
        assert_eq!((st.iter().filter(|&&f| f == 4).count(), Doc::len_of(&d.paints)), (n / 2 - 4, 3));
        // а на неокрашенной грани филамент 1 ничего не пишет
        paint_face(&mut d, &Json::parse(r#"{"point":[10,10,20],"normal":[0,0,1],"filament":1}"#).unwrap()).unwrap();
        assert_eq!(Doc::len_of(&d.paints), 3);
        // снять тело — снимается и грань на нём
        paint_face(&mut d, &Json::parse(r#"{"point":[50,10,0],"normal":[0,0,-1],"filament":1,"body":true}"#).unwrap()).unwrap();
        assert_eq!(Doc::len_of(&d.paints), 0);
    }

    #[test]
    fn touching_parts_stay_apart() {
        // два треугольника с общей вершиной и один отдельно: в группе
        // касающихся крупный — в тело, меньший — деталь; отдельный — в тело
        let t = |x: f32, n: usize| -> Vec<f32> { (0..n).flat_map(|i| vec![x, i as f32, 0., x + 1., i as f32, 0., x, i as f32 + 1., 0.]).collect() };
        let parts = vec![("a".to_string(), t(0., 1)), ("b".to_string(), t(1., 2)), ("".to_string(), t(9., 1))];
        let (main, objs) = split_parts(&parts);
        assert_eq!(main.len(), 27);
        assert_eq!(objs.len(), 1);
        assert_eq!(objs[0].name, "a");
        let parts = vec![("a".to_string(), t(0., 1)), ("".to_string(), t(1., 1))];
        let (_, objs) = split_parts(&parts);
        assert_eq!(objs[0].name, "object 2"); // равные — в тело первая
    }

    #[test]
    fn text_depth_to_hundredths() {
        // глубина 0.84 не округляется до 0.8
        let mut d = Doc::empty(0);
        new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        let v0 = mesh_volume(&d.mesh);
        exec(&mut d, "add_text", &Json::parse(r#"{"text":"I","center":[20,20,40],"normal":[0,0,1],"height":10,"depth":-0.84}"#).unwrap()).unwrap();
        let dv = v0 - mesh_volume(&d.mesh);
        let mut d2 = Doc::empty(0);
        new_shape(&mut d2, &Json::parse(r#"{"shape":"cube","size":40}"#).unwrap()).unwrap();
        exec(&mut d2, "add_text", &Json::parse(r#"{"text":"I","center":[20,20,40],"normal":[0,0,1],"height":10,"depth":-1}"#).unwrap()).unwrap();
        let dv1 = v0 - mesh_volume(&d2.mesh);
        assert!((dv / dv1 - 0.84).abs() < 1e-3, "{dv} vs {dv1}");
    }

    #[test]
    fn size_snaps_like_a_slider() {
        let mut d = Doc::empty(0);
        let r = new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":25.5}"#).unwrap()).unwrap();
        assert_eq!(r.get("bbox_max").and_then(|b| if let Json::Arr(v) = b { v[0].as_f64() } else { None }), Some(26.0));
        let r = new_shape(&mut d, &Json::parse(r#"{"shape":"cube","size":500}"#).unwrap()).unwrap();
        assert_eq!(r.get("volume_mm3").and_then(Json::as_f64), Some(160f64.powi(3)));
        assert!(new_shape(&mut d, &Json::parse(r#"{"shape":"torus"}"#).unwrap()).is_err());
        for (sh, tris) in [("sphere", 32 * 30), ("pyramid", 6), ("cylinder", 4 * 48), ("gear", 180 * 20)] {
            let r = new_shape(&mut d, &Json::parse(&format!(r#"{{"shape":"{sh}"}}"#)).unwrap()).unwrap();
            assert_eq!(r.get("triangles").and_then(Json::as_f64), Some(tris as f64), "{sh}");
            assert_eq!(r.get("open_edges").and_then(Json::as_f64), Some(0.0), "{sh}");
        }
    }

    #[test]
    fn iso_date_shape() {
        let s = iso_now();
        assert_eq!(s.len(), 24);
        assert!(s.ends_with('Z') && &s[4..5] == "-" && &s[10..11] == "T");
    }
    #[test]
    fn the_shelf_rebuilds_from_its_history_without_folds() {
        // протяжки 7…11 вставляют блок ровно в свой карман: boolmesh оставлял
        // совпавшие грани плёнкой (8 загибов на блок, 35 на всю полку) —
        // теперь такую булеву досчитывает точный движок (boolmesh_or_exact)
        let path = format!("{}/tests/fixtures/bench_shelf.3mf", env!("CARGO_MANIFEST_DIR")).replace(std::path::MAIN_SEPARATOR, "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        edit_step(&mut d, &Json::parse(r#"{"index":1,"args":{"filament":2}}"#).unwrap()).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh), (0, 0));
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn a_bottom_bevel_past_a_wall_hole_runs_the_ladder() {
        // cylinder --seed 154 --first 10: фаска дна поднимает низ веера
        // отверстия в стенке — 3 загиба; bevel_outline не было в FOLD_GUARD,
        // и они уходили молча. Теперь лестница exec их снимает
        let j = |s: &str| Json::parse(s).unwrap();
        let mut d = Doc::empty(0);
        exec(&mut d, "new_shape", &j(r#"{"shape":"cylinder","size":40}"#)).unwrap();
        exec(&mut d, "add_hole", &j(r#"{"point":[4.1409,32.1843,16.3751],"normal":[-0.7518,0.6593,0.0],"diameter":2.1,"depth":1.1}"#)).unwrap();
        exec(&mut d, "bevel_outline", &j(r#"{"point":[15.1846,11.5361,0.0],"normal":[0.0,0.0,-1.0],"size":0.99,"segments":2}"#)).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn a_tee_near_the_end_of_a_long_edge_is_stitched() {
        // final --seed 149 --first 3: перенос тела из двух копий FINAL
        // оставил вершину в 24 мкм от конца ребра длиной 30 мм — Т-стык
        // (0.0008 длины) не брался, 3 открытых ребра
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace(std::path::MAIN_SEPARATOR, "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        let j = |s: &str| Json::parse(s).unwrap();
        exec(&mut d, "bevel_edges", &j(r#"{"points":[[95.695,215.5,1.0]],"size":1.7,"segments":2}"#)).unwrap();
        exec(&mut d, "transform_body", &j(r#"{"move":[-0.93,3.3,-2.52],"copies":1}"#)).unwrap();
        exec(&mut d, "transform_body", &j(r#"{"move":[4.7,-1.56,4.02]}"#)).unwrap();
        assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0);
        assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0));
    }
    #[test]
    fn a_right_angle_turn_of_a_copy_welds_the_hole_rims() {
        // поворот на 90° тела из двух копий FINAL: ребро на четырёх
        // треугольниках (final --seed 171 --first 13)
        let path = format!("{}/tests/fixtures/bench_final.3mf", env!("CARGO_MANIFEST_DIR")).replace(std::path::MAIN_SEPARATOR, "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        for args in [r#"{"move":[2.22,0.11,0.9],"copies":1}"#, r#"{"rotate":{"axis":[0,0,1],"angle":90}}"#] {
            let v0 = mesh_volume(&d.mesh);
            transform_body(&mut d, &Json::parse(args).unwrap()).unwrap();
            assert_eq!(zc_core::fold_kinds(&d.mesh).0, 0, "{args}");
            assert_eq!((zc_core::open_edge_count(&d.mesh), zc_core::non_manifold_edge_count(&d.mesh)), (0, 0), "{args}");
            if args.contains("rotate") {
                assert!((mesh_volume(&d.mesh) - v0).abs() < 0.5, "поворот объёма не меняет: {v0} → {}", mesh_volume(&d.mesh));
            }
        }
    }
    #[test]
    fn faces_share_one_edge_map() {
        // карта рёбер одна на все грани (Ctx::eadj, Ctx::curved): область
        // каждой грани та же, что со своей картой, — плоские и скругления
        let j = |s: &str| Json::parse(s).unwrap();
        let mut d = Doc::empty(0);
        exec(&mut d, "new_shape", &j(r#"{"shape":"cylinder","size":40}"#)).unwrap();
        exec(&mut d, "add_hole", &j(r#"{"point":[20,20,40],"normal":[0,0,1],"diameter":10,"depth":15}"#)).unwrap();
        exec(&mut d, "bevel_outline", &j(r#"{"point":[5,20,40],"normal":[0,0,1],"size":2,"segments":4}"#)).unwrap();
        let (gs, hard) = (guides_vec(&d), hard_vec(&d));
        let ctx = || crate::paint::Ctx::new(&d.mesh, &gs, d.get("surfs"), &hard);
        let shared = ctx();
        assert!(!shared.surfs.is_empty());
        for t in (0..d.mesh.len() / 9).step_by(5) {
            assert_eq!(shared.region_at(t), ctx().region_at(t), "треугольник {t}");
        }
    }
    #[test]
    fn a_moved_cone_is_not_doubled_by_a_rebuild() {
        // final --seed 156 --first 5 (полка): у старого проекта в снимке base
        // нет surfs, и повтор истории оставлял поверхности конца истории —
        // заново сдвинутый конус ложился на прежний, и круглых граней
        // становилось на одну больше с каждой правкой шага
        let path = format!("{}/tests/fixtures/bench_shelf.3mf", env!("CARGO_MANIFEST_DIR")).replace(std::path::MAIN_SEPARATOR, "/");
        let mut d = Doc::empty(0);
        import_3mf(&mut d, &Json::parse(&format!(r#"{{"path":"{}"}}"#, path)).unwrap()).unwrap();
        let j = |s: &str| Json::parse(s).unwrap();
        // шаг как в call: выполнить и записать в историю
        let rec = |d: &mut Doc, name: &str, a: &str| {
            exec(d, name, &j(a)).unwrap();
            d.hist.push(Json::obj(vec![("command", Json::str(name)), ("args", j(a)), ("status", Json::str("ok")), ("change", Json::Null)]));
        };
        rec(&mut d, "add_frustum", r#"{"from":[55.5952,26.8,1.3236],"to":[55.5952,23.2,1.3236],"r1":1.4,"r2":3.8,"segments":24,"operation":"cut"}"#);
        rec(&mut d, "transform_body", r#"{"move":[0.32,-3.34,0.83]}"#);
        let n = |d: &Doc| match crate::paint::round_faces(&d.mesh, d.get("surfs")) { Json::Arr(a) => a.len(), _ => 0 };
        let n0 = n(&d);
        for r2 in ["3.3", "3.8", "3.8"] {
            edit_step(&mut d, &j(&format!(r#"{{"index":17,"args":{{"r2":{r2}}}}}"#))).unwrap();
        }
        assert_eq!(n(&d), n0);
    }
    /// глубина отверстия туда и обратно в старом проекте (снимок base без
    /// surfs): отверстие одно, а не два (shelf --wide 63400003)
    #[test]
    fn a_hole_depth_edited_back_is_listed_once() {
        let mut d = Doc::empty(0);
        let j = |s: &str| Json::parse(s).unwrap();
        import_3mf(&mut d, &j(&format!(r#"{{"path":"{}/tests/fixtures/bench_shelf.3mf"}}"#, env!("CARGO_MANIFEST_DIR").replace('\\', "/")))).unwrap();
        let a = r#"{"point":[40.8579,36.0,35.2608],"normal":[0.0,-1.0,0.0],"diameter":7.5,"depth":5.0}"#;
        exec(&mut d, "add_hole", &j(a)).unwrap();
        d.hist.push(Json::obj(vec![("command", Json::str("add_hole")), ("args", j(a)), ("status", Json::str("ok")), ("change", Json::Null)]));
        let faces = |d: &Doc| crate::paint::round_faces(&d.mesh, d.get("surfs")).dump();
        let was = faces(&d);
        let i = d.hist.len() - 1;
        for depth in ["6.16", "5.0"] {
            edit_step(&mut d, &j(&format!(r#"{{"index":{i},"args":{{"depth":{depth}}}}}"#))).unwrap();
            // и на полпути стенка одна: от прежней глубины ничего не остаётся
            let Json::Arr(l) = crate::paint::round_faces(&d.mesh, d.get("surfs")) else { panic!() };
            assert_eq!(l.len(), 1, "depth {depth}");
        }
        assert_eq!(faces(&d), was);
    }
    /// цепочка команд (отказ — не сбой): в конце ни дыр, ни загибов
    fn chain_stays_whole(chain: &[(&str, &str)]) {
        let mut d = Doc::empty(0);
        for (tool, args) in chain {
            let mut j = Json::parse(args).unwrap();
            let r = if *tool == "import_3mf" {
                let p = j.get("path").and_then(|p| p.as_str()).unwrap().to_string();
                j = Json::obj(vec![("path", Json::Str(format!("{}/{p}", env!("CARGO_MANIFEST_DIR")).replace('\\', "/")))]);
                import_3mf(&mut d, &j)
            } else {
                exec(&mut d, tool, &j)
            };
            let m = &d.mesh;
            assert_eq!((zc_core::open_edge_count(m), zc_core::non_manifold_edge_count(m), zc_core::fold_kinds(m).0), (0, 0, 0), "{tool} {args}: {:?}", r.err());
        }
    }
    /// грань с наклонными стенками, вдавленная внутрь: тело срезается, а не
    /// выворачивается (сдвинутая грань торчала сквозь стенки: 14933 мм³)
    #[test]
    fn a_pyramid_base_pushed_in_is_cut_off() {
        let mut d = Doc::empty(0);
        exec(&mut d, "new_shape", &Json::parse(r#"{"shape": "pyramid", "size": 40}"#).unwrap()).unwrap();
        exec(&mut d, "extrude_face", &Json::parse(r#"{"point": [7.7717, 20.1685, 0.0], "normal": [0.0, 0.0, -1.0], "distance": -4}"#).unwrap()).unwrap();
        let want = 40.0f64.powi(3) / 3.0 * 0.9f64.powi(3);
        assert!((mesh_volume(&d.mesh) - want).abs() < 0.5, "{} вместо {want}", mesh_volume(&d.mesh));
    }
    #[test]
    fn a_pattern_of_a_pyramid_pushed_base_a_stays_whole() {
        // стресс --wide, pyramid 11600000
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("extrude_face", r#"{"point": [7.7717, 20.1685, 0.0], "normal": [0.0, 0.0, -1.0], "distance": -4.01}"#),
            ("transform_body", r#"{"move": [-3.99, 2.78, -1.31]}"#),
            ("pattern_body", r#"{"axis_point": [5.0359, 26.9129, 16.7417], "axis": [-0.8944, 0.0, 0.4472], "count": 5, "angle": 360}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_pyramid_pushed_side_stays_whole() {
        // стресс --wide, pyramid 11600005
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("extrude_face", r#"{"point": [27.0058, 29.2764, 21.4472], "normal": [0.0, 0.8944, 0.4472], "distance": -5.08}"#),
            ("pattern_body", r#"{"axis_point": [26.8375, 6.8529, 13.7058], "axis": [0.0, -0.8944, 0.4472], "count": 5, "angle": 150}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_pyramid_pushed_base_b_stays_whole() {
        // стресс --wide, pyramid 11900003
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("extrude_face", r#"{"point": [8.8715, 30.5164, 0.0], "normal": [0.0, 0.0, -1.0], "distance": -5.08}"#),
            ("transform_body", r#"{"rotate": {"axis": [1, 0, 0], "angle": 180}}"#),
            ("transform_body", r#"{"rotate": {"axis": [0, 0, 1], "angle": 90}}"#),
            ("pattern_body", r#"{"axis_point": [3.4729, 6.7994, 34.9], "axis": [0.0, 0.0, 1.0], "count": 4, "angle": 90}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_cylinder_stays_whole() {
        // стресс --wide, cylinder 900004
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cylinder", "size": 40}"#),
            ("pattern_body", r#"{"axis_point": [13.109, -3.8674, 40.0], "axis": [0, 1, 0], "count": 5, "angle": 360}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_plate_stays_whole() {
        // стресс --wide, plate 1900001
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_plate.3mf"}"#),
            ("extrude_face", r#"{"point": [19.3788, 40.9014, 0.0], "normal": [0.0, -0.0, -1.0], "distance": -5.41}"#),
            ("bevel_outline", r#"{"point": [10.8601, 181.2512, 0.0], "normal": [-0.0, -0.0, -1.0], "size": 0.45, "segments": 1}"#),
            ("pattern_body", r#"{"axis_point": [13.9968, 18.8287, 0.6], "axis": [0.0, 0.0, 1.0], "count": 5, "angle": 90}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_patterned_hollow_cylinder_keeps_its_walls() {
        // стресс --wide, cylinder 51100002: heal_all закрывала дыры ценой
        // внутренних стенок, массив шёл по копии и рвался (345 с)
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cylinder", "size": 40}"#),
            ("shell_body", r#"{"thickness": 1.5}"#),
            ("pattern_body", r#"{"axis_point": [15.5716, 37.9383, 6.7239], "axis": [0, 1, 0], "count": 5, "angle": 360}"#),
            ("pattern_body", r#"{"axis_point": [15.4189, 25.596, -9.9858], "axis": [0, 1, 0], "count": 5, "angle": 90}"#),
        ]);
    }
    #[test]
    fn an_extruded_wall_does_not_go_through_a_neighbour() {
        // стресс --wide, pyramid 36000018 и 44300013: массив давал загибы
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("add_hole", r#"{"point": [37.374, 32.1074, 5.2521], "normal": [0.8944, -0.0, 0.4472], "diameter": 5.3, "depth": 2.7}"#),
            ("bevel_edges", r#"{"edges": "along_x", "size": 1.06, "segments": 1}"#),
            ("extrude_face", r#"{"point": [18.1899, 7.06, 14.12], "normal": [0.0, -0.8944, 0.4472], "distance": -5.23}"#),
            ("revolve_profile", r#"{"profile": [[14.992, 19.8796, 27.748], [14.992, 21.6082, 27.748], [12.3753, 21.6082, 29.0563], [12.3753, 19.8796, 29.0563]], "axis_point": [14.0976, 18.686, 28.1952], "axis_direction": [-0.8944, 0.0, 0.4472], "segments": 32, "operation": "join"}"#),
            ("pattern_body", r#"{"axis_point": [15.8691, 24.2558, 0.0], "axis": [0.0, 0.0, -1.0], "count": 5, "angle": 150}"#),
        ]);
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("lay_flat", r#"{"point": [12.4995, 18.6573, 24.9989], "normal": [-0.8944, 0.0, 0.4472]}"#),
            ("undo", r#"{}"#),
            ("cut_through", r#"{"point": [22.1857, 39.1882, 1.6237], "normal": [0.0, 0.8944, 0.4472]}"#),
            ("extrude_face", r#"{"point": [5.9164, 12.5398, 1.0883], "normal": [0.9129, 0.1826, -0.3651], "distance": 4.03}"#),
            ("pattern_body", r#"{"axis_point": [19.2434, 22.8529, 28.6081], "axis": [0.9129, 0.1826, -0.3651], "count": 5, "angle": 90}"#),
        ]);
        let mut d = Doc::empty(0);
        for (t, a) in [("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("cut_through", r#"{"point": [22.1857, 39.1882, 1.6237], "normal": [0.0, 0.8944, 0.4472]}"#),
            ("extrude_face", r#"{"point": [5.9164, 12.5398, 1.0883], "normal": [0.9129, 0.1826, -0.3651], "distance": 4.03}"#)] {
            exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
        }
        assert!(!crate::shell::self_cross(&tris_of(&d.mesh)));
    }
    #[test]
    fn a_copy_standing_face_to_face_leaves_no_film() {
        // стресс --wide, pyramid 52200013 и 50700008: плёнка между копиями
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("pattern_body", r#"{"axis_point": [6.5609, 13.2409, 13.1219], "axis": [0, 1, 0], "count": 2, "angle": 360}"#),
            ("add_text", r#"{"text": "OK", "center": [-9.7515, 25.6686, -2.4188], "normal": [0.0, 0.8944, -0.4472], "height": 7.6, "depth": 0.7}"#),
            ("transform_body", r#"{"move": [0.41, 4.08, 2.75], "copies": 1}"#),
        ]);
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("shell_body", r#"{"thickness": 1.3}"#),
            ("cut_through", r#"{"point": [8.816, 20.5537, 1.3], "normal": [0.0, 0.0, 1.0]}"#),
            ("pattern_body", r#"{"axis_point": [6.7241, 27.1807, 10.5419], "axis": [0, 1, 0], "count": 2, "angle": 360}"#),
            ("mirror_body", r#"{"plane_point": [31.1652, 3.3734, 3.8407], "plane_normal": [0.0, 0.8944, -0.4472], "mode": "join"}"#),
        ]);
        let mut d = Doc::empty(0);
        exec(&mut d, "new_shape", &Json::parse(r#"{"shape": "pyramid", "size": 40}"#).unwrap()).unwrap();
        exec(&mut d, "pattern_body", &Json::parse(r#"{"axis_point": [6.5609, 13.2409, 13.1219], "axis": [0, 1, 0], "count": 2, "angle": 360}"#).unwrap()).unwrap();
        assert!(!zc_core::has_film(&d.mesh));
    }
    #[test]
    fn a_model_of_sunken_bodies_is_copied_as_one() {
        // стресс --wide, shelf 49800011 и 41300009: накладки на торце полки
        // утоплены в неё и не сращены; вырез (шаг 5) их срезал, без него
        // копия и массив соединяли тело, пересекающее само себя
        for (cmd, args) in [("transform_body", r#"{"move": [4.09, -4.83, 3.67], "copies": 1}"#),
            ("mirror_body", r#"{"plane_point": [109.3, 100, 20], "plane_normal": [1, 0, 0], "mode": "join"}"#)] {
            let mut d = Doc::empty(0);
            import_3mf(&mut d, &Json::parse(r#"{"path": "tests/fixtures/bench_shelf.3mf"}"#).unwrap()).unwrap();
            exec(&mut d, "delete_step", &Json::parse(r#"{"index": 5}"#).unwrap()).unwrap();
            assert!(crate::shell::self_cross(&tris_of(&d.mesh)));
            exec(&mut d, cmd, &Json::parse(args).unwrap()).unwrap();
            assert_eq!((tears(&d.mesh), zc_core::fold_kinds(&d.mesh).0), (0, 0), "{cmd}");
            assert!(!crate::shell::self_cross(&tris_of(&d.mesh)), "{cmd}");
        }
    }
    #[test]
    fn laying_a_body_flat_keeps_it_whole() {
        // стресс --wide: ring 46800014 (19 рваных рёбер), gear 43200012 (65),
        // shelf 44000016, cube 47600007
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cylinder", "size": 40, "height": 15}"#),
            ("add_hole", r#"{"point": [20, 20, 15], "normal": [0, 0, 1], "diameter": 24, "depth": 15}"#),
            ("bevel_outline", r#"{"point": [4, 20, 15], "normal": [0, 0, 1], "size": 1, "segments": 3, "outlines": "all"}"#),
            ("lay_flat", r#"{"point": [13.5474, 8.7336, 0.0], "normal": [0.0, 0.0, -1.0]}"#),
            ("mirror_body", r#"{"plane_point": [1.9004, 11.5798, 9.2045], "plane_normal": [0, 0, 1], "mode": "join"}"#),
            ("lay_flat", r#"{"point": [29.5902, 27.1456, 9.4106], "normal": [-0.8193, -0.5734, 0.0]}"#),
        ]);
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "gear"}"#),
            ("lay_flat", r#"{"point": [-46.7049, -52.1369, 2.3396], "normal": [-0.6561, -0.7547, 0.0]}"#),
            ("extrude_face", r#"{"point": [34.1873, -22.431, 48.67], "normal": [0.6561, 0.7547, -0.0], "distance": 3.57}"#),
            ("pattern_body", r#"{"axis_point": [-8.7073, 0.2815, 26.897], "axis": [-0.6561, -0.7547, -0.0], "count": 4, "angle": 360}"#),
            ("bevel_outline", r#"{"point": [12.0444, -17.7602, 25.0042], "normal": [-0.6561, -0.7546, 0.0], "size": 0.79, "segments": 3}"#),
            ("lay_flat", r#"{"point": [-9.6679, 20.4632, -30.5141], "normal": [0.6561, 0.7547, 0.0]}"#),
        ]);
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_shelf.3mf"}"#),
            ("shell_body", r#"{"thickness": 1.4}"#),
            ("mirror_body", r#"{"plane_point": [0.0, 47.7003, 56.0871], "plane_normal": [0, 0, 1], "mode": "join"}"#),
            ("lay_flat", r#"{"point": [3.2262, 199.6244, 2.7738], "normal": [0.7071, 0.0, 0.7071]}"#),
        ]);
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cube", "size": 40}"#),
            ("add_text", r#"{"text": "ZC", "center": [39.5104, 1.3492, 40.0], "normal": [0.0, 0.0, 1.0], "height": 4.0, "depth": 0.51}"#),
            ("pattern_body", r#"{"axis_point": [34.9431, 0.0, 29.9501], "axis": [0, 1, 0], "count": 2, "angle": 150}"#),
            ("bevel_outline", r#"{"point": [2.8157, 0.0, 7.9417], "normal": [0.0, -1.0, 0.0], "size": 0.36, "segments": 1}"#),
            ("lay_flat", r#"{"point": [53.6509, 38.3018, 67.4338], "normal": [0.866, -0.0, 0.5]}"#),
        ]);
    }
    #[test]
    fn an_edge_does_not_move_through_another_wall() {
        // стресс --wide, cylinder 50200009: сетка цела, но грань ушла
        // сквозь соседнюю стенку
        let mut d = Doc::empty(0);
        let run = |d: &mut Doc, t: &str, a: &str| exec(d, t, &Json::parse(a).unwrap());
        run(&mut d, "new_shape", r#"{"shape": "cylinder", "size": 40}"#).unwrap();
        run(&mut d, "mirror_body", r#"{"plane_point": [3.6992, 8.4739, 38.3988], "plane_normal": [-0.8315, -0.5556, 0.0], "mode": "join"}"#).unwrap();
        let (before, undo) = (d.mesh.clone(), d.undo.len());
        let e = run(&mut d, "move_edge", r#"{"point": [-6.772, -21.0735, 40.0], "distance": 1.91, "end": "straight"}"#).unwrap_err();
        assert!(e.contains("goes through another wall"), "{e}");
        assert!(d.mesh == before && d.undo.len() == undo);
    }
    #[test]
    fn a_bevel_of_all_plate_edges_is_batched() {
        // стресс --wide, plate 33300000: 850 рёбер по одному шли дольше 15 минут
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_plate.3mf"}"#),
            ("bevel_edges", r#"{"edges": "all", "size": 0.1, "segments": 3}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_pyramid_edge_stays_whole() {
        // стресс --wide, pyramid 1600002
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("bevel_edges", r#"{"edges": "bottom_rim", "size": 1.28, "segments": 1}"#),
            ("extrude_face", r#"{"point": [11.6617, 8.2594, 16.5194], "normal": [0.0, -0.8944, 0.4472], "distance": 5.3}"#),
            ("extrude_face", r#"{"point": [38.8885, 9.4297, 2.224], "normal": [0.8944, 0.0, 0.4472], "distance": -1.88}"#),
            ("shell_body", r#"{"thickness": 2.4, "open_faces": [{"point": [32.472, 4.3519, 16.6446], "normal": [0.9129, 0.1826, 0.3652]}]}"#),
            ("pattern_body", r#"{"axis_point": [34.0224, 15.6585, 7.7074], "axis": [0.8944, 0.0, 0.4472], "count": 5, "angle": 90}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_ring_stays_whole() {
        // стресс --wide, ring 800000
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cylinder", "size": 40, "height": 15}"#),
            ("add_hole", r#"{"point": [20, 20, 15], "normal": [0, 0, 1], "diameter": 24, "depth": 15}"#),
            ("bevel_outline", r#"{"point": [4, 20, 15], "normal": [0, 0, 1], "size": 1, "segments": 3, "outlines": "all"}"#),
            ("pattern_body", r#"{"axis_point": [13.7257, 26.5536, 0.0], "axis": [0, 0, 1], "count": 4, "angle": 90}"#),
            ("add_text", r#"{"text": "R8", "center": [8.9707, 49.274, 10.917], "normal": [-0.5555, 0.8315, 0.0], "height": 7.5, "depth": 0.34}"#),
            ("extrude_face", r#"{"point": [2.611, 23.0498, 15.0], "normal": [0.0, 0.0, 1.0], "distance": 1.58}"#),
            ("add_sweep", r#"{"path": [[11.5847, 45.6145, 2.0], [11.5847, 45.6145, -9.4741], [11.5847, 26.6663, -9.4741], [7.0016, 26.6663, -11.7657]], "radius": 2.89, "segments": 16, "operation": "join"}"#),
            ("pattern_body", r#"{"axis_point": [13.7908, 51.8928, 16.8326], "axis": [0, 0, 1], "count": 2, "angle": 360}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_pyramid_plane_stays_whole() {
        // стресс --wide, pyramid 2000002
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("lay_flat", r#"{"point": [18.6137, 7.899, 15.798], "normal": [0.0, -0.8944, 0.4472]}"#),
            ("extrude_face", r#"{"point": [24.8276, 10.9275, 3.9578], "normal": [0.8944, -0.4, -0.2], "distance": 2.28}"#),
            ("extrude_face", r#"{"point": [39.7222, 39.07, 15.5256], "normal": [-0.0, 0.8944, 0.4472], "distance": -4.74}"#),
            ("shell_body", r#"{"thickness": 1.9, "open_faces": [{"point": [32.6827, 42.5653, -1.9746], "normal": [-0.0, 0.8944, 0.4472]}]}"#),
            ("bevel_edges", r#"{"points": [[40.0, 37.8885, 17.8885]], "size": 0.56, "segments": 4}"#),
            ("pattern_body", r#"{"axis_point": [12.0875, 12.3624, 13.6683], "axis": [0, 0, 1], "count": 5, "angle": 150}"#),
        ]);
    }
    #[test]
    fn a_pattern_of_a_box_stays_whole() {
        // стресс --wide, box 5500005
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cube", "size": 40}"#),
            ("shell_body", r#"{"thickness": 2, "open_faces": [{"point": [20, 20, 40], "normal": [0, 0, 1]}]}"#),
            ("cut_plane", r#"{"point": [33.4094, 4.5648, 2.0], "normal": [0, 0, -1]}"#),
            ("lay_flat", r#"{"point": [1.3154, 7.4323, 40.0], "normal": [0.0, 0.0, 1.0]}"#),
            ("add_text", r#"{"text": "R8", "center": [40.0, 33.8709, 33.8324], "normal": [1.0, 0.0, 0.0], "height": 6.4, "depth": 0.72}"#),
            ("sweep_profile", r#"{"profile": [[4.7469, 38.2145, 2.3913], [3.3179, 38.2145, 2.3913], [3.3179, 36.7855, 2.3913], [4.7469, 36.7855, 2.3913]], "path": [[4.0324, 37.5, 2.3913], [4.0324, 37.5, 15.4802], [-0.9251, 37.5, 15.4802]], "operation": "cut"}"#),
            ("add_text", r#"{"text": "ZC", "center": [30.8656, 0.0, 8.7339], "normal": [0.0, -1.0, 0.0], "height": 4.8, "depth": -0.48}"#),
            ("pattern_body", r#"{"axis_point": [40.0, 3.7933, 19.9411], "axis": [0, 0, 1], "count": 4, "angle": 360}"#),
        ]);
    }
    #[test]
    fn a_mirror_of_a_pyramid_stays_whole() {
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
            ("loft_profiles", r#"{"profile_a": [[42.2174, 26.9224, 0.5], [42.2174, 19.6096, 0.5], [34.9046, 19.6096, 0.5], [34.9046, 26.9224, 0.5]], "profile_b": [[42.3634, 27.0684, -7.5393], [42.3634, 19.4636, -7.5393], [34.7586, 19.4636, -7.5393], [34.7586, 27.0684, -7.5393]], "operation": "cut"}"#),
            ("cut_plane", r#"{"point": [23.1791, 37.2315, 5.537], "normal": [0, -1, 0]}"#),
            ("mirror_body", r#"{"plane_point": [2.7654, 38.4402, 3.1196], "plane_normal": [0.0, 0.8944, 0.4472], "mode": "join"}"#),
        ]);
    }
    #[test]
    fn a_mirror_of_a_bracket_stays_whole() {
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cube", "size": 40}"#),
            ("loft_profiles", r#"{"profile_a": [[8, -1, 8], [41, -1, 8], [41, 41, 8], [8, 41, 8]], "profile_b": [[8, -1, 41], [41, -1, 41], [41, 41, 41], [8, 41, 41]], "operation": "cut"}"#),
            ("add_hole", r#"{"point": [24, 12, 8], "normal": [0, 0, 1], "diameter": 5, "depth": 8}"#),
            ("add_hole", r#"{"point": [24, 28, 8], "normal": [0, 0, 1], "diameter": 5, "depth": 8}"#),
            ("bevel_edges", r#"{"points": [[8, 20, 8]], "size": 3, "segments": 6}"#),
            ("bevel_edges", r#"{"edges": "all", "size": 0.31, "segments": 3}"#),
            ("move_edge", r#"{"point": [12.584, 0.02, 7.775], "distance": 0.9, "end": "face"}"#),
            ("mirror_body", r#"{"plane_point": [37.4979, 0.0, 2.6765], "plane_normal": [0, 1, 0], "mode": "join"}"#),
        ]);
    }
    #[test]
    fn a_mirror_of_a_gear_stays_whole() {
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "gear"}"#),
            ("move_edge", r#"{"point": [-1.3615, 2.0965, 0.0], "distance": 0.73, "end": "straight"}"#),
            ("lay_flat", r#"{"point": [5.3243, 5.0816, -0.3586], "normal": [0.0218, 0.0204, -0.9996]}"#),
            ("cut_plane", r#"{"point": [-33.2915, 15.343, 2.4984], "normal": [0, -1, 0]}"#),
            ("cut_through", r#"{"point": [5.2498, 15.343, 9.5288], "normal": [0.0, -1.0, 0.0]}"#),
            ("bevel_edges", r#"{"edges": "vertical", "size": 0.31, "segments": 2}"#),
            ("mirror_body", r#"{"plane_point": [-58.6101, 18.4638, 2.9877], "plane_normal": [0, 1, 0], "mode": "join"}"#),
        ]);
    }
    #[test]
    fn a_mirror_of_a_cube_stays_whole() {
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cube", "size": 40}"#),
            ("extrude_face", r#"{"point": [37.0598, 28.0789, 0.0], "normal": [0.0, 0.0, -1.0], "distance": 5.51}"#),
            ("move_edge", r#"{"point": [20.0, 40.0, 40.0], "distance": 1.41, "end": "straight"}"#),
            ("add_sweep", r#"{"path": [[2.0, 17.9183, 18.4418], [-9.4847, 17.9183, 18.4418], [-9.4847, 17.9183, -0.5276], [-11.4109, 14.0658, -0.5276]], "radius": 1.45, "segments": 16, "operation": "cut"}"#),
            ("mirror_body", r#"{"plane_point": [13.9839, 40.612, 25.1668], "plane_normal": [0.0, 0.9997, -0.0243], "mode": "join"}"#),
        ]);
    }
    /// массив соединяет копии разом: перенос после него не рвёт тело
    #[test]
    fn a_move_after_a_pattern_of_a_plate_stays_whole() {
        // стресс --wide, plate 11200001: 18 разрывов и 6 загибов
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_plate.3mf"}"#),
            ("transform_body", r#"{"move": [-3.26, 4.2, -1.01], "copies": 1}"#),
            ("pattern_body", r#"{"axis_point": [12.6982, 53.7863, 0.0], "axis": [0, 1, 0], "count": 4, "angle": 90}"#),
            ("transform_body", r#"{"move": [0.27, 0.47, 2.32]}"#),
        ]);
    }
    #[test]
    fn two_patterns_of_a_plate_stay_whole() {
        // стресс --wide, plate 12900002: 2 загиба и 98 с
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_plate.3mf"}"#),
            ("transform_body", r#"{"move": [-0.87, -4.12, -2.58]}"#),
            ("lay_flat", r#"{"point": [5.0053, 25.8593, -1.98], "normal": [0.0, 0.0, 1.0]}"#),
            ("pattern_body", r#"{"axis_point": [20.3473, 146.1367, 0.4], "axis": [0.0, 0.0, -1.0], "count": 4, "angle": 150}"#),
            ("pattern_body", r#"{"axis_point": [-60.6063, 92.5594, 1.0], "axis": [0, 0, 1], "count": 4, "angle": 360}"#),
        ]);
    }
    /// стенка копии легла на стенку тела с разницей в микрон — копия
    /// сдвигается в другую сторону (JOIN_EXTRA)
    #[test]
    fn a_pattern_of_a_mirrored_plate_has_no_films() {
        // стресс --wide, plate 21200002: 2 загиба и 100 с
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_plate.3mf"}"#),
            ("mirror_body", r#"{"plane_point": [10.143, 112.6926, 0.8013], "plane_normal": [1, 0, 0], "mode": "join"}"#),
            ("pattern_body", r#"{"axis_point": [2.3507, 61.6647, 0.0], "axis": [0.0, 0.0, -1.0], "count": 5, "angle": 150}"#),
        ]);
    }
    /// карман, ушедший за дно полости, — отказ, а не тело, проходящее сквозь
    /// себя (потом зеркало и перенос давали на нём загибы)
    #[test]
    fn a_shell_whose_walls_collide_is_refused() {
        // стресс --wide: pyramid 16500000 и ring 22200003
        for chain in [
            &[
                ("new_shape", r#"{"shape": "pyramid", "size": 40}"#),
                ("add_hole", r#"{"point": [16.3914, 2.5052, 5.0104], "normal": [0.0, -0.8944, 0.4472], "diameter": 4.2, "depth": 5.4}"#),
                ("shell_body", r#"{"thickness": 0.9}"#),
            ][..],
            &[
                ("new_shape", r#"{"shape": "cylinder", "size": 40, "height": 15}"#),
                ("add_hole", r#"{"point": [20, 20, 15], "normal": [0, 0, 1], "diameter": 24, "depth": 15}"#),
                ("bevel_outline", r#"{"point": [4, 20, 15], "normal": [0, 0, 1], "size": 1, "segments": 3, "outlines": "all"}"#),
                ("extrude_face", r#"{"point": [14.6979, 39.2758, 1.7359], "normal": [-0.3214, 0.9469, 0.0], "distance": -1.72}"#),
                ("shell_body", r#"{"thickness": 2.2}"#),
            ][..],
        ] {
            let mut d = Doc::empty(0);
            let (last, rest) = chain.split_last().unwrap();
            for (t, a) in rest {
                exec(&mut d, t, &Json::parse(a).unwrap()).unwrap();
            }
            let before = d.mesh.clone();
            let e = exec(&mut d, last.0, &Json::parse(last.1).unwrap()).err().expect("стенки столкнулись");
            assert!(e.contains("collides with another wall"), "{e}");
            assert!(d.mesh == before);
        }
    }
    /// соседние вершины и щепка у порога площади переживают поворот на 90°
    #[test]
    fn a_right_turn_of_a_patterned_shelf_stays_whole() {
        // стресс --wide, shelf 26100001: 1 открытое ребро и 2 немногообразных
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_shelf.3mf"}"#),
            ("pattern_body", r#"{"axis_point": [56.7741, 19.7872, 65.5947], "axis": [0, 1, 0], "count": 4, "angle": 360}"#),
            ("transform_body", r#"{"rotate": {"axis": [1, 0, 0], "angle": 180}}"#),
            ("transform_body", r#"{"rotate": {"axis": [0, 0, 1], "angle": 90}}"#),
        ]);
    }
    /// целое тело, которое портится на сетке 0.001, берётся зеркалом без неё
    #[test]
    fn a_mirror_of_a_patterned_shelf_has_no_folds() {
        // стресс --wide, shelf 23200000: 4 загиба и 73 с
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_shelf.3mf"}"#),
            ("cut_plane", r#"{"point": [61.3885, 80.9781, 2.0], "normal": [0, 1, 0]}"#),
            ("pattern_body", r#"{"axis_point": [107.1, 37.15, 32.5884], "axis": [0, 0, 1], "count": 4, "angle": 90}"#),
            ("mirror_body", r#"{"plane_point": [85.2334, 10.4959, 27.9283], "plane_normal": [0.5, -0.866, 0.0], "mode": "join"}"#),
        ]);
    }
    /// поворот полки с копией: дефекты неокруглённого тела чинятся, объём тот же
    #[test]
    fn a_rotate_of_a_patterned_shelf_stays_whole() {
        // стресс --wide, shelf 22900003: 15 разрывов, 34 загиба
        chain_stays_whole(&[
            ("import_3mf", r#"{"path": "tests/fixtures/bench_shelf.3mf"}"#),
            ("pattern_body", r#"{"axis_point": [31.3638, 217.8122, 0.0], "axis": [0.0, 0.0, -1.0], "count": 4, "angle": 90}"#),
            ("extrude_face", r#"{"point": [77.6478, 27.8672, 0.0], "normal": [0.0, 0.0, -1.0], "distance": 3.64}"#),
            ("transform_body", r#"{"move": [-1.48, 4.51, 1.19], "copies": 1}"#),
            ("transform_body", r#"{"rotate": {"axis": [1, 0, 0], "angle": 30}}"#),
        ]);
    }
    /// полый купол, три массива подряд: внутренняя оболочка на месте
    #[test]
    fn three_patterns_of_a_hollow_dome_keep_the_volume() {
        let mut d = Doc::empty(0);
        let mut v = 0.0;
        for (tool, args) in [
            ("new_shape", r#"{"shape": "sphere", "size": 40}"#),
            ("cut_plane", r#"{"point": [20, 20, 20], "normal": [0, 0, -1]}"#),
            ("shell_body", r#"{"thickness": 1.0}"#),
            ("pattern_body", r#"{"axis_point": [25.0008, 36.3233, 28.5563], "axis": [0, 1, 0], "count": 4, "angle": 150}"#),
            ("pattern_body", r#"{"axis_point": [39.5863, 12.326, 23.667], "axis": [0, 0, 1], "count": 2, "angle": 360}"#),
            ("shell_body", r#"{"thickness": 0.9}"#),
            ("pattern_body", r#"{"axis_point": [6.6057, 10.8518, 29.9321], "axis": [0.6826, 0.56, -0.4696], "count": 3, "angle": 90}"#),
        ] {
            let v0 = v;
            let r = exec(&mut d, tool, &Json::parse(args).unwrap());
            v = mesh_volume(&d.mesh);
            if tool == "pattern_body" {
                r.unwrap();
                assert!(v > v0 && v < v0 * 4.0 && tears(&d.mesh) == 0, "{args}: {v0} -> {v}");
            }
        }
        assert!((v - 66198.4).abs() < 1.0, "{v}");
    }
    /// перенос после двух массивов: округление рвало тело (31 разрыв)
    #[test]
    fn a_move_after_two_patterns_of_a_grid_stays_whole() {
        // стресс --wide, grid 17200002
        chain_stays_whole(&[
            ("new_shape", r#"{"shape": "cube", "size": 40}"#),
            ("cut_plane", r#"{"point": [20, 20, 6], "normal": [0, 0, 1]}"#),
            ("add_hole", r#"{"point": [8, 8, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("add_hole", r#"{"point": [8, 20, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("add_hole", r#"{"point": [8, 32, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("add_hole", r#"{"point": [20, 8, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("add_hole", r#"{"point": [20, 20, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("add_hole", r#"{"point": [20, 32, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("add_hole", r#"{"point": [32, 8, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("add_hole", r#"{"point": [32, 20, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("add_hole", r#"{"point": [32, 32, 6], "normal": [0, 0, 1], "diameter": 6, "depth": 6}"#),
            ("extrude_face", r#"{"point": [0.0, 13.6046, 0.8223], "normal": [-1.0, 0.0, 0.0], "distance": 2.77}"#),
            ("pattern_body", r#"{"axis_point": [10.8529, -3.7951, 6.0], "axis": [0, 1, 0], "count": 5, "angle": 360}"#),
            ("extrude_face", r#"{"point": [10.1765, 15.4654, 13.9077], "normal": [0.5882, 0.0005, 0.8087], "distance": -4.65}"#),
            ("pattern_body", r#"{"axis_point": [15.8345, 11.8959, -9.3302], "axis": [0, 1, 0], "count": 5, "angle": 360}"#),
            ("transform_body", r#"{"move": [-3.28, -1.9, -4.11]}"#),
        ]);
    }
    #[test]
    fn a_copy_of_a_hollow_sphere_keeps_the_volume() {
        // стресс --wide, sphere 22500003: «лечилка» меняла объём
        let mut d = Doc::empty(0);
        for (tool, args) in [
            ("new_shape", r#"{"shape": "sphere", "size": 40}"#),
            ("shell_body", r#"{"thickness": 1.8, "open_faces": [{"point": [27.4709, 1.8016, 23.2674], "normal": [0.2889, -0.9524, 0.0975]}]}"#),
            ("mirror_body", r#"{"plane_point": [26.8752, 19.238, 36.8096], "plane_normal": [-0.29, 0.0284, -0.9566], "mode": "flip"}"#),
            ("pattern_body", r#"{"axis_point": [42.5653, 6.1003, 43.7783], "axis": [0, 0, 1], "count": 4, "angle": 90}"#),
            ("transform_body", r#"{"move": [-0.24, 4.48, 4.53], "copies": 1}"#),
        ] {
            let _ = exec(&mut d, tool, &Json::parse(args).unwrap());
        }
        let v = mesh_volume(&d.mesh);
        assert!((v - 50114.7).abs() < 2.0 && tears(&d.mesh) == 0 && zc_core::fold_kinds(&d.mesh).0 == 0, "{v}");
    }
    #[test]
    fn a_copy_of_a_hollow_bracket_keeps_the_volume() {
        // стресс --wide, bracket 21600000: «лечилка» меняла объём
        let mut d = Doc::empty(0);
        for (tool, args) in [
            ("new_shape", r#"{"shape": "cube", "size": 40}"#),
            ("loft_profiles", r#"{"profile_a": [[8, -1, 8], [41, -1, 8], [41, 41, 8], [8, 41, 8]], "profile_b": [[8, -1, 41], [41, -1, 41], [41, 41, 41], [8, 41, 41]], "operation": "cut"}"#),
            ("add_hole", r#"{"point": [24, 12, 8], "normal": [0, 0, 1], "diameter": 5, "depth": 8}"#),
            ("add_hole", r#"{"point": [24, 28, 8], "normal": [0, 0, 1], "diameter": 5, "depth": 8}"#),
            ("bevel_edges", r#"{"points": [[8, 20, 8]], "size": 3, "segments": 6}"#),
            ("shell_body", r#"{"thickness": 2.0, "open_faces": [{"point": [14.0834, 19.716, 8.0], "normal": [0.0, 0.0, 1.0]}]}"#),
            ("pattern_body", r#"{"axis_point": [10.1043, 37.0086, 0.0], "axis": [0, 1, 0], "count": 5, "angle": 360}"#),
            ("shell_body", r#"{"thickness": 2.3}"#),
            ("pattern_body", r#"{"axis_point": [20.623, 16.2648, -7.3112], "axis": [0, 1, 0], "count": 5, "angle": 90}"#),
            ("transform_body", r#"{"move": [4.48, -2.33, -4.25], "copies": 1}"#),
        ] {
            let _ = exec(&mut d, tool, &Json::parse(args).unwrap());
        }
        let v = mesh_volume(&d.mesh);
        assert!((v - 209201.9).abs() < 20.0 && tears(&d.mesh) == 0 && zc_core::fold_kinds(&d.mesh).0 == 0, "{v}");
    }
    #[test]
    fn a_move_of_a_mirrored_ring_keeps_the_volume() {
        // стресс --wide, ring 22200000: «лечилка» меняла объём
        let mut d = Doc::empty(0);
        for (tool, args) in [
            ("new_shape", r#"{"shape": "cylinder", "size": 40, "height": 15}"#),
            ("add_hole", r#"{"point": [20, 20, 15], "normal": [0, 0, 1], "diameter": 24, "depth": 15}"#),
            ("bevel_outline", r#"{"point": [4, 20, 15], "normal": [0, 0, 1], "size": 1, "segments": 3, "outlines": "all"}"#),
            ("pattern_body", r#"{"axis_point": [29.3347, 2.3514, 5.8361], "axis": [0.4423, -0.8969, 0.0], "count": 3, "angle": 150}"#),
            ("extrude_face", r#"{"point": [15.7065, 19.9055, 24.6023], "normal": [-0.8663, -0.4272, 0.2588], "distance": -5.14}"#),
            ("mirror_body", r#"{"plane_point": [26.4338, 38.8917, 5.5263], "plane_normal": [0, 0, 1], "mode": "join"}"#),
            ("shell_body", r#"{"thickness": 2.3, "open_faces": [{"point": [9.4121, 16.8607, 2.568], "normal": [0.835, 0.2419, 0.4942]}]}"#),
            ("transform_body", r#"{"move": [2.81, -4.7, 0.5]}"#),
        ] {
            let _ = exec(&mut d, tool, &Json::parse(args).unwrap());
        }
        let v = mesh_volume(&d.mesh);
        assert!((v - 30106.0).abs() < 2.0 && tears(&d.mesh) == 0 && zc_core::fold_kinds(&d.mesh).0 == 0, "{v}");
    }

    /// Сбой внутри команды — ответ об ошибке, а не упавший поток
    #[test]
    fn a_panic_inside_a_command_is_an_answer() {
        let mut d = Doc::empty(0);
        assert!(guarded(&mut d, "test_panic", &Json::Null).is_none());
        let a = Json::parse(r#"{"shape":"cube","size":40}"#).unwrap();
        assert!(guarded(&mut d, "new_shape", &a).unwrap().is_ok());
    }
}
