//! Команды MCP без вкладки: сервер сам считает ядром на Rust (крейт core/,
//! тот же код, что в zc_core.wasm, собран нативно). Работают с файлами STL
//! на диске (STL, 3MF, проект .zcad); схема — `web/tools_native.js`.
//!
//! Совпадение с редактором: ядро повторяет geom.js бит в бит, математика JS —
//! своя (core/src/jsmath.rs), а Rust не сливает умножение со сложением (FMA),
//! так что нативная сборка считает так же, как wasm во вкладке.

use crate::agent::Json;
use crate::geometry::Tri;

/// Схема команд (`web/tools_native.js`), разобранная один раз.
pub fn tools() -> Json {
    static CACHE: std::sync::OnceLock<Json> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let src = crate::TOOLS_NATIVE_JS;
            src.find("const ZC_NATIVE_TOOLS")
                .and_then(|i| src[i..].find('[').map(|j| i + j))
                .zip(src.rfind(']'))
                .filter(|(a, b)| a < b)
                .and_then(|(a, b)| Json::parse(&src[a..=b]))
                .unwrap_or(Json::Arr(vec![]))
        })
        .clone()
}

pub fn is_native(name: &str) -> bool {
    matches!(tools(), Json::Arr(ref t) if t.iter().any(|x| x.get("name").and_then(Json::as_str) == Some(name)))
}

/// Разбор STL: бинарный (84 + 50·n байт) или текстовый (`vertex x y z`).
/// Ответ — треугольники по 9 чисел, как сетка редактора.
pub fn parse_stl(bytes: &[u8]) -> Result<Vec<f32>, String> {
    if bytes.len() >= 84 {
        let n = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        if 84 + n * 50 == bytes.len() {
            let mut out = Vec::with_capacity(n * 9);
            for t in 0..n {
                let o = 84 + t * 50 + 12; // нормаль пропускаем
                for k in 0..9 {
                    let b = &bytes[o + k * 4..o + k * 4 + 4];
                    out.push(f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                }
            }
            return Ok(out);
        }
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "not an STL file (neither binary nor text)".to_string())?;
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if it.next() != Some("vertex") {
            continue;
        }
        for _ in 0..3 {
            let v: f32 = it.next().and_then(|s| s.parse().ok()).ok_or("broken vertex line in the STL")?;
            out.push(v);
        }
    }
    if out.is_empty() || out.len() % 9 != 0 {
        return Err("no triangles in the STL".into());
    }
    Ok(out)
}

fn to_tris(pos: &[f32]) -> Vec<Tri> {
    pos.chunks_exact(9).map(|c| [[c[0], c[1], c[2]], [c[3], c[4], c[5]], [c[6], c[7], c[8]]]).collect()
}

/// Состояние сетки — те же поля и определения, что у get_state редактора.
pub fn state(pos: &[f32]) -> Vec<(&'static str, Json)> {
    let mut vol = 0.0f64;
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for t in pos.chunks_exact(9) {
        let f = |i: usize| t[i] as f64;
        vol += (f(0) * (f(4) * f(8) - f(5) * f(7)) - f(1) * (f(3) * f(8) - f(5) * f(6)) + f(2) * (f(3) * f(7) - f(4) * f(6))) / 6.0;
        for v in 0..3 {
            for k in 0..3 {
                lo[k] = lo[k].min(f(v * 3 + k));
                hi[k] = hi[k].max(f(v * 3 + k));
            }
        }
    }
    let r3 = |x: f64| (x * 1000.0).round() / 1000.0;
    let bb = |v: [f64; 3]| Json::Arr(v.iter().map(|&x| Json::Num(if x.is_finite() { r3(x) } else { 0.0 })).collect());
    let open = zc_core::open_edge_count(pos);
    let nm = zc_core::non_manifold_edge_count(pos);
    // рёбра, которые два треугольника обходят в одну сторону: один вывернут
    let turned = zc_core::turned_edge_count(pos);
    vec![
        ("triangles", Json::Num((pos.len() / 9) as f64)),
        ("volume_mm3", Json::Num(r3(vol))),
        ("bbox_min", bb(lo)),
        ("bbox_max", bb(hi)),
        ("open_edges", Json::Num(open as f64)),
        ("nonmanifold_edges", Json::Num(nm as f64)),
        ("inverted_edges", Json::Num(turned as f64)),
        ("folded_edges", Json::Num(zc_core::folded_edge_count(pos) as f64)),
        ("printable", Json::Bool(open == 0 && nm == 0 && turned == 0)),
    ]
}

