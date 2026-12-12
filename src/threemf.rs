//! 3MF без вкладки: ZIP (без сжатия или deflate — так пишут слайсеры),
//! разбор модели как `parse3MF` в app.js — главная модель по связи из
//! `_rels/.rels`, единицы (unit), составные объекты (components, в том числе
//! в других частях пакета — p:path), сдвиги (transform), детали типа
//! support/other пропускаются. Запись — как `build3MF`: ZIP без сжатия,
//! вершины по ключу 0.001 мм, координаты с 4 знаками.

use crate::inflate::inflate;
use std::collections::HashMap;

// ---------------- ZIP ----------------

struct Entry {
    method: u16,
    size: usize,
    usize_: usize,
    start: usize,
}

fn u16le(b: &[u8], i: usize) -> Result<u16, String> {
    b.get(i..i + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or("broken ZIP".to_string())
}
fn u32le(b: &[u8], i: usize) -> Result<u32, String> {
    b.get(i..i + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or("broken ZIP".to_string())
}

/// части пакета: имя в нижнем регистре (OPC) → запись
fn zip_entries(buf: &[u8]) -> Result<HashMap<String, Entry>, String> {
    let lo = buf.len().saturating_sub(65557);
    let mut eocd = None;
    let mut i = buf.len().saturating_sub(22);
    loop {
        if u32le(buf, i)? == 0x0605_4b50 {
            eocd = Some(i);
            break;
        }
        if i == lo || i == 0 {
            break;
        }
        i -= 1;
    }
    let eocd = eocd.ok_or("not a 3MF package (no ZIP directory)")?;
    let n = u16le(buf, eocd + 10)? as usize;
    let mut p = u32le(buf, eocd + 16)? as usize;
    let mut out = HashMap::new();
    for _ in 0..n {
        if u32le(buf, p)? != 0x0201_4b50 {
            return Err("broken ZIP directory".into());
        }
        let method = u16le(buf, p + 10)?;
        let size = u32le(buf, p + 20)? as usize;
        let usize_ = u32le(buf, p + 24)? as usize;
        let (nl, xl, cl) = (u16le(buf, p + 28)? as usize, u16le(buf, p + 30)? as usize, u16le(buf, p + 32)? as usize);
        let lho = u32le(buf, p + 42)? as usize;
        let name = String::from_utf8_lossy(buf.get(p + 46..p + 46 + nl).ok_or("broken ZIP")?).trim_start_matches('/').to_string();
        p += 46 + nl + xl + cl;
        let start = lho + 30 + u16le(buf, lho + 26)? as usize + u16le(buf, lho + 28)? as usize;
        if start + size > buf.len() {
            return Err("broken ZIP: a part runs past the end".into());
        }
        out.insert(name.to_lowercase(), Entry { method, size, usize_, start });
    }
    Ok(out)
}

fn zip_read(buf: &[u8], e: &Entry) -> Result<Vec<u8>, String> {
    let data = &buf[e.start..e.start + e.size];
    match e.method {
        0 => Ok(data.to_vec()),
        8 => inflate(data, e.usize_.max(1) * 2 + 1024).map_err(|m| format!("3MF: {m}")),
        m => Err(format!("unsupported ZIP compression (method {m})")),
    }
}

fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (n, v) in t.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *v = c;
        }
        t
    });
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c = t[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

/// ZIP без сжатия (как makeZipStore в app.js)
fn zip_store(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let (nm, crc, sz) = (name.as_bytes(), crc32(data), data.len() as u32);
        let off = out.len() as u32;
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0]); // версия, флаги, метод 0, время, дата (1980-01-01)
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
        out.extend_from_slice(&(nm.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nm);
        out.extend_from_slice(data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&sz.to_le_bytes());
        central.extend_from_slice(&sz.to_le_bytes());
        central.extend_from_slice(&(nm.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(nm);
    }
    let (cd_off, cd_size) = (out.len() as u32, central.len() as u32);
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

// ---------------- XML: только теги и атрибуты ----------------

struct Tag {
    name: String, // без префикса пространства имён
    close: bool,
    attrs: Vec<(String, String)>,
}
impl Tag {
    fn attr(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
}

fn local(n: &str) -> &str {
    n.rsplit(':').next().unwrap_or(n)
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn tags(xml: &str) -> Result<Vec<Tag>, String> {
    let b = xml.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(off) = xml[i..].find('<') {
        i += off;
        if xml[i..].starts_with("<!--") {
            i += xml[i..].find("-->").ok_or("broken XML in the 3MF")? + 3;
            continue;
        }
        if xml[i..].starts_with("<?") || xml[i..].starts_with("<!") {
            i += xml[i..].find('>').ok_or("broken XML in the 3MF")? + 1;
            continue;
        }
        let close = b.get(i + 1) == Some(&b'/');
        let mut j = i + if close { 2 } else { 1 };
        let ns = j;
        while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'>' && b[j] != b'/' {
            j += 1;
        }
        let name = local(&xml[ns..j]).to_string();
        let mut attrs = Vec::new();
        loop {
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= b.len() {
                return Err("broken XML in the 3MF".into());
            }
            if b[j] == b'>' {
                j += 1;
                break;
            }
            if b[j] == b'/' {
                j += 1;
                continue;
            }
            let ks = j;
            while j < b.len() && b[j] != b'=' && !b[j].is_ascii_whitespace() {
                j += 1;
            }
            let key = local(&xml[ks..j]).to_string();
            while j < b.len() && (b[j].is_ascii_whitespace() || b[j] == b'=') {
                j += 1;
            }
            let q = *b.get(j).ok_or("broken XML in the 3MF")?;
            if q != b'"' && q != b'\'' {
                return Err("broken XML in the 3MF".into());
            }
            let vs = j + 1;
            let ve = vs + xml[vs..].find(q as char).ok_or("broken XML in the 3MF")?;
            attrs.push((key, unescape(&xml[vs..ve])));
            j = ve + 1;
        }
        out.push(Tag { name, close, attrs });
        i = j;
    }
    Ok(out)
}

// ---------------- 3MF ----------------

/// аффинная матрица 3×4: x' = m[0]·x + m[1]·y + m[2]·z + m[3] (строки)
type M34 = [[f64; 4]; 3];
const ID: M34 = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];

// «m00 m01 m02 m10 … m32»: строка-вектор, x' = x·m00 + y·m10 + z·m20 + m30
fn mat3mf(t: Option<&str>) -> Result<M34, String> {
    let Some(t) = t else { return Ok(ID) };
    let v: Vec<f64> = t.split_whitespace().map(|s| s.parse::<f64>().unwrap_or(f64::NAN)).collect();
    if v.len() != 12 || v.iter().any(|x| !x.is_finite()) {
        return Err(format!("bad transform \"{t}\""));
    }
    Ok([[v[0], v[3], v[6], v[9]], [v[1], v[4], v[7], v[10]], [v[2], v[5], v[8], v[11]]])
}
fn mul(a: &M34, b: &M34) -> M34 {
    let mut r = [[0.0; 4]; 3];
    for i in 0..3 {
        for j in 0..4 {
            r[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j] + if j == 3 { a[i][3] } else { 0.0 };
        }
    }
    r
}
fn det(m: &M34) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

enum Obj {
    Skip,
    Mesh(Vec<[f64; 3]>, Vec<[usize; 3]>, String), // вершины, треугольники, имя
    Comps(Vec<(String, Option<String>, M34)>), // objectid, path, transform
}

struct Model {
    unit: String,
    objs: HashMap<String, Obj>,
    items: Vec<(String, Option<String>, M34)>,
}

fn parse_model(xml: &str) -> Result<Model, String> {
    let mut m = Model { unit: "millimeter".into(), objs: HashMap::new(), items: Vec::new() };
    let mut cur: Option<(String, Obj)> = None;
    let mut cur_name = String::new();
    let num = |t: &Tag, k: &str| -> f64 { t.attr(k).and_then(|s| s.trim().parse().ok()).unwrap_or(f64::NAN) };
    for t in tags(xml)? {
        match (t.name.as_str(), t.close) {
            ("model", false) => {
                if let Some(u) = t.attr("unit") {
                    m.unit = u.to_string();
                }
            }
            ("object", false) => {
                let id = t.attr("id").unwrap_or("").to_string();
                cur_name = t.attr("name").unwrap_or("").to_string();
                let skip = matches!(t.attr("type"), Some("support" | "other"));
                cur = Some((id, if skip { Obj::Skip } else { Obj::Comps(Vec::new()) }));
            }
            ("object", true) => {
                if let Some((id, o)) = cur.take() {
                    m.objs.insert(id, o);
                }
            }
            ("mesh", false) => {
                if let Some((_, o @ Obj::Comps(_))) = cur.as_mut() {
                    *o = Obj::Mesh(Vec::new(), Vec::new(), cur_name.clone());
                }
            }
            ("vertex", false) => {
                if let Some((_, Obj::Mesh(vs, _, _))) = cur.as_mut() {
                    vs.push([num(&t, "x"), num(&t, "y"), num(&t, "z")]);
                }
            }
            ("triangle", false) => {
                if let Some((_, Obj::Mesh(_, ts, _))) = cur.as_mut() {
                    let g = |k: &str| t.attr(k).and_then(|s| s.trim().parse::<usize>().ok()).unwrap_or(usize::MAX);
                    ts.push([g("v1"), g("v2"), g("v3")]);
                }
            }
            ("component", false) => {
                if let Some((_, Obj::Comps(cs))) = cur.as_mut() {
                    cs.push((t.attr("objectid").unwrap_or("").to_string(), t.attr("path").map(str::to_string), mat3mf(t.attr("transform"))?));
                }
            }
            ("item", false) => {
                m.items.push((t.attr("objectid").unwrap_or("").to_string(), t.attr("path").map(str::to_string), mat3mf(t.attr("transform"))?));
            }
            _ => {}
        }
    }
    Ok(m)
}

/// Проект GraviCAD внутри 3MF (Metadata/zerocad.zcad) — текст, если есть
pub fn read_project(buf: &[u8]) -> Option<String> {
    let zip = zip_entries(buf).ok()?;
    let e = zip.get("metadata/zerocad.zcad")?;
    zip_read(buf, e).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Сетка из 3MF (треугольники по 9 чисел, мм): все детали подряд.
pub fn read(buf: &[u8]) -> Result<Vec<f32>, String> {
    Ok(read_parts(buf)?.into_iter().flat_map(|(_, m)| m).collect())
}

/// Детали 3MF по порядку сборки: каждая сеточная деталь (объект с mesh,
/// в том числе внутри components) — своё имя и свои треугольники, мм
pub fn read_parts(buf: &[u8]) -> Result<Vec<(String, Vec<f32>)>, String> {
    let zip = zip_entries(buf)?;
    let text = |path: &str| -> Result<Option<String>, String> {
        match zip.get(&path.trim_start_matches('/').to_lowercase()) {
            Some(e) => Ok(Some(String::from_utf8_lossy(&zip_read(buf, e)?).into_owned())),
            None => Ok(None),
        }
    };
    // главная модель — по связи 3dmodel из _rels/.rels
    let mut root = "3D/3dmodel.model".to_string();
    if let Some(rels) = text("_rels/.rels")? {
        for t in tags(&rels)? {
            if t.name == "Relationship" && !t.close && t.attr("Type").is_some_and(|s| s.ends_with("/3dmodel")) {
                if let Some(tg) = t.attr("Target") {
                    root = tg.to_string();
                }
            }
        }
    }
    let mut models: HashMap<String, Model> = HashMap::new();
    let load = |path: &str, models: &mut HashMap<String, Model>| -> Result<String, String> {
        let key = path.trim_start_matches('/').to_lowercase();
        if !models.contains_key(&key) {
            let t = text(path)?.ok_or(format!("the 3MF has no model part {path}"))?;
            models.insert(key.clone(), parse_model(&t)?);
        }
        Ok(key)
    };
    let top = load(&root, &mut models)?;
    let scale = match models[&top].unit.as_str() {
        "micron" => 0.001,
        "millimeter" => 1.0,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        u => return Err(format!("unknown unit {u}")),
    };
    let mut parts: Vec<(String, Vec<f32>)> = Vec::new();
    // обход: (часть пакета, объект, матрица, глубина)
    let items = models[&top].items.clone();
    let mut stack: Vec<(String, String, M34, usize)> =
        items.into_iter().rev().map(|(id, p, m)| (p.unwrap_or_else(|| root.clone()), id, m, 0)).collect();
    while let Some((path, id, m, depth)) = stack.pop() {
        if depth > 16 {
            return Err("components nest too deep".into());
        }
        let key = load(&path, &mut models)?;
        let obj = models[&key].objs.get(&id).ok_or(format!("object {id} is missing"))?;
        match obj {
            Obj::Skip => {}
            Obj::Mesh(vs, ts, name) => {
                let mut out: Vec<f32> = Vec::with_capacity(ts.len() * 9);
                let flip = det(&m) < 0.0; // зеркальный сдвиг выворачивает обход
                let tv: Vec<[f64; 3]> = vs
                    .iter()
                    .map(|v| {
                        let r = |i: usize| (m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2] + m[i][3]) * scale;
                        [r(0), r(1), r(2)]
                    })
                    .collect();
                for t in ts {
                    let ids = if flip { [t[0], t[2], t[1]] } else { *t };
                    for i in ids {
                        let p = tv.get(i).ok_or("a triangle refers to a missing vertex")?;
                        out.extend_from_slice(&[p[0] as f32, p[1] as f32, p[2] as f32]);
                    }
                }
                if !out.is_empty() {
                    parts.push((name.clone(), out));
                }
            }
            Obj::Comps(cs) => {
                for (cid, cp, ct) in cs.iter().rev() {
                    stack.push((cp.clone().unwrap_or_else(|| path.clone()), cid.clone(), mul(&m, ct), depth + 1));
                }
            }
        }
    }
    if parts.is_empty() {
        return Err("no triangles in the 3MF".into());
    }
    Ok(parts)
}

/// toFixed(4) из JS
fn fixed4(x: f32) -> String {
    crate::jsnum::to_fixed(x as f64, 4)
}

/// 3MF из сетки — как build3MF, без покраски. project — проект GraviCAD
/// (Metadata/zerocad.zcad): вкладка, открывая такой 3MF, восстанавливает
/// модель целиком
/// paint — филамент каждого треугольника (paintResolve); с проектом внутри
/// модель объявляет пространство имён slic3rpe, как build3MF вкладки
pub fn write(pos: &[f32], project: Option<&[u8]>, paint: Option<&[u8]>) -> Vec<u8> {
    write_with(pos, project, paint, &[])
}

/// paintCode: s < 3 — полубайт s<<2, s ≥ 3 — «C» и (s−3)
fn paint_attr(f: u8) -> String {
    if f > 1 {
        let c = if f < 3 { format!("{:X}", (f as u32) << 2) } else { format!("{:X}C", f - 3) };
        format!(" paint_color=\"{c}\" slic3rpe:mmu_segmentation=\"{c}\"")
    } else {
        String::new()
    }
}

/// сетка объекта <mesh>…</mesh> (вершины без дублей по ключу 0.001 мм, как
/// indexedMesh); f — филамент треугольника по его исходному номеру
fn mesh_xml(xml: &mut String, pos: &[f32], f: &dyn Fn(usize) -> u8) {
    let mut map: HashMap<(i64, i64, i64), usize> = HashMap::new();
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    let mut src: Vec<usize> = Vec::new();
    for (ti, t) in pos.chunks_exact(9).enumerate() {
        let mut f = [0usize; 3];
        for j in 0..3 {
            let (x, y, z) = (t[j * 3], t[j * 3 + 1], t[j * 3 + 2]);
            let k = zc_core::key_of(x as f64, y as f64, z as f64);
            f[j] = *map.entry(k).or_insert_with(|| {
                verts.push([x, y, z]);
                verts.len() - 1
            });
        }
        if f[0] != f[1] && f[1] != f[2] && f[0] != f[2] {
            tris.push(f);
            src.push(ti);
        }
    }
    *xml += "<mesh><vertices>\n";
    for v in &verts {
        *xml += &format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>\n", fixed4(v[0]), fixed4(v[1]), fixed4(v[2]));
    }
    *xml += "</vertices><triangles>\n";
    for (k, t) in tris.iter().enumerate() {
        *xml += &format!("<triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"{}/>\n", t[0], t[1], t[2], paint_attr(f(src[k])));
    }
    *xml += "</triangles></mesh>";
}

/// XML-экранирование значения атрибута
fn xml_attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// 3MF с отдельными деталями: главное тело — объект 1 (ровно как write),
/// каждая деталь — свой объект со своим именем и филаментом (им окрашены все
/// её треугольники) и своим пунктом сборки: слайсер видит детали
pub fn write_with(pos: &[f32], project: Option<&[u8]>, paint: Option<&[u8]>, side: &[(&str, &[f32], u8)]) -> Vec<u8> {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" \
         xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\"",
    );
    if project.is_some() {
        xml += " xmlns:slic3rpe=\"http://schemas.slic3r.org/3mf/2017/06\"";
    }
    xml += ">\n";
    xml += &format!("<metadata name=\"Application\">GraviCAD {}</metadata>\n", crate::BUILD);
    xml += "<resources><object id=\"1\" type=\"model\">";
    mesh_xml(&mut xml, pos, &|t| paint.map_or(0, |st| st[t]));
    xml += "</object>";
    for (i, (name, m, f)) in side.iter().enumerate() {
        xml += &format!("\n<object id=\"{}\" name=\"{}\" type=\"model\">", i + 2, xml_attr(name));
        mesh_xml(&mut xml, m, &|_| *f);
        xml += "</object>";
    }
    xml += "</resources>\n<build><item objectid=\"1\"/>";
    for i in 0..side.len() {
        xml += &format!("<item objectid=\"{}\"/>", i + 2);
    }
    xml += "</build>\n</model>";
    let types = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>{}</Types>",
        if project.is_some() {
            "<Override PartName=\"/Metadata/zerocad.zcad\" ContentType=\"application/vnd.zerocad.project+json\"/>"
        } else {
            ""
        }
    );
    let mut files: Vec<(&str, Vec<u8>)> = vec![
        ("[Content_Types].xml", types.into_bytes()),
        (
            "_rels/.rels",
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Target=\"/3D/3dmodel.model\" Id=\"rel0\" Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\"/></Relationships>"
                .to_vec(),
        ),
        ("3D/3dmodel.model", xml.into_bytes()),
    ];
    if let Some(p) = project {
        files.push(("Metadata/zerocad.zcad", p.to_vec()));
    }
    zip_store(&files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_fixed_like_js() {
        assert_eq!(fixed4(0.03125), "0.0313"); // ровная половина — вверх, как в JS
        assert_eq!(fixed4(-0.03125), "-0.0313");
        assert_eq!(fixed4(1.5), "1.5000");
        assert_eq!(fixed4(-0.00001), "-0.0000"); // как в JS: знак остаётся
    }

    #[test]
    fn write_then_read() {
        let pos: Vec<f32> = vec![0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 1.];
        let back = read(&write(&pos, None, None)).unwrap();
        assert_eq!(back, pos);
    }

    #[test]
    fn side_objects_are_own_objects() {
        // деталь — свой объект с именем и покраской всех треугольников
        let a: Vec<f32> = vec![0., 0., 0., 1., 0., 0., 0., 1., 0.];
        let b: Vec<f32> = vec![1., 0., 0., 2., 0., 0., 1., 1., 0.];
        let z = write_with(&a, Some(b"{}"), None, &[("tab & co", &b, 6)]);
        let parts = read_parts(&z).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!((parts[0].0.as_str(), parts[1].0.as_str()), ("", "tab & co"));
        assert_eq!((parts[0].1.clone(), parts[1].1.clone()), (a.clone(), b.clone()));
        let zip = zip_entries(&z).unwrap();
        let xml = String::from_utf8(zip_read(&z, &zip["3d/3dmodel.model"]).unwrap()).unwrap();
        assert_eq!(xml.matches("paint_color=\"3C\"").count(), 1);
        // без деталей — ровно прежний write
        assert_eq!(write_with(&a, None, None, &[]), write(&a, None, None));
    }

    #[test]
    fn components_units_and_deflate() {
        // составной объект в сантиметрах, деталь сдвинута на 1 см по x и
        // зеркалена по y; часть модели сжата deflate (как пишут слайсеры)
        let model = r#"<?xml version="1.0"?><model unit="centimeter" xmlns="x"><resources>
<object id="2" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/></vertices>
<triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>
<object id="3" type="support"><mesh><vertices><vertex x="0" y="0" z="0"/></vertices></mesh></object>
<object id="1" type="model"><components><component objectid="2" transform="1 0 0 0 -1 0 0 0 1 1 0 0"/><component objectid="3"/></components></object>
</resources><build><item objectid="1"/></build></model>"#;
        // deflate без сжатия (тип 0) — тот же путь inflate
        let mut d = vec![0x01];
        d.extend_from_slice(&(model.len() as u16).to_le_bytes());
        d.extend_from_slice(&(!(model.len() as u16)).to_le_bytes());
        d.extend_from_slice(model.as_bytes());
        let mut z = zip_store(&[("3D/3dmodel.model", d)]);
        // пометить часть как deflate: метод 8 в локальном и центральном заголовках
        z[8] = 8;
        let c = z.windows(4).position(|w| w == [0x50, 0x4b, 0x01, 0x02]).unwrap();
        z[c + 10] = 8;
        let pos = read(&z).unwrap();
        // зеркало по y выворачивает обход: (0,0,0), (0,-10,0), (10,0,0) со сдвигом x+10
        assert_eq!(pos, vec![10., 0., 0., 10., -10., 0., 20., 0., 0.]);
    }
}
