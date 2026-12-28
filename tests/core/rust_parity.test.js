// Ядро на Rust (web/zc_core.wasm) = geom.js бит в бит. Весь geom.js
// загружен, как в фоновом потоке; каждая перенесённая функция считается
// дважды — GEOM_RUST false и true — на одних и тех же сетках, сетка после
// вызова и ответ функции должны совпасть до бита. Сетки — булевы ящиков и
// конусов (meshBoolean) и они же с нарочными поломками: трещины, дыры,
// лоскуты на рёбрах, вывернутые копии, щепки от хорд
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const {loadGeom} = require('./load.js');
const {makeSolids} = require('./solids.js');

const G = loadGeom();
const {THREE} = G.ctx;
const {V, box, frustum, flat, rng} = makeSolids(THREE);

// хэш массива (FNV по битам float32) и сравнение двух прогонов
G.ev(`
  function __hash(a){ const u = new Uint32Array(a.buffer, a.byteOffset, a.length); let h = 2166136261;
    for(let i=0;i<u.length;i++){ h ^= u[i]; h = Math.imul(h, 16777619); } return (h >>> 0) + ':' + a.length; }
  function __run(rust, pos, call){
    GEOM_RUST = rust; setMeshFromArray(Float32Array.from(pos));
    let r; try{ r = call(); }catch(e){ return 'ERR ' + e.message; }
    if(r instanceof Float32Array) r = __hash(r);
    else if(r && r.arr) r = __hash(r.arr) + '/' + r.broken + '/' + r.order;
    else if(r && r.needPage) r = 'needPage';
    return __hash(mesh.geometry.attributes.position.array) + ' -> ' + r;
  }
`);
// сравнить JS и Rust для call (функция без аргументов, читает текущую сетку).
// stat: сколько прогонов изменили сетку и сколько упали — чтобы тест не
// выродился в сравнение двух ничего не делающих вызовов
const stat = {runs: 0, changed: 0, errors: 0, what: []};
const same = (pos, call, what, fails) => {
  const js = G.ctx.__run(false, pos, call), rs = G.ctx.__run(true, pos, call);
  stat.runs++;
  if(js.startsWith('ERR')){ stat.errors++; stat.what.push(what + ': ' + js); }
  else if(!pos.length || js.split(' -> ')[0] !== G.ctx.__hash(Float32Array.from(pos))) stat.changed++;
  if(js !== rs) fails.push(what + ': ' + js + ' | ' + rs);
};
const statOf = () => { const s = {...stat}; stat.runs = stat.changed = stat.errors = 0; stat.what = []; return s; };

// тела для булевых и сетки для ремонта
const solids = [
  box(0, 0, 0, 20, 20, 20),
  frustum([10, 10, -5], [10, 10, 25], 6, 6, 24),
  box(5, 5, 10, 15, 15, 30),
  frustum([2, 3, 4], [18, 15, 22], 4, 7, 16),
  box(20, 0, 0, 30, 20, 20),              // касается грани первого
  box(0, 0, 20, 20, 20, 25),              // лежит на крышке первого
  frustum([10, 10, 20], [10, 10, 28], 5, 2, 12),
];
const OPS = ['union', 'subtract', 'intersect'];
const pairs = [];
for(let i = 0; i < solids.length; i++) for(let j = 0; j < solids.length; j++) if(i !== j) pairs.push([i, j]);

let meshes = null; // результаты булевых (JS) — основа для ремонта
const baseMeshes = () => {
  if(meshes) return meshes;
  G.ev('GEOM_RUST = false');
  meshes = [];
  for(const [i, j] of pairs.filter((_, k) => k % 3 === 0)) for(const op of ['union', 'subtract']){
    const r = G.ctx.meshBoolean(solids[i], solids[j], op);
    if(r.length >= 36) meshes.push(r);
  }
  return meshes;
};

