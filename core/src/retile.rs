//! `retileFolds` из geom.js: кусок плоскости с загибом — замостить заново.
//!
//! Зачем. Правка (сдвиг ребра, выдавливание) двигает вершину, которая лежит
//! внутри плоской грани, а разбивка грани остаётся прежней: вершина переходит
//! хорду веера, и две дольки веера оказываются навстречу друг другу — плёнка
//! нулевой толщины. Переворот ребра тут не помогает (четырёхугольник
//! невыпуклый, а то и самопересекающийся), парный ремонт — тоже (перекрытие
//! частичное). Лечит только новая разбивка: взять кусок плоскости целиком,
//! оставить его границу как есть и замостить внутренность заново (earcut с
//! дырами — `triangulate_shape`, то же `THREE.ShapeUtils.triangulateShape`).
//!
//! Кусок — связные по ребру треугольники одной плоскости (ключ плоскости, как
//! в `coplanar.rs`). Граница — рёбра куска, у которых внутри куска один
//! хозяин: по ним пришиты стенки, поэтому они сохраняются дословно, и дыр не
//! появляется. Порядок обхода — по треугольникам и рёбрам, без перебора
//! хэш-карт: иначе обход петель (а с ним и замощение) менялся бы от запуска к
//! запуску, и движки разошлись бы.
//!
//! Ворота внутри: площадь замощения обязана совпасть с площадью петель
//! (контур минус дыры). Не совпала — значит контур сам себя пересекает и
//! область неоднозначна: вершина уехала за дальнее ребро узкой грани
//! (стенка толщиной 0.4 мм). Там порчена не разбивка, а геометрия,
//! и кусок остаётся как был — пусть команда честно откажет.
//!
//! Исключение — волосок (заход 70): кусок, средняя ширина которого (площадь
//! долек на полупериметр петель) меньше 0.01 мм. Это щепка-полоска, веер от
//! вершины почти на одной прямой с остальными; поворот на 30° округляет
//! точки до 0.001 мм, и часть долек переворачивается (FINAL, поворот
//! вокруг z: 14 долек на z = 6 шириной 5 мкм, 3 загиба). Замостить его
//! нечем — контур лежит сам на себе, — и он выбрасывается целиком; шов
//! зашивает `heal_tj_loop` за свечой. Стенку 0.4 мм это не задевает:
//! ворота по ширине в сорок раз уже.

use crate::{key_of, triangulate_shape, FxMap};

type K = (i64, i64, i64);
type P2 = [f64; 2];

/// исход замощения куска
enum Tile {
    /// дольки, обход, координаты, есть ли вырожденные
    Ok(Vec<[K; 3]>, bool, FxMap<K, [f64; 3]>, bool),
    Hair,
    Fail,
}

/// Хозяева ребра в порядке обхода: первые два — на месте, остальные (ребро
/// у трёх и больше) — в хвосте. Карта «пара троек i64 → вектор» на срезе
/// FINAL (235 тысяч треугольников) строилась 0.1 с — половина свечи
#[derive(Default)]
struct Own {
    two: [u32; 2],
    n: u32,
    more: Vec<u32>,
}
impl Own {
    fn push(&mut self, t: usize) {
        if self.n < 2 {
            self.two[self.n as usize] = t as u32;
        } else {
            self.more.push(t as u32);
        }
        self.n += 1;
    }
    fn len(&self) -> usize {
        self.n as usize
    }
    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.n as usize).map(|i| if i < 2 { self.two[i] as usize } else { self.more[i - 2] as usize })
    }
}

/// `Math.round` для ключа плоскости; NaN — отдельное значение
#[inline]
fn rk(x: f64) -> i64 {
    if x.is_nan() { i64::MIN } else { crate::js_round(x) as i64 }
}

/// площадь со знаком замкнутой ломаной (обход в плоскости куска)
fn area2(p: &[P2]) -> f64 {
    let mut s = 0.0;
    for i in 0..p.len() {
        let q = p[(i + 1) % p.len()];
        s += p[i][0] * q[1] - q[0] * p[i][1];
    }
    s / 2.0
}

