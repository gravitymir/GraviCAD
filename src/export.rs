//! Экспорт OBJ, STEP и GLB для документа без вкладки — бит в бит с app.js
//! (`buildOBJ`, `buildSTEP`, `glbParts` / `buildGLB`). Отличие одно: метка
//! времени в заголовке STEP — момент записи.
use crate::agent::Json;
use crate::jsnum::to_fixed;
use crate::solids::{cross, V3};
use std::collections::HashMap;

/// Number.prototype.toString(): кратчайшие цифры, правила ECMAScript
pub fn js_num_str(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let neg = x < 0.0;
    // «1.2345e-7»: кратчайшие цифры, которые читаются обратно в то же число
    let e = format!("{:e}", x.abs());
    let (mant, exp) = e.split_once('e').unwrap();
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i64;
    let n = exp.parse::<i64>().unwrap() + 1;
    let mut s = String::new();
    if neg {
        s.push('-');
    }
    if k <= n && n <= 21 {
        s.push_str(&digits);
        s.push_str(&"0".repeat((n - k) as usize));
    } else if 0 < n && n <= 21 {
        s.push_str(&digits[..n as usize]);
        s.push('.');
        s.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        s.push_str("0.");
        s.push_str(&"0".repeat((-n) as usize));
        s.push_str(&digits);
    } else {
        s.push_str(&digits[..1]);
        if k > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        s.push('e');
        s.push(if n - 1 >= 0 { '+' } else { '-' });
        s.push_str(&(n - 1).abs().to_string());
    }
    s
}

/// indexedMesh: вершины без дублей (по keyOf), треугольники без вырожденных
fn indexed(pos: &[f32]) -> (Vec<[f32; 3]>, Vec<[usize; 3]>) {
    let mut map: HashMap<(i64, i64, i64), usize> = HashMap::new();
    let (mut verts, mut tris) = (Vec::new(), Vec::new());
    for c in pos.chunks_exact(9) {
        let mut f = [0usize; 3];
        for j in 0..3 {
            let (x, y, z) = (c[j * 3], c[j * 3 + 1], c[j * 3 + 2]);
            let k = zc_core::key_of(x as f64, y as f64, z as f64);
            let id = *map.entry(k).or_insert_with(|| {
                verts.push([x, y, z]);
                verts.len() - 1
            });
            f[j] = id;
        }
        if f[0] != f[1] && f[1] != f[2] && f[0] != f[2] {
            tris.push(f);
        }
    }
    (verts, tris)
}

/// buildOBJ
pub fn obj(pos: &[f32], name: &str, build: &str) -> String {
    let (verts, tris) = indexed(pos);
    let mut out = vec![format!("# GraviCAD {build} — units: millimetres, Z up"), format!("o {name}")];
    for v in &verts {
        out.push(format!("v {} {} {}", to_fixed(v[0] as f64, 4), to_fixed(v[1] as f64, 4), to_fixed(v[2] as f64, 4)));
    }
    for t in &tris {
        out.push(format!("f {} {} {}", t[0] + 1, t[1] + 1, t[2] + 1));
    }
    out.join("\n") + "\n"
}