/// Сетка проекта GraviCAD (.zcad): поле mesh — Float32 в base64
pub fn parse_zcad(bytes: &[u8]) -> Result<Vec<f32>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the .zcad file is not text".to_string())?;
    let j = Json::parse(text).ok_or("the .zcad file is not valid JSON")?;
    if j.get("format").and_then(Json::as_str) != Some("zerocad") {
        return Err("not a GraviCAD project".into());
    }
    let b64 = j.get("mesh").and_then(Json::as_str).ok_or("the project has no mesh")?;
    let raw = crate::agent::base64_decode(b64).ok_or("broken mesh data in the project")?;
    if raw.len() % 36 != 0 || raw.is_empty() {
        return Err("broken mesh data in the project".into());
    }
    Ok(raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
}

/// путь из аргумента (абсолютный или имя в exports/) и сетка: STL, 3MF или
/// проект .zcad
fn file_arg(args: &Json, key: &str) -> Result<(std::path::PathBuf, Vec<f32>), String> {
    let raw = args.get(key).and_then(Json::as_str).ok_or(format!("{key} is required"))?;
    let mut path = std::path::PathBuf::from(raw);
    if path.components().count() == 1 {
        path = std::path::Path::new("exports").join(&path);
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !matches!(ext.as_str(), "stl" | "3mf" | "zcad") {
        return Err(format!("{} is not an .stl, .3mf or .zcad file", path.display()));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if bytes.len() > 256 * 1024 * 1024 {
        return Err("the file is larger than 256 MB".into());
    }
    let mesh = match ext.as_str() {
        "stl" => parse_stl(&bytes)?,
        "3mf" => crate::threemf::read(&bytes)?,
        _ => parse_zcad(&bytes)?,
    };
    Ok((path, mesh))
}

fn stem(p: &std::path::Path) -> String {
    p.file_stem().and_then(|s| s.to_str()).unwrap_or("mesh").to_string()
}

/// записать сетку в exports/<name>.<stl|3mf> (format из аргументов, по
/// умолчанию stl); ответ — путь
fn write_mesh(args: &Json, name: &str, pos: &[f32]) -> Result<String, String> {
    let fmt = args.get("format").and_then(Json::as_str).unwrap_or("stl");
    let bytes = match fmt {
        "stl" => crate::stl::to_binary(&crate::agent::safe_file_name(name), &to_tris(pos)),
        "3mf" => crate::threemf::write(pos, None, None),
        _ => return Err("format must be stl or 3mf".into()),
    };
    let name = crate::agent::safe_file_name(name);
    let dir = std::path::Path::new("exports");
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}.{fmt}"));
    std::fs::write(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let abs = std::fs::canonicalize(&path).unwrap_or(path);
    Ok(abs.display().to_string().trim_start_matches(r"\\?\").to_string())
}

fn no_lines() -> zc_core::Lock {
    zc_core::Lock::new(Vec::new(), &[])
}

/// Хвост булевой, затем щепки на гранях (`retile_flat`): берётся, только
/// если открытых, немногообразных рёбер и загибов не прибавилось
fn finish(pos: &[f32]) -> Option<Vec<f32>> {
    let m = zc_core::solid_bool_finish(pos, &no_lines()).ok()?;
    let bad = |m: &[f32]| (zc_core::open_edge_count(m), zc_core::non_manifold_edge_count(m), zc_core::folded_edge_count(m));
    match zc_core::retile_flat(&m, 0.01) {
        Some(r) => {
            let (a, b) = (bad(&r), bad(&m));
            Some(if a.0 <= b.0 && a.1 <= b.1 && a.2 <= b.2 { r } else { m })
        }
        None => Some(m),
    }
}

/// Выполнить команду. Ok — объект ответа (как `result` у вкладки).
pub fn call(name: &str, args: &Json) -> Result<Json, String> {
    match name {
        "mesh_check" => {
            let (path, pos) = file_arg(args, "path")?;
            let mut out = vec![("path", Json::Str(path.display().to_string()))];
            out.extend(state(&pos));
            Ok(Json::obj(out))
        }
        "mesh_repair" => {
            let (path, pos) = file_arg(args, "path")?;
            // вывернутые участки — к соседям, до сварки и чистки
            let turned = zc_core::align_mesh(&pos).map(|(m, _)| m);
            let fixed = finish(turned.as_deref().unwrap_or(&pos)).ok_or_else(|| "the repair hit a case the core does not handle".to_string())?;
            if fixed.is_empty() {
                return Err("the repair left nothing of the mesh".into());
            }
            let name = args.get("name").and_then(Json::as_str).map(str::to_string).unwrap_or(format!("{}_repaired", stem(&path)));
            let file = write_mesh(args, &name, &fixed)?;
            Ok(Json::obj(vec![("path", Json::Str(file)), ("before", Json::obj(state(&pos))), ("after", Json::obj(state(&fixed)))]))
        }
        "mesh_boolean" => {
            let (pa, a) = file_arg(args, "a")?;
            let (pb, b) = file_arg(args, "b")?;
            let op_s = args.get("op").and_then(Json::as_str).unwrap_or("");
            let op = match op_s {
                "union" => zc_core::Op::Union,
                "subtract" => zc_core::Op::Subtract,
                "intersect" => zc_core::Op::Intersect,
                _ => return Err("op must be union, subtract or intersect".into()),
            };
            for (p, m) in [(&pa, &a), (&pb, &b)] {
                if zc_core::open_edge_count(m) > 0 {
                    return Err(format!("{} is not a closed solid (open edges) — repair it first with mesh_repair", p.display()));
                }
            }
            let a64: Vec<f64> = a.iter().map(|&x| x as f64).collect();
            let b64: Vec<f64> = b.iter().map(|&x| x as f64).collect();
            let (out, engine) = zc_core::bool_auto(&a64, &b64, op).map_err(|_| "the boolean hit a case the core does not handle".to_string())?;
            if out.is_empty() {
                return Err("the result is empty".into());
            }
            let fixed = finish(&out).ok_or_else(|| "the repair after the boolean hit a case the core does not handle".to_string())?;
            let name = args.get("name").and_then(Json::as_str).map(str::to_string).unwrap_or(format!("{}_{op_s}_{}", stem(&pa), stem(&pb)));
            let file = write_mesh(args, &name, &fixed)?;
            let mut res = vec![("path", Json::Str(file)), ("boolean", Json::str(engine))];
            res.extend(state(&fixed));
            Ok(Json::obj(res))
        }
        _ => Err(format!("unknown command {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(o: [f32; 3], s: f32) -> Vec<f32> {
        let v = |x: f32, y: f32, z: f32| [o[0] + x * s, o[1] + y * s, o[2] + z * s];
        let c = [v(0., 0., 0.), v(1., 0., 0.), v(1., 1., 0.), v(0., 1., 0.), v(0., 0., 1.), v(1., 0., 1.), v(1., 1., 1.), v(0., 1., 1.)];
        let f = [[0, 3, 2], [0, 2, 1], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]];
        f.iter().flat_map(|t| t.iter().flat_map(|&i| c[i])).collect()
    }

    #[test]
    fn stl_roundtrip_and_state() {
        let pos = cube([0., 0., 0.], 10.);
        let bin = crate::stl::to_binary("t", &to_tris(&pos));
        assert_eq!(parse_stl(&bin).unwrap(), pos);
        let ascii = crate::stl::to_ascii("t", &to_tris(&pos));
        assert_eq!(parse_stl(ascii.as_bytes()).unwrap(), pos);
        let st = Json::obj(state(&pos));
        assert_eq!(st.get("volume_mm3").and_then(Json::as_f64), Some(1000.0));
        assert_eq!(st.get("open_edges").and_then(Json::as_f64), Some(0.0));
    }

    #[test]
    fn boolean_of_two_cubes() {
        let a: Vec<f64> = cube([0., 0., 0.], 2.).iter().map(|&x| x as f64).collect();
        let b: Vec<f64> = cube([1., 1., 1.], 2.).iter().map(|&x| x as f64).collect();
        let out = zc_core::mesh_boolean(&a, &b, zc_core::Op::Subtract).unwrap();
        let fixed = zc_core::solid_bool_finish(&out, &no_lines()).unwrap();
        let st = Json::obj(state(&fixed));
        assert_eq!(st.get("volume_mm3").and_then(Json::as_f64), Some(7.0));
        assert_eq!(st.get("printable").and_then(Json::as_bool), Some(true));
    }

    /// крышка со вставленным цилиндром в 180 сторон: верх крышки движок мостит
    /// веером игл в десятки мм длиной и в микроны толщиной (сообщение magnet)
    #[test]
    fn a_union_leaves_no_slivers_on_a_flat_face() {
        let ring = |cx: f64, cy: f64, r: f64, n: usize| -> Vec<[f64; 2]> {
            (0..n).map(|i| (i as f64 / n as f64 * std::f64::consts::TAU).sin_cos()).map(|(s, c)| [cx + r * c, cy + r * s]).collect()
        };
        let prism = |p: &[[f64; 2]], z0: f64, z1: f64| -> Vec<f64> {
            let n = p.len();
            let v = |i: usize, z: f64| [(p[i % n][0] * 1e4).round() / 1e4, (p[i % n][1] * 1e4).round() / 1e4, z];
            let c = |z: f64| [p.iter().map(|q| q[0]).sum::<f64>() / n as f64, p.iter().map(|q| q[1]).sum::<f64>() / n as f64, z];
            let mut t = Vec::new();
            for i in 0..n {
                t.extend([v(i, z0), v(i + 1, z0), v(i + 1, z1), v(i, z0), v(i + 1, z1), v(i, z1)]);
                t.extend([c(z1), v(i, z1), v(i + 1, z1), c(z0), v(i + 1, z0), v(i, z0)]);
            }
            t.concat()
        };
        let thin = |m: &[f32]| {
            let p = |t: &[f32], i: usize| [t[i * 3] as f64, t[i * 3 + 1] as f64, t[i * 3 + 2] as f64];
            m.chunks_exact(9)
                .filter(|t| {
                    let e = |a: usize, b: usize| (0..3).map(|k| (p(t, a)[k] - p(t, b)[k]).powi(2)).sum::<f64>().sqrt();
                    let (a, b, c) = (e(0, 1), e(1, 2), e(2, 0));
                    let s = (a + b + c) / 2.0;
                    2.0 * (s * (s - a) * (s - b) * (s - c)).max(0.0).sqrt() / a.max(b).max(c) < 0.01
                })
                .count()
        };
        // крышка — квадрат 143.5 мм с круглыми углами по 24 отрезка
        let lid: Vec<[f64; 2]> = (0..100)
            .map(|i| (i / 25, ((i / 25 * 24 + i % 25) as f64 * 3.75).to_radians().sin_cos()))
            .map(|(q, (s, c))| [[45.0, -45.0, -45.0, 45.0][q] + 26.75 * c, [45.0, 45.0, -45.0, -45.0][q] + 26.75 * s])
            .collect();
        let plate = prism(&lid, 0.0, 3.0);
        let post = prism(&ring(29.698, 29.698, 5.0, 180), 2.5, 24.7);
        let out = zc_core::mesh_boolean(&plate, &post, zc_core::Op::Union).unwrap();
        let old = zc_core::solid_bool_finish(&out, &no_lines()).unwrap();
        let new = finish(&out).unwrap();
        assert!(thin(&old) > 0, "случай больше не повторяется");
        assert_eq!(thin(&new), 0);
        assert_eq!(Json::obj(state(&new)).get("printable").and_then(Json::as_bool), Some(true));
        assert_eq!(new.len(), old.len());
    }

    /// вывернутая грань: счёт рёбер её не видел, printable был true
    #[test]
    fn inverted_faces_are_counted() {
        let mut pos = cube([0., 0., 0.], 10.);
        for t in 0..2 {
            (0..3).for_each(|k| pos.swap(t * 9 + 3 + k, t * 9 + 6 + k));
        }
        let st = Json::obj(state(&pos));
        assert_eq!(st.get("open_edges").and_then(Json::as_f64), Some(0.0));
        assert_eq!(st.get("inverted_edges").and_then(Json::as_f64), Some(4.0));
        assert_eq!(st.get("printable").and_then(Json::as_bool), Some(false));
        let (m, n) = zc_core::align_mesh(&pos).unwrap();
        assert_eq!((n, m), (2, cube([0., 0., 0.], 10.)));
    }

    #[test]
    fn schema_parses() {
        let Json::Arr(t) = tools() else { panic!("tools_native.js не разобрался") };
        assert_eq!(t.len(), 5); // batch, help + три команды с файлами
        assert!(is_native("help"));
        assert!(is_native("mesh_boolean") && !is_native("get_state"));
    }
}