// поломки: каждая — новый массив
const broken = () => {
  const R = rng(20261129), out = [];
  for(const m of baseMeshes()){
    const nT = m.length / 9;
    for(let kind = 0; kind < 5; kind++){
      const a = Array.from(m);
      for(let r = 0; r < 1 + Math.floor(R() * 4); r++){
        const t = Math.floor(R() * (a.length / 9)) * 9;
        if(kind === 0){ const j = Math.floor(R() * 3) * 3, d = 0.002 + R() * 0.01; for(let c = 0; c < 3; c++) a[t + j + c] += (R() - 0.5) * 2 * d; }
        else if(kind === 1) a.splice(t, 9);
        else if(kind === 2){ const e = Math.floor(R() * 3), o1 = t + e * 3, o2 = t + ((e + 1) % 3) * 3, s = 0.2 + R() * 0.6;
          const mid = [0, 1, 2].map(c => a[o1 + c] + (a[o2 + c] - a[o1 + c]) * s + (R() - 0.5) * 0.01);
          a.push(a[o2], a[o2 + 1], a[o2 + 2], a[o1], a[o1 + 1], a[o1 + 2], ...mid); }
        else if(kind === 3){ const P = j => a.slice(t + j * 3, t + j * 3 + 3), s = 0.3 + R() * 0.4;
          const mid = [0, 1, 2].map(c => P(0)[c] + (P(1)[c] - P(0)[c]) * s + (R() - 0.5) * 0.004);
          a.splice(t, 9, ...P(0), ...mid, ...P(2), ...mid, ...P(1), ...P(2)); }
        else { for(let q = 0; q < nT * 9; q += 9) for(const j of [0, 6, 3]) for(let c = 0; c < 3; c++) a.push(m[q + j + c] * 0.5 + [40, 0, 0][c]); break; }
      }
      out.push(new Float32Array(a));
    }
  }
  return out;
};

test('meshBoolean: Rust = JS', () => {
  const fails = [];
  G.ev('GEOM_BOOL_ENGINE = "exact"');
  for(const [i, j] of pairs) for(const op of OPS)
    same([], () => G.ctx.meshBoolean(solids[i], solids[j], op), `meshBoolean ${i} ${op} ${j}`, fails);
  assert.deepEqual(fails, []);
  assert.equal(statOf().errors, 0);
});

test('mesh repair: Rust = JS on broken meshes', () => {
  const fails = [];
  const calls = {
    cleanupMesh: () => G.ctx.cleanupMesh(),
    healTJunctions: () => G.ctx.healTJunctions(),
    healCoplanarOverlaps: () => G.ctx.healCoplanarOverlaps(),
    healCracks: () => G.ctx.healCracks(),
    removeInvertedShells: () => G.ctx.removeInvertedShells(),
    healAll: () => G.ctx.healAll(),
    weldVertices: () => G.ctx.weldVertices(0.0015),
    tidySlivers: () => G.ctx.tidySlivers(),
    collapseCollinearVertices: () => G.ctx.collapseCollinearVertices(),
  };
  const all = [...baseMeshes(), ...broken()];
  all.forEach((m, k) => { for(const [name, call] of Object.entries(calls)) same(m, call, name + ' #' + k, fails); });
  assert.deepEqual(fails.slice(0, 5), []);
  const st = statOf();
  console.log('repair:', JSON.stringify(st));
  assert.equal(st.errors, 0);
  assert.ok(st.changed > st.runs * 0.3, 'too few runs changed the mesh: ' + JSON.stringify(st));
});

test('lines keep their ends: tidySlivers and collapse with guides, Rust = JS', () => {
  const fails = [];
  // линии — рёбра первого ящика и диагональ крышки, точки — углы
  G.ev(`guides.length = 0; anchors.length = 0;
    for(const [a, b] of [[[0,0,20],[20,0,20]], [[20,0,20],[20,20,20]], [[0,0,20],[20,20,20]], [[0,0,0],[0,0,20]]])
      guides.push({a: new THREE.Vector3(...a), b: new THREE.Vector3(...b)});
    anchors.push({pos: new THREE.Vector3(20, 20, 0)});`);
  try{
    broken().forEach((m, k) => {
      same(m, () => G.ctx.tidySlivers(), 'tidySlivers+guides #' + k, fails);
      same(m, () => G.ctx.collapseCollinearVertices(), 'collapse+guides #' + k, fails);
    });
  } finally { G.ev('guides.length = 0; anchors.length = 0;'); }
  assert.deepEqual(fails.slice(0, 5), []);
  const st = statOf();
  console.log('guides:', JSON.stringify(st));
  assert.ok(st.changed > st.runs * 0.3, 'too few runs changed the mesh: ' + JSON.stringify(st));
});