/// buildSTEP: AP214. Тело — грани, цилиндры и конусы (ADVANCED_BREP, step.rs в
/// ядре); не вышло — гранёное (FACETED_BREP), каждый треугольник — плоская
/// грань. stamp — toISOString().slice(0, 19)
pub fn step(pos: &[f32], name: &str, build: &str, stamp: &str) -> String {
    // паника ядра — гранёный вид, как ловушка wasm во вкладке
    let solid = std::panic::catch_unwind(|| zc_core::step_solid(pos)).ok().flatten().map(|r| r.0);
    // (+v.toFixed(6)).toString(), без точки — с точкой на конце
    let num = |v: f32| {
        let mut t = js_num_str(to_fixed(v as f64, 6).parse::<f64>().unwrap_or(f64::NAN));
        if !t.contains(['.', 'e', 'E']) {
            t.push('.');
        }
        t
    };
    let esc = |t: &str| t.replace('\'', "''");
    let nm = esc(name);
    let mut l: Vec<String> = Vec::new();
    let mut add = |txt: String| -> usize {
        l.push(format!("#{}={};", l.len() + 1, txt));
        l.len()
    };
    let app_ctx = add("APPLICATION_CONTEXT('core data for automotive mechanical design processes')".into());
    add(format!("APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app_ctx})"));
    let prod_ctx = add(format!("PRODUCT_CONTEXT('',#{app_ctx},'mechanical')"));
    let prod = add(format!("PRODUCT('{nm}','{nm}','',(#{prod_ctx}))"));
    add(format!("PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{prod}))"));
    let form = add(format!("PRODUCT_DEFINITION_FORMATION('','',#{prod})"));
    let def_ctx = add(format!("PRODUCT_DEFINITION_CONTEXT('part definition',#{app_ctx},'design')"));
    let pdef = add(format!("PRODUCT_DEFINITION('design','',#{form},#{def_ctx})"));
    let pds = add(format!("PRODUCT_DEFINITION_SHAPE('','',#{pdef})"));
    let u_len = add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))".into());
    let u_ang = add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))".into());
    let u_sol = add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())".into());
    let unc = add(format!("UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{u_len},'distance_accuracy_value','confusion accuracy')", if solid.is_some() { "1.E-03" } else { "1.E-05" }));
    let ctx = add(format!(
        "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{unc}))GLOBAL_UNIT_ASSIGNED_CONTEXT((#{u_len},#{u_ang},#{u_sol}))REPRESENTATION_CONTEXT('Context #1','3D Context with UNIT and UNCERTAINTY'))"
    ));
    let o = add("CARTESIAN_POINT('',(0.,0.,0.))".into());
    let dz = add("DIRECTION('',(0.,0.,1.))".into());
    let dx = add("DIRECTION('',(1.,0.,0.))".into());
    let ax = add(format!("AXIS2_PLACEMENT_3D('',#{o},#{dz},#{dx})"));
    if solid.is_none() {
        let (verts, tris) = indexed(pos);
        let pts: Vec<usize> = verts.iter().map(|v| add(format!("CARTESIAN_POINT('',({},{},{}))", num(v[0]), num(v[1]), num(v[2])))).collect();
        let faces: Vec<usize> = tris
            .iter()
            .map(|t| {
                let lp = add(format!("POLY_LOOP('',(#{},#{},#{}))", pts[t[0]], pts[t[1]], pts[t[2]]));
                let bound = add(format!("FACE_OUTER_BOUND('',#{lp},.T.)"));
                add(format!("FACE('',(#{bound}))"))
            })
            .collect();
        let list: Vec<String> = faces.iter().map(|f| format!("#{f}")).collect();
        let shell = add(format!("CLOSED_SHELL('',({}))", list.join(",")));
        let brep = add(format!("FACETED_BREP('{nm}',#{shell})"));
        let rep = add(format!("FACETED_BREP_SHAPE_REPRESENTATION('{nm}',(#{brep},#{ax}),#{ctx})"));
        add(format!("SHAPE_DEFINITION_REPRESENTATION(#{pds},#{rep})"));
    }
    let mut out = vec![
        "ISO-10303-21;".to_string(),
        "HEADER;".into(),
        format!("FILE_DESCRIPTION(('GraviCAD {}solid'),'2;1');", if solid.is_some() { "" } else { "faceted " }),
        format!("FILE_NAME('{nm}.step','{stamp}',(''),(''),'GraviCAD {}','GraviCAD','');", esc(build)),
        "FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));".into(),
        "ENDSEC;".into(),
        "DATA;".into(),
    ];
    out.extend(l);
    if let Some(t) = solid {
        out.push(t.trim_end().replace("%N", &nm));
    }
    out.extend(["ENDSEC;".to_string(), "END-ISO-10303-21;".into(), String::new()]);
    out.join("\n")
}

