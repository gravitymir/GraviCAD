// Щель объединения (weldFoldVertices, заход 70): две дольки на общем ребре
// навстречу друг другу, их третьи вершины разошлись на 2 мкм — загиб;
// сварка вершин загибов сводит их, чужой треугольник с вершиной в 1 мкм от
// них не трогается. Тот же случай, что weld_fold_vertices_closes_the_slit
// в ядре — числа бит в бит
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const {loadGeom} = require('./load.js');

const G = loadGeom();
test('weld of fold vertices closes the slit', () => {
  const pos = Float32Array.from([
    0,0,0, 1,0,0, 0,1,0,
    0.002,0,0, 0,1,0, 1,0,0,
    5,0,0, 6,0,0, 5,1,0,
    0.001,0,0, 0,0,1, 0,1,1,
  ]);
  assert.equal(G.ctx.foldKinds(pos)[0], 1);
  const r = G.ctx.weldFoldVertices(pos, 0.003);
  assert.ok(r);
  assert.deepEqual(Array.from(r.slice(9, 12)), [0, 0, 0]);
  assert.deepEqual(Array.from(r.slice(0, 9)), Array.from(pos.slice(0, 9)));
  assert.deepEqual(Array.from(r.slice(12)), Array.from(pos.slice(12)));
  assert.equal(G.ctx.weldFoldVertices(r, 0.003), null);
  assert.equal(G.ctx.weldFoldVertices(pos, 0.001), null);
});