/// точка внутри ломаной — чётность пересечений луча по +x
fn inside(p: P2, poly: &[P2]) -> bool {
    let mut c = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if x > p[0] {
                c = !c;
            }
        }
    }
    c
}

/// `None` — сетка не изменилась (загибов нет или ни один кусок не взят).
pub fn retile_folds(pos: &[f32]) -> Option<Vec<f32>> {
    retile_folds_with(pos, false)
}

/// `retileFolds(pos, true)` — седьмая свеча лестницы (заход 70): кусок, который
/// целиком не замостить или замостить только с вырожденными дольками,
/// замащивается местно — загнутые дольки и одно, два, три кольца соседей
/// внутри куска. Шестая свеча (`retile_folds`) остаётся как была: на зеркале
/// полки с четырьмя копиями именно полное замощение с `heal_tj_loop` за ним
/// зашивает 12 открытых рёбер булевой, а местное их не трогает
pub fn retile_folds_local(pos: &[f32]) -> Option<Vec<f32>> {
    retile_folds_with(pos, true)
}

fn retile_folds_with(pos: &[f32], local: bool) -> Option<Vec<f32>> {
    let n_t = pos.len() / 9;
    if n_t == 0 {
        return None;
    }
    let p = |i: usize| pos[i] as f64;
    // ключи углов, нормали, ключ плоскости и ориентация — по порядку
    let mut ks: Vec<[K; 3]> = Vec::with_capacity(n_t);
    let mut nn: Vec<Option<[f64; 3]>> = Vec::with_capacity(n_t);
    let mut pkey: Vec<Option<(i64, i64, i64, i64)>> = Vec::with_capacity(n_t);
    let mut pnrm: Vec<[f64; 3]> = Vec::with_capacity(n_t);
    let mut orient: Vec<bool> = Vec::with_capacity(n_t);
    for t in 0..n_t {
        let o = t * 9;
        ks.push([
            key_of(p(o), p(o + 1), p(o + 2)),
            key_of(p(o + 3), p(o + 4), p(o + 5)),
            key_of(p(o + 6), p(o + 7), p(o + 8)),
        ]);
        let (ux, uy, uz) = (p(o + 3) - p(o), p(o + 4) - p(o + 1), p(o + 5) - p(o + 2));
        let (vx, vy, vz) = (p(o + 6) - p(o), p(o + 7) - p(o + 1), p(o + 8) - p(o + 2));
        let (nx, ny, nz) = (uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx);
        let l2 = nx * nx + ny * ny + nz * nz;
        if l2 <= 1e-18 {
            nn.push(None);
            pkey.push(None);
            pnrm.push([0.0, 0.0, 0.0]);
            orient.push(true);
            continue;
        }
        let l = l2.sqrt();
        let n = [nx / l, ny / l, nz / l];
        nn.push(Some(n));
        // канонический вид нормали, как в coplanar.rs
        let (mut cx, mut cy, mut cz, mut up) = (n[0], n[1], n[2], true);
        if cx < -1e-4 || (cx.abs() <= 1e-4 && (cy < -1e-4 || (cy.abs() <= 1e-4 && cz < 0.0))) {
            cx = -cx;
            cy = -cy;
            cz = -cz;
            up = false;
        }
        let d = cx * p(o) + cy * p(o + 1) + cz * p(o + 2);
        pkey.push(Some((rk(cx * 200.0), rk(cy * 200.0), rk(cz * 200.0), rk(d * 20.0))));
        pnrm.push([cx, cy, cz]);
        orient.push(up);
    }
    // рёбра: номера вершин (те же ключи, `corner_ids`) -> треугольники
    let (cid, _) = crate::cracks::corner_ids(pos);
    let ek = |t: usize, e: usize| crate::cracks::ek2(cid[t * 3 + e], cid[t * 3 + (e + 1) % 3]);
    let mut owners: FxMap<u64, Own> = FxMap::default();
    owners.reserve(n_t * 3 / 2);
    for t in 0..n_t {
        for e in 0..3 {
            if cid[t * 3 + e] == cid[t * 3 + (e + 1) % 3] {
                continue;
            }
            owners.entry(ek(t, e)).or_default().push(t);
        }
    }
    // треугольники со строгим загибом — в порядке треугольников и рёбер
    let far = |t: usize, s: usize, ns: [f64; 3]| -> f64 {
        let (a, b) = (t * 9, s * 9);
        let mut m = 0.0f64;
        for j in 0..3 {
            let d = (p(a + j * 3) - p(b)) * ns[0] + (p(a + j * 3 + 1) - p(b + 1)) * ns[1] + (p(a + j * 3 + 2) - p(b + 2)) * ns[2];
            if d.abs() > m {
                m = d.abs();
            }
        }
        m
    };
    let mut folded: Vec<usize> = Vec::new();
    let mut is_folded = vec![false; n_t];
    for t in 0..n_t {
        for e in 0..3 {
            let (a, b) = (ks[t][e], ks[t][(e + 1) % 3]);
            if a == b {
                continue;
            }
            let l = &owners[&ek(t, e)];
            if l.len() != 2 {
                continue;
            }
            let u = if l.two[0] as usize == t { l.two[1] as usize } else { l.two[0] as usize };
            let (Some(na), Some(nb)) = (nn[t], nn[u]) else { continue };
            if na[0] * nb[0] + na[1] * nb[1] + na[2] * nb[2] >= -0.98 {
                continue;
            }
            if far(t, u, nb) >= 0.01 || far(u, t, na) >= 0.01 {
                continue;
            }
            if !is_folded[t] {
                is_folded[t] = true;
                folded.push(t);
            }
        }
    }
    if folded.is_empty() {
        return None;
    }
    // плоские координаты куска с затравкой seed — тот же базис, что в coplanar.rs
    let to2s = |seed: usize, coord: &FxMap<K, [f64; 3]>, k: &K| -> P2 {
        let n = pnrm[seed];
        let z = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let mut u = [z[1] * n[2] - z[2] * n[1], z[2] * n[0] - z[0] * n[2], z[0] * n[1] - z[1] * n[0]];
        let ul = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
        let s = 1.0 / if ul == 0.0 { 1.0 } else { ul };
        u = [u[0] * s, u[1] * s, u[2] * s];
        let v = [n[1] * u[2] - n[2] * u[1], n[2] * u[0] - n[0] * u[2], n[0] * u[1] - n[1] * u[0]];
        let q = coord[k];
        [q[0] * u[0] + q[1] * u[1] + q[2] * u[2], q[0] * v[0] + q[1] * v[1] + q[2] * v[2]]
    };
    let tile = |comp: &[usize], seed: usize, allow_hair: bool| -> Tile {
        // координата ключа — из долек самого куска (заход 70): в ячейке
        // 0.001 мм бывают разные точные вершины, и координата первого
        // появления по всей сетке ставила новым долькам чужую точку — рёбра
        // с соседями расходились (срез FINAL после зеркала: 62 открытых)
        let mut coord: FxMap<K, [f64; 3]> = FxMap::default();
        for &t in comp {
            for j in 0..3 {
                let o = t * 9 + j * 3;
                coord.entry(ks[t][j]).or_insert([p(o), p(o + 1), p(o + 2)]);
            }
        }
        // рёбра куска: сколько хозяев внутри куска
        let mut cnt: FxMap<(K, K), usize> = FxMap::default();
        for &t in comp {
            for e in 0..3 {
                let (a, b) = (ks[t][e], ks[t][(e + 1) % 3]);
                if a == b {
                    continue;
                }
                *cnt.entry(if a < b { (a, b) } else { (b, a) }).or_insert(0) += 1;
            }
        }
        if cnt.values().any(|&c| c > 2) {
            return Tile::Fail; // ребро у трёх долек — кусок не поверхность, мимо
        }
        // граница — в порядке обхода треугольников
        let mut border: Vec<(K, K)> = Vec::new();
        let mut seen_e: FxMap<(K, K), bool> = FxMap::default();
        for &t in comp {
            for e in 0..3 {
                let (a, b) = (ks[t][e], ks[t][(e + 1) % 3]);
                if a == b {
                    continue;
                }
                let k = if a < b { (a, b) } else { (b, a) };
                if cnt[&k] != 1 || seen_e.insert(k, true).is_some() {
                    continue;
                }
                border.push(k);
            }
        }
        if border.is_empty() {
            return Tile::Fail;
        }
        let mut adj: FxMap<K, Vec<K>> = FxMap::default();
        let mut starts: Vec<K> = Vec::new();
        let mut seen_v: FxMap<K, bool> = FxMap::default();
        for &(a, b) in &border {
            adj.entry(a).or_default().push(b);
            adj.entry(b).or_default().push(a);
            for k in [a, b] {
                if seen_v.insert(k, true).is_none() {
                    starts.push(k);
                }
            }
        }
        if adj.values().any(|v| v.len() != 2) {
            return Tile::Fail; // вершина с тремя границами — петли не разобрать
        }
        // петли
        let mut on_loop: FxMap<K, bool> = FxMap::default();
        let mut loops: Vec<Vec<K>> = Vec::new();
        let mut broke = false;
        for start in starts {
            if on_loop.contains_key(&start) {
                continue;
            }
            let mut lp = vec![start];
            on_loop.insert(start, true);
            let mut prev = start;
            let mut cur = adj[&start][0];
            while cur != start {
                lp.push(cur);
                on_loop.insert(cur, true);
                let nb = &adj[&cur];
                let nxt = if nb[0] == prev { nb[1] } else { nb[0] };
                prev = cur;
                cur = nxt;
                if lp.len() > border.len() {
                    broke = true;
                    break;
                }
            }
            if broke {
                break;
            }
            loops.push(lp);
        }
        if broke || loops.is_empty() {
            return Tile::Fail;
        }
        // плоские координаты — тот же базис, что в coplanar.rs
        let n = pnrm[seed];
        let z = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let mut u = [z[1] * n[2] - z[2] * n[1], z[2] * n[0] - z[0] * n[2], z[0] * n[1] - z[1] * n[0]];
        let ul = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
        let s = 1.0 / if ul == 0.0 { 1.0 } else { ul };
        u = [u[0] * s, u[1] * s, u[2] * s];
        let v = [n[1] * u[2] - n[2] * u[1], n[2] * u[0] - n[0] * u[2], n[0] * u[1] - n[1] * u[0]];
        let to2 = |k: &K| -> P2 {
            let q = coord[k];
            [q[0] * u[0] + q[1] * u[1] + q[2] * u[2], q[0] * v[0] + q[1] * v[1] + q[2] * v[2]]
        };
        let lp2: Vec<Vec<P2>> = loops.iter().map(|l| l.iter().map(&to2).collect()).collect();
        // кто в кого вложен: нечётная глубина — дыра
        let depth: Vec<usize> = (0..lp2.len())
            .map(|i| (0..lp2.len()).filter(|&j| j != i && inside(lp2[i][0], &lp2[j])).count())
            .collect();
        // куда смотрит кусок: знак суммы площадей его долек в этой плоскости
        let mut s2 = 0.0f64;
        for &t in comp {
            let (a, b, c) = (to2(&ks[t][0]), to2(&ks[t][1]), to2(&ks[t][2]));
            s2 += (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        }
        let want_ccw = s2 >= 0.0;
        // замощение
        let mut new_tris: Vec<[K; 3]> = Vec::new();
        let mut ok = true;
        for i in 0..loops.len() {
            if depth[i] % 2 == 1 {
                continue;
            }
            let holes: Vec<usize> = (0..loops.len()).filter(|&j| depth[j] == depth[i] + 1 && inside(lp2[j][0], &lp2[i])).collect();
            let hole_pts: Vec<Vec<P2>> = holes.iter().map(|&j| lp2[j].clone()).collect();
            let Some(faces) = triangulate_shape(&lp2[i], &hole_pts) else {
                ok = false;
                break;
            };
            if faces.is_empty() {
                ok = false;
                break;
            }
            let mut all: Vec<K> = loops[i].clone();
            for &j in &holes {
                all.extend_from_slice(&loops[j]);
            }
            for f in faces {
                if f[0] >= all.len() || f[1] >= all.len() || f[2] >= all.len() {
                    ok = false;
                    break;
                }
                new_tris.push([all[f[0]], all[f[1]], all[f[2]]]);
            }
            if !ok {
                break;
            }
        }
        // волосок: кусок нулевой ширины (средняя ширина — площадь долек на
        // полупериметр петель — меньше 0.01 мм, допуск загиба) — замостить
        // его нечем, контур сам на себе. Такой кусок выбрасывается целиком,
        // а шов зашивает healTJLoop за свечой: края волоска — те же линии
        let hair = || {
            let mut a = 0.0f64;
            for &t in comp {
                let (a0, b0, c0) = (to2(&ks[t][0]), to2(&ks[t][1]), to2(&ks[t][2]));
                a += ((b0[0] - a0[0]) * (c0[1] - a0[1]) - (b0[1] - a0[1]) * (c0[0] - a0[0])).abs() / 2.0;
            }
            let mut per = 0.0f64;
            for l in &lp2 {
                for i in 0..l.len() {
                    let (x, y) = (l[i], l[(i + 1) % l.len()]);
                    per += ((y[0] - x[0]) * (y[0] - x[0]) + (y[1] - x[1]) * (y[1] - x[1])).sqrt();
                }
            }
            per > 0.0 && a / (per / 2.0) < 0.01
        };
        if !ok || new_tris.is_empty() {
            return if allow_hair && hair() { Tile::Hair } else { Tile::Fail };
        }
        // площадь замощения против площади петель: не сошлась — контур сам
        // себя пересекает, область неоднозначна, кусок не трогаем
        let mut got = 0.0f64;
        for t in &new_tris {
            let (a, b, c) = (to2(&t[0]), to2(&t[1]), to2(&t[2]));
            got += ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0;
        }
        let mut want = 0.0f64;
        for i in 0..loops.len() {
            let a = area2(&lp2[i]).abs();
            if depth[i] % 2 == 0 {
                want += a;
            } else {
                want -= a;
            }
        }
        if (got - want).abs() > 1e-9 + 1e-6 * want.abs() {
            return if allow_hair && hair() { Tile::Hair } else { Tile::Fail };
        }
        // вырожденные дольки (заход 70; |u×v| < 1e-6, как в openEdgeCount):
        // их рёбра считаются открытыми — earcut на большом срезе FINAL с
        // микроступеньками давал 62 таких ребра (final --seed 19 --first 17).
        // Такой кусок сначала пробуют местной заплаткой, а не вышло — берут
        // как раньше (cleanupMesh за свечой часть их убирает: зеркало полки
        // на четырёх копиях). Пропуск вершин на прямой законен — Т-стыки
        // зашивает healTJLoop
        let mut degen = false;
        for t in &new_tris {
            let (a, b, c) = (coord[&t[0]], coord[&t[1]], coord[&t[2]]);
            let (ux, uy, uz) = (b[0] - a[0], b[1] - a[1], b[2] - a[2]);
            let (vx, vy, vz) = (c[0] - a[0], c[1] - a[1], c[2] - a[2]);
            if crate::js_hypot3(uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx) < 1e-6 {
                degen = true;
                break;
            }
        }
        Tile::Ok(new_tris, want_ccw, coord, degen)
    };
    let put = |part: &[usize], new_tris: Vec<[K; 3]>, want_ccw: bool, coord: &FxMap<K, [f64; 3]>, seed: usize, drop: &mut Vec<bool>, add: &mut Vec<f32>| {
        for &t in part {
            drop[t] = true;
        }
        for t in new_tris {
            let (a, b, c) = (to2s(seed, coord, &t[0]), to2s(seed, coord, &t[1]), to2s(seed, coord, &t[2]));
            let ccw = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) >= 0.0;
            let order = if ccw == want_ccw { [0, 1, 2] } else { [0, 2, 1] };
            for j in order {
                let q = coord[&t[j]];
                add.extend_from_slice(&[q[0] as f32, q[1] as f32, q[2] as f32]);
            }
        }
    };
    let mut drop = vec![false; n_t];
    let mut done = vec![false; n_t];
    let mut add: Vec<f32> = Vec::new();
    let mut changed = false;
    for &seed in &folded {
        let Some(gk) = pkey[seed] else { continue };
        if done[seed] {
            continue;
        }
        // кусок: связные по ребру треугольники той же плоскости
        let mut comp: Vec<usize> = vec![seed];
        done[seed] = true;
        let mut i = 0;
        while i < comp.len() {
            let t = comp[i];
            i += 1;
            for e in 0..3 {
                let (a, b) = (ks[t][e], ks[t][(e + 1) % 3]);
                if a == b {
                    continue;
                }
                for s in owners[&ek(t, e)].iter() {
                    if s != t && !done[s] && pkey[s] == Some(gk) {
                        done[s] = true;
                        comp.push(s);
                    }
                }
            }
        }
        let full = tile(&comp, seed, true);
        let clean = matches!(full, Tile::Ok(_, _, _, d) if !d || !local);
        if let Tile::Hair = full {
            for &t in &comp {
                drop[t] = true;
            }
        } else if clean {
            if let Tile::Ok(tris, w, c, _) = full {
                put(&comp, tris, w, &c, seed, &mut drop, &mut add);
            }
        } else if !local {
            continue;
        } else {
            // местная заплатка (заход 70): загнутые дольки куска и одно,
            // два, три кольца соседей по ребру внутри куска — по номерам;
            // только чистая, без вырожденных долек
            let mut inc: FxMap<usize, bool> = FxMap::default();
            for &t in &comp {
                inc.insert(t, true);
            }
            let mut sub: Vec<usize> = comp.iter().copied().filter(|&t| is_folded[t]).collect();
            let mut took = false;
            for _ in 0..3 {
                let mut ins: FxMap<usize, bool> = FxMap::default();
                for &t in &sub {
                    ins.insert(t, true);
                }
                let mut grow = sub.clone();
                for &t in &sub {
                    for e in 0..3 {
                        let (a, b) = (ks[t][e], ks[t][(e + 1) % 3]);
                        if a == b {
                            continue;
                        }
                        for s in owners[&ek(t, e)].iter() {
                            if inc.contains_key(&s) && !ins.contains_key(&s) {
                                ins.insert(s, true);
                                grow.push(s);
                            }
                        }
                    }
                }
                grow.sort_unstable();
                sub = grow;
                if sub.len() >= comp.len() {
                    break;
                }
                if let Tile::Ok(tris, w, c, false) = tile(&sub, seed, false) {
                    put(&sub, tris, w, &c, seed, &mut drop, &mut add);
                    took = true;
                    break;
                }
            }
            if !took {
                if let Tile::Ok(tris, w, c, true) = full {
                    put(&comp, tris, w, &c, seed, &mut drop, &mut add);
                } else {
                    continue;
                }
            }
        }
        changed = true;
    }
    if !changed {
        return None;
    }
    let mut out = Vec::with_capacity(pos.len());
    for t in 0..n_t {
        if !drop[t] {
            out.extend_from_slice(&pos[t * 9..t * 9 + 9]);
        }
    }
    out.extend_from_slice(&add);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Веер от далёкой вершины: грань 10×4 разбита от точки (10, 0) на три
    /// дольки через точки (0, 1) и (0, 3) на левом краю. Средняя точка
    /// уезжает вправо, за хорду веера — две дольки оказываются навстречу,
    /// это и есть плёнка. Новая разбивка её убирает, границу сохраняет
    #[test]
    fn a_vertex_pushed_across_a_fan_chord_is_retiled() {
        // грань z = 0 (нормаль вверх) + стенки, чтобы границу было чем держать
        let face: Vec<[f64; 2]> = vec![[10.0, 0.0], [0.0, 0.0], [0.0, 1.0], [1.5, 2.8], [0.0, 3.0], [0.0, 4.0], [10.0, 4.0]];
        // веер от face[0]
        let mut pos: Vec<f32> = Vec::new();
        let mut push = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
            for q in [a, b, c] {
                pos.extend_from_slice(&[q[0] as f32, q[1] as f32, 0.0]);
            }
        };
        for i in 1..face.len() - 1 {
            push(face[0], face[i], face[i + 1]);
        }
        let before = zc_folds(&pos);
        assert!(before > 0, "зонд обязан давать загиб, а даёт {before}");
        let out = retile_folds(&pos).expect("перепланировка обязана сработать");
        assert_eq!(zc_folds(&out), 0, "загиб остался");
        // граница та же: те же рёбра с одним хозяином
        assert_eq!(border_of(&pos), border_of(&out), "граница куска поехала");
    }

    /// Контур сам себя пересекает (вершина уехала за дальнее ребро узкой
    /// грани): область неоднозначна, кусок остаётся как был
    #[test]
    fn a_self_crossing_outline_is_left_alone() {
        // узкая полоска 4×0.4 и вершина, уехавшая за её дальний край
        let quad: Vec<[f64; 2]> = vec![[0.0, 0.0], [2.0, 1.2], [4.0, 0.4], [0.0, 0.4]];
        let mut pos: Vec<f32> = Vec::new();
        for i in 1..quad.len() - 1 {
            for q in [quad[0], quad[i], quad[i + 1]] {
                pos.extend_from_slice(&[q[0] as f32, q[1] as f32, 0.0]);
            }
        }
        assert!(zc_folds(&pos) > 0, "зонд обязан давать загиб");
        assert!(retile_folds(&pos).is_none(), "самопересекающийся контур трогать нельзя");
    }

    /// Волосок (заход 70): веер от (10, 0) на точки почти на той же прямой —
    /// полоска шириной 4 мкм, средняя точка по другую сторону хорды. Замостить
    /// нечем, кусок выбрасывается целиком (шов зашивает heal_tj_loop)
    #[test]
    fn a_hairline_piece_is_dropped() {
        let apex = [10.0, 0.0];
        let pts: Vec<[f64; 2]> = vec![[0.0, 0.004], [1.0, 0.0], [2.0, 0.004], [3.0, 0.004]];
        let mut pos: Vec<f32> = Vec::new();
        for i in 0..pts.len() - 1 {
            for q in [apex, pts[i], pts[i + 1]] {
                pos.extend_from_slice(&[q[0] as f32, q[1] as f32, 0.0]);
            }
        }
        assert!(zc_folds(&pos) > 0, "зонд обязан давать загиб");
        let out = retile_folds(&pos).expect("волосок обязан уйти");
        assert!(out.is_empty(), "от волоска остались {} треугольников", out.len() / 9);
    }

    fn zc_folds(m: &[f32]) -> usize {
        crate::fold_kinds(m).0
    }
    /// рёбра с одним хозяином — отсортированный список
    fn border_of(m: &[f32]) -> Vec<(K, K)> {
        let mut cnt: std::collections::HashMap<(K, K), usize> = std::collections::HashMap::new();
        for t in 0..m.len() / 9 {
            for e in 0..3 {
                let (o1, o2) = (t * 9 + e * 3, t * 9 + ((e + 1) % 3) * 3);
                let a = key_of(m[o1] as f64, m[o1 + 1] as f64, m[o1 + 2] as f64);
                let b = key_of(m[o2] as f64, m[o2 + 1] as f64, m[o2 + 2] as f64);
                if a == b {
                    continue;
                }
                *cnt.entry(if a < b { (a, b) } else { (b, a) }).or_insert(0) += 1;
            }
        }
        let mut v: Vec<(K, K)> = cnt.into_iter().filter(|(_, c)| *c == 1).map(|(k, _)| k).collect();
        v.sort_unstable();
        v
    }
}