/// new Date().toISOString().slice(0, 19) — сейчас, UTC
pub fn iso_now() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    // дни от 1970-01-01 — в дату (алгоритм Хиннанта)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", rem / 3600, rem / 60 % 60, rem % 60)
}

/// имя и точка детали или хотспота проекта ({name, p})
pub struct Named {
    pub name: String,
    pub p: V3,
}
pub fn named_list(j: Option<&Json>) -> Vec<Named> {
    let Some(Json::Arr(l)) = j else { return Vec::new() };
    l.iter()
        .filter_map(|x| {
            let name = x.get("name").and_then(Json::as_str)?.to_string();
            let Some(Json::Arr(p)) = x.get("p") else { return None };
            let n = |i: usize| crate::jsnum::num(p.get(i));
            Some(Named { name, p: [n(0), n(1), n(2)] })
        })
        .collect()
}

/// nearestTri: ближайший к точке треугольник и расстояние до самой грани
pub fn nearest_tri(pos: &[f32], p: V3) -> (Option<usize>, f64) {
    let (mut best, mut bd) = (None, f64::INFINITY);
    for t in 0..pos.len() / 9 {
        let o = t * 9;
        let v = |k: usize| [pos[o + k] as f64, pos[o + k + 1] as f64, pos[o + k + 2] as f64];
        let (a, b, c) = (v(0), v(3), v(6));
        let mut bx = crate::xform::Bx::empty();
        bx.add(a);
        bx.add(b);
        bx.add(c);
        if bx.distance(p) > bd {
            continue;
        }
        let q = crate::solids::closest_point_pub(a, b, c, p);
        let d = crate::solids::dist(q, p);
        if d < bd {
            bd = d;
            best = Some(t);
        }
    }
    (best, bd)
}

/// glbParts: именованные детали (по точке на них), остальное — body-main
pub fn glb_parts(pos: &[f32], parts: &[Named]) -> Vec<(String, Vec<f32>)> {
    let comp = crate::xform::body_components(pos);
    let mut taken: HashMap<usize, String> = HashMap::new();
    for pn in parts {
        // compAtPoint: деталь не дальше 5 мм
        let (t, d) = nearest_tri(pos, pn.p);
        if let Some(t) = t.filter(|_| d <= 5.0) {
            taken.entry(comp[t]).or_insert_with(|| pn.name.clone());
        }
    }
    let mut order: Vec<String> = Vec::new();
    let mut by_name: HashMap<String, Vec<f32>> = HashMap::new();
    let mut rest = Vec::new();
    for (t, c) in comp.iter().enumerate() {
        let dst = match taken.get(c) {
            Some(name) => by_name.entry(name.clone()).or_insert_with(|| {
                order.push(name.clone());
                Vec::new()
            }),
            None => &mut rest,
        };
        dst.extend_from_slice(&pos[t * 9..t * 9 + 9]);
    }
    let has_main = by_name.contains_key("body-main");
    let mut out: Vec<(String, Vec<f32>)> = order.into_iter().map(|n| {
        let v = by_name.remove(&n).unwrap();
        (n, v)
    }).collect();
    if !rest.is_empty() {
        out.push((if has_main { "body-rest" } else { "body-main" }.to_string(), rest));
    }
    out
}

