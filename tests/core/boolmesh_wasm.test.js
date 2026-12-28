// boolmesh в zc_core.wasm (вкладка) = boolmesh нативно (сервер), бит в бит:
// хэши результатов сверяются с образцом, который пишет тест ядра
// core/tests/boolmesh_parity.rs (core/tests/fixtures_boolmesh.json)
'use strict';
const test = require('node:test');
const assert = require('node:assert');
const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..', '..');
const T = path.join(ROOT, 'core', 'tests');

function stl(p){
  const b = fs.readFileSync(path.join(T, p));
  const n = b.readUInt32LE(80), out = new Float64Array(n * 9);
  for(let i=0;i<n;i++) for(let k=0;k<9;k++) out[i*9+k] = b.readFloatLE(84 + i*50 + 12 + k*4);
  return out;
}
function fnv(f32){
  const u8 = new Uint8Array(f32.buffer, f32.byteOffset, f32.byteLength);
  let h = 0xcbf29ce484222325n;
  for(const x of u8){ h ^= BigInt(x); h = (h * 0x100000001b3n) & 0xffffffffffffffffn; }
  return h.toString(16).padStart(16, '0');
}

test('boolmesh: zc_core.wasm = native, bit for bit', () => {
  const X = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(path.join(ROOT, 'web', 'zc_core.wasm')))).exports;
  const want = JSON.parse(fs.readFileSync(path.join(T, 'fixtures_boolmesh.json'), 'utf8'));
  const cases = {
    seam_subtract: ['fixtures_seam/body.stl', 'fixtures_seam/tool_long.stl', 1],
    seam_union: ['fixtures_seam/body.stl', 'fixtures_seam/tool_long.stl', 0],
    seam_intersect: ['fixtures_seam/body.stl', 'fixtures_seam/tool_long.stl', 2],
    coplanar_union: ['fixtures_cop/body.stl', 'fixtures_cop/tool.stl', 0],
  };
  for(const [name, [fa, fb, op]] of Object.entries(cases)){
    const a = stl(fa), b = stl(fb), n = 1 + a.length + b.length;
    const sp = X.zc_seg(n);
    const S = new Float64Array(X.memory.buffer, sp, n);
    S[0] = a.length; S.set(a, 1); S.set(b, 1 + a.length);
    const len = X.zc_manifold_boolean(op);
    assert.strictEqual(X.zc_stat(), 0, name + ': boolmesh refused the input');
    const out = new Float32Array(X.memory.buffer, X.zc_out(), len).slice();
    assert.strictEqual(out.length, want[name].floats, name + ' length');
    assert.strictEqual(fnv(out), want[name].fnv, name + ' hash');
  }
});

// Сбой движка — ловушка wasm: булева отвечает null (считает другой движок),
// а ядро заменяется чистым экземпляром и работает дальше
test('a trap inside the engine is a refusal, and the core works after it', () => {
  const {loadGeom} = require('./load.js');
  const g = loadGeom();
  g.ctx.__bytes = fs.readFileSync(path.join(ROOT, 'web', 'zc_core.wasm'));
  const r = g.ev(`(() => {
    GEOM_RUST = true; GEOM_BOOL_ENGINE = 'boolmesh';
    geomCoreModule = new WebAssembly.Module(__bytes);
    const good = new WebAssembly.Instance(geomCoreModule), trap = () => { throw new WebAssembly.RuntimeError('unreachable'); };
    const bad = {exports: {...good.exports, zc_manifold_boolean: trap, zc_join_copies: trap}};
    const cube = (o, s) => {
      const v = i => new THREE.Vector3(o + (i & 1 ? s : 0), o + (i & 2 ? s : 0), o + (i & 4 ? s : 0)), out = [];
      for(const q of [[0,2,3,1],[4,5,7,6],[0,1,5,4],[2,6,7,3],[0,4,6,2],[1,3,7,5]])
        out.push([v(q[0]), v(q[1]), v(q[2])], [v(q[0]), v(q[2]), v(q[3])]);
      return out;
    };
    const flat = T => T.flatMap(t => t.flatMap(v => [v.x, v.y, v.z]));
    const a = cube(0, 10), b = cube(5, 10), M = new THREE.Matrix4().makeTranslation(5, 5, 5);
    const res = [];
    geomCore = bad; res.push(boolmeshBooleanOrNull(a, b, 'union') === null, geomCore !== bad);
    res.push(boolmeshBooleanOrNull(a, b, 'union').length > 0);
    geomCore = bad; res.push(joinCopiesOrNull(flat(a), flat(a), [M], 0) === null, geomCore !== bad);
    res.push(joinCopiesOrNull(flat(a), flat(a), [M], 0).length > 0);
    return res;
  })()`);
  assert.deepStrictEqual([...r], [true, true, true, true, true, true]);
});
