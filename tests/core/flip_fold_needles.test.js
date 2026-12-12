// Вывернутая игла вдоль ребра стыка (flipFoldNeedles, заход 70): вершина A на
// 0.4 мкм за прямой стыка B–C, игла (A B C) смотрит навстречу соседкам по
// грани — 2 загиба; переворот её длинного ребра с треугольником за стыком
// снимает оба. Правильную иглу в той же плоскости свеча не трогает. Тот же
// случай, что folded_needle_on_a_crease_is_flipped в ядре — числа бит в бит
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const {loadGeom} = require('./load.js');

const G = loadGeom();
test('folded needle on a crease is flipped', () => {
  const a = [1,-0.0004,0], b = [0,0,0], c = [2,0,0], f = [1,1,0], w = [1,0,-1];
  const p0 = [10,0,0], p1 = [12,0,0], p2 = [11,0.0004,0], p3 = [11,-1,0];
  const pos = Float32Array.from([[b,a,f],[a,c,f],[a,b,c],[c,b,w],[p0,p1,p2],[p1,p0,p3]].flat(2));
  assert.equal(G.ctx.foldKinds(pos)[0], 2);
  const r = G.ctx.flipFoldNeedles(pos);
  assert.ok(r);
  assert.equal(r.length, 6 * 9);
  assert.equal(G.ctx.foldKinds(r)[0], 0);
  assert.deepEqual(Array.from(r.slice(18, 36)), Array.from(pos.slice(36, 54)));
  assert.equal(G.ctx.flipFoldNeedles(r), null);
  assert.notDeepEqual(Array.from(G.ctx.flipNeedles(pos, 0.01, 1).slice(18, 36)), Array.from(pos.slice(36, 54)));
  // вывод — как у ядра (новые треугольники в конце, в том же порядке)
  assert.deepEqual(Array.from(r.slice(36)), [1,-0.0004,0, 0,0,0, 1,0,-1,  1,-0.0004,0, 1,0,-1, 2,0,0].map(Math.fround));
});