/// glbPart: вершины части без дублей (точка + нормаль), оси glTF
fn glb_part(tris: &[f32]) -> (Vec<f32>, Vec<f32>, Vec<u32>) {
    let mut map: HashMap<String, u32> = HashMap::new();
    let (mut pos, mut nrm, mut idx) = (Vec::new(), Vec::new(), Vec::new());
    for o in (0..tris.len() / 9 * 9).step_by(9) {
        let v = |k: usize| [tris[o + k] as f64, tris[o + k + 1] as f64, tris[o + k + 2] as f64];
        let (a, b, c) = (v(0), v(3), v(6));
        let n = cross(crate::solids::sub(b, a), crate::solids::sub(c, a));
        if n[0] * n[0] + n[1] * n[1] + n[2] * n[2] < 1e-18 {
            continue;
        }
        let n = crate::solids::normalize(n);
        let nv = [n[0], n[2], -n[1]];
        for p in [a, b, c] {
            let pv = [p[0] / 1000.0, p[2] / 1000.0, -p[1] / 1000.0];
            let k = format!(
                "{},{},{}|{},{},{}",
                to_fixed(pv[0], 5), to_fixed(pv[1], 5), to_fixed(pv[2], 5),
                to_fixed(nv[0], 3), to_fixed(nv[1], 3), to_fixed(nv[2], 3)
            );
            let i = *map.entry(k).or_insert_with(|| {
                let i = (pos.len() / 3) as u32;
                pos.extend(pv.iter().map(|&x| x as f32));
                nrm.extend(nv.iter().map(|&x| x as f32));
                i
            });
            idx.push(i);
        }
    }
    (pos, nrm, idx)
}

/// JSON.stringify: числа — как в JS
fn js_json(j: &Json, out: &mut String) {
    match j {
        Json::Num(n) => out.push_str(&if n.is_finite() { js_num_str(*n) } else { "null".into() }),
        Json::Arr(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                js_json(x, out);
            }
            out.push(']');
        }
        Json::Obj(kv) => {
            out.push('{');
            for (i, (k, v)) in kv.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Json::Str(k.clone()).dump());
                out.push(':');
                js_json(v, out);
            }
            out.push('}');
        }
        _ => out.push_str(&j.dump()),
    }
}

