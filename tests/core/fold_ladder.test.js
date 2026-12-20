// Лестница загибов во вкладке (foldLadder): свеча, которую проверка
// отклонила, не должна портить сетку, с которой идут следующие свечи и
// откат. weldVertices правит сетку на месте (pos.set), а лестница отдавала
// ей сам keep — перенос копией final --seed 35 --first 7 выходил из лестницы
// с 1586 рёбрами на трёх гранях, а сервер (ядро сетку не трогает) — целым
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const {loadGeom} = require('./load.js');

test('a rejected candle that edits the mesh in place does not spoil the rollback', () => {
  const G = loadGeom();
  G.ev('GEOM_RUST = false');
  // загиб: два треугольника через общее ребро смотрят навстречу
  const pos = Float32Array.from([0,0,0, 10,0,0, 5,5,0,   10,0,0, 0,0,0, 5,4,0]);
  assert.ok(G.ctx.foldKinds(pos)[0] > 0);
  // все свечи пусты, кроме сварки: она сдвигает вершину на месте и
  // прибавляет загибы — проверка её отклоняет
  G.ev(`for(const f of ['flipFolds', 'repairFoldPairs', 'flipNeedles', 'retileFolds', 'flipFoldNeedles',
                        'weldFoldVertices', 'collapseFoldRidges', 'refanSliverStrips']) globalThis[f] = () => null;
        healCoplanarOverlaps = () => {}; cleanupMesh = () => {};
        weldVertices = () => { const p = mesh.geometry.attributes.position.array; p[6] = 99; return true; };`);
  for(const local of [false, true]){
    G.ctx.__in = pos.slice();
    G.ev('setMeshFromArray(__in); foldLadder(' + local + ')');
    assert.deepEqual(Array.from(G.ev('mesh.geometry.attributes.position.array')), Array.from(pos), local ? 'window' : 'body');
  }
});
