//! Ядро геометрии GraviCAD на Rust (этап 2, README «Стратегия: ядро на Rust»).
//!
//! Функции повторяют `web/geom.js` бит в бит: те же ключи вершин, тот же
//! порядок перебора, те же пороги и та же арифметика в f64 (без FMA). Одна
//! сборка — WebAssembly для фонового потока (`geom-worker.js`, переключатель
//! `GEOM_RUST`), позже та же — нативно в сервере.
//!
//! Перенесено: `heal_t_junctions` (`healTJunctions`), `cleanup_mesh`
//! (`cleanupMesh`) и `heal_tj_loop` — цикл «чистка + Т-стыки до сходимости»,
//! который в geom.js повторяется в healAll, healCracks и фаске;
//! `split_mesh_by_chord` (`splitMeshByChord`, врезка линии) и `split_chords` —
//! пачка врезок за один вызов (контур текста, заживление перекрытий);
//! `tidy_slivers` (`tidySlivers`) — чистка щепок целиком, с замком линий.
//! `heal_coplanar_overlaps` (`healCoplanarOverlaps`) — заживление копланарных
//! перекрытий, обе фазы; `retile_folds` (`retileFolds`) — кусок плоскости с
//! загибом замащивается заново (retile.rs).
//! `weld_vertices` (`weldVertices`) и `collapse_collinear_vertices`
//! (`collapseCollinearVertices`) — сварка расщеплённых точек и вершины на прямых.
//! Хвост ремонта (`cracks.rs`): `weldOpenVertices`, `dropFlapSlivers`,
//! `closeSliverHoles`, `healCracks`, `removeInvertedShells` и `heal_all` —
//! весь `healAll` одним вызовом.
//! `text_carve` (`textCarveCore`) — врезка контура надписи с ремонтом.
//! `mesh_boolean` (`meshBoolean`) — точные булевы, вместе с запасным earcut
//! three (`earcut.rs`); `NeedJs` — только там, где JS бросил бы ошибку.
//! Ремонт после булевой (`afterbool.rs`): хвост `solidBoolMesh` и
//! `bevelRoundCore`.
//! `manifold_boolean` — булевы boolmesh (Manifold на Rust), `bool_auto` —
//! выбранный движок с запасным `mesh_boolean` (manifold_bool.rs).

mod afterbool;
pub use afterbool::{bevel_finish, drop_needle_fins, flip_folds, cut_folds, trim_fold_tips, drop_fold_fans, fold_gap, fold_kinds, fold_tris, fold_window, folded_edge_count, repair_fold_pairs, resolve_degenerate, resolve_needles, drop_hole_needles, solid_bool_finish, solid_bool_finish_local, tidy_after_bool, tidy_after_bool_fine, LOCAL_MARGIN};
mod boolean;
pub mod jsmath;
pub mod jspow;
pub use boolean::{mesh_boolean, NeedJs, Op};
mod manifold_bool;
pub use manifold_bool::{align_mesh, bool_auto, bool_engine, boolmesh_or_exact, join_copies, joined_ray_misses, union_ray_misses, unite_shells, JOIN_RAY_MISSES, JOIN_ATTEMPTS, last_bool_engine, manifold_boolean, note_boolmesh, set_bool_engine};
mod chord;
pub use chord::js_hypot2;
mod earcut;
pub use earcut::triangulate_shape;
pub use chord::{split_chords, split_mesh_by_chord};
mod collinear;
mod cracks;
mod films;
pub use films::has_film;
pub use cracks::{non_manifold_edge_count, turned_edge_count, boundary_loops, close_sliver_holes, drop_flap_slivers, heal_all, heal_all_keep_coplanar, heal_cracks, open_edge_count, edge_defects, remove_inverted_shells, weld_open_vertices};
pub use collinear::{collapse_collinear_vertices, collapse_fold_ridges, refan_sliver_strips, weld_fold_vertices, weld_vertices, Protect};
mod coplanar;
pub use coplanar::{cancel_fold_walls, heal_coplanar_overlaps};
mod retile;
pub use retile::{retile_folds, retile_folds_local};
mod slivers;
mod inspect;
pub use inspect::{inspect, InspectOpts};
mod step;
pub use step::{step_solid, StepStat};
mod text;
pub use text::text_carve;
pub use slivers::{collapse_short_edges, flip_fold_needles, flip_needles, retile_flat, tidy_slivers, weld_tiny_edges, Lock};

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Быстрый хэш для целочисленных ключей (как FxHash в rustc): SipHash
/// стандартной карты здесь съедал бы большую часть выигрыша.
#[derive(Default, Clone, Copy)]
pub struct Fx(u64);
impl Hasher for Fx {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.write_u64(i as u64);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.write_u64(i as u64);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}
type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

/// Math.round из JS: ближайшее целое, половина — вверх (к +∞).
/// Знак нуля не повторён (Math.round(-0.4) в JS — минус ноль): здесь результат
/// всегда идёт в целое (ключи), а для координат — jsnum::js_round в сервере.
#[inline]
fn js_round(x: f64) -> f64 {
    let r = x.floor();
    if x - r >= 0.5 { r + 1.0 } else { r }
}

/// Ключ вершины, как `keyOf` в geom.js: координаты в микронах (QP = 1000).
/// -0 и 0 — один ключ, как у строки JS.
#[inline]
pub fn key_of(x: f64, y: f64, z: f64) -> (i64, i64, i64) {
    // то же, что js_round(v * 1000) as i64, но без вызова floor: ключи берут
    // у каждого угла сетки, а floor на x86-64 без SSE4.1 — вызов функции
    let k = |v: f64| {
        let v = v * 1000.0;
        if !(v.abs() < 4e15) {
            return js_round(v) as i64;
        }
        let i = v as i64;
        let r = if i as f64 > v { i - 1 } else { i };
        if v - r as f64 >= 0.5 { r + 1 } else { r }
    };
    (k(x), k(y), k(z))
}

/// Math.hypot из V8 (builtins/math.tq): деление на максимум и сумма Кэхэна —
/// иначе на границе допуска решения JS и Rust могли бы разойтись.
#[inline]
pub fn js_hypot3(a: f64, b: f64, c: f64) -> f64 {
    let (a, b, c) = (a.abs(), b.abs(), c.abs());
    let max = a.max(b).max(c);
    if max == f64::INFINITY {
        return f64::INFINITY;
    }
    if max.is_nan() || a.is_nan() || b.is_nan() || c.is_nan() {
        return f64::NAN;
    }
    if max == 0.0 {
        return 0.0;
    }
    let mut sum = 0.0f64;
    let mut comp = 0.0f64;
    for v in [a, b, c] {
        let n = v / max;
        let summand = n * n - comp;
        let prelim = sum + summand;
        comp = (prelim - sum) - summand;
        sum = prelim;
    }
    sum.sqrt() * max
}