// настоящая врезка «CLIFFORDS BAR» на плитке (вход text_carve: сетка,
// отрезки контура — они же линии): сварка с замком, Т-стыки и ремонт
// загибов в чистке щепок идут здесь всерьёз
test('text carve of a real label: Rust = JS', () => {
  const fails = [];
  for(const h of [15]){ // 10 мм — в тесте ядра (JS-путь здесь медленный)
    const b = require('fs').readFileSync(require('path').join(__dirname, 'fixtures', 'text_plate_' + h + '.bin'));
    const nb = Number(b.readBigUInt64LE(0)), ns = Number(b.readBigUInt64LE(8));
    const pos = new Float32Array(nb);
    for(let i = 0; i < nb; i++) pos[i] = b.readFloatLE(32 + i * 4);
    const o = 32 + nb * 4, f = i => b.readDoubleLE(o + i * 8);
    const segs = Array.from({length: ns}, (_, i) => [V(f(i*6), f(i*6+1), f(i*6+2)), V(f(i*6+3), f(i*6+4), f(i*6+5))]);
    G.ctx.__segs = segs;
    G.ev('GEOM_BOOL_ENGINE = "exact"; guides.length = 0; for(const [a, b] of __segs) guides.push({a, b});');
    try{ same(Array.from(pos), () => G.ctx.textCarveCore(segs), 'text plate ' + h, fails); }
    finally { G.ev('guides.length = 0;'); }
  }
  assert.deepEqual(fails, []);
  const st = statOf();
  assert.equal(st.errors, 0);
  assert.equal(st.changed, st.runs);
});

test('chords, text carve, solid boolean, bevel: Rust = JS', () => {
  const fails = [];
  G.ev('GEOM_BOOL_ENGINE = "exact"');
  const R = rng(7);
  const cube = flat(box(0, 0, 0, 40, 40, 10));
  // хорды по крышке во всех режимах
  for(const mode of [false, true, 'outline', 'segment']){
    const segs = Array.from({length: 30}, () => { const x = R() * 40, y = R() * 40;
      return [V(x, y, 10), V(x + (R() - 0.5) * 20, y + (R() - 0.5) * 20, 10)]; });
    same(cube, () => G.ctx.splitMeshByChords(segs, mode), 'chords ' + mode, fails);
  }
  // контур «букв» — клетки 2×2 мм на крышке, их линии — guides
  const cells = new Set();
  for(let k = 0; k < 40; k++) cells.add(Math.floor(R() * 12) + ',' + Math.floor(R() * 6));
  const segs = [];
  for(const c of cells){ const [x, y] = c.split(',').map(Number), X = 6 + x * 2, Y = 12 + y * 2;
    if(!cells.has(x + ',' + (y - 1))) segs.push([V(X, Y, 10), V(X + 2, Y, 10)]);
    if(!cells.has(x + ',' + (y + 1))) segs.push([V(X, Y + 2, 10), V(X + 2, Y + 2, 10)]);
    if(!cells.has((x - 1) + ',' + y)) segs.push([V(X, Y, 10), V(X, Y + 2, 10)]);
    if(!cells.has((x + 1) + ',' + y)) segs.push([V(X + 2, Y, 10), V(X + 2, Y + 2, 10)]); }
  G.ctx.__segs = segs;
  G.ev('guides.length = 0; for(const [a, b] of __segs) guides.push({a, b});');
  try{ same(cube, () => G.ctx.textCarveCore(segs), 'textCarveCore', fails); }
  finally { G.ev('guides.length = 0;'); }
  // булева тела с телом и ремонт после неё
  const body = flat(solids[0]);
  // конус 6 стоит на крышке: пересечение с ним пусто — его не берём
  for(const op of ['cut', 'join', 'intersect']) for(const k of op === 'intersect' ? [1, 2, 3] : [1, 2, 3, 6])
    same(body, () => G.ctx.solidBoolMesh(Float32Array.from(body), solids[k], op, true), 'solidBoolMesh ' + op + ' ' + k, fails);
  // фаска: «инструменты» — вычитаемые и добавляемые ящики по рёбрам
  const tools = [{tris: box(-1, -1, 8, 41, 2, 11), union: false}, {tris: box(38, -1, -1, 41, 41, 2), union: false}, {tris: box(10, 10, 9, 20, 20, 12), union: true}];
  for(const orders of [[[0]], [[0, 1]], [[0, 1, 2], [2, 1, 0]]])
    same(cube, () => G.ctx.bevelRoundCore(Float32Array.from(cube), tools, [], orders), 'bevelRoundCore ' + JSON.stringify(orders), fails);
  // от 32 инструментов — пачками (bevelBatches): соседи задевают друг друга
  const many = [];
  for(let i = 0; i < 36; i++) many.push({tris: box(i*1.1, -1, 8, i*1.1 + 1.3, 2 + (i % 5)*0.3, 11), union: false});
  for(let i = 0; i < 6; i++) many.push({tris: box(i*6 + 1, 1, 9, i*6 + 4, 5, 12), union: true});
  const all = many.map((_, i) => i);
  for(const orders of [[all], [all.slice().reverse()]])
    same(cube, () => G.ctx.bevelRoundCore(Float32Array.from(cube), many, [], orders), 'bevelRoundCore batched ' + orders[0][0], fails);
  assert.deepEqual(fails, []);
  const st = statOf();
  console.log('chords/text/bool/bevel:', JSON.stringify(st));
  assert.equal(st.errors, 0);
  assert.equal(st.changed, st.runs, 'every call here must change the mesh');
});