/// buildGLB(parts, empties, rootName); Err — «nothing to export»
pub fn glb(parts: &[(String, Vec<f32>)], empties: &[Named], root: &str, build: &str) -> Result<Vec<u8>, String> {
    let num = Json::Num;
    let s = |x: &str| Json::Str(x.to_string());
    let mut bin: Vec<u8> = Vec::new();
    let (mut views, mut accs, mut meshes, mut nodes, mut children) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let pad4 = |n: usize| (4 - n % 4) % 4;
    let mut add_view = |bin: &mut Vec<u8>, bytes: &[u8], target: f64| -> usize {
        let pad = pad4(bin.len());
        bin.extend(std::iter::repeat_n(0u8, pad));
        views.push(Json::obj(vec![("buffer", num(0.0)), ("byteOffset", num(bin.len() as f64)), ("byteLength", num(bytes.len() as f64)), ("target", num(target))]));
        bin.extend_from_slice(bytes);
        views.len() - 1
    };
    for (name, tris) in parts {
        let (gp, gn, gi) = glb_part(tris);
        if gi.is_empty() {
            continue;
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for c in gp.chunks_exact(3) {
            for j in 0..3 {
                let x = c[j] as f64;
                // Math.min / Math.max
                lo[j] = if x < lo[j] { x } else { lo[j] };
                hi[j] = if x > hi[j] { x } else { hi[j] };
            }
        }
        let f32b = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let arr3 = |v: [f64; 3]| Json::Arr(v.iter().map(|&x| num(x)).collect());
        let vp = add_view(&mut bin, &f32b(&gp), 34962.0);
        accs.push(Json::obj(vec![("bufferView", num(vp as f64)), ("componentType", num(5126.0)), ("count", num((gp.len() / 3) as f64)), ("type", s("VEC3")),
            ("min", arr3(lo)), ("max", arr3(hi))]));
        let a_pos = accs.len() - 1;
        let vn = add_view(&mut bin, &f32b(&gn), 34962.0);
        accs.push(Json::obj(vec![("bufferView", num(vn as f64)), ("componentType", num(5126.0)), ("count", num((gn.len() / 3) as f64)), ("type", s("VEC3"))]));
        let a_nrm = accs.len() - 1;
        let wide = gp.len() / 3 > 65535;
        let ib: Vec<u8> = if wide { gi.iter().flat_map(|x| x.to_le_bytes()).collect() } else { gi.iter().flat_map(|&x| (x as u16).to_le_bytes()).collect() };
        let vi = add_view(&mut bin, &ib, 34963.0);
        accs.push(Json::obj(vec![("bufferView", num(vi as f64)), ("componentType", num(if wide { 5125.0 } else { 5123.0 })), ("count", num(gi.len() as f64)), ("type", s("SCALAR"))]));
        let a_idx = accs.len() - 1;
        meshes.push(Json::obj(vec![("name", s(name)), ("primitives", Json::Arr(vec![Json::obj(vec![
            ("attributes", Json::obj(vec![("POSITION", num(a_pos as f64)), ("NORMAL", num(a_nrm as f64))])),
            ("indices", num(a_idx as f64)), ("material", num(0.0))])]))]));
        nodes.push(Json::obj(vec![("name", s(name)), ("mesh", num((meshes.len() - 1) as f64))]));
        children.push(num((nodes.len() - 1) as f64));
    }
    for e in empties {
        let p = [e.p[0] / 1000.0, e.p[2] / 1000.0, -e.p[1] / 1000.0];
        nodes.push(Json::obj(vec![("name", s(&e.name)), ("translation", Json::Arr(p.iter().map(|&x| num(x)).collect()))]));
        children.push(num((nodes.len() - 1) as f64));
    }
    if children.is_empty() {
        return Err("nothing to export".into());
    }
    nodes.push(Json::obj(vec![("name", s(if root.is_empty() { "car" } else { root })), ("children", Json::Arr(children))]));
    let off = bin.len();
    let json = Json::obj(vec![
        ("asset", Json::obj(vec![("version", s("2.0")), ("generator", Json::Str(format!("GraviCAD {build}")))])),
        ("scene", num(0.0)),
        ("scenes", Json::Arr(vec![Json::obj(vec![("nodes", Json::Arr(vec![num((nodes.len() - 1) as f64)]))])])),
        ("nodes", Json::Arr(nodes)),
        ("meshes", Json::Arr(meshes)),
        ("accessors", Json::Arr(accs)),
        ("bufferViews", Json::Arr(views)),
        ("materials", Json::Arr(vec![Json::obj(vec![("name", s("default")), ("pbrMetallicRoughness", Json::obj(vec![
            ("baseColorFactor", Json::Arr(vec![num(0.8), num(0.8), num(0.82), num(1.0)])), ("metallicFactor", num(0.1)), ("roughnessFactor", num(0.8))])),
            ("doubleSided", Json::Bool(true))])])),
        ("buffers", Json::Arr(vec![Json::obj(vec![("byteLength", num(off as f64))])])),
    ]);
    let mut js = String::new();
    js_json(&json, &mut js);
    let mut ju = js.into_bytes();
    ju.extend(std::iter::repeat_n(0x20u8, pad4(ju.len())));
    let bin_len = off + pad4(off);
    let total = 12 + 8 + ju.len() + 8 + bin_len;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&0x46546C67u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(ju.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    out.extend_from_slice(&ju);
    out.extend_from_slice(&(bin_len as u32).to_le_bytes());
    out.extend_from_slice(&0x004E4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    out.resize(total, 0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::js_num_str;

    #[test]
    fn number_to_string_like_js() {
        for (x, s) in [(0.1, "0.1"), (-0.0, "0"), (1e-7, "1e-7"), (1.5e-7, "1.5e-7"), (0.000001, "0.000001"), (123456.0, "123456"),
                       (1e21, "1e+21"), (1.2345e21, "1.2345e+21"), (0.019999999552965164, "0.019999999552965164"), (-40.5, "-40.5"), (1e20, "100000000000000000000")] {
            assert_eq!(js_num_str(x), s);
        }
    }
}