/// `healTJunctions` из geom.js. Т-стыки после подрезки: цельное ребро с одной
/// стороны против двух кусков с другой — ребро делится по чужой вершине. За
/// вызов не больше 16 делений, порядок тот же: первое граничное ребро по
/// порядку треугольников, на нём — вершина, раньше всех встретившаяся в сетке.
///
/// Вход — треугольники по 9 чисел. `None` — делить нечего (сетка та же).
pub fn heal_t_junctions(pos: &[f32]) -> Option<Vec<f32>> {
    let n_t0 = pos.len() / 9;
    let mut buf: Vec<f32> = Vec::with_capacity(pos.len() + 16 * 18);
    buf.extend_from_slice(pos);
    buf.resize(pos.len() + 16 * 18, 0.0);
    let mut buf_len = pos.len();
    let mut tris: Vec<usize> = (0..n_t0).map(|t| t * 9).collect();

    let mut v_id: FxMap<(i64, i64, i64), u32> = FxMap::default();
    v_id.reserve(n_t0 * 2);
    let mut v_last: Vec<usize> = Vec::new();
    let mut v_first: Vec<u64> = Vec::new();
    let mut cid: Vec<u32> = vec![0; buf.len() / 3];
    for c in 0..n_t0 * 3 {
        let o = c * 3;
        let k = key_of(buf[o] as f64, buf[o + 1] as f64, buf[o + 2] as f64);
        let id = match v_id.get(&k) {
            Some(&id) => {
                v_last[id as usize] = o;
                id
            }
            None => {
                let id = v_last.len() as u32;
                v_id.insert(k, id);
                v_last.push(o);
                v_first.push(c as u64);
                id
            }
        };
        cid[c] = id;
    }
    drop(v_id);
    let n_v = v_last.len();
    // координаты вершины — по последнему вхождению
    let mut vx = vec![0f64; n_v * 3];
    for i in 0..n_v {
        let o = v_last[i];
        vx[i * 3] = buf[o] as f64;
        vx[i * 3 + 1] = buf[o + 1] as f64;
        vx[i * 3 + 2] = buf[o + 2] as f64;
    }
    let nv64 = n_v as u64;
    let ek = |i: u32, j: u32| -> u64 {
        let (i, j) = (i as u64, j as u64);
        if i < j { i * nv64 + j } else { j * nv64 + i }
    };
    let mut cnt: FxMap<u64, i32> = FxMap::default();
    cnt.reserve(n_t0 * 2);
    for t in 0..n_t0 {
        for e in 0..3 {
            *cnt.entry(ek(cid[t * 3 + e], cid[t * 3 + (e + 1) % 3])).or_insert(0) += 1;
        }
    }
    // корзины вершин, шаг H = 1 мм
    let mut grid: FxMap<(i64, i64, i64), Vec<u32>> = FxMap::default();
    for i in 0..n_v {
        let k = (vx[i * 3].floor() as i64, vx[i * 3 + 1].floor() as i64, vx[i * 3 + 2].floor() as i64);
        grid.entry(k).or_default().push(i as u32);
    }

    let mut splits = 0;
    let mut t = 0usize;
    let mut seen: Vec<u32> = vec![u32::MAX; n_v]; // метка «уже смотрели» = номер поиска
    let mut search = 0u32;
    while splits < 16 && t < tris.len() {
        let mut hit: Option<(usize, u32)> = None;
        while t < tris.len() {
            let o = tris[t];
            let c0 = o / 3;
            for e in 0..3 {
                let i1 = cid[c0 + e];
                let i2 = cid[c0 + (e + 1) % 3];
                if cnt.get(&ek(i1, i2)).copied() != Some(1) {
                    continue; // только граничные
                }
                let o1 = o + e * 3;
                let o2 = o + ((e + 1) % 3) * 3;
                let a = [buf[o1] as f64, buf[o1 + 1] as f64, buf[o1 + 2] as f64];
                let b = [buf[o2] as f64, buf[o2 + 1] as f64, buf[o2 + 2] as f64];
                search = search.wrapping_add(1);
                let v = cand_on(&a, &b, i1, i2, &vx, &v_first, &grid, &mut seen, search);
                if v >= 0 {
                    hit = Some((e, v as u32));
                    break;
                }
            }
            if hit.is_some() {
                break;
            }
            t += 1;
        }
        let Some((e, v)) = hit else { break };
        // делим треугольник по точке на ребре
        let o = tris[t];
        let c0 = o / 3;
        let (a, b, c) = (e, (e + 1) % 3, (e + 2) % 3);
        let (ia, ib, ic) = (cid[c0 + a], cid[c0 + b], cid[c0 + c]);
        let vc = |k: usize| [buf[o + k * 3], buf[o + k * 3 + 1], buf[o + k * 3 + 2]];
        let vv = [vx[v as usize * 3] as f32, vx[v as usize * 3 + 1] as f32, vx[v as usize * 3 + 2] as f32];
        let (va, vb, vcc) = (vc(a), vc(b), vc(c));
        let n1 = buf_len;
        let n2 = buf_len + 9;
        let vals = [va, vv, vcc, vv, vb, vcc];
        for (j, p) in vals.iter().enumerate() {
            buf[buf_len + j * 3..buf_len + j * 3 + 3].copy_from_slice(p);
        }
        buf_len += 18;
        cid[n1 / 3] = ia;
        cid[n1 / 3 + 1] = v;
        cid[n1 / 3 + 2] = ic;
        cid[n2 / 3] = v;
        cid[n2 / 3 + 1] = ib;
        cid[n2 / 3 + 2] = ic;
        for (x, y, d) in [
            (ia, ib, -1), (ib, ic, -1), (ic, ia, -1),
            (ia, v, 1), (v, ic, 1), (ic, ia, 1),
            (v, ib, 1), (ib, ic, 1), (ic, v, 1),
        ] {
            let k = ek(x, y);
            let n = cnt.get(&k).copied().unwrap_or(0) + d;
            if n != 0 { cnt.insert(k, n); } else { cnt.remove(&k); }
        }
        tris.splice(t..t + 1, [n1, n2]);
        splits += 1;
        // первое вхождение вершин в новом порядке
        v_first.fill(u64::MAX);
        let mut cc = 0u64;
        for &o in &tris {
            for j in 0..3 {
                let i = cid[o / 3 + j] as usize;
                if cc < v_first[i] { v_first[i] = cc; }
                cc += 1;
            }
        }
    }
    if splits == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(tris.len() * 9);
    for &o in &tris {
        out.extend_from_slice(&buf[o..o + 9]);
    }
    Some(out)
}