// чистка щепок после булевой (tidyAfterBool): срез плоскостью через
// отверстия и косые цилиндры даёт рёбра короче 0.05 мм; JS = Rust, в том
// числе откат по объёму и замкнутости
test('tidy after boolean: Rust = JS', () => {
  const fails = [];
  G.ev('GEOM_BOOL_ENGINE = "exact"; guides.length = 0;');
  const R = rng(11);
  let made = 0;
  for(let k = 0; k < 12; k++){
    // ящик с косым отверстием, затем срез плоскостью почти у вершин отверстия
    const a = [5 + R() * 10, 5 + R() * 10, -5], b = [5 + R() * 10, 5 + R() * 10, 25];
    const raw = G.ctx.meshBoolean(box(0, 0, 0, 20, 20, 20), frustum(a, b, 2 + R() * 3, 2 + R() * 3, 12 + Math.floor(R() * 20)), 'subtract');
    const T = [];
    for(let i = 0; i < raw.length; i += 9) T.push([V(raw[i], raw[i+1], raw[i+2]), V(raw[i+3], raw[i+4], raw[i+5]), V(raw[i+6], raw[i+7], raw[i+8])]);
    const z = 3 + R() * 14;
    const cut = G.ctx.meshBoolean(T, box(-5, -5, z, 25, 25, 30), 'subtract');
    if(!cut.length) continue;
    made++;
    same(Array.from(cut), () => G.ctx.tidyAfterBool(), 'tidyAfterBool ' + k, fails);
  }
  assert.ok(made >= 8, 'meshes: ' + made);
  assert.deepEqual(fails, []);
  const st = statOf();
  console.log('tidyAfterBool:', JSON.stringify(st));
  assert.equal(st.errors, 0);
  assert.ok(st.changed >= 4, 'tidy must change some of the meshes: ' + st.changed);
});

// вырез поперёк шва полки (y = 136): линия пересечения на неплоской
// передней грани идёт почти коллинеарными точками, хорды earcut поверх неё
// склеивали куски бруска по обе стороны — выбрасывался весь брусок, и тело
// оставалось открытым (объём 2282 вместо ~135 000). JS = Rust и объём верный
test('boolean across the shelf seam: Rust = JS and the body stays', () => {
  const fs = require('fs'), path = require('path');
  const stl = f => { const b = fs.readFileSync(path.join(__dirname, '..', '..', 'core', 'tests', 'fixtures_seam', f));
    const n = b.readUInt32LE(80), out = [];
    for(let i = 0; i < n; i++){ const o = 84 + i * 50 + 12, v = k => b.readFloatLE(o + k * 4);
      out.push([V(v(0), v(1), v(2)), V(v(3), v(4), v(5)), V(v(6), v(7), v(8))]); }
    return out; };
  const body = stl('body.stl'), tool = stl('tool_long.stl');
  const vol = a => { let s = 0; for(let i = 0; i < a.length; i += 9)
    s += a[i]*(a[i+4]*a[i+8]-a[i+5]*a[i+7]) - a[i+1]*(a[i+3]*a[i+8]-a[i+5]*a[i+6]) + a[i+2]*(a[i+3]*a[i+7]-a[i+4]*a[i+6]);
    return s / 6; };
  G.ev('GEOM_RUST = false'); const js = G.ctx.meshBoolean(body, tool, 'subtract');
  G.ev('GEOM_RUST = true'); const rs = G.ctx.meshBoolean(body, tool, 'subtract');
  assert.equal(G.ctx.__hash(js), G.ctx.__hash(rs));
  const flat0 = new Float32Array(body.length * 9); body.forEach((t, i) => t.forEach((p, j) => flat0.set([p.x, p.y, p.z], i * 9 + j * 3)));
  const removed = vol(flat0) - vol(js);
  assert.ok(Math.abs(removed - 3753.4) < 5, 'removed ' + removed);
});
