// Загрузка ядра геометрии для тестов без браузера: из web/geom.js и web/app.js берутся
// нужные функции верхнего уровня (тот же код, что работает в редакторе, —
// не копия), вокруг — THREE из web/vendor и константы ключей вершин.
// Конец функции — строка из одной «}» в начале строки (так оформлен app.js)
'use strict';
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const ROOT = path.join(__dirname, '..', '..');
const APP = process.env.ZC_APP || path.join(ROOT, 'web', 'app.js');
const GEOM = process.env.ZC_GEOM || path.join(ROOT, 'web', 'geom.js');

function extract(src, name){
  const start = src.indexOf('\nfunction ' + name + '(');
  if(start < 0) throw new Error('function ' + name + ' not found in web/geom.js or web/app.js');
  const end = src.indexOf('\n}\n', start);
  if(end < 0) throw new Error('end of function ' + name + ' not found');
  return src.slice(start + 1, end + 3);
}

// ядро на Rust (web/zc_core.wasm) — экземпляр на весь процесс
let wasmCore = null;
function rustCore(){
  if(!wasmCore) wasmCore = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(path.join(ROOT, 'web', 'zc_core.wasm'))));
  return wasmCore;
}
// ZC_CORE=rust — перенесённые функции считает ядро на Rust: те же тесты
// проверяют обе версии (README, «Как запускать и проверять»)
const RUST = process.env.ZC_CORE === 'rust';

// names: функции geom.js и app.js, которые нужны тесту (зависимости перечислять тоже)
function loadCore(names){
  const src = (fs.readFileSync(GEOM, 'utf8') + '\n' + fs.readFileSync(APP, 'utf8')).replace(/\r\n/g, '\n');
  // Uint8Array/DataView/TextEncoder нужны писателям файлов (GLB), ZC_BUILD —
  // подпись в их заголовке
  const ctx = {console, Math, Float32Array, Float64Array, Uint8Array, Uint16Array, Uint32Array, Int32Array,
    ArrayBuffer, DataView, TextEncoder, TextDecoder, Map, Set, Array, Number, JSON, Infinity, Error,
    Object, isFinite, ZC_BUILD: 'test'};
  ctx.window = ctx;
  vm.createContext(ctx);
  vm.runInContext(fs.readFileSync(path.join(ROOT, 'web', 'vendor', 'three.min.js'), 'utf8'), ctx);
  if(!ctx.THREE) throw new Error('THREE did not load from web/vendor/three.min.js');
  const qp = /const QP = (\d+);/.exec(src);
  if(!qp) throw new Error('QP not found in web/geom.js');
  const code = [
    'const QP = ' + qp[1] + ';',
    'const kf = v => Math.round(v*QP);',
    'const keyOf = (x,y,z) => kf(x)+","+kf(y)+","+kf(z);',
    // без ZC_CORE=rust перенесённые функции идут по JS; с ним — ядро на Rust,
    // вокруг него то же, что в фоновом потоке (geomCoreRun, линии и точки)
    ...(RUST ? ['function geomRustOn(){ return true; }', 'const geomCore = __core;', 'let guides = [], anchors = [];',
      ...['geomCoreRun', 'geomCoreCall', 'geomCoreGuides'].filter(n => !names.includes(n)).map(n => extract(src, n))]
      : names.includes('geomRustOn') ? [] : ['function geomRustOn(){ return false; }']),
    ...names.map(n => extract(src, n)),
    'this.keyOf = keyOf;',
    ...names.map(n => 'this.' + n + ' = ' + n + ';')
  ].join('\n');
  if(RUST) ctx.__core = rustCore();
  vm.runInContext(code, ctx, {filename: 'app.js (extracted)'});
  return ctx;
}

// Весь web/geom.js, как в фоновом потоке: текущая сетка — лёгкая подмена
// (mesh, setMeshFromArray), guides и anchors — массивы, ядро на Rust
// загружено. Переключатель — GEOM_RUST (ev('GEOM_RUST = true')).
// ev(code) — выполнить код в этом окружении
function loadGeom(){
  const ctx = {console, Math, Float32Array, Float64Array, Uint8Array, Uint16Array, Uint32Array, Int32Array,
    ArrayBuffer, DataView, Map, Set, Array, Number, JSON, Infinity, Error, Object, isFinite, WebAssembly};
  ctx.window = ctx;
  vm.createContext(ctx);
  vm.runInContext(fs.readFileSync(path.join(ROOT, 'web', 'vendor', 'three.min.js'), 'utf8'), ctx);
  vm.runInContext(fs.readFileSync(GEOM, 'utf8'), ctx, {filename: 'geom.js'});
  ctx.__core = rustCore();
  vm.runInContext(`
    let mesh = null, guides = [], anchors = [];
    function setMeshFromArray(f32){
      const attr = {array: f32, version: 0, set needsUpdate(v){ if(v) this.version++; }};
      mesh = {geometry: {attributes: {position: attr}}};
    }
    geomCore = __core;`, ctx, {filename: 'worker stub'});
  return {ctx, ev: code => vm.runInContext(code, ctx)};
}

module.exports = {loadCore, loadGeom};