/// `cleanupMesh` из geom.js: выбрасывает вырожденные треугольники (площадь
/// < 1e-6 или две вершины с одним ключом) и пары «тот же треугольник в
/// обратном обходе» (грань и её изнанка). `None` — выбрасывать нечего.
pub fn cleanup_mesh(pos: &[f32]) -> Option<Vec<f32>> {
    // вершины — номерами по ключу (равны номера ⇔ равны ключи)
    type K = u32;
    let n_t = pos.len() / 9;
    let (cid, nv) = cracks::corner_ids(pos);
    let mut drop = vec![false; n_t];
    // группа — один и тот же набор трёх ключей; внутри — по порядку
    // треугольников. Тройки разложены по меньшей вершине, без хеш-карты
    let mut off = vec![0u32; nv + 1];
    let mut tk: Vec<[K; 3]> = vec![[0; 3]; n_t];
    for t in 0..n_t {
        let o = t * 9;
        let p = |j: usize| pos[o + j] as f64;
        let k = [cid[t * 3], cid[t * 3 + 1], cid[t * 3 + 2]];
        let (ux, uy, uz) = (p(3) - p(0), p(4) - p(1), p(5) - p(2));
        let (vx, vy, vz) = (p(6) - p(0), p(7) - p(1), p(8) - p(2));
        let ar = js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx);
        if ar < 1e-6 || k[0] == k[1] || k[1] == k[2] || k[0] == k[2] {
            drop[t] = true;
            continue;
        }
        tk[t] = k;
        off[k[0].min(k[1]).min(k[2]) as usize] += 1;
    }
    let mut sum = 0;
    for x in off.iter_mut() {
        sum += *x;
        *x = sum;
    }
    // (средняя вершина, большая, треугольник)
    let mut lst = vec![(0u32, 0u32, 0u32); sum as usize];
    for t in (0..n_t).rev() {
        if !drop[t] {
            let mut k = tk[t];
            k.sort();
            let i = &mut off[k[0] as usize];
            *i -= 1;
            lst[*i as usize] = (k[1], k[2], t as u32);
        }
    }
    // b — та же тройка, что a, в обратном обходе?
    let opposite = |a: &[K; 3], b: &[K; 3]| {
        let r = [b[2], b[1], b[0]];
        (0..3).any(|s| r[s] == a[0] && r[(s + 1) % 3] == a[1] && r[(s + 2) % 3] == a[2])
    };
    // треугольник — ровно в одной группе, поэтому порядок групп не важен
    let mut a: Vec<usize> = Vec::new();
    let mut end = 0;
    while end < lst.len() {
        let from = end;
        let v = tk[lst[from].2 as usize].iter().copied().min().unwrap() as usize;
        if from == off[v] as usize {
            lst[from..off[v + 1] as usize].sort_unstable();
        }
        let g = lst[from];
        while end < off[v + 1] as usize && (lst[end].0, lst[end].1) == (g.0, g.1) {
            end += 1;
        }
        if end - from < 2 {
            continue;
        }
        a.clear();
        a.extend(lst[from..end].iter().map(|x| x.2 as usize));
        for i in 0..a.len() {
            if drop[a[i]] {
                continue;
            }
            for j in i + 1..a.len() {
                if drop[a[j]] {
                    continue;
                }
                if opposite(&tk[a[i]], &tk[a[j]]) {
                    drop[a[i]] = true;
                    drop[a[j]] = true;
                    break;
                }
            }
        }
    }
    if !drop.iter().any(|&d| d) {
        return None;
    }
    let mut out = Vec::with_capacity(pos.len());
    for t in 0..n_t {
        if !drop[t] {
            out.extend_from_slice(&pos[t * 9..t * 9 + 9]);
        }
    }
    Some(out)
}

/// Цикл из geom.js: `for(i<max_iter){ len0; cleanupMesh(); healTJunctions();
/// if(длина та же) break; }` — целиком здесь, без копирования сетки туда и
/// обратно на каждом проходе. `None` — сетка не менялась.
pub fn heal_tj_loop(pos: &[f32], max_iter: usize) -> Option<Vec<f32>> {
    TjLoop::new(pos).run(max_iter)
}

/// Тот же цикл `cleanup_mesh` + `heal_t_junctions`, но без пересборки на
/// каждом проходе (прежде — ключи всех углов, карты рёбер и групп заново, а
/// проходов на крупной сетке 5…10). Номера вершин — один раз: новые углы —
/// копии старых, ключи те же. Счёт рёбер ведётся на ходу. Чистка после
/// первой смотрит только новые треугольники и группы, куда они попали:
/// после чистки в группе нет пары «грань — изнанка», новая пара может быть
/// только с новым треугольником. Выход тот же бит в бит, что у цепочки
/// функций.
struct TjLoop {
    buf: Vec<f32>,       // углы всех треугольников, когда-либо бывших (по 9)
    cid: Vec<u32>,       // номер вершины угла
    tris: Vec<u32>,      // текущие треугольники: номер слота в buf, по порядку
    alive: Vec<bool>,    // по слоту
    nv: usize,
    cnt: FxMap<u64, i32>,
    groups: FxMap<[u32; 3], u32>, // отсортированная тройка -> голова списка
    gnext: Vec<u32>,     // по слоту: следующий в группе
    gkey: Vec<[u32; 3]>, // по слоту: ключ группы (у вырожденных не нужен)
    fresh: Vec<u32>,     // слоты, появившиеся после прошлой чистки
    first: bool,
    // корзины вершин (шаг 1 мм) живут между проходами: координата вершины —
    // по последнему вхождению и меняется редко; вершины без треугольников
    // остаются в корзинах, их отсекает v_first = MAX
    vx: Vec<f64>,
    vcell: Vec<Option<(i64, i64, i64)>>,
    grid: FxMap<(i64, i64, i64), Vec<u32>>,
    grid_ok: bool,
    // у какой-то вершины углы с разными координатами (в пределах ключа):
    // тогда её координата зависит от порядка и пересчитывается на каждом
    // проходе; новые углы — копии старых, так что «у всех одинаковые»
    // сохраняется
    mixed: bool,
    bnd: Vec<bool>,    // конец ребра, бывшего граничным (с запасом)
    v_first: Vec<u64>, // первое вхождение вершины (номер угла в порядке tris)
    vf_ok: bool,
    seen: Vec<u32>,
    search: u32,
}

impl TjLoop {
    fn new(pos: &[f32]) -> TjLoop {
        let n = pos.len() / 9;
        let (cid, nv) = crate::cracks::corner_ids(pos);
        let mut c0 = vec![u32::MAX; nv];
        let mut mixed = false;
        for (c, &v) in cid.iter().enumerate() {
            let f = &mut c0[v as usize];
            if *f == u32::MAX {
                *f = c as u32;
            } else if pos[c * 3..c * 3 + 3] != pos[*f as usize * 3..*f as usize * 3 + 3] {
                mixed = true;
                break;
            }
        }
        TjLoop {
            buf: pos[..n * 9].to_vec(),
            cid,
            tris: (0..n as u32).collect(),
            alive: vec![true; n],
            nv,
            cnt: FxMap::default(),
            groups: FxMap::default(),
            gnext: vec![u32::MAX; n],
            gkey: vec![[0; 3]; n],
            fresh: Vec::new(),
            first: true,
            vx: vec![f64::NAN; nv * 3],
            vcell: vec![None; nv],
            grid: FxMap::default(),
            grid_ok: false,
            mixed,
            bnd: vec![false; nv],
            v_first: vec![u64::MAX; nv],
            vf_ok: false,
            seen: vec![u32::MAX; nv],
            search: 0,
        }
    }
    #[inline]
    fn ek(&self, i: u32, j: u32) -> u64 {
        crate::cracks::ek2(i, j)
    }
    fn bump(&mut self, s: u32, d: i32) {
        let c = s as usize * 3;
        for e in 0..3 {
            let k = self.ek(self.cid[c + e], self.cid[c + (e + 1) % 3]);
            let n = self.cnt.get(&k).copied().unwrap_or(0) + d;
            if n != 0 { self.cnt.insert(k, n); } else { self.cnt.remove(&k); }
            if n == 1 {
                self.bnd[(k >> 32) as usize] = true;
                self.bnd[(k & 0xffff_ffff) as usize] = true;
            }
        }
    }
    fn degenerate(&self, s: u32) -> bool {
        let o = s as usize * 9;
        let c = s as usize * 3;
        let (i, j, k) = (self.cid[c], self.cid[c + 1], self.cid[c + 2]);
        if i == j || j == k || i == k {
            return true;
        }
        let p = |q: usize| self.buf[o + q] as f64;
        let (ux, uy, uz) = (p(3) - p(0), p(4) - p(1), p(5) - p(2));
        let (vx, vy, vz) = (p(6) - p(0), p(7) - p(1), p(8) - p(2));
        js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx) < 1e-6
    }
    fn group_add(&mut self, s: u32) {
        let c = s as usize * 3;
        let mut k = [self.cid[c], self.cid[c + 1], self.cid[c + 2]];
        k.sort();
        self.gkey[s as usize] = k;
        let h = self.groups.entry(k).or_insert(u32::MAX);
        self.gnext[s as usize] = *h;
        *h = s;
    }
    /// `cleanup_mesh`; true — что-то выброшено
    fn cleanup(&mut self) -> bool {
        let mut drop: Vec<u32> = Vec::new();
        let mut dirty: Vec<[u32; 3]> = Vec::new();
        let cand: Vec<u32> = if self.first { self.tris.clone() } else { std::mem::take(&mut self.fresh) };
        for &s in &cand {
            if !self.alive[s as usize] {
                continue;
            }
            if self.degenerate(s) {
                drop.push(s);
                continue;
            }
            self.group_add(s);
            dirty.push(self.gkey[s as usize]);
        }
        let mut gone: FxMap<u32, ()> = FxMap::default();
        for &s in &drop {
            gone.insert(s, ());
        }
        dirty.sort_unstable();
        dirty.dedup();
        // место в текущем порядке
        let mut rank: Vec<u32> = Vec::new();
        let opposite = |a: [u32; 3], b: [u32; 3]| {
            let r = [b[2], b[1], b[0]];
            (0..3).any(|s| r[s] == a[0] && r[(s + 1) % 3] == a[1] && r[(s + 2) % 3] == a[2])
        };
        let mut mem: Vec<u32> = Vec::new();
        for g in dirty {
            mem.clear();
            let mut s = self.groups[&g];
            while s != u32::MAX {
                if self.alive[s as usize] && !gone.contains_key(&s) {
                    mem.push(s);
                }
                s = self.gnext[s as usize];
            }
            if mem.len() < 2 {
                continue;
            }
            if rank.is_empty() {
                rank = vec![u32::MAX; self.alive.len()];
                for (i, &s) in self.tris.iter().enumerate() {
                    rank[s as usize] = i as u32;
                }
            }
            mem.sort_unstable_by_key(|&s| rank[s as usize]);
            let tk = |s: u32| {
                let c = s as usize * 3;
                [self.cid[c], self.cid[c + 1], self.cid[c + 2]]
            };
            let mut dd = vec![false; mem.len()];
            for i in 0..mem.len() {
                if dd[i] {
                    continue;
                }
                for j in i + 1..mem.len() {
                    if dd[j] {
                        continue;
                    }
                    if opposite(tk(mem[i]), tk(mem[j])) {
                        dd[i] = true;
                        dd[j] = true;
                        break;
                    }
                }
            }
            for i in 0..mem.len() {
                if dd[i] {
                    drop.push(mem[i]);
                    gone.insert(mem[i], ());
                }
            }
        }
        if self.first {
            // счёт рёбер — по всем, затем минус выброшенные
            self.first = false;
            for &s in &self.tris {
                let c = s as usize * 3;
                for e in 0..3 {
                    let k = crate::cracks::ek2(self.cid[c + e], self.cid[c + (e + 1) % 3]);
                    *self.cnt.entry(k).or_insert(0) += 1;
                }
            }
            for (&k, &n) in &self.cnt {
                if n == 1 {
                    self.bnd[(k >> 32) as usize] = true;
                    self.bnd[(k & 0xffff_ffff) as usize] = true;
                }
            }
        }
        if drop.is_empty() {
            return false;
        }
        for &s in &drop {
            self.alive[s as usize] = false;
            self.bump(s, -1);
        }
        self.vf_ok = false;
        let alive = &self.alive;
        self.tris.retain(|&s| alive[s as usize]);
        true
    }
    /// `heal_t_junctions`; число делений
    fn tjunc(&mut self) -> usize {
        let nv = self.nv;
        // координаты вершины — по последнему вхождению
        if !self.grid_ok || self.mixed {
            self.grid_ok = true;
            let mut v_last = vec![u32::MAX; nv];
            for &s in &self.tris {
                for j in 0..3 {
                    v_last[self.cid[s as usize * 3 + j] as usize] = s * 3 + j as u32;
                }
            }
            for i in 0..nv {
                if v_last[i] == u32::MAX {
                    continue;
                }
                let o = v_last[i] as usize * 3;
                let p = [self.buf[o] as f64, self.buf[o + 1] as f64, self.buf[o + 2] as f64];
                if self.vcell[i].is_some() && p[0] == self.vx[i * 3] && p[1] == self.vx[i * 3 + 1] && p[2] == self.vx[i * 3 + 2] {
                    continue;
                }
                self.vx[i * 3..i * 3 + 3].copy_from_slice(&p);
                let k = (p[0].floor() as i64, p[1].floor() as i64, p[2].floor() as i64);
                if self.vcell[i] == Some(k) {
                    continue;
                }
                if let Some(old) = self.vcell[i] {
                    let l = self.grid.get_mut(&old).unwrap();
                    let at = l.iter().position(|&x| x == i as u32).unwrap();
                    l.swap_remove(at);
                }
                self.grid.entry(k).or_default().push(i as u32);
                self.vcell[i] = Some(k);
            }
        }
        let mut bnd = std::mem::take(&mut self.bnd);
        let mut v_first = std::mem::take(&mut self.v_first);
        let mut seen = std::mem::take(&mut self.seen);
        let mut search = self.search;
        let refirst = |tris: &[u32], cid: &[u32], v_first: &mut Vec<u64>| {
            v_first.fill(u64::MAX);
            let mut cc = 0u64;
            for &s in tris {
                for j in 0..3 {
                    let i = cid[s as usize * 3 + j] as usize;
                    if cc < v_first[i] { v_first[i] = cc; }
                    cc += 1;
                }
            }
        };
        if !self.vf_ok {
            refirst(&self.tris, &self.cid, &mut v_first);
            self.vf_ok = true;
        }
        let mut splits = 0;
        let mut t = 0usize;
        while splits < 16 && t < self.tris.len() {
            let mut hit: Option<(usize, u32)> = None;
            while t < self.tris.len() {
                let s = self.tris[t] as usize;
                for e in 0..3 {
                    let i1 = self.cid[s * 3 + e];
                    let i2 = self.cid[s * 3 + (e + 1) % 3];
                    if !(bnd[i1 as usize] && bnd[i2 as usize]) || self.cnt.get(&self.ek(i1, i2)).copied() != Some(1) {
                        continue;
                    }
                    let o1 = s * 9 + e * 3;
                    let o2 = s * 9 + ((e + 1) % 3) * 3;
                    let b = &self.buf;
                    let pa = [b[o1] as f64, b[o1 + 1] as f64, b[o1 + 2] as f64];
                    let pb = [b[o2] as f64, b[o2 + 1] as f64, b[o2 + 2] as f64];
                    search = search.wrapping_add(1);
                    let v = cand_on(&pa, &pb, i1, i2, &self.vx, &v_first, &self.grid, &mut seen, search);
                    if v >= 0 {
                        hit = Some((e, v as u32));
                        break;
                    }
                }
                if hit.is_some() {
                    break;
                }
                t += 1;
            }
            let Some((e, v)) = hit else { break };
            let s = self.tris[t];
            let o = s as usize * 9;
            let c0 = s as usize * 3;
            let (a, b, c) = (e, (e + 1) % 3, (e + 2) % 3);
            let (ia, ib, ic) = (self.cid[c0 + a], self.cid[c0 + b], self.cid[c0 + c]);
            let vc = |k: usize| [self.buf[o + k * 3], self.buf[o + k * 3 + 1], self.buf[o + k * 3 + 2]];
            let vx = &self.vx;
            let vv = [vx[v as usize * 3] as f32, vx[v as usize * 3 + 1] as f32, vx[v as usize * 3 + 2] as f32];
            let (va, vb, vcc) = (vc(a), vc(b), vc(c));
            let n1 = (self.buf.len() / 9) as u32;
            for p in [va, vv, vcc, vv, vb, vcc] {
                self.buf.extend_from_slice(&p);
            }
            self.cid.extend_from_slice(&[ia, v, ic, v, ib, ic]);
            self.alive[s as usize] = false;
            self.alive.extend_from_slice(&[true, true]);
            self.gnext.extend_from_slice(&[u32::MAX, u32::MAX]);
            self.gkey.extend_from_slice(&[[0; 3], [0; 3]]);
            self.fresh.extend_from_slice(&[n1, n1 + 1]);
            for (x, y, d) in [
                (ia, ib, -1), (ib, ic, -1), (ic, ia, -1),
                (ia, v, 1), (v, ic, 1), (ic, ia, 1),
                (v, ib, 1), (ib, ic, 1), (ic, v, 1),
            ] {
                let k = self.ek(x, y);
                let n = self.cnt.get(&k).copied().unwrap_or(0) + d;
                if n != 0 { self.cnt.insert(k, n); } else { self.cnt.remove(&k); }
                if n == 1 {
                    bnd[x as usize] = true;
                    bnd[y as usize] = true;
                }
            }
            self.tris.splice(t..t + 1, [n1, n1 + 1]);
            splits += 1;
            // первые вхождения без прохода по всей сетке: всё после
            // треугольника t сдвинулось на 3 угла, в его месте — шесть углов
            // двух новых (ia v ic | v ib ic)
            let b0 = t as u64 * 3;
            for f in v_first.iter_mut() {
                if *f != u64::MAX && *f >= b0 + 3 {
                    *f += 3;
                }
            }
            let blk = [ia, v, ic, v, ib, ic];
            for (j, &x) in blk.iter().enumerate() {
                if blk[..j].contains(&x) {
                    continue;
                }
                // вхождение раньше блока — остаётся; иначе первое в блоке
                if v_first[x as usize] >= b0 {
                    v_first[x as usize] = b0 + j as u64;
                }
            }
            if cfg!(debug_assertions) && std::env::var_os("ZC_BOOL_CHECK").is_some() {
                let mut chk = vec![u64::MAX; nv];
                refirst(&self.tris, &self.cid, &mut chk);
                debug_assert!(chk == v_first, "v_first на ходу");
            }
        }
        self.bnd = bnd;
        self.v_first = v_first;
        self.seen = seen;
        self.search = search;
        splits
    }
    fn run(mut self, max_iter: usize) -> Option<Vec<f32>> {
        let mut changed = false;
        for _ in 0..max_iter {
            let len0 = self.tris.len();
            if self.cleanup() {
                changed = true;
            }
            if self.tjunc() > 0 {
                changed = true;
            }
            if self.tris.len() == len0 {
                break;
            }
        }
        if !changed {
            return None;
        }
        let mut out = Vec::with_capacity(self.tris.len() * 9);
        for &s in &self.tris {
            out.extend_from_slice(&self.buf[s as usize * 9..s as usize * 9 + 9]);
        }
        Some(out)
    }
}

/// Вершина на ребре AB (не его концы i1, i2): внутри отрезка (1e-3 от
/// концов, а на ребре длиннее 5 мм — 5 мкм) и не дальше 0.01 мм от него;
/// из таких — раньше всех встреченная. Отступ в долях длины на длинном
/// ребре не пускал вершину у конца: перенос тела из двух копий FINAL
/// (final --seed 149 --first 3) оставил вершину в 24 мкм от конца ребра
/// длиной 30 мм (0.0008 длины) — 3 открытых ребра, которых не брал ни один
/// хвост
#[allow(clippy::too_many_arguments)]
fn cand_on(
    a: &[f64; 3], b: &[f64; 3], i1: u32, i2: u32,
    vx: &[f64], v_first: &[u64], grid: &FxMap<(i64, i64, i64), Vec<u32>>,
    seen: &mut [u32], search: u32,
) -> i64 {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let abz = b[2] - a[2];
    let l2 = abx * abx + aby * aby + abz * abz;
    if l2 < 1e-9 {
        return -1;
    }
    const R: f64 = 0.011;
    let e = 1e-3f64.min(0.005 / l2.sqrt());
    let x0 = (a[0].min(b[0]) - R).floor() as i64;
    let x1 = (a[0].max(b[0]) + R).floor() as i64;
    let y0 = (a[1].min(b[1]) - R).floor() as i64;
    let y1 = (a[1].max(b[1]) + R).floor() as i64;
    let z0 = (a[2].min(b[2]) - R).floor() as i64;
    let z1 = (a[2].max(b[2]) + R).floor() as i64;
    let test = |i: u32| -> bool {
        if i == i1 || i == i2 {
            return false;
        }
        let i = i as usize;
        let (vx_, vy, vz) = (vx[i * 3], vx[i * 3 + 1], vx[i * 3 + 2]);
        let tp = ((vx_ - a[0]) * abx + (vy - a[1]) * aby + (vz - a[2]) * abz) / l2;
        if tp <= e || tp >= 1.0 - e {
            return false;
        }
        let qx = a[0] + abx * tp;
        let qy = a[1] + aby * tp;
        let qz = a[2] + abz * tp;
        js_hypot3(vx_ - qx, vy - qy, vz - qz) <= 0.01
    };
    let mut best: i64 = -1;
    let mut take = |i: u32| {
        // v_first = MAX — вершина без треугольников (в цикле чистки)
        if v_first[i as usize] != u64::MAX && test(i) && (best < 0 || v_first[i as usize] < v_first[best as usize]) {
            best = i as i64;
        }
    };
    let mut cell = |x: i64, y: i64, z: i64| {
        if let Some(l) = grid.get(&(x, y, z)) {
            for &i in l {
                if seen[i as usize] != search {
                    seen[i as usize] = search;
                    take(i);
                }
            }
        }
    };
    if (x1 - x0 + 1) * (y1 - y0 + 1) * (z1 - z0 + 1) <= 64 {
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    cell(x, y, z);
                }
            }
        }
        return best;
    }
    // длинное ребро: не вся коробка (прежде больше 4096 ячеек — перебор всех
    // вершин), а слои по главной оси, в каждом — коробка своего куска отрезка.
    // Подходящая вершина не дальше 0.01 от точки отрезка, так что её ячейка в
    // эти коробки (запас R) попадает; выбор — меньший v_first, от порядка
    // обхода не зависит
    let d = [abx.abs(), aby.abs(), abz.abs()];
    let m = if d[0] >= d[1] && d[0] >= d[2] { 0 } else if d[1] >= d[2] { 1 } else { 2 };
    let (o1, o2) = ((m + 1) % 3, (m + 2) % 3);
    let ab = [abx, aby, abz];
    let lo = (a[m].min(b[m]) - R).floor() as i64;
    let hi = (a[m].max(b[m]) + R).floor() as i64;
    for s in lo..=hi {
        // часть отрезка, где координата m в [s - R, s + 1 + R]
        let (mut u0, mut u1) = (((s as f64 - R) - a[m]) / ab[m], ((s as f64 + 1.0 + R) - a[m]) / ab[m]);
        if u0 > u1 {
            std::mem::swap(&mut u0, &mut u1);
        }
        let (u0, u1) = ((u0 - 1e-9).max(0.0), (u1 + 1e-9).min(1.0));
        if u0 > u1 {
            continue;
        }
        let rng = |k: usize| {
            let (p, q) = (a[k] + ab[k] * u0, a[k] + ab[k] * u1);
            ((p.min(q) - R).floor() as i64, (p.max(q) + R).floor() as i64)
        };
        let (p0, p1) = rng(o1);
        let (q0, q1) = rng(o2);
        for p in p0..=p1 {
            for q in q0..=q1 {
                let mut c = [0i64; 3];
                c[m] = s;
                c[o1] = p;
                c[o2] = q;
                cell(c[0], c[1], c[2]);
            }
        }
    }
    best
}

// ---------- вход-выход для WebAssembly ----------
// Без wasm-bindgen: поток кладёт треугольники в буфер zc_in(len), зовёт
// функцию и читает ответ из zc_out() длиной, которую она вернула (0 — сетка
// не изменилась). Память после вызова может вырасти — вид на неё JS
// пересоздаёт каждый раз.
#[cfg(target_arch = "wasm32")]
mod ffi {
    use std::cell::RefCell;
    thread_local! {
        static IN: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
        static OUT: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
        static SEG: RefCell<Vec<f64>> = const { RefCell::new(Vec::new()) };
        static BODY: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
        static STAT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    // второе число ответа (например, сколько вершин стянуто)
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_stat() -> usize {
        STAT.with(|c| c.get())
    }

    // SEG: [число отрезков, отрезки по 6, число линий, число точек, линии
    // по 6, точки по 3]
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_text_carve() -> usize {
        let (segs, lock) = SEG.with(|s| {
            let s = s.borrow();
            let ns = s[0] as usize;
            let segs: Vec<([f64; 3], [f64; 3])> =
                s[1..1 + ns * 6].chunks_exact(6).map(|c| ([c[0], c[1], c[2]], [c[3], c[4], c[5]])).collect();
            let r = &s[1 + ns * 6..];
            let (ng, na) = (r[0] as usize, r[1] as usize);
            let g = &r[2..2 + ng * 6];
            let a = &r[2 + ng * 6..2 + ng * 6 + na * 3];
            let lock = super::Lock::new(
                g.chunks_exact(6).map(|c| ([c[0], c[1], c[2]], [c[3], c[4], c[5]])).collect(),
                &a.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect::<Vec<_>>(),
            );
            (segs, lock)
        });
        put(IN.with(|b| super::text_carve(&b.borrow(), &segs, &lock)))
    }

    // SEG: [число чисел A, A по 9 на треугольник, B]; op: 0 union, 1 subtract,
    // 2 intersect. zc_stat: 0 — готово (длина может быть 0), 1 — считать на JS
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_mesh_boolean(op: u32) -> usize {
        let r = SEG.with(|s| {
            let s = s.borrow();
            let na = s[0] as usize;
            let op = match op { 0 => super::Op::Union, 2 => super::Op::Intersect, _ => super::Op::Subtract };
            super::mesh_boolean(&s[1..1 + na], &s[1 + na..], op)
        });
        match r {
            Ok(v) => {
                STAT.with(|c| c.set(0));
                OUT.with(|o| *o.borrow_mut() = v);
                OUT.with(|o| o.borrow().len())
            }
            Err(_) => {
                STAT.with(|c| c.set(1));
                OUT.with(|o| o.borrow_mut().clear());
                0
            }
        }
    }

    // булева boolmesh (manifold_bool.rs, boolmesh_or_exact), вход как у
    // zc_mesh_boolean; zc_stat: 0 — готово boolmesh (длина может быть 0),
    // 2 — boolmesh добавил загибов, готово точным движком, 1 — вход не
    // годится, считать exact
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_manifold_boolean(op: u32) -> usize {
        let r = SEG.with(|s| {
            let s = s.borrow();
            let na = s[0] as usize;
            let op = match op { 0 => super::Op::Union, 2 => super::Op::Intersect, _ => super::Op::Subtract };
            super::boolmesh_or_exact(&s[1..1 + na], &s[1 + na..], op)
        });
        match r {
            Some((v, used)) => {
                STAT.with(|c| c.set(if used == "exact" { 2 } else { 0 }));
                OUT.with(|o| *o.borrow_mut() = v);
                OUT.with(|o| o.borrow().len())
            }
            None => {
                STAT.with(|c| c.set(1));
                OUT.with(|o| o.borrow_mut().clear());
                0
            }
        }
    }

    // join_copies: SEG = [чисел тела, чисел копируемой части, они сами,
    // матрицы по 16]; zc_stat: 0 — готово, 1 — соединять по одной
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_join_copies(attempt: u32) -> usize {
        let r = SEG.with(|s| {
            let s = s.borrow();
            let (a, b) = (2 + s[0] as usize, 2 + s[0] as usize + s[1] as usize);
            super::join_copies(&s[2..a], &s[a..b], &s[b..], attempt)
        });
        STAT.with(|c| c.set(r.is_none() as _));
        OUT.with(|o| *o.borrow_mut() = r.unwrap_or_default());
        OUT.with(|o| o.borrow().len())
    }

    // joined_ray_misses: IN = тело после починки
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_joined_misses() -> usize {
        IN.with(|b| super::joined_ray_misses(&b.borrow()))
    }

    // union_ray_misses: IN = n чисел частей, потом тело
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_union_misses(n: usize) -> usize {
        IN.with(|b| {
            let a: Vec<f64> = b.borrow().iter().map(|&x| x as f64).collect();
            super::union_ray_misses(&a[..n], &a[n..])
        })
    }

    // для сверки с THREE.ShapeUtils.triangulateShape: SEG = [число контуров,
    // точек в каждом (первый — внешний), координаты x,y…]; ответ — номера
    // вершин (f32), zc_stat 1 — JS упал бы
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_triangulate_shape() -> usize {
        let r = SEG.with(|s| {
            let s = s.borrow();
            let nr = s[0] as usize;
            let mut at = 1 + nr;
            let mut rings: Vec<Vec<[f64; 2]>> = Vec::new();
            for k in 0..nr {
                let n = s[1 + k] as usize;
                rings.push(s[at..at + 2 * n].chunks_exact(2).map(|c| [c[0], c[1]]).collect());
                at += 2 * n;
            }
            super::triangulate_shape(&rings[0], &rings[1..])
        });
        match r {
            Some(t) => {
                STAT.with(|c| c.set(0));
                put(Some(t.iter().flatten().map(|&i| i as f32).collect()))
            }
            None => {
                STAT.with(|c| c.set(1));
                put(None)
            }
        }
    }

    // SEG — как у zc_tidy_slivers: [число линий, число точек, линии, точки]
    fn seg_guides() -> (super::Lock, super::Protect) {
        SEG.with(|s| {
            let s = s.borrow();
            let (ng, na) = (s[0] as usize, s[1] as usize);
            let g = &s[2..2 + ng * 6];
            let a = &s[2 + ng * 6..2 + ng * 6 + na * 3];
            let lock = super::Lock::new(
                g.chunks_exact(6).map(|c| ([c[0], c[1], c[2]], [c[3], c[4], c[5]])).collect(),
                &a.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect::<Vec<_>>(),
            );
            let pts: Vec<[f64; 3]> = s[2..2 + ng * 6 + na * 3].chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            (lock, super::Protect::new(&pts))
        })
    }

    // хвост solidBoolMesh; ответ всегда сетка (может быть пустой), zc_stat 1 —
    // JS упал бы, считать на JS
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_solid_bool_finish() -> usize {
        let (lock, _) = seg_guides();
        match IN.with(|b| super::solid_bool_finish(&b.borrow(), &lock)) {
            Ok(v) => {
                STAT.with(|c| c.set(0));
                put(Some(v))
            }
            Err(_) => {
                STAT.with(|c| c.set(1));
                put(None)
            }
        }
    }

    // тело до булевой для zc_solid_bool_finish_local
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_body(len: usize) -> *mut f32 {
        BODY.with(|b| {
            let mut b = b.borrow_mut();
            b.clear();
            b.resize(len, 0.0);
            b.as_mut_ptr()
        })
    }

    // хвост solidBoolMesh, не трогающий тело вдали от инструмента: IN —
    // результат булевой, BODY — тело до неё, рамка инструмента — аргументами
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_solid_bool_finish_local(x0: f64, y0: f64, z0: f64, x1: f64, y1: f64, z1: f64) -> usize {
        let (lock, _) = seg_guides();
        let r = IN.with(|b| BODY.with(|body| super::solid_bool_finish_local(&b.borrow(), &body.borrow(), [x0, y0, z0], [x1, y1, z1], &lock)));
        match r {
            Ok(v) => {
                STAT.with(|c| c.set(0));
                put(Some(v))
            }
            Err(_) => {
                STAT.with(|c| c.set(1));
                put(None)
            }
        }
    }

    // хвост bevelRoundCore для одного порядка рёбер; ответ всегда сетка
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_bevel_finish() -> usize {
        let (lock, prot) = seg_guides();
        put(Some(IN.with(|b| super::bevel_finish(&b.borrow(), &prot, &lock))))
    }

    // tidyAfterBool: SEG — как у zc_tidy_slivers; None — сетка та же
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_tidy_after_bool() -> usize {
        let (lock, _) = seg_guides();
        put(IN.with(|b| super::tidy_after_bool(&b.borrow(), &lock)))
    }

    // то же с мелкой сваркой (tidyAfterBoolFine)
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_tidy_after_bool_fine() -> usize {
        let (lock, _) = seg_guides();
        put(IN.with(|b| super::tidy_after_bool_fine(&b.borrow(), &lock)))
    }

    // dropNeedleFins: None — плавников нет
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_drop_needle_fins() -> usize {
        put(IN.with(|b| super::drop_needle_fins(&b.borrow())))
    }

    // flipFolds: None — переворачивать нечего
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_flip_folds() -> usize {
        put(IN.with(|b| super::flip_folds(&b.borrow())))
    }

    // Счёт и лечилки лестницы загибов (fold_ladder в src/doc.rs): во
    // вкладке они шли на JS — один счёт загибов на 110 тысячах треугольников
    // 0.8 с, а за перенос копией их десятки. Бит в бит с geom.js

    // foldKinds: загибы; клинья — в zc_stat
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_fold_kinds() -> usize {
        let (f, w) = IN.with(|b| super::fold_kinds(&b.borrow()));
        STAT.with(|c| c.set(w));
        f
    }

    // uniteShells: утопленные друг в друга тела — одним (manifold_bool.rs)
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_unite_shells() -> usize {
        put(IN.with(|b| super::unite_shells(&b.borrow())))
    }

    // hasFilm: плёнка между двумя стенками (films.rs)
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_has_film() -> usize {
        IN.with(|b| super::has_film(&b.borrow()) as usize)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_open_edge_count() -> usize {
        IN.with(|b| super::open_edge_count(&b.borrow()))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_non_manifold_edge_count() -> usize {
        IN.with(|b| super::non_manifold_edge_count(&b.borrow()))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_turned_edge_count() -> usize {
        IN.with(|b| super::turned_edge_count(&b.borrow()))
    }

    // foldWindow: в OUT окно, следом остальное тело; zc_stat — длина окна.
    // 0 — загибов нет (null)
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_fold_window(rings: usize) -> usize {
        match IN.with(|b| super::fold_window(&b.borrow(), rings)) {
            Some((w, r)) => {
                STAT.with(|c| c.set(w.len()));
                let mut v = w;
                v.extend_from_slice(&r);
                put(Some(v))
            }
            None => {
                STAT.with(|c| c.set(0));
                put(None)
            }
        }
    }

    // foldGap: 1 — есть, вектор в zc_gap(0..3); 0 — null
    thread_local! {
        static GAP: std::cell::Cell<[f64; 3]> = const { std::cell::Cell::new([0.0; 3]) };
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_fold_gap() -> usize {
        match IN.with(|b| super::fold_gap(&b.borrow())) {
            Some(g) => {
                GAP.with(|c| c.set(g));
                1
            }
            None => 0,
        }
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_gap(i: usize) -> f64 {
        GAP.with(|c| c.get()[i])
    }

    // repairFoldPairs: zc_stat 1 — там, где JS бросает исключение (Err);
    // 2 — сетка та же (JS отдаёт тот же массив)
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_repair_fold_pairs(max_passes: usize) -> usize {
        match IN.with(|b| super::repair_fold_pairs(&b.borrow(), max_passes).map(|v| if v[..] == b.borrow()[..] { None } else { Some(v) })) {
            Ok(None) => {
                STAT.with(|c| c.set(2));
                put(None)
            }
            Ok(Some(v)) => {
                STAT.with(|c| c.set(0));
                put(Some(v))
            }
            Err(_) => {
                STAT.with(|c| c.set(1));
                put(None)
            }
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_flip_needles(h_max: f64, max_passes: usize) -> usize {
        put(IN.with(|b| super::flip_needles(&b.borrow(), h_max, max_passes)))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_retile_folds(local: u32) -> usize {
        put(IN.with(|b| if local != 0 { super::retile_folds_local(&b.borrow()) } else { super::retile_folds(&b.borrow()) }))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_cancel_fold_walls() -> usize {
        put(IN.with(|b| super::cancel_fold_walls(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_trim_fold_tips() -> usize {
        put(IN.with(|b| super::trim_fold_tips(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_cut_folds() -> usize {
        put(IN.with(|b| super::cut_folds(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_drop_fold_fans() -> usize {
        put(IN.with(|b| super::drop_fold_fans(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_flip_fold_needles() -> usize {
        put(IN.with(|b| super::flip_fold_needles(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_weld_fold_vertices(eps: f64) -> usize {
        put(IN.with(|b| super::weld_fold_vertices(&b.borrow(), eps)))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_collapse_fold_ridges() -> usize {
        put(IN.with(|b| super::collapse_fold_ridges(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_refan_sliver_strips() -> usize {
        put(IN.with(|b| super::refan_sliver_strips(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_heal_cracks() -> usize {
        put(IN.with(|b| super::heal_cracks(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_resolve_needles() -> usize {
        put(IN.with(|b| super::resolve_needles(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_drop_hole_needles() -> usize {
        put(IN.with(|b| super::drop_hole_needles(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_heal_all() -> usize {
        put(IN.with(|b| super::heal_all(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_heal_all_keep_coplanar() -> usize {
        put(IN.with(|b| super::heal_all_keep_coplanar(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_remove_inverted_shells() -> usize {
        put(IN.with(|b| super::remove_inverted_shells(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_weld_vertices(eps: f64) -> usize {
        put(IN.with(|b| super::weld_vertices(&b.borrow(), eps)))
    }

    // SEG — как у zc_tidy_slivers; защищены концы линий и точки
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_collapse_collinear() -> usize {
        let prot = SEG.with(|s| {
            let s = s.borrow();
            let (ng, na) = (s[0] as usize, s[1] as usize);
            let pts: Vec<[f64; 3]> = s[2..2 + ng * 6 + na * 3].chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
            super::Protect::new(&pts)
        });
        let (out, n) = IN.with(|b| super::collapse_collinear_vertices(&b.borrow(), &prot));
        STAT.with(|c| c.set(n));
        put(out)
    }

    // отрезки для zc_split_chords: по 7 чисел (A, B, режим), f64 — как у THREE
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_seg(len: usize) -> *mut f64 {
        SEG.with(|b| {
            let mut b = b.borrow_mut();
            b.clear();
            b.resize(len, 0.0);
            b.as_mut_ptr()
        })
    }

    // SEG: [число линий, число точек, линии по 6 чисел, точки по 3]
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_tidy_slivers(max_len: f64) -> usize {
        let lock = SEG.with(|s| {
            let s = s.borrow();
            let (ng, na) = (s[0] as usize, s[1] as usize);
            let g = &s[2..2 + ng * 6];
            let a = &s[2 + ng * 6..2 + ng * 6 + na * 3];
            super::Lock::new(
                g.chunks_exact(6).map(|c| ([c[0], c[1], c[2]], [c[3], c[4], c[5]])).collect(),
                &a.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect::<Vec<_>>(),
            )
        });
        put(IN.with(|b| super::tidy_slivers(&b.borrow(), max_len, &lock)))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_heal_coplanar() -> usize {
        put(IN.with(|b| super::heal_coplanar_overlaps(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_split_chords() -> usize {
        put(IN.with(|b| SEG.with(|s| super::split_chords(&b.borrow(), &s.borrow()))))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_in(len: usize) -> *mut f32 {
        IN.with(|b| {
            let mut b = b.borrow_mut();
            b.clear();
            b.resize(len, 0.0);
            b.as_mut_ptr()
        })
    }

    thread_local! {
        static TEXT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }
    // проверка для печати (inspect.rs): ответ — JSON строкой в TEXT, длина в
    // байтах; bed ≤ 0 — стол не задан
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_inspect(min_wall: f64, overhang: f64, bx: f64, by: f64, bz: f64) -> usize {
        let o = super::InspectOpts { min_wall, max_overhang_deg: overhang, bed: if bx > 0.0 { Some([bx, by, bz]) } else { None } };
        let s = IN.with(|b| super::inspect(&b.borrow(), &o));
        TEXT.with(|t| {
            let mut t = t.borrow_mut();
            *t = s.into_bytes();
            t.len()
        })
    }
    // тело для STEP (step.rs) текстом в TEXT; 0 — писать гранёный вид
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_step_solid() -> usize {
        let s = IN.with(|b| super::step_solid(&b.borrow())).map(|r| r.0).unwrap_or_default();
        TEXT.with(|t| {
            let mut t = t.borrow_mut();
            *t = s.into_bytes();
            t.len()
        })
    }
    #[unsafe(no_mangle)]
    pub extern "C" fn zc_text() -> *const u8 {
        TEXT.with(|t| t.borrow().as_ptr())
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_out() -> *const f32 {
        OUT.with(|b| b.borrow().as_ptr())
    }

    // ответ — в OUT, длина; 0 — сетка не изменилась
    fn put(r: Option<Vec<f32>>) -> usize {
        OUT.with(|o| {
            let mut o = o.borrow_mut();
            match r {
                Some(v) => { *o = v; o.len() }
                None => { o.clear(); 0 }
            }
        })
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_heal_t_junctions() -> usize {
        put(IN.with(|b| super::heal_t_junctions(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_cleanup_mesh() -> usize {
        put(IN.with(|b| super::cleanup_mesh(&b.borrow())))
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn zc_heal_tj_loop(max_iter: usize) -> usize {
        put(IN.with(|b| super::heal_tj_loop(&b.borrow(), max_iter)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_round_ties_up() {
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(-0.4), 0.0);
        assert_eq!(key_of(-0.0001, 0.0, 0.0005), (0, 0, 1));
    }

    #[test]
    fn hypot_matches_plain_on_simple() {
        assert_eq!(js_hypot3(3.0, 4.0, 0.0), 5.0);
        assert_eq!(js_hypot3(0.0, 0.0, 0.0), 0.0);
    }

    /// Квадрат из двух треугольников, у одного из которых на ребре лежит
    /// вершина соседа (T-стык): ребро делится.
    #[test]
    fn splits_a_t_junction() {
        // большой треугольник (0,0)-(2,0)-(0,2); снизу ребро (0,0)-(2,0)
        // против двух кусков (0,0)-(1,0) и (1,0)-(2,0)
        let pos: Vec<f32> = vec![
            0., 0., 0., 2., 0., 0., 0., 2., 0., // большой
            1., 0., 0., 0., 0., 0., 1., -1., 0., // кусок 1 (навстречу)
            2., 0., 0., 1., 0., 0., 1., -1., 0., // кусок 2
        ];
        let out = heal_t_junctions(&pos).expect("должен делить");
        assert_eq!(out.len(), 4 * 9);
        // первые два треугольника — половинки большого
        assert_eq!(&out[0..9], &[0., 0., 0., 1., 0., 0., 0., 2., 0.]);
        assert_eq!(&out[9..18], &[1., 0., 0., 2., 0., 0., 0., 2., 0.]);
    }

    #[test]
    fn cleanup_drops_degenerate_and_inside_out_pairs() {
        let tri = [0f32, 0., 0., 1., 0., 0., 0., 1., 0.];
        let back = [0f32, 0., 0., 0., 1., 0., 1., 0., 0.];
        let flat = [0f32, 0., 0., 1., 0., 0., 2., 0., 0.];
        let keep = [5f32, 5., 5., 6., 5., 5., 5., 6., 5.];
        let pos: Vec<f32> = [tri, flat, back, keep].concat();
        assert_eq!(cleanup_mesh(&pos).unwrap(), keep.to_vec());
        assert!(cleanup_mesh(&keep).is_none());
    }

    #[test]
    fn clean_mesh_is_untouched() {
        let pos: Vec<f32> = vec![0., 0., 0., 1., 0., 0., 0., 1., 0.];
        assert!(heal_t_junctions(&pos).is_none());
    }
}
