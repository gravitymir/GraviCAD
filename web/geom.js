// Ядро геометрии GraviCAD: булевы и починка сетки. Тот же код грузят и
// страница (до app.js), и фоновый поток geom-worker.js, поэтому здесь нет
// ни страницы, ни сцены. Функции работают с текущей сеткой через mesh
// (mesh.geometry.attributes.position.array) и заменяют её через
// setMeshFromArray: на странице это настоящая модель из app.js, в потоке —
// лёгкая подмена из geom-worker.js. collapseCollinearVertices читает ещё
// guides и anchors (концы линий и точки не стягиваются) — их тоже даёт
// окружение. Нужен THREE (vendor/three.min.js)

// квантование координат, 0.001 мм: ключ вершины — её координаты в микронах
const QP = 1000;
const kf = v => Math.round(v*QP);
const keyOf = (x,y,z) => kf(x)+','+kf(y)+','+kf(z);

// режим врезки для ядра на Rust: false/true/'outline'/'segment' -> 0..3
const chordMode = w => w === 'segment' ? 3 : (w === 'outline' ? 2 : (w ? 1 : 0));
// Пачка врезок подряд — как цикл splitMeshByChord по отрезкам. С ядром на
// Rust — один вызов: сетка не гоняется туда-обратно и не пересобирается на
// каждой хорде (контур текста — сотни хорд)
function splitMeshByChords(segs, wholeLine){
  if(!segs.length) return;
  if(!geomRustOn()){ for(const [A, B] of segs) splitMeshByChord(A, B, wholeLine); return; }
  const X = geomCore.exports, m = chordMode(wholeLine);
  const sp = X.zc_seg(segs.length * 7);
  const S = new Float64Array(X.memory.buffer, sp, segs.length * 7);
  segs.forEach(([A, B], i) => S.set([A.x, A.y, A.z, B.x, B.y, B.z, m], i * 7));
  const out = geomCoreRun('zc_split_chords', mesh.geometry.attributes.position.array);
  if(out) setMeshFromArray(out);
}
function splitMeshByChord(A, B, wholeLine){
  if(geomRustOn()) return splitMeshByChords([[A, B]], wholeLine); // то же на Rust (core/), бит в бит
  // wholeLine === 'segment' — точный рез строго по отрезку (сегменты круга):
  // без продления за концы и без допусков против осколков
  // точные пороги — только сегментам круга; тексту и прямоугольнику точный
  // рез на веерном дне кармана давал вырожденные осколки и щели
  const exact = wholeLine === 'segment';
  if(wholeLine === 'segment') wholeLine = false;
  // wholeLine === 'outline' — контур букв: режет как true, но прилипает и
  // пропускает рез только в пределах 0.005 мм. При 0.02/0.04 угол буквы
  // садился на точку хорды крышки в 0.02 мм от него, рёбра контура уходили
  // с линии, и заливка протекала (плитка «CLIFFORDS BAR» со скруглёнными
  // углами). Щепки от узкого порога убирает tidySlivers — точки на линиях
  // она не уводит (guideLock)
  const outline = wholeLine === 'outline';
  if(outline) wholeLine = true;
  const posArr = mesh.geometry.attributes.position.array;
  const dir = new THREE.Vector3().subVectors(B, A);
  const chordLen = dir.length();
  if(chordLen < 1e-6) return;
  dir.multiplyScalar(1/chordLen);
  const triCount = posArr.length/9;
  const V = [new THREE.Vector3(), new THREE.Vector3(), new THREE.Vector3()];
  const keyV = v => keyOf(v.x, v.y, v.z);
  const ekey = (a,b) => { const k1=keyV(a), k2=keyV(b); return k1<k2 ? k1+'|'+k2 : k2+'|'+k1; };
  const tOf = P => dir.x*(P.x-A.x) + dir.y*(P.y-A.y) + dir.z*(P.z-A.z);
  const splitTris = new Map(); // triIdx -> [[a,b,c],...] готовые осколки
  const edgeCuts = new Map();  // ключ ребра -> точка реза на нём
  // фаза 1: режем копланарные треугольники вдоль хорды, запоминаем точки на рёбрах
  for(let ti=0; ti<triCount; ti++){
    const o = ti*9;
    for(let k=0;k<3;k++) V[k].fromArray(posArr, o+k*3);
    const n = new THREE.Vector3().crossVectors(
      new THREE.Vector3().subVectors(V[1],V[0]),
      new THREE.Vector3().subVectors(V[2],V[0]));
    const a2 = n.length();
    if(a2 < 1e-9) continue;
    n.multiplyScalar(1/a2);
    if(Math.abs(n.dot(new THREE.Vector3().subVectors(A, V[0]))) > 0.05 ||
       Math.abs(n.dot(new THREE.Vector3().subVectors(B, V[0]))) > 0.05) continue;
    const nl = new THREE.Vector3().crossVectors(n, dir);
    const d = V.map(v => nl.dot(new THREE.Vector3().subVectors(v, A)));
    const EPS = 1e-3;
    const s = d.map(x => x > EPS ? 1 : (x < -EPS ? -1 : 0));
    if(!(s.includes(1) && s.includes(-1))) continue;
    if(wholeLine){
      // сегмент обязан пересекать треугольник (2D в плоскости грани)
      const nA=[Math.abs(n.x),Math.abs(n.y),Math.abs(n.z)];
      const drop = nA[0]>=nA[1]&&nA[0]>=nA[2] ? 0 : (nA[1]>=nA[2] ? 1 : 2);
      const to2p = p => drop===0 ? [p.y,p.z] : (drop===1 ? [p.x,p.z] : [p.x,p.y]);
      const t2 = V.map(to2p), a2 = to2p(A), b2 = to2p(B);
      const orr=(p,q,r)=>(q[0]-p[0])*(r[1]-p[1])-(q[1]-p[1])*(r[0]-p[0]);
      const inTri = p => {
        const s1=orr(t2[0],t2[1],p), s2=orr(t2[1],t2[2],p), s3=orr(t2[2],t2[0],p);
        return (s1>=0&&s2>=0&&s3>=0)||(s1<=0&&s2<=0&&s3<=0);
      };
      let ok = inTri(a2) || inTri(b2);
      if(!ok) for(let e2=0;e2<3;e2++)
        if(segCross2(a2,b2,t2[e2],t2[(e2+1)%3])){ ok=true; break; }
      if(!ok) continue;
    }
    // Замкнутый контур (круг, прямоугольник, текст) режем точно: допуски
    // против микроосколков оставляли вершины в сотых мм от хорды, край
    // области выходил зубчатым — у отверстия появлялись «грани» по 0.2 мм²,
    // а стенка кармана — полоски с лишними рёбрами. Осколки на плоской грани
    // безвредны; одиночной линии допуски оставлены как были
    const SNAP = exact ? 1e-4 : (outline ? 0.005 : 0.02), NEAR = exact ? 1e-4 : (outline ? 0.005 : 0.04);
    // точка реза прилипает только к концам СВОЕГО ребра: прилипание к
    // противоположной вершине тонкого треугольника подворачивало осколок на
    // соседа — наложения ломали булевы (клинья и лишние линии у текста)
    const snapE = (P, i, j) => (P.distanceTo(V[i]) < SNAP ? V[i].clone()
      : (P.distanceTo(V[j]) < SNAP ? V[j].clone() : P));
    const isVert = P => { for(let i=0;i<3;i++) if(P.distanceTo(V[i]) < 1e-6) return i; return -1; };
    // середина линии реза должна лежать внутри отрезка хорды — иначе это
    // продолжение линии за её концом (режет дольки вдоль, до вала)
    const CT = exact ? 1e-4 : 0.05;
    const inChord = (t1,t2) => { const tm=(t1+t2)/2; return tm > -CT && tm < chordLen+CT; };
    // конец хорды внутри треугольника (угол полилинии): обычный рез тут
    // отбрасывается правилом середины и угол остаётся рваным — ставим
    // вершину в конце хорды и дорезаем веером вокруг неё
    if(!wholeLine){
      const nAbs=[Math.abs(n.x),Math.abs(n.y),Math.abs(n.z)];
      const dropAx = nAbs[0]>=nAbs[1]&&nAbs[0]>=nAbs[2] ? 0 : (nAbs[1]>=nAbs[2] ? 1 : 2);
      const to2e = p => dropAx===0 ? [p.y,p.z] : (dropAx===1 ? [p.x,p.z] : [p.x,p.y]);
      const t2 = V.map(to2e);
      const orr2=(p,q,r)=>(q[0]-p[0])*(r[1]-p[1])-(q[1]-p[1])*(r[0]-p[0]);
      const sgnT = Math.sign(orr2(t2[0],t2[1],t2[2])) || 1;
      const inside = p => { // строго внутри: до каждой стороны больше 0.1 мм
        for(let e2=0;e2<3;e2++){
          const a=t2[e2], b=t2[(e2+1)%3];
          const L=Math.hypot(b[0]-a[0],b[1]-a[1])||1;
          if(orr2(a,b,p)*sgnT/L < (exact ? 1e-4 : 0.1)) return false;
        }
        return true;
      };
      // отрезок целиком внутри треугольника (короткий сегмент круга на
      // большой грани): веер вокруг A, затем в том осколке, где лежит B, —
      // веер вокруг B; ребро A-B появляется ровно по отрезку, без продлений
      if(inside(to2e(A)) && inside(to2e(B))){
        const b2 = to2e(B), fan = [];
        for(let e2=0;e2<3;e2++){
          const X = V[e2], Y = V[(e2+1)%3];
          const x2 = to2e(X), y2 = to2e(Y), a2 = to2e(A);
          const inXYA = orr2(x2,y2,b2)*sgnT >= 0 && orr2(y2,a2,b2)*sgnT >= 0 && orr2(a2,x2,b2)*sgnT >= 0;
          if(inXYA) fan.push([X.clone(), Y.clone(), B.clone()], [Y.clone(), A.clone(), B.clone()], [A.clone(), X.clone(), B.clone()]);
          else fan.push([X.clone(), Y.clone(), A.clone()]);
        }
        splitTris.set(ti, fan);
        continue;
      }
      let done = false;
      for(const E of [A, B]){
        if(!inside(to2e(E))) continue;
        // точка входа хорды: пересечение линии с границей внутри отрезка
        const cand = [];
        for(let e2=0;e2<3;e2++){
          const j2=(e2+1)%3;
          if(s[e2]===0){ cand.push({P:V[e2].clone(), edge:-1}); continue; }
          if(s[e2]*s[j2] < 0)
            cand.push({P:new THREE.Vector3().lerpVectors(V[e2],V[j2], d[e2]/(d[e2]-d[j2])), edge:e2});
        }
        const inRange = cand.filter(c=>{ const t=tOf(c.P); return t>-CT && t<chordLen+CT; });
        if(inRange.length !== 1) break;
        const P = inRange[0].edge >= 0 ? snapE(inRange[0].P, inRange[0].edge, (inRange[0].edge+1)%3) : inRange[0].P;
        if(P.distanceTo(E) < (exact ? 1e-4 : 0.1)) break; // хорда едва зацепила треугольник
        const edge = isVert(P) >= 0 ? -1 : inRange[0].edge;
        const fan = [];
        for(let e2=0;e2<3;e2++){
          const X=V[e2], Y=V[(e2+1)%3];
          if(edge === e2)
            fan.push([X.clone(), P.clone(), E.clone()], [P.clone(), Y.clone(), E.clone()]);
          else
            fan.push([X.clone(), Y.clone(), E.clone()]);
        }
        splitTris.set(ti, fan);
        if(edge >= 0) edgeCuts.set(ekey(V[edge], V[(edge+1)%3]), P.clone());
        done = true;
        break;
      }
      if(done) continue;
    }
    const zeroIdx = s.indexOf(0);
    if(zeroIdx >= 0){
      // вершина на линии, две другие по разные стороны
      const a0 = zeroIdx, b0 = (zeroIdx+1)%3, c0 = (zeroIdx+2)%3;
      // рез почти вдоль ребра даёт микроосколки — границей служит само ребро
      if(Math.min(Math.abs(d[b0]), Math.abs(d[c0])) < NEAR) continue;
      const P = snapE(new THREE.Vector3().lerpVectors(V[b0], V[c0], d[b0]/(d[b0]-d[c0])), b0, c0);
      if(isVert(P) >= 0) continue; // рез совпал с существующим ребром
      if(!wholeLine && !inChord(tOf(V[a0]), tOf(P))) continue;
      splitTris.set(ti, [[V[a0].clone(), V[b0].clone(), P], [V[a0].clone(), P.clone(), V[c0].clone()]]);
      edgeCuts.set(ekey(V[b0], V[c0]), P.clone());
    } else {
      let a0 = 0;
      if(s[1] !== s[0] && s[1] !== s[2]) a0 = 1;
      else if(s[2] !== s[0] && s[2] !== s[1]) a0 = 2;
      const b0 = (a0+1)%3, c0 = (a0+2)%3;
      // рез, прижатый к вершине, оставил бы микроосколок
      if(Math.abs(d[a0]) < NEAR) continue;
      const Pab = snapE(new THREE.Vector3().lerpVectors(V[a0], V[b0], d[a0]/(d[a0]-d[b0])), a0, b0);
      const Pca = snapE(new THREE.Vector3().lerpVectors(V[c0], V[a0], d[c0]/(d[c0]-d[a0])), c0, a0);
      if(!wholeLine && !inChord(tOf(Pab), tOf(Pca))) continue;
      const va = isVert(Pab), vb = isVert(Pca);
      if(va >= 0 && vb >= 0) continue; // рез вдоль существующего ребра
      if(va >= 0){ // реальный рез только Pca: линия через вершину va
        if(va === a0) continue; // вырожденный случай
        splitTris.set(ti, [[V[va].clone(), V[c0].clone(), Pca],
                           [V[va].clone(), Pca.clone(), V[a0].clone()]]);
        edgeCuts.set(ekey(V[c0], V[a0]), Pca.clone());
      } else if(vb >= 0){ // реальный рез только Pab
        if(vb === a0) continue;
        splitTris.set(ti, [[V[a0].clone(), Pab, V[vb].clone()],
                           [Pab.clone(), V[b0].clone(), V[vb].clone()]]);
        edgeCuts.set(ekey(V[a0], V[b0]), Pab.clone());
      } else {
        splitTris.set(ti, [[V[a0].clone(), Pab, Pca],
                           [Pab.clone(), V[b0].clone(), V[c0].clone()],
                           [Pab.clone(), V[c0].clone(), Pca.clone()]]);
        edgeCuts.set(ekey(V[a0], V[b0]), Pab.clone());
        edgeCuts.set(ekey(V[c0], V[a0]), Pca.clone());
      }
    }
  }
  if(!splitTris.size) return;
  // фаза 2: собираем меш; у нерезаных соседей делим рёбра с точками реза
  // (иначе остаются Т-стыки — «полоски» ложных граничных рёбер)
  const out = [];
  const pushTri = (a,b,c) => {
    const ar = new THREE.Vector3().crossVectors(
      new THREE.Vector3().subVectors(b,a),
      new THREE.Vector3().subVectors(c,a)).length();
    if(ar < 1e-6) return;
    out.push(a.x,a.y,a.z, b.x,b.y,b.z, c.x,c.y,c.z);
  };
  for(let ti=0; ti<triCount; ti++){
    const o = ti*9;
    if(splitTris.has(ti)){
      for(const st of splitTris.get(ti)) pushTri(st[0], st[1], st[2]);
      continue;
    }
    for(let k=0;k<3;k++) V[k].fromArray(posArr, o+k*3);
    const sub = [[V[0].clone(), V[1].clone(), V[2].clone()]];
    let again = true;
    while(again){
      again = false;
      for(let si=0; si<sub.length && !again; si++){
        const [a,b,c] = sub[si];
        const edges = [[a,b,c],[b,c,a],[c,a,b]]; // [X, Y, противоположная Z]
        for(let e=0; e<3; e++){
          const [X, Y, Z] = edges[e];
          const P = edgeCuts.get(ekey(X, Y));
          if(!P) continue;
          if(P.distanceTo(X)<1e-6 || P.distanceTo(Y)<1e-6) continue;
          sub.splice(si, 1, [X, P.clone(), Z], [P.clone(), Y, Z]);
          again = true;
          break;
        }
      }
    }
    if(sub.length === 1){
      for(let j=0;j<9;j++) out.push(posArr[o+j]);
    } else {
      for(const st of sub) pushTri(st[0], st[1], st[2]);
    }
  }
  // страховка: дубликаты С ОДИНАКОВЫМ обходом выкидываем; противоположные
  // ориентации — разные поверхности (низ грани + стенка), их не трогаем
  const seen = new Set();
  const ded = [];
  for(let i=0;i<out.length;i+=9){
    const k = [keyOf(out[i],out[i+1],out[i+2]), keyOf(out[i+3],out[i+4],out[i+5]),
               keyOf(out[i+6],out[i+7],out[i+8])];
    // циклическая нормализация: старт с минимального ключа, порядок сохраняем
    let m = 0;
    if(k[1] < k[m]) m = 1;
    if(k[2] < k[m]) m = 2;
    const ks = k[m] + '#' + k[(m+1)%3] + '#' + k[(m+2)%3];
    if(seen.has(ks)) continue;
    seen.add(ks);
    for(let j=0;j<9;j++) ded.push(out[i+j]);
  }
  setMeshFromArray(new Float32Array(ded));
}
// пересекаются ли 2D-отрезки ab и cd (строго, касание не считается)
function segCross2(a,b,c,d){
  const o=(p,q,r)=>(q[0]-p[0])*(r[1]-p[1])-(q[1]-p[1])*(r[0]-p[0]);
  const o1=o(a,b,c), o2=o(a,b,d), o3=o(c,d,a), o4=o(c,d,b);
  return ((o1>0)!==(o2>0)) && ((o3>0)!==(o4>0));
}
// контуры дырок: граничные рёбра (у которых один треугольник), развёрнутые
// задом наперёд — тогда залитая по ним грань смотрит наружу
function boundaryLoops(){
  const pos = mesh.geometry.attributes.position.array;
  const seen = new Map();
  for(let t=0;t<pos.length/9;t++){
    for(let e=0;e<3;e++){
      const o1=t*9+e*3, o2=t*9+((e+1)%3)*3;
      const a=new THREE.Vector3().fromArray(pos,o1), b=new THREE.Vector3().fromArray(pos,o2);
      const k1=keyOf(a.x,a.y,a.z), k2=keyOf(b.x,b.y,b.z);
      const ek = k1<k2 ? k1+'|'+k2 : k2+'|'+k1;
      const r = seen.get(ek);
      if(r) r.n++;
      else seen.set(ek, {n:1, a, b, ka:k1, kb:k2});
    }
  }
  const nxt = new Map();
  for(const r of seen.values()) if(r.n===1) nxt.set(r.kb, {from:r.b, kTo:r.ka});
  const loops = [], used = new Set();
  for(const k0 of nxt.keys()){
    if(used.has(k0)) continue;
    const loop = []; let k = k0;
    while(true){
      const e = nxt.get(k);
      if(!e || used.has(k)) { break; }
      used.add(k);
      loop.push(e.from.clone());
      k = e.kTo;
      if(k === k0){ if(loop.length>=3) loops.push(loop); break; }
    }
  }
  return loops;
}
// уборка после выдавливания: вырожденные треугольники и «нулевые пары»
// (совпадающие треугольники противоположной ориентации — внутренние
// перегородки от выдавливания туда-обратно) удаляются
// Иглы после булевой: треугольники со сторонами вроде 0.046 × 2.5 × 2.5.
// Нормаль такой щепки — шум, поэтому её края рисуются лишними рёбрами и
// дробят длинное ребро на куски. Лечение — схлопывание короткого ребра
// (edge collapse, как в mesh decimation): его концы сливаются в один, а два
// треугольника при ребре вырождаются и выпадают. Схлопываем только там, где
// это не рвёт сетку: у концов ребра общих соседей должно быть ровно столько,
// сколько треугольников на ребре (link condition) — иначе получится
// немногообразный стык
// Что линии проекта не дают сдвигать при чистке: конец линии (и точку-якорь)
// — никуда, точку на линии — только в другую точку той же линии.
// canMove(p, q) — можно ли подтянуть вершину p ([x,y,z]) к q
function guideLock(){
  const C = 0.05, ends = new Map(), segs = new Map();
  const ck = (x, y, z) => Math.floor(x / C) + ',' + Math.floor(y / C) + ',' + Math.floor(z / C);
  const put = (m, k, v) => { let l = m.get(k); if(!l) m.set(k, l = []); l.push(v); };
  const gl = typeof guides !== 'undefined' && guides ? guides : [];
  const al = typeof anchors !== 'undefined' && anchors ? anchors : [];
  for(const g of gl){ put(ends, ck(g.a.x, g.a.y, g.a.z), g.a); put(ends, ck(g.b.x, g.b.y, g.b.z), g.b); }
  for(const a of al) put(ends, ck(a.pos.x, a.pos.y, a.pos.z), a.pos);
  if(!ends.size) return {canMove: () => true, endDist: () => Infinity, hasEnds: false};
  // отрезки — в корзины по габариту (короткие рёбра у линий, длинные линии редки)
  const SC = 2, sk = (x, y, z) => Math.floor(x / SC) + ',' + Math.floor(y / SC) + ',' + Math.floor(z / SC);
  for(const g of gl){
    const lo = [Math.min(g.a.x, g.b.x), Math.min(g.a.y, g.b.y), Math.min(g.a.z, g.b.z)].map(v => Math.floor((v - 0.01) / SC));
    const hi = [Math.max(g.a.x, g.b.x), Math.max(g.a.y, g.b.y), Math.max(g.a.z, g.b.z)].map(v => Math.floor((v + 0.01) / SC));
    if((hi[0]-lo[0]+1) * (hi[1]-lo[1]+1) * (hi[2]-lo[2]+1) > 4096) continue; // огромная линия — не держим
    for(let x=lo[0];x<=hi[0];x++) for(let y=lo[1];y<=hi[1];y++) for(let z=lo[2];z<=hi[2];z++) put(segs, x+','+y+','+z, g);
  }
  const TOL = 2e-3;
  // расстояние до ближайшего конца линии (точки-якоря), если оно < TOL; иначе Infinity
  const endDist = p => {
    const x0 = Math.floor((p[0]-TOL)/C), x1 = Math.floor((p[0]+TOL)/C), y0 = Math.floor((p[1]-TOL)/C), y1 = Math.floor((p[1]+TOL)/C),
      z0 = Math.floor((p[2]-TOL)/C), z1 = Math.floor((p[2]+TOL)/C);
    let best = Infinity;
    for(let x=x0;x<=x1;x++) for(let y=y0;y<=y1;y++) for(let z=z0;z<=z1;z++){
      const l = ends.get(x+','+y+','+z);
      if(l) for(const Q of l){ const d = Math.hypot(Q.x-p[0], Q.y-p[1], Q.z-p[2]); if(d < TOL && d < best) best = d; }
    }
    return best;
  };
  const isEnd = p => endDist(p) < TOL;
  const dSeg = (g, p) => {
    const dx = g.b.x-g.a.x, dy = g.b.y-g.a.y, dz = g.b.z-g.a.z, L2 = dx*dx + dy*dy + dz*dz;
    const t = L2 > 1e-18 ? Math.max(0, Math.min(1, ((p[0]-g.a.x)*dx + (p[1]-g.a.y)*dy + (p[2]-g.a.z)*dz) / L2)) : 0;
    return Math.hypot(g.a.x + dx*t - p[0], g.a.y + dy*t - p[1], g.a.z + dz*t - p[2]);
  };
  return {canMove(p, q){
    if(isEnd(p)) return false;
    const l = segs.get(sk(p[0], p[1], p[2]));
    if(l) for(const g of l) if(dSeg(g, p) < TOL && dSeg(g, q) >= TOL) return false;
    return true;
  }, endDist, hasEnds: true};
}
function collapseShortEdges(pos, maxLen = 0.05, maxPasses = 6, maxDV = 0.02){
  const K = (x, y, z) => keyOf(x, y, z);
  const lock = guideLock();
  let cur = pos;
  for(let pass = 0; pass < maxPasses; pass++){
    const nT = cur.length / 9;
    const keyAt = new Array(nT * 3), P = new Map();     // ключ -> точка
    for(let t = 0; t < nT; t++) for(let j = 0; j < 3; j++){
      const o = t*9 + j*3, k = K(cur[o], cur[o+1], cur[o+2]);
      keyAt[t*3 + j] = k;
      if(!P.has(k)) P.set(k, [cur[o], cur[o+1], cur[o+2]]);
    }
    // соседи вершины и треугольники ребра
    const nb = new Map(), edges = new Map();
    const add = (m, k, v) => { let s = m.get(k); if(!s) m.set(k, s = new Set()); s.add(v); };
    for(let t = 0; t < nT; t++) for(let e = 0; e < 3; e++){
      const a = keyAt[t*3 + e], b = keyAt[t*3 + (e+1)%3];
      if(a === b) continue;
      add(nb, a, b); add(nb, b, a);
      const ek = a < b ? a+'|'+b : b+'|'+a;
      add(edges, ek, t);
    }
    // треугольники при вершине — по ним считаем, на сколько сдвинется объём
    const triAt = new Map();
    for(let t = 0; t < nT; t++) for(let j = 0; j < 3; j++) add(triAt, keyAt[t*3 + j], t);
    const det = (p, q, r) => p[0]*(q[1]*r[2] - q[2]*r[1]) - p[1]*(q[0]*r[2] - q[2]*r[0]) + p[2]*(q[0]*r[1] - q[1]*r[0]);
    // объём, который уедет, если вершину A подтянуть к B (треугольники,
    // где A есть, а B нет — остальные вырождаются и выпадают)
    const moveVol = (a, b) => {
      const pa = P.get(a), pb = P.get(b);
      let dv = 0;
      for(const t of triAt.get(a) || []){
        const k = [keyAt[t*3], keyAt[t*3+1], keyAt[t*3+2]];
        // треугольники с обоими концами тоже считаем: после схлопывания у них
        // две вершины совпадают и объём обнуляется — формула это и даёт
        const i = k.indexOf(a), q = P.get(k[(i+1)%3]), r = P.get(k[(i+2)%3]);
        dv += (det(pb, q, r) - det(pa, q, r)) / 6;
      }
      return Math.abs(dv);
    };
    // Стягивание A → B не должно выворачивать уцелевшие треугольники при A:
    // у длинного узкого соседа (стенка Shell 1 × 69 мм) высота меньше
    // сдвига, и без проверки он переворачивался — плоский лоскут поверх
    // соседа (folded_edges), сетка замкнута и объём тот же, поэтому прежние
    // проверки tidySlivers его не видели. Сравниваем нормали до и после
    const collapseFlips = (a, b) => {
      const pa = P.get(a), pb = P.get(b);
      for(const t of triAt.get(a) || []){
        const k = [keyAt[t*3], keyAt[t*3+1], keyAt[t*3+2]];
        if(k.includes(b)) continue;                  // выродится и выпадет
        const i = k.indexOf(a), q = P.get(k[(i+1)%3]), r = P.get(k[(i+2)%3]);
        const nrm = (p0) => {
          const u = [q[0]-p0[0], q[1]-p0[1], q[2]-p0[2]], v = [r[0]-p0[0], r[1]-p0[1], r[2]-p0[2]];
          return [u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]];
        };
        const n0 = nrm(pa), n1 = nrm(pb);
        const l0 = Math.hypot(...n0), l1 = Math.hypot(...n1);
        if(l0 < 2e-4) continue;                      // сам щепка (площадь < 1e-4 мм²) — её и убираем
        if(l1 < 1e-12) return true;                  // станет вырожденным, но не выпадет — Т-стык
        if((n0[0]*n1[0] + n0[1]*n1[1] + n0[2]*n1[2]) / (l0 * l1) < 0.5) return true;
        // форма не должна меняться: сдвиг A → B обязан лежать в плоскости
        // каждого треугольника при A (внутри плоской грани или вдоль прямого
        // излома). Порог объёма (maxDV) этого не ловил: вершину на стыке
        // цилиндра и конуса стягивало к соседней, излом становился ломаным,
        // и в редакторе вылезали отрезки на две грани (4.5 мм на Ø91.5)
        const off = ((pb[0]-pa[0])*n0[0] + (pb[1]-pa[1])*n0[1] + (pb[2]-pa[2])*n0[2]) / l0;
        if(Math.abs(off) > 0.002) return true;
      }
      return false;
    };
    // короткие рёбра по возрастанию длины; тянем ту вершину, от которой тело
    // почти не меняется (лишнюю точку на ребре — к углу, а не наоборот)
    const cand = [];
    for(const [ek, ts] of edges){
      const [a, b] = ek.split('|'), pa = P.get(a), pb = P.get(b);
      const L = Math.hypot(pa[0]-pb[0], pa[1]-pb[1], pa[2]-pb[2]);
      if(L > maxLen) continue;
      const va = moveVol(a, b), vb = moveVol(b, a);
      // линии держат свои точки: угол буквы (конец линии) не двигаем, точку
      // на линии — только вдоль неё. Иначе угол уезжал к соседней точке
      // хорды в 0.07 мм, отрезок контура оставался без ребра, и заливка
      // протекала из «R» на всю плитку
      const okA = lock.canMove(pa, pb) && va <= maxDV, okB = lock.canMove(pb, pa) && vb <= maxDV;
      if(!okA && !okB) continue; // тонкая деталь (у неё сотни мм³) или обе точки держит линия
      const keepB = okA && (!okB || va <= vb);
      cand.push({a: keepB ? a : b, b: keepB ? b : a, L, ts});
    }
    if(!cand.length) break;
    cand.sort((x, y) => x.L - y.L);
    const map = new Map(), touched = new Set();
    for(const {a, b, ts} of cand){
      if(touched.has(a) || touched.has(b)) continue;
      // общие соседи = вершины напротив ребра, по одной на треугольник
      const na = nb.get(a), nbb = nb.get(b);
      let common = 0;
      for(const k of na) if(nbb.has(k)) common++;
      if(common !== ts.size) continue;              // иначе рвём сетку
      if(collapseFlips(a, b)) continue;             // иначе выворачиваем соседа
      map.set(a, b);
      touched.add(a); touched.add(b);
      for(const k of na) touched.add(k);
      for(const k of nbb) touched.add(k);
    }
    if(!map.size) break;
    const out = [];
    for(let t = 0; t < nT; t++){
      const k = [0, 1, 2].map(j => { const kk = keyAt[t*3 + j]; return map.get(kk) || kk; });
      if(k[0] === k[1] || k[1] === k[2] || k[0] === k[2]) continue; // выродился — выпал
      for(let j = 0; j < 3; j++){
        const p = P.get(k[j]);
        out.push(p[0], p[1], p[2]);
      }
    }
    cur = new Float32Array(out);
  }
  return cur;
}
// чистка после булевой: схлопываем микрорёбра, но откатываемся, если сетка
// перестала быть замкнутой или объём поплыл
// Щепка без короткой стороны — длинный узкий треугольник (5.5 × 0.004 мм),
// вершина которого лежит почти на его длинной стороне (Т-стык от булевой).
// Схлопывание коротких рёбер её не берёт, поэтому длинная сторона
// переворачивается (edge flip): щепка и сосед за длинной стороной (a b v) +
// (b a w) становятся (v a w) + (v w b). Вершина v лежит почти на ab, так что
// новые треугольники — почти в плоскости соседа: объём меняется на площадь ×
// высоту щепки (тысячные мм³). Переворот разрешён, если v проецируется внутрь
// ab, ребра v–w ещё нет (сетка остаётся многообразной), новые треугольники
// смотрят туда же, куда сосед, и оба толще щепки. За проход каждая вершина
// участвует в одном перевороте; проходы — пока есть что переворачивать
// only — флаги треугольников pos: на первом проходе кандидаты только из них
function flipNeedles(pos, hMax = 0.01, maxPasses = 12, only = null){
  // то же на Rust (core/), бит в бит; нечего переворачивать — тот же массив, как ниже
  if(only === null && geomRustOn()) return geomCoreRun('zc_flip_needles', pos, [hMax, maxPasses]) || pos;
  let cur = pos;
  for(let pass = 0; pass < maxPasses; pass++){
    const nT = cur.length / 9, P = new Map(), T = new Array(nT);
    for(let t = 0; t < nT; t++){
      T[t] = [0, 1, 2].map(j => {
        const o = t*9 + j*3, k = keyOf(cur[o], cur[o+1], cur[o+2]);
        if(!P.has(k)) P.set(k, new THREE.Vector3(cur[o], cur[o+1], cur[o+2]));
        return k;
      });
    }
    const E = new Map();                       // направленное ребро a>b -> треугольник
    T.forEach((k, t) => { for(let j = 0; j < 3; j++) E.set(k[j] + '>' + k[(j+1)%3], t); });
    const cross = (a, b, c) => new THREE.Vector3().subVectors(P.get(b), P.get(a))
      .cross(new THREE.Vector3().subVectors(P.get(c), P.get(a)));
    const longest = k => {
      let best = null;
      for(let j = 0; j < 3; j++){
        const a = k[j], b = k[(j+1)%3], L = P.get(a).distanceTo(P.get(b));
        if(!best || L > best.L) best = {a, b, v: k[(j+2)%3], L};
      }
      best.h = cross(best.a, best.b, best.v).length() / best.L;
      return best;
    };
    const cand = [];
    T.forEach((k, t) => {
      if(only && pass === 0 && !only[t]) return;
      if(k[0] === k[1] || k[1] === k[2] || k[0] === k[2]) return;
      const c = longest(k);
      if(c.h < hMax) cand.push(Object.assign(c, {t}));
    });
    if(!cand.length) break;
    cand.sort((x, y) => x.h - y.h);
    const gone = new Set(), busy = new Set(), add = [];
    for(const c of cand){
      if(gone.has(c.t) || busy.has(c.a) || busy.has(c.b) || busy.has(c.v)) continue;
      const A = P.get(c.a), ab = new THREE.Vector3().subVectors(P.get(c.b), A);
      const s = new THREE.Vector3().subVectors(P.get(c.v), A).dot(ab) / ab.lengthSq();
      if(!(s > 1e-4 && s < 1 - 1e-4)) continue;
      const u = E.get(c.b + '>' + c.a);
      if(u === undefined || gone.has(u)) continue;
      const w = T[u].find(x => x !== c.a && x !== c.b);
      if(!w || w === c.v || busy.has(w) || E.has(c.v + '>' + w) || E.has(w + '>' + c.v)) continue;
      const nu = cross(c.b, c.a, w);
      if(nu.lengthSq() < 1e-18) continue;
      if(cross(c.v, c.a, w).dot(nu) <= 0 || cross(c.v, w, c.b).dot(nu) <= 0) continue;
      if(Math.min(longest([c.v, c.a, w]).h, longest([c.v, w, c.b]).h) <= c.h) continue;
      gone.add(c.t); gone.add(u);
      for(const x of [c.a, c.b, c.v, w]) busy.add(x);
      add.push([c.v, c.a, w], [c.v, w, c.b]);
    }
    if(!add.length) break;
    const out = new Float32Array((nT - gone.size + add.length) * 9);
    let o = 0;
    const put = k => { for(const kk of k){ const p = P.get(kk); out[o++] = p.x; out[o++] = p.y; out[o++] = p.z; } };
    T.forEach((k, t) => { if(!gone.has(t)) put(k); });
    for(const k of add) put(k);
    cur = out;
  }
  return cur;
}
// flipFoldNeedles — восьмая свеча лестницы (заход 70): переворот длинного
// ребра только у игл (высота < 0.01 мм), которые сами входят в пару загиба,
// один проход. Вершина на ребре стыка двух граней, округлённая до сетки
// 0.001 мм, выходит за прямую стыка на доли микрона, и игла вдоль стыка
// выворачивается навстречу соседу (final --seed 16 --first 11). null —
// нечего переворачивать. Бит в бит с flip_fold_needles
function flipFoldNeedles(pos){
  if(geomRustOn()) return geomCoreRun('zc_flip_fold_needles', pos); // то же на Rust (core/), бит в бит
  const only = foldTris(pos);
  if(!only.some(x => x)) return null;
  const r = flipNeedles(pos, 0.01, 1, only);
  return r === pos ? null : r;
}
// Сварка только вершин загнутых треугольников (foldTris): вершина уходит
// в первую (по порядку треугольников) вершину загибов, отстоящую не дальше
// eps по каждой оси, — во всей сетке. Остальные вершины не двигаются (в
// отличие от weldVertices). Лечит «щель» объединения: копия прошла в 0.5–2
// мкм от старых вершин, и между почти совпавшими парами осталась двойная
// плёнка (зеркало final --seed 5 --first 9). null — загибов нет или ничего
// не сварилось. Бит в бит с weld_fold_vertices (core/src/collinear.rs)
function weldFoldVertices(pos, eps){
  if(geomRustOn()) return geomCoreRun('zc_weld_fold_vertices', pos, eps); // то же на Rust (core/), бит в бит
  const only = foldTris(pos);
  const f = Float32Array.from(pos), bits = new Uint32Array(f.buffer);
  const key = o => bits[o] + ',' + bits[o+1] + ',' + bits[o+2];
  const reps = [], map = new Map();
  for(let t=0; t<only.length; t++){
    if(!only[t]) continue;
    for(let j=0;j<3;j++){
      const o = t*9 + j*3, k = key(o);
      if(map.has(k)) continue;
      const v = [f[o], f[o+1], f[o+2]];
      const r = reps.find(r => Math.abs(r[0] - v[0]) <= eps && Math.abs(r[1] - v[1]) <= eps && Math.abs(r[2] - v[2]) <= eps);
      if(r) map.set(k, r); else { reps.push(v); map.set(k, v); }
    }
  }
  const out = Float32Array.from(f), ob = new Uint32Array(out.buffer);
  const rb = new Float32Array(3), rbb = new Uint32Array(rb.buffer);
  let changed = false;
  for(let o=0; o + 2 < out.length; o+=3){
    const r = map.get(key(o));
    if(!r) continue;
    rb[0] = r[0]; rb[1] = r[1]; rb[2] = r[2];
    if(rbb[0] !== ob[o] || rbb[1] !== ob[o+1] || rbb[2] !== ob[o+2]){
      ob[o] = rbb[0]; ob[o+1] = rbb[1]; ob[o+2] = rbb[2];
      changed = true;
    }
  }
  return changed ? out : null;
}
// Стягивание кромки загиба (одиннадцатая свеча). Кончик честного лезвия
// (клин исходной модели ~5.5°), торчащий из-под копии на 20 мкм: вершины его
// кромки — на сетке 0.001 мм через каждые 12 мкм, и узкие треугольники у
// кромки от округления перекошены на градусы — пара меряется раствором
// меньше 3° и считается загибом (копия копии final --seed 35 --first 7).
// Ребро пары стягивается в точку: сперва сама кромка, потом короткие (до
// 0.02 мм) рёбра пары — от короткого к длинному (игла на стыке граней
// x = −1.476 там же). Берётся, только если общие соседи концов ребра — ровно
// третьи вершины двух его треугольников и ни один перенесённый треугольник
// не вырождается и не меняет сторону. Вершины в одном проходе не трогаются
// дважды. null — нечего стягивать. Бит в бит с collapse_fold_ridges
// (core/src/collinear.rs)
function collapseFoldRidges(pos){
  if(geomRustOn()) return geomCoreRun('zc_collapse_fold_ridges', pos); // то же на Rust (core/), бит в бит
  const only = foldTris(pos);
  const nt = pos.length / 9;
  const ids = new Map(), p = [], tris = new Array(nt);
  for(let t=0; t<nt; t++){
    const k = [0, 0, 0];
    for(let j=0;j<3;j++){
      const o = t*9 + j*3, key = keyOf(pos[o], pos[o+1], pos[o+2]);
      let i = ids.get(key);
      if(i === undefined){ i = p.length; ids.set(key, i); p.push([pos[o], pos[o+1], pos[o+2]]); }
      k[j] = i;
    }
    tris[t] = k;
  }
  const nv = p.length;
  const sub = (a, b) => [a[0]-b[0], a[1]-b[1], a[2]-b[2]];
  const cross = (a, b) => [a[1]*b[2] - a[2]*b[1], a[2]*b[0] - a[0]*b[2], a[0]*b[1] - a[1]*b[0]];
  const dot = (a, b) => a[0]*b[0] + a[1]*b[1] + a[2]*b[2];
  const len = a => Math.sqrt(a[0]*a[0] + a[1]*a[1] + a[2]*a[2]);
  const nrm = k => cross(sub(p[k[1]], p[k[0]]), sub(p[k[2]], p[k[0]]));
  const de = new Map(), vt = Array.from({length: nv}, () => []);
  const ek = (a, b) => a * nv + b;
  for(let t=0; t<nt; t++){
    const k = tris[t];
    for(let j=0;j<3;j++){ de.set(ek(k[j], k[(j+1)%3]), t); vt[k[j]].push(t); }
  }
  const nbr = v => {
    const s = [];
    for(const t of vt[v]) for(const x of tris[t]) if(x !== v && !s.includes(x)) s.push(x);
    return s;
  };
  const busy = new Array(nv).fill(false), gone = new Array(nt).fill(false);
  const remap = new Map();
  for(let t=0; t<nt; t++){
    if(!only[t] || gone[t]) continue;
    const k = tris[t];
    if(k[0] === k[1] || k[1] === k[2] || k[0] === k[2]) continue;
    for(let j=0;j<3;j++){
      const a = k[j], b = k[(j+1)%3], r1 = k[(j+2)%3];
      const u = de.get(ek(b, a));
      if(u === undefined || u === t || !only[u] || gone[u]) continue;
      const r2 = tris[u].find(x => x !== a && x !== b);
      if(r2 === undefined) continue;
      const na = nrm(k), nb = nrm(tris[u]), la = len(na), lb = len(nb);
      if(la < 1e-18 || lb < 1e-18 || dot(na, nb) / (la * lb) >= -0.98) continue;
      if([a, b, r1, r2].some(x => busy[x])) continue;
      // рёбра-кандидаты: кромка, потом короткие рёбра пары
      // кромка — не длиннее 0.5 мм (как collapse_fold_ridges)
      const cand = len(sub(p[a], p[b])) <= 0.5 ? [[a, b]] : [], short = [];
      for(const kk of [k, tris[u]]) for(let i=0;i<3;i++){
        const x = kk[i], y = kk[(i+1)%3];
        if((x === a && y === b) || (x === b && y === a)) continue;
        const l = len(sub(p[x], p[y]));
        if(l <= 0.02) short.push([l, x, y]);
      }
      short.sort((s, q) => s[0] - q[0]);
      for(const s of short) cand.push([s[1], s[2]]);
      let pick = null;
      for(const [x, y] of cand){
        const t1 = de.get(ek(x, y)), t2 = de.get(ek(y, x));
        if(t1 === undefined || t2 === undefined) continue;
        if(t1 === t2 || gone[t1] || gone[t2]) continue;
        const w1 = tris[t1].find(z => z !== x && z !== y), w2 = tris[t2].find(z => z !== x && z !== y);
        if(w1 === undefined || w2 === undefined) continue;
        if(w1 === w2 || [x, y, w1, w2].some(z => busy[z])) continue;
        const sx = nbr(x), sy = nbr(y);
        const common = sx.filter(z => sy.includes(z));
        if(common.length !== 2 || !common.includes(w1) || !common.includes(w2)) continue;
        for(const [from, to] of [[x, y], [y, x]]){
          let ok = true;
          for(const s of vt[from]){
            if(s === t1 || s === t2) continue;
            const o = tris[s];
            if(o.includes(to)){ ok = false; break; }
            const m = o.map(z => z === from ? to : z);
            const n0 = nrm(o), n1 = nrm(m);
            if(len(n1) < 1e-12 || dot(n0, n1) <= 0){ ok = false; break; }
          }
          if(ok){ pick = [from, to, t1, t2]; break; }
        }
        if(pick) break;
      }
      if(!pick) continue;
      const [from, to, t1, t2] = pick;
      gone[t1] = true; gone[t2] = true;
      for(const s of vt[from]) for(const x of tris[s]) busy[x] = true;
      for(const s of vt[to]) for(const x of tris[s]) busy[x] = true;
      remap.set(from, to);
      break;
    }
  }
  if(!remap.size) return null;
  const out = [];
  for(let t=0; t<nt; t++){
    if(gone[t]) continue;
    for(const x of tris[t]){ const y = remap.has(x) ? remap.get(x) : x; out.push(p[y][0], p[y][1], p[y][2]); }
  }
  return new Float32Array(out);
}
// Разрезка полосы игл (двенадцатая свеча). Острое ребро стенки: с одной
// стороны вдоль него цепочка вершин, с другой — одно длинное ребро
// треугольника T, а щель между ними забита иглами нулевой площади. Одна
// вершина цепочки отошла от прямой на 2 мкм — две иглы вывернулись
// (зеркало с Join на FINAL, final --seed 37 --first 19). Полоса игл
// (связная по рёбрам, высота меньше 0.005 мм, длина до 2 мм) вынимается
// вместе с T, а многоугольник «цепочка + третья вершина T» режется по ушам
// в плоскости T. null — нечего резать. Бит в бит с refan_sliver_strips
// (core/src/collinear.rs)
function refanSliverStrips(pos){
  if(geomRustOn()) return geomCoreRun('zc_refan_sliver_strips', pos); // то же на Rust (core/), бит в бит
  const only = foldTris(pos);
  const nt = pos.length / 9;
  const ids = new Map(), p = [], tris = new Array(nt);
  for(let t=0; t<nt; t++){
    const k = [0, 0, 0];
    for(let j=0;j<3;j++){
      const o = t*9 + j*3, key = keyOf(pos[o], pos[o+1], pos[o+2]);
      let i = ids.get(key);
      if(i === undefined){ i = p.length; ids.set(key, i); p.push([pos[o], pos[o+1], pos[o+2]]); }
      k[j] = i;
    }
    tris[t] = k;
  }
  const nv = p.length;
  const sub = (a, b) => [a[0]-b[0], a[1]-b[1], a[2]-b[2]];
  const cross = (a, b) => [a[1]*b[2] - a[2]*b[1], a[2]*b[0] - a[0]*b[2], a[0]*b[1] - a[1]*b[0]];
  const dot = (a, b) => a[0]*b[0] + a[1]*b[1] + a[2]*b[2];
  const len = a => Math.sqrt(a[0]*a[0] + a[1]*a[1] + a[2]*a[2]);
  const dist = (a, b) => len(sub(a, b));
  const nrm = k => cross(sub(p[k[1]], p[k[0]]), sub(p[k[2]], p[k[0]]));
  const de = new Map(), vt = Array.from({length: nv}, () => []);
  const ek = (a, b) => a * nv + b;
  for(let t=0; t<nt; t++){
    const k = tris[t];
    for(let j=0;j<3;j++){ de.set(ek(k[j], k[(j+1)%3]), t); vt[k[j]].push(t); }
  }
  // игла: высота к длинной стороне меньше 0.005 мм, длинная сторона до 2 мм
  const thin = t => {
    const k = tris[t];
    if(k[0] === k[1] || k[1] === k[2] || k[0] === k[2]) return false;
    const l = Math.max(Math.max(dist(p[k[0]], p[k[1]]), dist(p[k[1]], p[k[2]])), dist(p[k[2]], p[k[0]]));
    return l > 0 && l <= 2 && len(nrm(k)) / l < 0.005;
  };
  const busy = new Array(nv).fill(false), gone = new Array(nt).fill(false);
  const add = [];
  for(let t0=0; t0<nt; t0++){
    if(!only[t0] || gone[t0] || !thin(t0) || tris[t0].some(x => busy[x])) continue;
    // полоса игл от t0 по общим рёбрам
    const reg = [t0];
    let big = false;
    for(let i=0; i<reg.length && !big; i++){
      const k = tris[reg[i]];
      for(let j=0;j<3;j++){
        const s = de.get(ek(k[(j+1)%3], k[j]));
        if(s === undefined || gone[s] || reg.includes(s) || !thin(s)) continue;
        reg.push(s);
        if(reg.length > 64){ big = true; break; }
      }
    }
    if(big || reg.length < 2) continue;
    // край полосы — рёбра, чей обратный не в полосе
    const bd = [];
    let bad = false;
    for(const r of reg){
      const k = tris[r];
      for(let j=0;j<3;j++){
        const x = k[j], y = k[(j+1)%3], s = de.get(ek(y, x));
        if(s === undefined) bad = true;
        else if(!reg.includes(s)) bd.push([x, y]);
      }
    }
    if(bad || bd.length < 3) continue;
    // простая петля
    const lp = [bd[0][0]];
    let cur = bd[0][1];
    while(cur !== lp[0]){
      if(lp.includes(cur) || lp.length > bd.length){ bad = true; break; }
      lp.push(cur);
      const nx = bd.filter(e => e[0] === cur).map(e => e[1]);
      if(nx.length !== 1){ bad = true; break; }
      cur = nx[0];
    }
    if(bad || lp.length !== bd.length) continue;
    const m = lp.length;
    // концы — самая далёкая пара; все вершины петли — у прямой между ними
    let ia = 0, ib = 0, dm = -1;
    for(let a=0; a<m; a++) for(let b=a+1; b<m; b++){
      const d = dist(p[lp[a]], p[lp[b]]);
      if(d > dm){ ia = a; ib = b; dm = d; }
    }
    const pa = p[lp[ia]], ab = sub(p[lp[ib]], pa);
    if(lp.some(x => len(cross(ab, sub(p[x], pa))) / dm > 0.005)) continue;
    // одна сторона — одно ребро (u → v по полосе), другая — цепочка v → … → u
    let u, v, chain;
    if((ia + 1) % m === ib){ u = lp[ia]; v = lp[ib]; chain = []; for(let q=0; q<m; q++) chain.push(lp[(ib + q) % m]); }
    else if((ib + 1) % m === ia){ u = lp[ib]; v = lp[ia]; chain = []; for(let q=0; q<m; q++) chain.push(lp[(ia + q) % m]); }
    else continue;
    const tt = de.get(ek(v, u));
    if(tt === undefined || gone[tt] || reg.includes(tt)) continue;
    const w = tris[tt].find(z => z !== u && z !== v);
    if(w === undefined || chain.includes(w) || busy[w]) continue;
    // вершины внутри полосы — только в полосе
    let ok = true;
    for(const r of reg) for(const x of tris[r]) if(!lp.includes(x) && vt[x].some(s => !reg.includes(s))) ok = false;
    if(!ok || lp.some(x => busy[x])) continue;
    // многоугольник v → цепочка → u → w в плоскости T режется по ушам
    const n0 = nrm(tris[tt]);
    const e1r = sub(p[u], p[v]), e1 = [e1r[0] / dm, e1r[1] / dm, e1r[2] / dm];
    const e2r = cross(n0, e1), l2 = len(e2r);
    if(l2 < 1e-18) continue;
    const e2 = [e2r[0] / l2, e2r[1] / l2, e2r[2] / l2];
    const poly = chain.slice(); poly.push(w);
    const o = p[v];
    const uv = poly.map(x => { const d = sub(p[x], o); return [dot(d, e1), dot(d, e2)]; });
    const idx = poly.map((_, q) => q), fan = [];
    const ar = (a, b, c) => (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    while(idx.length > 3 && ok){
      const n = idx.length;
      let cut = -1;
      for(let q=0; q<n; q++){
        const a = idx[(q + n - 1) % n], b = idx[q], c = idx[(q + 1) % n];
        if(ar(uv[a], uv[b], uv[c]) <= 0) continue;
        const inside = idx.some(z => z !== a && z !== b && z !== c && ar(uv[a], uv[b], uv[z]) >= 0 && ar(uv[b], uv[c], uv[z]) >= 0 && ar(uv[c], uv[a], uv[z]) >= 0);
        if(!inside){ cut = q; break; }
      }
      if(cut < 0) ok = false;
      else { fan.push([poly[idx[(cut + n - 1) % n]], poly[idx[cut]], poly[idx[(cut + 1) % n]]]); idx.splice(cut, 1); }
    }
    if(ok) fan.push([poly[idx[0]], poly[idx[1]], poly[idx[2]]]);
    // новые рёбра (не по краю многоугольника) — не заняты снаружи; новые
    // треугольники не вырождены и смотрят как T
    const np = poly.length;
    const rim = (x, y) => { for(let q=0; q<np; q++){ const a = poly[q], b = poly[(q + 1) % np]; if((a === x && b === y) || (a === y && b === x)) return true; } return false; };
    const taken = (x, y) => { const s = de.get(ek(x, y)); return s !== undefined && s !== tt && !reg.includes(s); };
    for(const f of fan){
      if(!ok) break;
      const n = nrm(f);
      if(len(n) < 1e-12 || dot(n, n0) <= 0) ok = false;
      for(let j=0;j<3;j++){
        const x = f[j], y = f[(j+1)%3];
        if(!rim(x, y) && (taken(x, y) || taken(y, x))) ok = false;
      }
    }
    if(!ok) continue;
    for(const r of reg) gone[r] = true;
    gone[tt] = true;
    for(const x of lp) busy[x] = true;
    busy[w] = true;
    for(const f of fan) add.push(f);
  }
  if(!add.length) return null;
  const out = [];
  for(let t=0; t<nt; t++){
    if(gone[t]) continue;
    for(const x of tris[t]) out.push(p[x][0], p[x][1], p[x][2]);
  }
  for(const k of add) for(const x of k) out.push(p[x][0], p[x][1], p[x][2]);
  return new Float32Array(out);
}
// Ребро в 1 мкм, которое не схлопнуть: у его концов есть «третий общий сосед»,
// и схлопывание отклоняется как опасное (порвало бы сетку). Но такое ребро
// короче шага ключа вершин (0.001 мм) — концы просто свариваются, а
// выродившиеся и задвоившиеся треугольники выпадают. Союз-поиск: микрорёбра
// могут идти цепочкой
// lock (guideLock): конец линии не уходит — к нему переезжает соседняя точка.
// Замок выбирает только направление, ребро сваривается всегда (иначе
// микрорёбра давали рёбра на три грани). Заперты обе (кучка точек в 0.002 мм
// от одного угла — текст 8 мм) — остаётся та, что ближе к концу линии, при
// равенстве — b. Без замка — корень a к b.
// Угол засечки «I» (16 мм на плитке) сваривался с точкой хорды на стволе в
// 0.007 мм и уезжал с линии. Бит в бит с ядром (weld_tiny_edges_locked)
function weldTinyEdges(pos, maxLen = 0.01, lock = null){
  const nT = pos.length / 9, keyAt = new Array(nT * 3), P = new Map();
  for(let t = 0; t < nT; t++) for(let j = 0; j < 3; j++){
    const o = t*9 + j*3, k = keyOf(pos[o], pos[o+1], pos[o+2]);
    keyAt[t*3 + j] = k;
    if(!P.has(k)) P.set(k, [pos[o], pos[o+1], pos[o+2]]);
  }
  const par = new Map();
  const find = k => { while(par.get(k) !== k){ par.set(k, par.get(par.get(k))); k = par.get(k); } return k; };
  for(const k of P.keys()) par.set(k, k);
  // звезда вершины и изменение объёма (×6), если её перенести в q
  const star = new Map();
  for(let t = 0; t < nT; t++) for(let j = 0; j < 3; j++){ const k = keyAt[t*3 + j]; const l = star.get(k); if(l) l.push(t); else star.set(k, [t]); }
  const det = (p, q, r) => p[0] * (q[1] * r[2] - q[2] * r[1]) - p[1] * (q[0] * r[2] - q[2] * r[0]) + p[2] * (q[0] * r[1] - q[1] * r[0]);
  const starDv = (k, q) => {
    let dv = 0;
    for(const t of star.get(k) || []){
      const p0 = P.get(keyAt[t*3]), p1 = P.get(keyAt[t*3+1]), p2 = P.get(keyAt[t*3+2]);
      const r = (j, p) => keyAt[t*3 + j] === k ? q : p;
      dv += det(r(0, p0), r(1, p1), r(2, p2)) - det(p0, p1, p2);
    }
    return dv;
  };
  // двигать ту, чей перенос меньше меняет объём: точка на хорде дуги уходит
  // вдоль хорды в вершину дуги, а не вершина дуги — с дуги (торец
  // скругления полки: −0.26 мм³). Почти равно — как прежде, a к b. Бит в бит с ядром
  const keepAByVolume = (ra, rb) => Math.abs(starDv(rb, P.get(ra))) + 1e-9 < Math.abs(starDv(ra, P.get(rb)));
  let welds = 0;
  for(let t = 0; t < nT; t++) for(let e = 0; e < 3; e++){
    const a = keyAt[t*3 + e], b = keyAt[t*3 + (e+1)%3];
    if(a === b) continue;
    const pa = P.get(a), pb = P.get(b);
    if(Math.hypot(pa[0]-pb[0], pa[1]-pb[1], pa[2]-pb[2]) > maxLen) continue;
    const ra = find(a), rb = find(b);
    if(ra !== rb){
      let keepA;
      if(lock){
        const pa = P.get(ra), pb = P.get(rb), ma = lock.canMove(pa, pb), mb = lock.canMove(pb, pa);
        keepA = !ma && !mb ? lock.endDist(pa) < lock.endDist(pb) : ma && mb ? keepAByVolume(ra, rb) : !ma && mb;
      } else keepA = keepAByVolume(ra, rb);
      if(keepA) par.set(rb, ra);
      else par.set(ra, rb);
      welds++;
    }
  }
  if(!welds) return pos;
  const out = [];
  for(let t = 0; t < nT; t++){
    const k = [0, 1, 2].map(j => find(keyAt[t*3 + j]));
    if(k[0] === k[1] || k[1] === k[2] || k[0] === k[2]) continue;
    for(const kk of k){ const p = P.get(kk); out.push(p[0], p[1], p[2]); }
  }
  return new Float32Array(out);
}
function tidySlivers(maxLen = 0.05){
  const before = mesh.geometry.attributes.position.array;
  if(geomRustOn()) return tidySliversRust(before, maxLen); // то же на Rust (core/), бит в бит
  const keep = before.slice(), nBefore = before.length;
  // отправная точка: сетка могла прийти уже с дефектами (врезка контура
  // текста оставляет их сотнями). Требовать после чистки идеала нельзя —
  // тогда она отказывается работать именно там, где нужнее всего. Условие:
  // не стало хуже, чем было
  // считаем дефекты вместе: сварка меняет немногообразное ребро на открытое
  // (5 -> 3) — это улучшение, а подсчёт по каждому виду отдельно отвергал его
  const bad0 = openEdgeCount() + nonManifoldEdgeCount();
  const worse = () => openEdgeCount() + nonManifoldEdgeCount() > bad0;
  // 1) сварка микрорёбер. Объём здесь не проверяем: вершины двигаются не
  // дальше 0.01 мм (меньше шага ключа), и на большой грани это законно даёт
  // заметные в мм³ доли. Требуем только, чтобы сетка осталась замкнутой
  let base = before;
  // Сначала с замком линий (углы букв не уходят с линий); стало хуже —
  // прежняя сварка без замка (текст 8 мм на плитке: с замком сетка выходила
  // хуже, и чистка откатывалась целиком); хуже и она — как было. Бит в бит с ядром
  // Т-стыки после сварки с замком: точка, подтянутая к углу буквы, делит
  // длинную сторону с одной стороны, а с другой треугольник выпал — сторона
  // целая (16 мм: 12 открытых рёбер). Залечиваем — и только потом судим
  const lock = guideLock();
  const welded = weldTinyEdges(before, 0.01, lock);
  if(welded !== before){
    setMeshFromArray(welded);
    cleanupMesh();
    if(lock.hasEnds) for(let i = 0; i < 20; i++){
      const n = mesh.geometry.attributes.position.array.length, a0 = mesh.geometry.attributes.position.array;
      healTJunctions();
      if(mesh.geometry.attributes.position.array !== a0) cleanupMesh();
      if(mesh.geometry.attributes.position.array.length === n) break;
    }
    if(worse()){
      setMeshFromArray(weldTinyEdges(keep));
      cleanupMesh();
      if(worse()) setMeshFromArray(keep);
    }
    base = mesh.geometry.attributes.position.array;
  }
  // 2) схлопывание коротких рёбер и переворот щепок — эти правки объём
  // менять не должны. Одного прохода мало: щепки стоят цепочками, и соседняя
  // становится схлопываемой только после того, как ушла первая — на плитке со
  // скруглёнными углами и надписью 14288 -> 3526 -> 408 -> 6
  const v0 = meshVolumeOf(base);
  // допуск по объёму — доля от размера детали. Схлопывание двигает вершину не
  // дальше maxLen, но объём меняют не убранные щепки (они плоские), а соседние
  // настоящие треугольники, так что ни число щепок, ни их площадь сдвиг не
  // ограничивают — ограничивает размер детали. Замеры: плитка 213×23×0.8 с
  // надписью — 0.34 мм³ на 5188 (0.007 %), она же толщиной 5 — 2.13 на 25703
  // (0.008 %). Прежние 1e-6 откатывали чистку целиком; 5e-4 их пропускает и
  // всё ещё ловит потерю канавки (565 мм³ на колесе Ø140 против порога 70)
  const tol = Math.max(0.05, Math.abs(v0) * 5e-4);
  let lastGood = base.slice();
  for(let pass = 0; pass < 6; pass++){
    const cur = mesh.geometry.attributes.position.array;
    const out = flipNeedles(collapseShortEdges(cur, maxLen));
    if(out === cur) break;
    setMeshFromArray(out);
    cleanupMesh();
    const now = mesh.geometry.attributes.position.array;
    if(worse() || Math.abs(meshVolumeOf(now) - v0) > tol){
      setMeshFromArray(lastGood);
      break;
    }
    lastGood = now.slice();
  }
  // 3) загибы: сварка подтягивает точки к углам букв, и длинная щепка рядом
  // переворачивается (текст 15 мм на плитке — 15 загибов). Ремонт плоский —
  // объём тот же; берём, только если загибов меньше и сетка не хуже
  {
    const cur = mesh.geometry.attributes.position.array, f0 = foldedEdgeCount(cur);
    if(f0 > 0){
      const u = unfoldFlat(cur, 4, lock);
      if(u !== cur){
        setMeshFromArray(u);
        cleanupMesh();
        const m = mesh.geometry.attributes.position.array;
        if(worse() || foldedEdgeCount(m) >= f0 || Math.abs(meshVolumeOf(m) - v0) > tol) setMeshFromArray(cur);
      }
    }
  }
  const pos = mesh.geometry.attributes.position.array;
  return pos.length === nBefore ? 0 : Math.max(1, (nBefore - pos.length) / 9);
}
// Плоская щепка t = (a, b, v), перевёрнутая на соседа u = (b, a, w) через
// своё длинное ребро (вершина v легла внутрь u — так бывает, когда сварка
// подтягивает точку к углу буквы): пара t + u заменяется на (v, a, w) и
// (v, w, b). Не берёт пара (вершина ушла дальше соседа) — вершина
// перевёрнутой щепки с плоской звездой едет в соседнюю вершину (ближние
// первыми, с замком линий), если после этого вся звезда смотрит как надо.
// Контур тот же — форма грани и объём не меняются. Нечего чинить — тот же
// массив. Бит в бит с ядром (unfold_flat)
function unfoldFlat(pos, maxPasses = 4, lock = guideLock()){
  let cur = pos;
  for(let pass = 0; pass < maxPasses; pass++){
    const nT = cur.length / 9, id = new Map(), P = [], T = new Array(nT);
    for(let t = 0; t < nT; t++){
      T[t] = [0, 1, 2].map(j => {
        const o = t*9 + j*3, k = keyOf(cur[o], cur[o+1], cur[o+2]);
        let i = id.get(k);
        if(i === undefined){ i = P.length; id.set(k, i); P.push([cur[o], cur[o+1], cur[o+2]]); }
        return i;
      });
    }
    const E = new Map();                       // направленное ребро -> треугольник (последний)
    T.forEach((k, t) => { for(let j = 0; j < 3; j++) E.set(k[j] * 4294967296 + k[(j+1)%3], t); });
    const eGet = (a, b) => E.get(a * 4294967296 + b);
    const sub = (a, b) => [a[0]-b[0], a[1]-b[1], a[2]-b[2]];
    const len = a => Math.sqrt(a[0]*a[0] + a[1]*a[1] + a[2]*a[2]);
    const dot = (a, b) => a[0]*b[0] + a[1]*b[1] + a[2]*b[2];
    const unit = (a, b, c) => {
      const pa = P[a], u = sub(P[b], pa), v = sub(P[c], pa);
      const n = [u[1]*v[2] - u[2]*v[1], u[2]*v[0] - u[0]*v[2], u[0]*v[1] - u[1]*v[0]];
      const l = len(n);
      return l > 1e-12 ? [n[0]/l, n[1]/l, n[2]/l] : null;
    };
    const degen = k => k[0] === k[1] || k[1] === k[2] || k[0] === k[2];
    const gone = new Uint8Array(nT), busy = new Uint8Array(P.length), add = [];
    // 1) пара: перевёрнутая щепка + сосед через длинное ребро
    for(let t = 0; t < nT; t++){
      if(gone[t]) continue;
      const k = T[t];
      if(degen(k)) continue;
      let j0 = 0, l0 = -1;
      for(let j = 0; j < 3; j++){ const l = len(sub(P[k[j]], P[k[(j+1)%3]])); if(l > l0){ l0 = l; j0 = j; } }
      const a = k[j0], b = k[(j0+1)%3], v = k[(j0+2)%3];
      const u = eGet(b, a);
      if(u === undefined || u === t || gone[u]) continue;
      const ku = T[u], w = ku.find(x => x !== a && x !== b);
      if(w === undefined) continue;
      if(w === v || busy[a] || busy[b] || busy[v] || busy[w]) continue;
      const nt = unit(k[0], k[1], k[2]), nu = unit(ku[0], ku[1], ku[2]);
      if(!nt || !nu) continue;
      if(dot(nt, nu) >= -0.98) continue; // не загиб
      const ok = n => n !== null && dot(n, nu) > 0.98;
      if(!ok(unit(v, a, w)) || !ok(unit(v, w, b))) continue;
      gone[t] = 1; gone[u] = 1;
      for(const x of [a, b, v, w]) busy[x] = 1;
      add.push([v, a, w], [v, w, b]);
    }
    // 2) вершина перевёрнутой щепки едет в соседнюю
    const star = P.map(() => []);
    for(let t = 0; t < nT; t++) for(const x of T[t]) star[x].push(t);
    const moved = [];
    for(let t = 0; t < nT; t++){
      if(gone[t]) continue;
      const k = T[t];
      if(degen(k)) continue;
      const n0 = unit(k[0], k[1], k[2]);
      if(!n0) continue;
      let folds = 0;
      for(let j = 0; j < 3; j++){
        const u = eGet(k[(j+1)%3], k[j]);
        if(u !== undefined){
          const ku = T[u], nu = unit(ku[0], ku[1], ku[2]);
          if(nu && dot(n0, nu) < -0.98) folds++;
        }
      }
      if(folds < 2) continue;
      const rf = [-n0[0], -n0[1], -n0[2]];
      vLoop: for(const v of k){
        const sv = star[v];
        if(sv.some(s => gone[s] || T[s].some(x => busy[x]))) continue;
        if(!sv.every(s => { const ks = T[s], n = unit(ks[0], ks[1], ks[2]); return n !== null && Math.abs(dot(n, rf)) > 0.98; })) continue;
        const qs = [];
        for(const s of sv) for(const x of T[s]) if(x !== v && !qs.includes(x)) qs.push(x);
        const pv = P[v];
        qs.sort((x, y) => { const dx = len(sub(P[x], pv)), dy = len(sub(P[y], pv)); return dx < dy ? -1 : dx > dy ? 1 : 0; });
        for(const q of qs){
          if(!lock.canMove(pv, P[q])) continue;
          const good = sv.every(s => {
            const ks = T[s];
            if(ks.includes(q)) return true; // выпадет
            const r = ks.map(x => x === v ? q : x), n = unit(r[0], r[1], r[2]);
            return n !== null && dot(n, rf) > 0.98;
          });
          if(!good) continue;
          for(const s of sv) for(const x of T[s]) busy[x] = 1;
          moved.push([v, q]);
          break vLoop;
        }
      }
    }
    if(!add.length && !moved.length) break;
    const to = P.map((_, i) => i);
    for(const [v, q] of moved) to[v] = q;
    const out = [];
    for(let t = 0; t < nT; t++){
      if(gone[t]) continue;
      const r = T[t].map(x => to[x]);
      if(degen(r)) continue;
      for(const kk of r) out.push(P[kk][0], P[kk][1], P[kk][2]);
    }
    for(const k of add) for(const kk of k) out.push(P[kk][0], P[kk][1], P[kk][2]);
    cur = new Float32Array(out);
  }
  return cur;
}
// tidySlivers на Rust: линии и точки проекта (их держит guideLock) едут в
// ядро вместе с сеткой — [число линий, число точек, линии по 6, точки по 3]
// линии и точки проекта — в ядро на Rust (zc_seg): [число линий, число
// точек, линии по 6 чисел, точки по 3]
// pre — числа перед ними (у врезки текста — её отрезки)
function geomCoreGuides(pre = []){
  const gl = typeof guides !== 'undefined' && guides ? guides : [];
  const al = typeof anchors !== 'undefined' && anchors ? anchors : [];
  const X = geomCore.exports, p0 = pre.length, n = p0 + 2 + gl.length*6 + al.length*3;
  // сначала zc_seg: он может нарастить память ядра, и прежний buffer отсоединится
  const sp = X.zc_seg(n);
  const S = new Float64Array(X.memory.buffer, sp, n);
  S.set(pre);
  S[p0] = gl.length; S[p0+1] = al.length;
  let i = p0 + 2;
  for(const g of gl){ S.set([g.a.x, g.a.y, g.a.z, g.b.x, g.b.y, g.b.z], i); i += 6; }
  for(const a of al){ S.set([a.pos.x, a.pos.y, a.pos.z], i); i += 3; }
}
// Чистка щепок после булевой: до четырёх проходов tidySlivers, пока число
// треугольников меняется. Откат, если стало больше открытых или
// немногообразных рёбер или загибов, либо объём ушёл дальше
// max(0.05, |V|·1e-6) мм³ (дугу скругления двигать нельзя). Точная булева
// оставляет точки пересечения как есть — рёбра короче 0.05 мм у среза
// плоскостью, текста, скругления (полка: 587 щепок против 39 у Manifold).
// Бит в бит с ядром (tidy_after_bool)
// Ремонт пар загибов после булевой на пути переноса тела (зеркало, перенос,
// массив): главный путь булевых делает это в solidBoolFinish, а сюда он не
// доходил — зеркало полки оставляло 2 загиба из 33, что дала булева.
// Бит в бит с fix_fold_pairs (src/doc.rs)
function fixFoldPairs(){
  const f0 = foldKinds(mesh.geometry.attributes.position.array)[0];
  if(!f0) return;
  const keep = mesh.geometry.attributes.position.array.slice();
  // вырожденный треугольник без третьей вершины: ядро отдаёт Err и ремонт
  // пропускает (let Ok(..) else return) — здесь так же, а не исключение
  let r;
  try{ r = repairFoldPairs(keep, 4); }catch(e){ return; }
  setMeshFromArray(r);
  cleanupMesh();
  const pos = mesh.geometry.attributes.position.array;
  if(openEdgeCount() > 0 || nonManifoldEdgeCount() > 0 || foldKinds(pos)[0] >= f0) setMeshFromArray(keep);
}
function tidyAfterBool(){
  const pos0 = mesh.geometry.attributes.position.array;
  if(geomRustOn()){
    geomCoreGuides();
    const out = geomCoreRun('zc_tidy_after_bool', pos0);
    if(out) setMeshFromArray(out);
    return;
  }
  const keep = pos0.slice();
  const o0 = openEdgeCount(), n0 = nonManifoldEdgeCount(), f0 = foldedEdgeCount(keep), v0 = meshVolumeOf(keep);
  // объём ушёл за допуск после прохода — отказ сразу (как tidy_after_bool)
  const tolV = Math.max(0.05, Math.abs(v0) * 1e-6);
  for(let k=0; k<4 && tidySlivers() > 0; k++)
    if(Math.abs(meshVolumeOf(mesh.geometry.attributes.position.array) - v0) > tolV){ setMeshFromArray(keep); return; }
  const m = mesh.geometry.attributes.position.array;
  if(openEdgeCount() > o0 || nonManifoldEdgeCount() > n0 || foldedEdgeCount(m) > f0 ||
     Math.abs(meshVolumeOf(m) - v0) > Math.max(0.05, Math.abs(v0) * 1e-6)) setMeshFromArray(keep);
}
function tidySliversRust(before, maxLen){
  const nBefore = before.length;
  geomCoreGuides();
  const out = geomCoreRun('zc_tidy_slivers', before, maxLen);
  if(out) setMeshFromArray(out);
  const pos = mesh.geometry.attributes.position.array;
  return pos.length === nBefore ? 0 : Math.max(1, (nBefore - pos.length) / 9);
}
function cleanupMesh(){
  const pos = mesh.geometry.attributes.position.array;
  if(geomRustOn()){ // то же на Rust (core/), бит в бит
    const out = geomCoreRun('zc_cleanup_mesh', pos);
    if(out) setMeshFromArray(out);
    return;
  }
  const nT = pos.length/9;
  const drop = new Uint8Array(nT);
  const byKeys = new Map();
  for(let t=0;t<nT;t++){
    const o=t*9;
    const k = [keyOf(pos[o],pos[o+1],pos[o+2]),
               keyOf(pos[o+3],pos[o+4],pos[o+5]),
               keyOf(pos[o+6],pos[o+7],pos[o+8])];
    const ux=pos[o+3]-pos[o], uy=pos[o+4]-pos[o+1], uz=pos[o+5]-pos[o+2];
    const vx=pos[o+6]-pos[o], vy=pos[o+7]-pos[o+1], vz=pos[o+8]-pos[o+2];
    const ar = Math.hypot(uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx);
    if(ar < 1e-6 || k[0]===k[1] || k[1]===k[2] || k[0]===k[2]){ drop[t]=1; continue; }
    const sk = [...k].sort().join('#');
    let a = byKeys.get(sk); if(!a){ a=[]; byKeys.set(sk, a); }
    a.push({t, k});
  }
  const opposite = (a,b)=>{ // b — та же тройка в обратном обходе?
    const r = [b[2],b[1],b[0]];
    for(let s=0;s<3;s++)
      if(r[s]===a[0] && r[(s+1)%3]===a[1] && r[(s+2)%3]===a[2]) return true;
    return false;
  };
  for(const a of byKeys.values()){
    if(a.length < 2) continue;
    for(let i=0;i<a.length;i++){
      if(drop[a[i].t]) continue;
      for(let j=i+1;j<a.length;j++){
        if(drop[a[j].t]) continue;
        if(opposite(a[i].k, a[j].k)){ drop[a[i].t]=1; drop[a[j].t]=1; break; }
      }
    }
  }
  let removed = 0; for(const d of drop) removed += d;
  if(!removed) return;
  const out = new Float32Array(pos.length - removed*9);
  let o = 0;
  for(let t=0;t<nT;t++){
    if(drop[t]) continue;
    for(let j=0;j<9;j++) out[o++] = pos[t*9+j];
  }
  setMeshFromArray(out);
}
// «Заживление» перекрытий: стенка кармана, легшая в плоскость соседней
// грани, аннигилирует с её материалом — грань подрезается, как в SketchUp.
// Фаза 1: в плоскостях, где есть обе ориентации, врезаем рёбра друг в друга;
// фаза 2: треугольник, чей центроид накрыт противоположным копланарным,
// удаляется (с обеих сторон пары «материал—стенка»).
function healCoplanarOverlaps(){
  if(geomRustOn()){ // обе фазы на Rust (core/), бит в бит
    const out = geomCoreRun('zc_heal_coplanar', mesh.geometry.attributes.position.array);
    if(out) setMeshFromArray(out);
    return;
  }
  const planeGroups = () => {
    const pos = mesh.geometry.attributes.position.array;
    const groups = new Map();
    for(let t=0;t<pos.length/9;t++){
      const o=t*9;
      const ux=pos[o+3]-pos[o], uy=pos[o+4]-pos[o+1], uz=pos[o+5]-pos[o+2];
      const vx=pos[o+6]-pos[o], vy=pos[o+7]-pos[o+1], vz=pos[o+8]-pos[o+2];
      let nx=uy*vz-uz*vy, ny=uz*vx-ux*vz, nz=ux*vy-uy*vx;
      const L = Math.hypot(nx,ny,nz);
      if(L < 1e-6) continue;
      nx/=L; ny/=L; nz/=L;
      let orient = 1;
      if(nx < -1e-4 || (Math.abs(nx)<=1e-4 && (ny < -1e-4 || (Math.abs(ny)<=1e-4 && nz < 0)))){
        nx=-nx; ny=-ny; nz=-nz; orient = -1; // канонический знак нормали
      }
      const d = nx*pos[o] + ny*pos[o+1] + nz*pos[o+2];
      const key = Math.round(nx*200)+','+Math.round(ny*200)+','+Math.round(nz*200)+'|'+Math.round(d*20);
      let g = groups.get(key);
      if(!g){ g = {n:[nx,ny,nz], tris:[]}; groups.set(key, g); }
      g.tris.push({t, orient});
    }
    return groups;
  };
  { // фаза 1: взаимная врезка рёбер (splitMeshByChord пропустит нережущие)
    const pos = mesh.geometry.attributes.position.array;
    const segs = [];
    for(const g of planeGroups().values()){
      const pl = g.tris.filter(x=>x.orient>0), mn = g.tris.filter(x=>x.orient<0);
      if(!pl.length || !mn.length) continue;
      // режем крупную сторону рёбрами МЕНЬШЕЙ: у гладкой крышки колеса
      // тысячи треугольников, и врезка всех её рёбер (каждая — проход по
      // сетке) стоила бы минут. Вторгшаяся стенка всегда мала
      const seen = new Set();
      for(const {t} of (pl.length <= mn.length ? pl : mn)){
        for(let e=0;e<3;e++){
          const o1=t*9+e*3, o2=t*9+((e+1)%3)*3;
          const k1=keyOf(pos[o1],pos[o1+1],pos[o1+2]), k2=keyOf(pos[o2],pos[o2+1],pos[o2+2]);
          const ek = k1<k2 ? k1+'|'+k2 : k2+'|'+k1;
          if(seen.has(ek)) continue;
          seen.add(ek);
          segs.push([new THREE.Vector3(pos[o1],pos[o1+1],pos[o1+2]),
                     new THREE.Vector3(pos[o2],pos[o2+1],pos[o2+2])]);
        }
      }
    }
    // предохранитель по времени: сотни врезок — уже не «заживление»
    if(segs.length <= 400) splitMeshByChords(segs);
  }
  { // фаза 2: аннигиляция накрытых треугольников
    const pos = mesh.geometry.attributes.position.array;
    const drop = new Uint8Array(pos.length/9);
    for(const g of planeGroups().values()){
      const pls = g.tris.filter(x=>x.orient>0), mns = g.tris.filter(x=>x.orient<0);
      if(!pls.length || !mns.length) continue;
      const N = new THREE.Vector3(g.n[0], g.n[1], g.n[2]);
      const U = (Math.abs(N.z)<0.9 ? new THREE.Vector3(0,0,1) : new THREE.Vector3(1,0,0))
        .cross(N).normalize();
      const V = N.clone().cross(U);
      const p2 = i => [pos[i]*U.x+pos[i+1]*U.y+pos[i+2]*U.z,
                       pos[i]*V.x+pos[i+1]*V.y+pos[i+2]*V.z];
      const tri2 = t => [p2(t*9), p2(t*9+3), p2(t*9+6)];
      const cent = T => [(T[0][0]+T[1][0]+T[2][0])/3, (T[0][1]+T[1][1]+T[2][1])/3];
      const inTri = (p, T) => {
        const cr = (a,b)=> (b[0]-a[0])*(p[1]-a[1]) - (b[1]-a[1])*(p[0]-a[0]);
        const s1=cr(T[0],T[1]), s2=cr(T[1],T[2]), s3=cr(T[2],T[0]);
        return (s1>=-1e-6 && s2>=-1e-6 && s3>=-1e-6) || (s1<=1e-6 && s2<=1e-6 && s3<=1e-6);
      };
      if(pls.length * mns.length > 2e6) continue; // пара крупных плоскостей — мимо
      const P2 = pls.map(x=>({x, T:tri2(x.t)}));
      const M2 = mns.map(x=>({x, T:tri2(x.t)}));
      for(const a of P2){
        const c = cent(a.T);
        for(const b of M2) if(inTri(c, b.T)){ drop[a.x.t]=1; break; }
      }
      for(const b of M2){
        const c = cent(b.T);
        for(const a of P2) if(inTri(c, a.T)){ drop[b.x.t]=1; break; }
      }
    }
    let removed = 0; for(const d of drop) removed += d;
    if(removed){
      const out = new Float32Array(pos.length - removed*9);
      let o = 0;
      for(let t=0;t<pos.length/9;t++){
        if(drop[t]) continue;
        for(let j=0;j<9;j++) out[o++] = pos[t*9+j];
      }
      setMeshFromArray(out);
    }
  }
}
// Чистка и Т-стыки по кругу, пока длина сетки не перестанет меняться (не
// больше maxIter проходов). С ядром на Rust весь цикл — один вызов: сетка не
// копируется туда и обратно на каждом проходе
function healTJLoop(maxIter){
  if(geomRustOn()){
    const out = geomCoreRun('zc_heal_tj_loop', mesh.geometry.attributes.position.array, maxIter);
    if(out) setMeshFromArray(out);
    return;
  }
  for(let i=0;i<maxIter;i++){
    const len0 = mesh.geometry.attributes.position.array.length;
    cleanupMesh(); healTJunctions();
    if(mesh.geometry.attributes.position.array.length === len0) break;
  }
}
// Т-стыки после подрезки: цельное ребро с одной стороны против двух кусков
// с другой. Делим ребро по чужой вершине, пока сетка не сойдётся.
// За вызов — не больше 16 делений, порядок тот же, что у прежнего перебора:
// первое граничное ребро по порядку треугольников, на нём — вершина,
// встретившаяся в сетке раньше всех. Прежде каждое деление заново строило
// карты всей сетки, сверяло граничное ребро со ВСЕМИ вершинами и
// пересобирало геометрию (нормали): на фаске полки 0.7 с на вызов, а
// вызовов десятки. Теперь карты строятся раз, вершины ищутся по сетке
// корзин, а после деления перебор продолжается с того же треугольника:
// раньше по порядку нового граничного ребра не появляется (деление лишь
// убирает разделённое ребро и добавляет два куска на этом месте), а
// вершины не добавляются. Геометрия собирается один раз в конце
function healTJunctions(){
  const pos = mesh.geometry.attributes.position.array;
  if(geomRustOn()){ // то же на Rust (core/), бит в бит
    const out = geomCoreRun('zc_heal_t_junctions', pos);
    if(out) setMeshFromArray(out);
    return;
  }
  const nT0 = pos.length / 9;
  // треугольники — смещения в буфере: исходные на своих местах, новые в хвосте
  const buf = new Float32Array(pos.length + 16 * 18);
  buf.set(pos);
  let bufLen = pos.length;
  const tris = new Array(nT0);
  for(let t=0;t<nT0;t++) tris[t] = t * 9;
  const vId = new Map(), vLast = [], vFirst = [];
  const cid = new Int32Array(buf.length / 3);
  for(let c=0;c<nT0*3;c++){
    const o = c * 3, k = keyOf(buf[o], buf[o+1], buf[o+2]);
    let id = vId.get(k);
    if(id === undefined){ id = vLast.length; vId.set(k, id); vLast.push(o); vFirst.push(c); }
    else vLast[id] = o;
    cid[c] = id;
  }
  const nV = vLast.length;
  const VX = new Float64Array(nV * 3); // координаты вершины — по последнему вхождению
  for(let i=0;i<nV;i++){ VX[i*3] = buf[vLast[i]]; VX[i*3+1] = buf[vLast[i]+1]; VX[i*3+2] = buf[vLast[i]+2]; }
  const ek = (i, j) => i < j ? i * nV + j : j * nV + i;
  const cnt = new Map();
  for(let t=0;t<nT0;t++) for(let e=0;e<3;e++){
    const k = ek(cid[t*3+e], cid[t*3+(e+1)%3]);
    cnt.set(k, (cnt.get(k) || 0) + 1);
  }
  // корзины вершин
  const H = 1, grid = new Map(), gk = (x, y, z) => (x * 73856093) ^ (y * 19349663) ^ (z * 83492791);
  for(let i=0;i<nV;i++){
    const k = gk(Math.floor(VX[i*3] / H), Math.floor(VX[i*3+1] / H), Math.floor(VX[i*3+2] / H));
    let l = grid.get(k); if(!l) grid.set(k, l = []); l.push(i);
  }
  const candOn = (A, B, i1, i2) => {
    const abx = B[0]-A[0], aby = B[1]-A[1], abz = B[2]-A[2];
    const L2 = abx*abx + aby*aby + abz*abz;
    if(L2 < 1e-9) return -1;
    const R = 0.011;
    // отступ от концов: 1e-3 длины, на ребре длиннее 5 мм — 5 мкм (бит в бит
    // с cand_on в core/src/lib.rs; final --seed 149 --first 3)
    const e = Math.min(1e-3, 0.005 / Math.sqrt(L2));
    const x0 = Math.floor((Math.min(A[0], B[0]) - R) / H), x1 = Math.floor((Math.max(A[0], B[0]) + R) / H);
    const y0 = Math.floor((Math.min(A[1], B[1]) - R) / H), y1 = Math.floor((Math.max(A[1], B[1]) + R) / H);
    const z0 = Math.floor((Math.min(A[2], B[2]) - R) / H), z1 = Math.floor((Math.max(A[2], B[2]) + R) / H);
    const test = i => {
      if(i === i1 || i === i2) return false;
      const vx = VX[i*3], vy = VX[i*3+1], vz = VX[i*3+2];
      const tp = ((vx-A[0])*abx + (vy-A[1])*aby + (vz-A[2])*abz) / L2;
      if(tp <= e || tp >= 1-e) return false;
      const qx = A[0]+abx*tp, qy = A[1]+aby*tp, qz = A[2]+abz*tp;
      return Math.hypot(vx-qx, vy-qy, vz-qz) <= 0.01;
    };
    let best = -1;
    const take = i => { if(test(i) && (best < 0 || vFirst[i] < vFirst[best])) best = i; };
    if((x1-x0+1) * (y1-y0+1) * (z1-z0+1) > 4096){ for(let i=0;i<nV;i++) take(i); }
    else {
      const seen = new Set();
      for(let x=x0;x<=x1;x++) for(let y=y0;y<=y1;y++) for(let z=z0;z<=z1;z++){
        const l = grid.get(gk(x, y, z));
        if(l) for(const i of l){ if(!seen.has(i)){ seen.add(i); take(i); } }
      }
    }
    return best;
  };
  // первое вхождение вершин в новом порядке: деление вставляет углы на место
  // треугольника, и вершина могла впервые встретиться раньше
  const refreshFirst = () => {
    vFirst.fill(Infinity);
    let c = 0;
    for(const o of tris){ for(let j=0;j<3;j++, c++){ const i = cid[o/3 + j]; if(c < vFirst[i]) vFirst[i] = c; } }
  };
  let splits = 0, t = 0;
  const A = [0, 0, 0], B = [0, 0, 0];
  while(splits < 16 && t < tris.length){
    let hit = null;
    for(; t < tris.length && !hit; t++){
      const o = tris[t], c0 = o / 3;
      for(let e=0;e<3;e++){
        const i1 = cid[c0+e], i2 = cid[c0+(e+1)%3];
        if(cnt.get(ek(i1, i2)) !== 1) continue; // только граничные
        const o1 = o + e*3, o2 = o + ((e+1)%3)*3;
        A[0] = buf[o1]; A[1] = buf[o1+1]; A[2] = buf[o1+2];
        B[0] = buf[o2]; B[1] = buf[o2+1]; B[2] = buf[o2+2];
        const v = candOn(A, B, i1, i2);
        if(v >= 0){ hit = {e, v}; break; }
      }
      if(hit) break;
    }
    if(!hit) break;
    // делим треугольник по точке на ребре
    const o = tris[t], c0 = o / 3, {e, v} = hit;
    const a = e, b = (e+1)%3, c = (e+2)%3;
    const ia = cid[c0+a], ib = cid[c0+b], ic = cid[c0+c];
    const Vc = k => [buf[o+k*3], buf[o+k*3+1], buf[o+k*3+2]];
    const vv = [VX[v*3], VX[v*3+1], VX[v*3+2]];
    const n1 = bufLen, n2 = bufLen + 9;
    buf.set([...Vc(a), ...vv, ...Vc(c), ...vv, ...Vc(b), ...Vc(c)], bufLen);
    bufLen += 18;
    cid[n1/3] = ia; cid[n1/3+1] = v; cid[n1/3+2] = ic;
    cid[n2/3] = v; cid[n2/3+1] = ib; cid[n2/3+2] = ic;
    for(const [x, y, d] of [[ia, ib, -1], [ib, ic, -1], [ic, ia, -1], [ia, v, 1], [v, ic, 1], [ic, ia, 1], [v, ib, 1], [ib, ic, 1], [ic, v, 1]]){
      const k = ek(x, y), n = (cnt.get(k) || 0) + d;
      if(n) cnt.set(k, n); else cnt.delete(k);
    }
    tris.splice(t, 1, n1, n2);
    splits++;
    refreshFirst();
  }
  if(!splits) return;
  const out = new Float32Array(tris.length * 9);
  for(let i=0;i<tris.length;i++) out.set(buf.subarray(tris[i], tris[i] + 9), i * 9);
  setMeshFromArray(out);
}
// «Антиматерия»: выдавливание, прошедшее сквозь тело в пустоту, оставляет
// замкнутые вывернутые наизнанку компоненты (грани смотрят внутрь, объём
// отрицательный — поэтому рёбра выбираются, а грани нет). Пустоту не
// вычитаем — такие оболочки удаляем целиком.
function removeInvertedShells(){
  if(geomRustOn()){ // на Rust (core/), бит в бит
    const out = geomCoreRun('zc_remove_inverted_shells', mesh.geometry.attributes.position.array);
    if(out) setMeshFromArray(out);
    return;
  }
  const pos = mesh.geometry.attributes.position.array;
  const nT = pos.length/9;
  if(nT < 4) return;
  const parent = new Int32Array(nT);
  for(let i=0;i<nT;i++) parent[i]=i;
  const find = i => { while(parent[i]!==i){ parent[i]=parent[parent[i]]; i=parent[i]; } return i; };
  const eMap = new Map();
  for(let t=0;t<nT;t++) for(let e=0;e<3;e++){
    const o1=t*9+e*3, o2=t*9+((e+1)%3)*3;
    const k1=keyOf(pos[o1],pos[o1+1],pos[o1+2]), k2=keyOf(pos[o2],pos[o2+1],pos[o2+2]);
    const ek = k1<k2 ? k1+'|'+k2 : k2+'|'+k1;
    const prev = eMap.get(ek);
    if(prev !== undefined){
      let a=find(prev), b=find(t);
      if(a!==b) parent[a]=b;
    } else eMap.set(ek, t);
  }
  const vol = new Map(); // корень компоненты -> знаковый объём
  for(let t=0;t<nT;t++){
    const o=t*9, r=find(t);
    const v = (pos[o]  *(pos[o+4]*pos[o+8]-pos[o+5]*pos[o+7])
             - pos[o+1]*(pos[o+3]*pos[o+8]-pos[o+5]*pos[o+6])
             + pos[o+2]*(pos[o+3]*pos[o+7]-pos[o+4]*pos[o+6]))/6;
    vol.set(r, (vol.get(r)||0) + v);
  }
  const bad = new Set();
  for(const [r,v] of vol) if(v < -0.1) bad.add(r);
  if(!bad.size) return;
  // вычесть больше, чем есть тела — честный результат: пусто.
  // «Куб из антиматерии» (вычет -80 из тела в 40) удаляется целиком.
  const keep = [];
  for(let t=0;t<nT;t++)
    if(!bad.has(find(t))) for(let j=0;j<9;j++) keep.push(pos[t*9+j]);
  setMeshFromArray(new Float32Array(keep));
}
// Инструменты мыши (выдавливание, карман, текст, фаска, сдвиг ребра)
// сначала идут точным meshBoolean; BSP остаётся запасным путём — если
// входное тело не замкнуто, точный путь бросил ошибку или дал щели
function openEdgesOfTris(tris){
  const cnt = new Map();
  for(const t of tris){
    const k = t.map(v => keyOf(v.x, v.y, v.z));
    // выпадают только треугольники, схлопнутые ключом; игла нулевой площади с
    // тремя разными ключами держит рёбра соседей — её выброс и давал «щели»
    if(k[0] === k[1] || k[1] === k[2] || k[0] === k[2]) continue;
    for(let e=0;e<3;e++){ const a = k[e], b = k[(e+1)%3], ek = a < b ? a+'|'+b : b+'|'+a; cnt.set(ek, (cnt.get(ek)||0) + 1); }
  }
  let open = 0; for(const c of cnt.values()) if(c === 1) open++;
  return open;
}
// после булевой: лечилки (сварка, Т-стыки, трещины — секунды на крупной
// сетке) нужны, только если в сетке остались щели или рёбра с 3+ гранями;
// точный результат обычно чист — хватает чистки вырожденных треугольников
function healAfterBool(){
  cleanupMesh();
  if(openEdgeCount() === 0 && nonManifoldEdgeCount() === 0) return;
  healAll();
}
// useManifold — считать выбранным движком (GEOM_BOOL_ENGINE: boolmesh или
// Manifold); отказал — meshBoolean. Чем посчитано — geomLastEngine
function exactBool(aTris, bTris, op, useManifold){
  try{
    if(!aTris.length || !bTris.length) return null;
    if(openEdgesOfTris(aTris) || openEdgesOfTris(bTris)) return null;
    let arr = null;
    geomLastEngine = 'exact';
    if(useManifold) arr = engineBooleanOrNull(aTris, bTris, op);
    if(!arr) arr = meshBoolean(aTris, bTris, op);
    const tris = [];
    for(let i=0;i<arr.length;i+=9)
      tris.push([new THREE.Vector3(arr[i],arr[i+1],arr[i+2]), new THREE.Vector3(arr[i+3],arr[i+4],arr[i+5]),
                 new THREE.Vector3(arr[i+6],arr[i+7],arr[i+8])]);
    if(openEdgesOfTris(tris)) return null;
    return tris;
  }catch(err){ console.warn('exact boolean failed, falling back to BSP:', err.message); return null; }
}
// ---------- точные булевы над замкнутыми сетками (без BSP) ----------
// BSP режет плоскостями одного тела всё другое: на гладком корпусе (тело
// вращения) и трубе носика объединение шло 40 с и оставляло сотни дыр.
// Здесь, как в Cork/libigl mesh boolean: считаются отрезки пересечения
// пар треугольников, каждый задетый треугольник перетриангулируется с этими
// отрезками как с рёбрами, куски классифицируются «внутри/снаружи» другого
// тела лучом — по одному на связную область между линиями пересечения.
// Точка «ребро × треугольник» считается один раз от концов ребра,
// упорядоченных по номеру, и кэшируется; все точки идут через общий пул с
// допуском, куда заранее положены вершины обоих тел, — у соседей по шву
// номер точки один и тот же. Вырожденные случаи, частые у симметричных
// построений: вершина или ребро в плоскости чужой грани, точка на чужом
// ребре (регистрируется на нём, иначе Т-стык), совпадающие грани (цилиндр
// стоит на грани куба) — у совпавших кусков своё правило, как в Fusion:
// при объединении встречные грани исчезают, попутные остаются одной
function meshBoolean(aTris, bTris, op){
  if(geomRustOn()){ // на Rust (core/), бит в бит; до earcut three дошло — считает JS ниже
    const X = geomCore.exports, nA = aTris.length * 9, n = 1 + nA + bTris.length * 9;
    const sp = X.zc_seg(n); // сначала zc_seg: он может нарастить память
    const S = new Float64Array(X.memory.buffer, sp, n);
    S[0] = nA;
    let i = 1;
    for(const T of [aTris, bTris]) for(const t of T) for(const v of t){ S[i++] = v.x; S[i++] = v.y; S[i++] = v.z; }
    const len = X.zc_mesh_boolean(op === 'union' ? 0 : op === 'intersect' ? 2 : 1);
    if(X.zc_stat() === 0) return new Float32Array(X.memory.buffer, X.zc_out(), len).slice();
  }
  const EPS = 2e-5, f = Math.fround;
  // точки пересечения ближе POOL — одна точка: две точки в 2.2e-5 мм друг от
  // друга (чуть больше EPS, но в одном ключе редактора) давали щепку и
  // Т-стык, через который протекала классификация (4 конуса из одной точки
  // с неокруглённой осью: объём +1400 мм³). 5e-4 уже сливает лишнее
  const POOL = 2e-4;
  const P = [];
  // пул точек: пространственный хеш с допуском
  const cellS = POOL * 2, hash = new Map();
  const hk = (x, y, z) => x+','+y+','+z;
  const poolFind = X => {
    const cx = Math.floor(X.x / cellS), cy = Math.floor(X.y / cellS), cz = Math.floor(X.z / cellS);
    for(let dx=-1;dx<=1;dx++) for(let dy=-1;dy<=1;dy++) for(let dz=-1;dz<=1;dz++){
      const L = hash.get(hk(cx+dx, cy+dy, cz+dz)); if(!L) continue;
      for(const id of L) if(P[id].distanceToSquared(X) < POOL*POOL) return id;
    }
    return -1;
  };
  // Точки ПЕРЕСЕЧЕНИЯ в одной ячейке ключа редактора (0.001 мм) — одна точка:
  // редактор сваривает вершины по ключу, и две такие точки дальше POOL друг от
  // друга после сварки давали щепки и Т-стыки (второй V-зубец шестерни:
  // результат замкнут бит в бит, а в редакторе — 15 щелей). Вершины самих
  // тел так не сливаем — это рождало немногообразные рёбра у цилиндров
  const keyId = new Map(), interKey = new Map();
  let pooling = false;
  const pool = X => {
    const f0 = poolFind(X); if(f0 >= 0) return f0;
    const kk = keyOf(X.x, X.y, X.z), same = interKey.get(kk);
    if(same !== undefined) return same;
    const id = P.length; P.push(X); if(pooling) interKey.set(kk, id);
    const k = hk(Math.floor(X.x / cellS), Math.floor(X.y / cellS), Math.floor(X.z / cellS));
    let L = hash.get(k); if(!L) hash.set(k, L = []); L.push(id);
    return id;
  };
  // вершины с одним ключом приложения (0.001 мм) — одна точка: сетка после
  // прошлых операций сварена по ключу, а позиции расходятся на доли микрона,
  // и без этого в точной топологии тела оставались щели (16 у отверстия Ø6)
  const index = tris => {
    const T = [];
    for(const t of tris){
      const ids = t.map(v => { const k = keyOf(v.x, v.y, v.z); let id = keyId.get(k);
        if(id === undefined){ id = pool(new THREE.Vector3(f(v.x), f(v.y), f(v.z))); keyId.set(k, id); } return id; });
      if(ids[0] !== ids[1] && ids[1] !== ids[2] && ids[0] !== ids[2]) T.push(ids);
    }
    return T;
  };
  const TA = index(aTris), TB = index(bTris);
  pooling = true;
  const plane = T => T.map(([i, j, k]) => {
    const n = new THREE.Vector3().subVectors(P[j], P[i]).cross(new THREE.Vector3().subVectors(P[k], P[i]));
    const len = n.length(); if(len > 0) n.multiplyScalar(1/len);
    return {n, d: n.dot(P[i]), ok: len > 1e-10};
  });
  const plA = plane(TA), plB = plane(TB);
  const boxOf = ([i, j, k]) => new THREE.Box3().setFromPoints([P[i], P[j], P[k]]).expandByScalar(EPS * 2);
  const bxA = TA.map(boxOf), bxB = TB.map(boxOf);
  const all = new THREE.Box3(); bxB.forEach(b => all.union(b));
  const sz = all.getSize(new THREE.Vector3());
  const cell = Math.max(1e-3, Math.cbrt(sz.x * sz.y * sz.z / Math.max(1, TB.length)) * 1.5, Math.max(sz.x, sz.y, sz.z) / 128);
  const cix = v => Math.floor(v / cell);
  const grid = new Map();
  bxB.forEach((b, t) => {
    for(let x=cix(b.min.x); x<=cix(b.max.x); x++) for(let y=cix(b.min.y); y<=cix(b.max.y); y++) for(let z=cix(b.min.z); z<=cix(b.max.z); z++){
      const k = x+','+y+','+z; let L = grid.get(k); if(!L) grid.set(k, L = []); L.push(t);
    }
  });
  const onEdge = new Map(); // "lo_hi" -> Set номеров точек на ребре
  const EKey = (i, j) => i < j ? i+'_'+j : j+'_'+i;
  const regEdge = (i, j, id) => { if(id === i || id === j) return; const k = EKey(i, j); let s = onEdge.get(k); if(!s) onEdge.set(k, s = new Set()); s.add(id); };
  const sgn = (v, pl) => { const d = pl.n.dot(P[v]) - pl.d; return d > EPS ? 1 : d < -EPS ? -1 : 0; };
  // где точка X в плоскости треугольника: снаружи / вершина k / ребро k / внутри
  const locate = (X, tri, n) => {
    let onE = -1;
    for(let e=0;e<3;e++){
      const A = P[tri[e]], B = P[tri[(e+1)%3]], ab = new THREE.Vector3().subVectors(B, A), L = ab.length();
      const c = ab.cross(new THREE.Vector3().subVectors(X, A)).dot(n) / L;
      if(c < -EPS) return {out: true};
      if(c < EPS) onE = onE < 0 ? e : onE;
    }
    for(let e=0;e<3;e++) if(P[tri[e]].distanceToSquared(X) < EPS*EPS) return {vertex: tri[e]};
    return onE >= 0 ? {edge: onE} : {};
  };
  // точка в треугольнике: к вершине — её номер; на ребре — зарегистрировать
  const attach = (id, tri, loc) => {
    if(loc.vertex !== undefined) return loc.vertex;
    if(loc.edge !== undefined) regEdge(tri[loc.edge], tri[(loc.edge+1)%3], id);
    return id;
  };
  const cacheET = new Map(), cacheEE = new Map();
  // пересечение двух рёбер в одной плоскости (нормаль n)
  const edgeEdge = (i, j, k, l, n) => {
    const key = EKey(i, j) < EKey(k, l) ? EKey(i, j)+'x'+EKey(k, l) : EKey(k, l)+'x'+EKey(i, j);
    const c = cacheEE.get(key); if(c !== undefined) return c;
    let res = -1;
    const [a, b] = i < j ? [i, j] : [j, i], [p, q] = k < l ? [k, l] : [l, k];
    const r = new THREE.Vector3().subVectors(P[b], P[a]), s = new THREE.Vector3().subVectors(P[q], P[p]);
    const den = r.clone().cross(s).dot(n);
    if(Math.abs(den) > 1e-12){
      const qp = new THREE.Vector3().subVectors(P[p], P[a]);
      const t = qp.clone().cross(s).dot(n) / den, u = qp.clone().cross(r).dot(n) / den;
      const tl = EPS / r.length(), ul = EPS / s.length();
      if(t > tl && t < 1 - tl && u > ul && u < 1 - ul){
        res = pool(P[a].clone().addScaledVector(r, t));
        regEdge(a, b, res); regEdge(p, q, res);
      }
    }
    cacheEE.set(key, res); return res;
  };
  // точки ребра (i, j) на треугольнике: 0, 1 или 2 (ребро лежит в плоскости)
  const edgeTri = (i, j, tri, pl, tag) => {
    const lo = Math.min(i, j), hi = Math.max(i, j), key = lo+'_'+hi+'_'+tag;
    const c = cacheET.get(key); if(c !== undefined) return c;
    const sl = sgn(lo, pl), sh = sgn(hi, pl);
    let res = [];
    if(sl !== 0 && sh !== 0 && sl !== sh){
      const dl = pl.n.dot(P[lo]) - pl.d, dh = pl.n.dot(P[hi]) - pl.d;
      const X = P[lo].clone().lerp(P[hi], dl / (dl - dh));
      const loc = locate(X, tri, pl.n);
      if(!loc.out){
        let id = loc.vertex !== undefined ? loc.vertex : pool(X);
        id = attach(id, tri, loc);
        regEdge(lo, hi, id);
        res = [id];
      }
    } else if(sl === 0 && sh !== 0 || sh === 0 && sl !== 0){
      const v = sl === 0 ? lo : hi, loc = locate(P[v], tri, pl.n);
      if(!loc.out) res = [attach(v, tri, loc)];
    } else if(sl === 0 && sh === 0){
      const pts = [];
      for(const v of [lo, hi]){ const loc = locate(P[v], tri, pl.n); if(!loc.out) pts.push(attach(v, tri, loc)); }
      for(let e=0;e<3;e++){ const id = edgeEdge(lo, hi, tri[e], tri[(e+1)%3], pl.n); if(id >= 0) pts.push(id); }
      const d = new THREE.Vector3().subVectors(P[hi], P[lo]);
      const u = [...new Set(pts)].sort((p, q) => new THREE.Vector3().subVectors(P[p], P[lo]).dot(d) - new THREE.Vector3().subVectors(P[q], P[lo]).dot(d));
      res = u.length >= 2 ? [u[0], u[u.length-1]] : u;
    }
    cacheET.set(key, res); return res;
  };
  const segA = new Map(), segB = new Map(), copA = new Map(), copB = new Map();
  const addTo = (M, t, s) => { let L = M.get(t); if(!L) M.set(t, L = []); L.push(s); };
  const stamp = new Int32Array(TB.length).fill(-1);
  let pairs = 0;
  TA.forEach((ta, a) => {
    if(!plA[a].ok) return;
    const b0 = bxA[a];
    if(!b0.intersectsBox(all)) return;
    for(let x=cix(b0.min.x); x<=cix(b0.max.x); x++) for(let y=cix(b0.min.y); y<=cix(b0.max.y); y++) for(let z=cix(b0.min.z); z<=cix(b0.max.z); z++){
      const L = grid.get(x+','+y+','+z); if(!L) continue;
      for(const b of L){
        if(stamp[b] === a || !plB[b].ok) continue;
        stamp[b] = a;
        if(!b0.intersectsBox(bxB[b])) continue;
        const tb = TB[b];
        const coplanar = tb.every(v => sgn(v, plA[a]) === 0) && ta.every(v => sgn(v, plB[b]) === 0);
        if(coplanar){
          let any = false;
          for(let e=0;e<3;e++){
            const s1 = edgeTri(tb[e], tb[(e+1)%3], ta, plA[a], 'a'+a); if(s1.length === 2){ addTo(segA, a, s1); any = true; }
            const s2 = edgeTri(ta[e], ta[(e+1)%3], tb, plB[b], 'b'+b); if(s2.length === 2){ addTo(segB, b, s2); any = true; }
            if(s1.length || s2.length) any = true;
          }
          if(any){ addTo(copA, a, b); addTo(copB, b, a); pairs++; }
          continue;
        }
        const pts = new Set();
        for(let e=0;e<3;e++){
          for(const id of edgeTri(ta[e], ta[(e+1)%3], tb, plB[b], 'b'+b)) pts.add(id);
          for(const id of edgeTri(tb[e], tb[(e+1)%3], ta, plA[a], 'a'+a)) pts.add(id);
        }
        if(pts.size < 2) continue;
        let arr = [...pts];
        if(arr.length > 2){
          let best = [arr[0], arr[1]], bd = -1;
          for(let i=0;i<arr.length;i++) for(let j=i+1;j<arr.length;j++){ const d = P[arr[i]].distanceToSquared(P[arr[j]]); if(d > bd){ bd = d; best = [arr[i], arr[j]]; } }
          arr = best;
        }
        addTo(segA, a, arr); addTo(segB, b, arr); pairs++;
      }
    }
  });
  const ray = new THREE.Ray(), hit = new THREE.Vector3();
  const dirs = [new THREE.Vector3(0.5773, 0.5774, 0.5775), new THREE.Vector3(-0.3141, 0.8192, -0.4794), new THREE.Vector3(0.7071, -0.1003, 0.7)].map(d => d.normalize());
  const inside = (pt, T) => {
    let votes = 0;
    for(const d of dirs){
      ray.set(pt, d); let c = 0;
      for(const [i, j, k] of T) if(ray.intersectTriangle(P[i], P[j], P[k], false, hit)) c++;
      if(c % 2) votes++;
    }
    return votes >= 2;
  };
  const shell = (T, flipIt) => T.flatMap(([i, j, k]) => (flipIt ? [i, k, j] : [i, j, k]).flatMap(v => [P[v].x, P[v].y, P[v].z]));
  if(!pairs){
    // не касаются гранями: каждая оболочка A и каждая оболочка B целиком
    // внутри другого тела или снаружи. Раньше «A внутри B» проверялось по
    // первому треугольнику A — у модели из нескольких тел это одна оболочка
    // (резак, накрывший отдельное тело, его не трогал). Бит в бит с ядром
    const cen = ([i, j, k]) => P[i].clone().add(P[j]).add(P[k]).multiplyScalar(1/3);
    // оболочки по общим вершинам: номер у каждого треугольника, первые треугольники
    const compsOf = T => {
      const par = T.map((_, i) => i), root = i => { while(par[i] !== i){ par[i] = par[par[i]]; i = par[i]; } return i; };
      const byV = new Map();
      T.forEach((t, i) => { for(const v of t){ const j = byV.get(v); if(j === undefined) byV.set(v, i); else { const r1 = root(i), r2 = root(j); if(r1 !== r2) par[r1] = r2; } } });
      const idx = new Map(), of = [], first = [];
      T.forEach((t, i) => { const r = root(i); if(!idx.has(r)){ idx.set(r, first.length); first.push(i); } of.push(idx.get(r)); });
      return {of, first};
    };
    // A: остаются оболочки снаружи B (у пересечения — внутри), в своём порядке
    const ca = compsOf(TA);
    const keepA = ca.first.map(i => inside(cen(TA[i]), TB) === (op === 'intersect'));
    let out = shell(TA.filter((t, i) => keepA[ca.of[i]]));
    // B: снаружи A — к объединению, внутри A — к пересечению и (вывернутой) к вычитанию
    const cb = compsOf(TB);
    cb.first.forEach((i0, ci) => {
      const inA = inside(cen(TB[i0]), TA), c = TB.filter((t, i) => cb.of[i] === ci);
      if(op === 'union' && !inA) out = out.concat(shell(c));
      if(op === 'intersect' && inA) out = out.concat(shell(c));
      if(op === 'subtract' && inA) out = out.concat(shell(c, true));
    });
    return new Float32Array(out);
  }
  // перетриангуляция одного треугольника с отрезками
  const retri = (tri, pl, segs) => {
    const n = pl.n, ax = Math.abs(n.x) > Math.abs(n.y) ? (Math.abs(n.x) > Math.abs(n.z) ? 0 : 2) : (Math.abs(n.y) > Math.abs(n.z) ? 1 : 2);
    const sg = [n.x, n.y, n.z][ax] >= 0 ? 1 : -1;
    const to2 = V => ax === 0 ? [V.y, sg * V.z] : ax === 1 ? [V.z, sg * V.x] : [V.x, sg * V.y];
    const loc = new Map(), X = [], G = [];
    // точка в углу треугольника (ключ редактора совпал с его вершиной, но
    // дальше допуска пула) — это сама вершина: иначе в одном месте две точки,
    // обход граней ломается и треугольник пропадает целиком (третья V-канавка
    // шестерни: 6.7 мм² стенки). Только свои углы: глобальная замена сливала
    // точку на ребре рядом с вершиной и давала немногообразное ребро. Бит в
    // бит с соседом из другого тела номера могут разойтись — редактор
    // сваривает по ключу, и по ключу сетка замкнута
    const cornerKey = new Map(tri.map(v => [keyOf(P[v].x, P[v].y, P[v].z), v]));
    const L = id => {
      const c = cornerKey.get(keyOf(P[id].x, P[id].y, P[id].z));
      if(c !== undefined) id = c;
      let l = loc.get(id); if(l === undefined){ l = X.length; X.push(to2(P[id])); G.push(id); loc.set(id, l); } return l;
    };
    const edges = new Set();
    const addE = (u, v) => { if(u !== v) edges.add(u < v ? u+'_'+v : v+'_'+u); };
    for(let e=0;e<3;e++){
      const i = tri[e], j = tri[(e+1)%3];
      const s = onEdge.get(EKey(i, j));
      const ds = new THREE.Vector3().subVectors(P[j], P[i]);
      const ch = [i, ...(s ? [...s].sort((p, q) => new THREE.Vector3().subVectors(P[p], P[i]).dot(ds) - new THREE.Vector3().subVectors(P[q], P[i]).dot(ds)) : []), j];
      for(let c=0;c+1<ch.length;c++) addE(L(ch[c]), L(ch[c+1]));
    }
    const segE = new Set(); // рёбра-линии пересечения (и их куски после деления)
    for(const [p, q] of segs){ const u = L(p), v = L(q); if(u !== v){ addE(u, v); segE.add(u < v ? u+'_'+v : v+'_'+u); } }
    // рёбра на одной прямой, наложенные друг на друга (длинное поверх двух
    // коротких — у дна букв), делятся точками, лежащими на них
    for(const e of [...edges]){
      const [u, v] = e.split('_').map(Number), A = X[u], B = X[v];
      const dx = B[0]-A[0], dy = B[1]-A[1], L2 = dx*dx + dy*dy;
      const mids = [];
      for(let w=0; w<X.length; w++){
        if(w === u || w === v) continue;
        const cx = dx*(X[w][1]-A[1]) - dy*(X[w][0]-A[0]);
        if(cx*cx > EPS*EPS * L2) continue;
        const t = ((X[w][0]-A[0])*dx + (X[w][1]-A[1])*dy) / L2;
        if(t > 1e-9 && t < 1 - 1e-9) mids.push([t, w]);
      }
      if(!mids.length) continue;
      edges.delete(e);
      mids.sort((a, b) => a[0] - b[0]);
      const ch = [u, ...mids.map(m => m[1]), v];
      for(let c=0;c+1<ch.length;c++){
        addE(ch[c], ch[c+1]);
        if(segE.has(e)) segE.add(ch[c] < ch[c+1] ? ch[c]+'_'+ch[c+1] : ch[c+1]+'_'+ch[c]);
      }
    }
    // Линия пересечения, легшая вдоль существующего ребра, делится его
    // промежуточными вершинами — границей между областями должны стать и
    // куски: иначе через них область «внутри» срастается с «снаружи» (клин
    // V-канавки во всю высоту грани шестерни не вырезался вовсе)
    for(const e of segE) if(edges.has(e)){ const [u, v] = e.split('_').map(Number); constrPieces.add(EKey(G[u], G[v])); }
    const nb = X.map(() => []);
    for(const e of edges){ const [u, v] = e.split('_').map(Number); nb[u].push(v); nb[v].push(u); }
    for(let changed = true; changed;){ // висячие рёбра мешают обходу граней
      changed = false;
      for(let v=0;v<X.length;v++) if(nb[v].length === 1){ const w = nb[v][0]; nb[w] = nb[w].filter(x => x !== v); nb[v] = []; changed = true; }
    }
    for(let v=0;v<X.length;v++) nb[v].sort((p, q) => Math.atan2(X[p][1]-X[v][1], X[p][0]-X[v][0]) - Math.atan2(X[q][1]-X[v][1], X[q][0]-X[v][0]));
    const used = new Set(), loops = [];
    for(let u=0;u<X.length;u++) for(const v of nb[u]){
      if(used.has(u+'>'+v)) continue;
      const loop = []; let a = u, b = v, guard = edges.size * 2 + 4;
      while(guard-- > 0 && !used.has(a+'>'+b)){
        used.add(a+'>'+b); loop.push(a);
        const lst = nb[b], idx = lst.indexOf(a);
        const c = lst[(idx - 1 + lst.length) % lst.length];
        a = b; b = c;
      }
      loops.push(loop);
    }
    const area = lp => { let s = 0; for(let i=0;i<lp.length;i++){ const p = X[lp[i]], q = X[lp[(i+1)%lp.length]]; s += p[0]*q[1] - q[0]*p[1]; } return s / 2; };
    const faces = [], holes = [];
    for(const lp of loops){ const A = area(lp); if(A > 1e-14) faces.push({lp, A, holes: []}); else if(A < -1e-14) holes.push({lp, A}); }
    holes.sort((p, q) => p.A - q.A); holes.shift(); // самый отрицательный — сам треугольник
    const pip = (pt, lp) => { let c = false;
      for(let i=0, j=lp.length-1; i<lp.length; j=i++){ const a = X[lp[i]], b = X[lp[j]];
        if((a[1] > pt[1]) !== (b[1] > pt[1]) && pt[0] < (b[0]-a[0]) * (pt[1]-a[1]) / (b[1]-a[1]) + a[0]) c = !c; }
      return c; };
    for(const h of holes){
      const p = X[h.lp[0]], q = X[h.lp[1]], dx = q[0]-p[0], dy = q[1]-p[1];
      const pt = [(p[0]+q[0])/2 - dy*1e-4, (p[1]+q[1])/2 + dx*1e-4];
      let host = null;
      for(const fc of faces) if(pip(pt, fc.lp) && (!host || fc.A < host.A)) host = fc;
      if(host) host.holes.push(h.lp);
    }
    const out = [];
    const segCross = (p1, p2, p3, p4) => {
      const d = (a, b, c) => (b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0]);
      const d1 = d(p3, p4, p1), d2 = d(p3, p4, p2), d3 = d(p1, p2, p3), d4 = d(p1, p2, p4);
      return ((d1 > 0 && d2 < 0) || (d1 < 0 && d2 > 0)) && ((d3 > 0 && d4 < 0) || (d3 < 0 && d4 > 0));
    };
    for(const fc of faces){
      const faceStart = out.length;
      let poly = fc.lp.slice();
      for(const h of fc.holes.sort((p, q) => Math.max(...q.map(v => X[v][0])) - Math.max(...p.map(v => X[v][0])))){
        let hi = 0; h.forEach((v, i) => { if(X[v][0] > X[h[hi]][0]) hi = i; });
        const hv = h[hi];
        const cand = poly.map((v, i) => i).sort((i, j) => (X[poly[i]][0]-X[hv][0])**2 + (X[poly[i]][1]-X[hv][1])**2 - (X[poly[j]][0]-X[hv][0])**2 - (X[poly[j]][1]-X[hv][1])**2);
        let oi = cand[0];
        const rings = [poly, ...fc.holes];
        // мост не должен пересекать рёбра и проходить через вершины (коллинеарные
        // рёбра отверстия на одной прямой с мостом segCross не видит)
        const onBridge = (A, B, w) => {
          const cx = (B[0]-A[0])*(w[1]-A[1]) - (B[1]-A[1])*(w[0]-A[0]);
          const L2 = (B[0]-A[0])**2 + (B[1]-A[1])**2;
          if(cx*cx > 1e-12 * L2) return false;
          const t = ((w[0]-A[0])*(B[0]-A[0]) + (w[1]-A[1])*(B[1]-A[1])) / L2;
          return t > 1e-9 && t < 1 - 1e-9;
        };
        for(const i of cand){
          let clear = true;
          for(const r of rings){
            for(let k=0;k<r.length && clear;k++){
              if(segCross(X[poly[i]], X[hv], X[r[k]], X[r[(k+1)%r.length]])) clear = false;
              else if(r[k] !== poly[i] && r[k] !== hv && onBridge(X[poly[i]], X[hv], X[r[k]])) clear = false;
            }
            if(!clear) break;
          }
          if(clear){ oi = i; break; }
        }
        poly = poly.slice(0, oi+1).concat(h.slice(hi), h.slice(0, hi), [hv, poly[oi]], poly.slice(oi+1));
      }
      const cr = (a, b, c) => (X[b][0]-X[a][0])*(X[c][1]-X[a][1]) - (X[b][1]-X[a][1])*(X[c][0]-X[a][0]);
      const idx = poly.slice();
      // Обход куска может прийти по часовой (после мостов к отверстиям или
      // когда грань смотрит против базиса): «отрезание ушей» ждёт обхода
      // против часовой, иначе ни один угол не подходит и кусок остаётся
      // необработанным — так падала булева на тонком четырёхугольнике.
      // Разворачиваем обход, а выходные треугольники возвращаем как были
      const cw = area(idx) < 0;
      if(cw) idx.reverse();
      const emit = (a, b, c) => out.push(cw ? [G[c], G[b], G[a]] : [G[a], G[b], G[c]]);
      const lid = new Map(); // глобальный номер → локальный (для проверки площадей)
      G.forEach((g, i) => { if(!lid.has(g)) lid.set(g, i); });
      const outStart = out.length;
      let guard = idx.length * idx.length + 10;
      while(idx.length > 3 && guard-- > 0){
        let cut = -1;
        // два прохода: сначала уши с допуском EPS (расстояния — у координат
        // из Float32 шум ~1e-6, и «ухо» из трёх точек на одной прямой давало
        // щепку и Т-стык), если таких нет — честно тонкие уши
        for(const tol of [EPS, 0]){
          for(let i=0;i<idx.length && cut < 0;i++){
            const a = idx[(i-1+idx.length)%idx.length], b = idx[i], c = idx[(i+1)%idx.length];
            const len = (p, q) => Math.hypot(X[q][0]-X[p][0], X[q][1]-X[p][1]) || 1;
            const lab = len(a, b), lbc = len(b, c), lca = len(c, a);
            if(cr(a, b, c) / lca <= (tol || 1e-12)) continue;
            let ok = true;
            for(const w of idx){ // точка на самой диагонали a–c тоже мешает: иначе Т-стык
              if(w === a || w === b || w === c) continue;
              if(cr(a, b, w) / lab > tol && cr(b, c, w) / lbc > tol && cr(c, a, w) / lca > -tol){ ok = false; break; }
            }
            if(ok) cut = i;
          }
          if(cut >= 0) break;
        }
        if(cut < 0) break;
        emit(idx[(cut-1+idx.length)%idx.length], idx[cut], idx[(cut+1)%idx.length]);
        idx.splice(cut, 1);
      }
      if(idx.length === 3) emit(idx[0], idx[1], idx[2]);
      else if(idx.length > 3){
        // застрял на щепке уже EPS (точки почти на одной прямой, любое ухо
        // перекрыто соседней точкой): веер — топологически замкнут, ширина
        // и так нулевая
        let per = 0; for(let i=0;i<idx.length;i++){ const p = X[idx[i]], q = X[idx[(i+1)%idx.length]]; per += Math.hypot(q[0]-p[0], q[1]-p[1]); }
        if(Math.abs(area(idx)) > EPS * per){
          // Застряли на настоящем куске: значит раньше срезали «ухо», которое
          // срезать было нельзя (допуск EPS), и остаток запутался. Раскладываем
          // ВЕСЬ кусок заново проверенным earcut из three — он держит и тонкие,
          // и невыпуклые контуры. Обход берём как у исходного куска
          const cont = poly.map(i => new THREE.Vector2(X[i][0], X[i][1]));
          const faces = THREE.ShapeUtils.triangulateShape(cont, []);
          if(!faces || !faces.length) throw new Error('could not triangulate an intersected triangle');
          out.length = outStart;
          const want = area(poly) >= 0 ? 1 : -1;
          for(const f of faces){
            const i0 = poly[f[0]], i1 = poly[f[1]], i2 = poly[f[2]];
            const cr2 = (X[i1][0]-X[i0][0])*(X[i2][1]-X[i0][1]) - (X[i1][1]-X[i0][1])*(X[i2][0]-X[i0][0]);
            out.push(cr2 * want >= 0 ? [G[i0], G[i1], G[i2]] : [G[i0], G[i2], G[i1]]);
          }
        }
        else for(let i=1;i+1<idx.length;i++) emit(idx[0], idx[i], idx[i+1]);
      }
      // Проверка: сумма площадей треугольников куска = площадь контура минус
      // отверстия. Мосты к нескольким отверстиям (буквы A и B в одной грани
      // куба) при иных положениях давали наложение — грань покрыта дважды,
      // после булевой 59 открытых и 27 немногообразных рёбер. Тогда кусок
      // раскладывается заново earcut'ом three с отверстиями
      if(fc.holes.length){
        const triA = t => { const [a, b, c] = t.map(g => X[lid.get(g)]);
          return Math.abs((b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0])) / 2; };
        let got = 0; for(let i=faceStart;i<out.length;i++) got += triA(out[i]);
        let want = Math.abs(fc.A); for(const h of fc.holes) want -= Math.abs(area(h));
        if(Math.abs(got - want) > 1e-9 + 1e-6 * Math.abs(fc.A)){
          const v2 = i => new THREE.Vector2(X[i][0], X[i][1]);
          const tri = THREE.ShapeUtils.triangulateShape(fc.lp.map(v2), fc.holes.map(h => h.map(v2)));
          if(tri && tri.length){
            const all = fc.lp.concat(...fc.holes), sg = area(fc.lp) >= 0 ? 1 : -1;
            out.length = faceStart;
            for(const f of tri){
              const i0 = all[f[0]], i1 = all[f[1]], i2 = all[f[2]];
              const c2 = (X[i1][0]-X[i0][0])*(X[i2][1]-X[i0][1]) - (X[i1][1]-X[i0][1])*(X[i2][0]-X[i0][0]);
              out.push(c2 * sg >= 0 ? [G[i0], G[i1], G[i2]] : [G[i0], G[i2], G[i1]]);
            }
          }
        }
      }
    }
    return out;
  };
  const frags = []; // {ids, side, parent}
  const constrPieces = new Set();
  const cut = (T, pl, segs, side) => T.forEach((t, i) => {
    const s = segs.get(i);
    const touched = s || t.some((v, e) => onEdge.has(EKey(v, t[(e+1)%3])));
    if(!touched){ frags.push({ids: t, side, parent: i}); return; }
    for(const fr of retri(t, pl[i], s || [])) frags.push({ids: fr, side, parent: i});
  });
  cut(TA, plA, segA, 0); cut(TB, plB, segB, 1);
  // совпавшие с чужой гранью куски: попутно (same) или встречно (opposite)
  const onState = frags.map(fr => {
    const cop = (fr.side === 0 ? copA : copB).get(fr.parent);
    if(!cop) return null;
    const [p, q, r] = fr.ids, c = P[p].clone().add(P[q]).add(P[r]).multiplyScalar(1/3);
    const myN = (fr.side === 0 ? plA : plB)[fr.parent].n;
    for(const o of cop){
      const T = fr.side === 0 ? TB : TA, pl = (fr.side === 0 ? plB : plA)[o];
      const loc = locate(c, T[o], pl.n);
      if(!loc.out) return pl.n.dot(myN) > 0 ? 'same' : 'opposite';
    }
    return null;
  });
  const constr = constrPieces;
  for(const M of [segA, segB]) for(const L of M.values()) for(const [p, q] of L) constr.add(EKey(p, q));
  // Ребро, лежащее на цепочке граничных отрезков, — тоже граница. Линия
  // пересечения на неплоской грани идёт почти коллинеарными точками, и
  // earcut срезает «уши» в них: хорда поверх цепочки появляется у кусков по
  // обе стороны линии, и без этой проверки они склеивались в одну область
  // (вырез поперёк шва полки съедал всё тело). Следующая точка цепочки — с
  // наименьшим продвижением вдоль ребра: от порядка обхода не зависит. Бит в бит с ядром
  const cAdj = new Map();
  for(const ek of constr){ const [a, b] = ek.split('_').map(Number);
    (cAdj.get(a) || cAdj.set(a, []).get(a)).push(b); (cAdj.get(b) || cAdj.set(b, []).get(b)).push(a); }
  const covered = (u, v) => {
    if(!cAdj.has(u) || !cAdj.has(v)) return false;
    const pu = P[u], d = new THREE.Vector3().subVectors(P[v], pu), l2 = d.lengthSq();
    if(l2 < 1e-24) return false;
    const tol = Math.min(5e-5, 1e-2 * Math.sqrt(l2));
    let cur = u, tc = 0;
    for(let it = 0; it < 64; it++){
      const nb = cAdj.get(cur); if(!nb) return false;
      let bt = 0, bw = -1;
      for(const w of nb){
        const t = new THREE.Vector3().subVectors(P[w], pu).dot(d) / l2;
        if(!(t > tc + 1e-12 && t <= 1 + 1e-9)) continue;
        if(P[w].distanceToSquared(pu.clone().addScaledVector(d, t)) > tol * tol) continue;
        if(bw < 0 || t < bt || (t === bt && w < bw)){ bt = t; bw = w; }
      }
      if(bw < 0) return false;
      if(bw === v) return true;
      cur = bw; tc = bt;
    }
    return false;
  };
  const par = frags.map((_, i) => i);
  const root = i => { while(par[i] !== i){ par[i] = par[par[i]]; i = par[i]; } return i; };
  // сколько кусков одного тела у ребра: хорда над цепочкой — граница, только
  // если у неё три куска и больше (куски с обеих сторон линии и «ухо» между
  // ними). Два куска — обычное ребро: «ухо» нулевой площади с одной стороны
  // (четыре конуса из одной точки) остаётся в своей области
  const eCount = new Map();
  frags.forEach((fr, i) => { if(onState[i]) return; for(let e=0;e<3;e++){
    const k = fr.side + '#' + EKey(fr.ids[e], fr.ids[(e+1)%3]); eCount.set(k, (eCount.get(k) || 0) + 1); } });
  const byEdge = new Map();
  frags.forEach((fr, i) => { if(onState[i]) return; for(let e=0;e<3;e++){
    const ek = EKey(fr.ids[e], fr.ids[(e+1)%3]);
    if(constr.has(ek)) continue;
    if(eCount.get(fr.side + '#' + ek) >= 3 && covered(Math.min(fr.ids[e], fr.ids[(e+1)%3]), Math.max(fr.ids[e], fr.ids[(e+1)%3]))) continue;
    const k = fr.side + '#' + ek, j = byEdge.get(k);
    if(j === undefined) byEdge.set(k, i); else { const r1 = root(i), r2 = root(j); if(r1 !== r2) par[r1] = r2; }
  }});
  const comps = new Map();
  frags.forEach((fr, i) => { if(onState[i]) return; const r = root(i); if(!comps.has(r)) comps.set(r, []); comps.get(r).push(i); });
  const keep = new Array(frags.length).fill(false), flip = new Array(frags.length).fill(false);
  for(const list of comps.values()){
    let best = list[0], ba = -1;
    for(const i of list){ const [p, q, r] = frags[i].ids;
      const ar = new THREE.Vector3().subVectors(P[q], P[p]).cross(new THREE.Vector3().subVectors(P[r], P[p])).lengthSq();
      if(ar > ba){ ba = ar; best = i; } }
    const fr = frags[best], [p, q, r] = fr.ids;
    const inOther = inside(P[p].clone().add(P[q]).add(P[r]).multiplyScalar(1/3), fr.side === 0 ? TB : TA);
    let k, fl = false;
    // пересечение: от обоих тел остаётся то, что внутри другого, обход не
    // трогаем — так по двум видам чертежа получается тело, совпадающее с
    // каждым силуэтом (классический приём blueprint-моделирования)
    if(op === 'intersect') k = inOther;
    else if(op === 'union') k = !inOther;
    else { if(fr.side === 0) k = !inOther; else { k = inOther; fl = true; } }
    for(const i of list){ keep[i] = k; flip[i] = fl; }
  }
  frags.forEach((fr, i) => {
    const st = onState[i]; if(!st) return;
    // объединение: попутные — одна грань (от A), встречные — исчезают;
    // вычитание: грань A остаётся только там, где B подходит к ней встречно
    if(op === 'union' || op === 'intersect') keep[i] = st === 'same' && fr.side === 0;
    else keep[i] = st === 'opposite' && fr.side === 0;
  });
  const arr = [];
  frags.forEach((fr, i) => {
    if(!keep[i]) return;
    const [p, q, r] = flip[i] ? [fr.ids[0], fr.ids[2], fr.ids[1]] : fr.ids;
    for(const id of [p, q, r]) arr.push(P[id].x, P[id].y, P[id].z);
  });
  return new Float32Array(arr);
}
// дыры и рёбра на три грани в массиве вершин (как open/nonmanifold у get_state)
function meshHealthOf(pos){
  const cnt = new Map();
  for(let o=0;o<pos.length;o+=9){
    const ux=pos[o+3]-pos[o], uy=pos[o+4]-pos[o+1], uz=pos[o+5]-pos[o+2];
    const vx=pos[o+6]-pos[o], vy=pos[o+7]-pos[o+1], vz=pos[o+8]-pos[o+2];
    if(Math.hypot(uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx) < 1e-6) continue;
    for(let e=0;e<3;e++){
      const o1 = o+e*3, o2 = o+((e+1)%3)*3;
      const k1 = keyOf(pos[o1],pos[o1+1],pos[o1+2]), k2 = keyOf(pos[o2],pos[o2+1],pos[o2+2]);
      if(k1 === k2) continue;
      const ek = k1 < k2 ? k1+'|'+k2 : k2+'|'+k1;
      cnt.set(ek, (cnt.get(ek) || 0) + 1);
    }
  }
  let open = 0, nm = 0;
  for(const c of cnt.values()){ if(c === 1) open++; else if(c > 2) nm++; }
  return {open, nm};
}
// полный цикл заживления до сходимости: одиночный прогон оставляет сотни
// Т-стыков, когда стенки новой экструзии скользят вдоль старых стенок
// (например, поднятые донья гравировки); healTJunctions чинит ≤16 за вызов
// Сварка вершин ближе eps. BSP выдаёт одну и ту же точку пересечения с
// разницей в один квант округления (0.001 мм): ключи вершин расходятся, и в
// сетке остаются щели (два скругления с общим углом давали 6 открытых рёбер)
function weldVertices(eps){
  const pos = mesh.geometry.attributes.position.array;
  if(geomRustOn()){ // на Rust (core/), бит в бит; сетка правится на месте, как в JS
    const out = geomCoreRun('zc_weld_vertices', pos, eps);
    if(!out) return false;
    pos.set(out);
    mesh.geometry.attributes.position.needsUpdate = true;
    return true;
  }
  const grid = new Map();
  const cellKey = (i, j, k) => i + ',' + j + ',' + k;
  let changed = false;
  for(let i=0;i<pos.length;i+=3){
    const x = pos[i], y = pos[i+1], z = pos[i+2];
    const ci = Math.floor(x/eps), cj = Math.floor(y/eps), ck = Math.floor(z/eps);
    let hit = null;
    for(let a=-1;a<=1 && !hit;a++) for(let b=-1;b<=1 && !hit;b++) for(let c=-1;c<=1 && !hit;c++){
      const arr = grid.get(cellKey(ci+a, cj+b, ck+c));
      if(!arr) continue;
      for(const r of arr)
        if(Math.abs(r[0]-x) <= eps && Math.abs(r[1]-y) <= eps && Math.abs(r[2]-z) <= eps){ hit = r; break; }
    }
    if(hit){
      if(hit[0] !== x || hit[1] !== y || hit[2] !== z){
        pos[i] = hit[0]; pos[i+1] = hit[1]; pos[i+2] = hit[2]; changed = true;
      }
    } else {
      const kk = cellKey(ci, cj, ck);
      let arr = grid.get(kk);
      if(!arr){ arr = []; grid.set(kk, arr); }
      arr.push([x, y, z]);
    }
  }
  if(changed) mesh.geometry.attributes.position.needsUpdate = true;
  return changed;
}
// Лишние вершины на прямых: BSP оставляет точки разрезов посреди прямых
// рёбер (стык скруглений), лечилка Т-стыков тянет к ним треугольники-иглы
// через всю грань. Короткая сторона иглы — сотые мм, и округление 0.001
// перекашивает её плоскость на градусы: грань распадается на треугольники
// с разной заливкой. Вершина, лежащая между двумя соседями на одной прямой,
// стягивается в ближайшего из них, если форма от этого не меняется: каждый
// её треугольник остаётся в своей плоскости и не выворачивается. Концы
// нарисованных линий и точки не трогаем — на них держатся области граней
function collapseCollinearVertices(){
  if(geomRustOn()){ // все 20 проходов с чисткой — один вызов ядра, бит в бит
    geomCoreGuides();
    const out = geomCoreRun('zc_collapse_collinear', mesh.geometry.attributes.position.array);
    if(out) setMeshFromArray(out);
    return geomCore.exports.zc_stat();
  }
  const TOL = 0.002;
  const protectedPts = [];
  for(const g of guides) protectedPts.push(g.a, g.b);
  for(const a of anchors) protectedPts.push(a.pos);
  // концы линий — по корзинам 0.02 мм: перебор всех концов на каждую вершину
  // (260 линий полки × 7 тысяч вершин) занимал почти всю чистку после фаски
  const PC = 0.02, pGrid = new Map(), pk = (x, y, z) => x + ',' + y + ',' + z;
  for(const P of protectedPts){
    const k = pk(Math.floor(P.x / PC), Math.floor(P.y / PC), Math.floor(P.z / PC));
    let l = pGrid.get(k); if(!l) pGrid.set(k, l = []); l.push(P);
  }
  const isProtected = v => {
    const x0 = Math.floor((v.x - 0.01) / PC), x1 = Math.floor((v.x + 0.01) / PC);
    const y0 = Math.floor((v.y - 0.01) / PC), y1 = Math.floor((v.y + 0.01) / PC);
    const z0 = Math.floor((v.z - 0.01) / PC), z1 = Math.floor((v.z + 0.01) / PC);
    for(let x=x0;x<=x1;x++) for(let y=y0;y<=y1;y++) for(let z=z0;z<=z1;z++){
      const l = pGrid.get(pk(x, y, z));
      if(l && l.some(P => P.distanceToSquared(v) < 1e-4)) return true;
    }
    return false;
  };
  const V = (arr, o) => new THREE.Vector3(arr[o], arr[o+1], arr[o+2]);
  let total = 0;
  for(let pass=0; pass<20; pass++){
    const pos = mesh.geometry.attributes.position.array;
    const nT = pos.length/9;
    const verts = new Map(); // key -> {p, tris:[{t, j}]}
    for(let t=0;t<nT;t++) for(let j=0;j<3;j++){
      const o = t*9 + j*3;
      const k = keyOf(pos[o], pos[o+1], pos[o+2]);
      let e = verts.get(k);
      if(!e){ e = {p: V(pos, o), tris: []}; verts.set(k, e); }
      e.tris.push({t, j});
    }
    const touched = new Uint8Array(nT);
    let n = 0;
    for(const [vk, ve] of verts){
      if(ve.tris.some(r => touched[r.t])) continue;
      const v = ve.p;
      if(isProtected(v)) continue;
      // соседи
      const nb = new Map();
      for(const r of ve.tris) for(let j=0;j<3;j++){
        if(j === r.j) continue;
        const o = r.t*9 + j*3;
        const k = keyOf(pos[o], pos[o+1], pos[o+2]);
        if(!nb.has(k)) nb.set(k, verts.get(k).p);
      }
      const nbl = [...nb.entries()];
      // пара соседей, между которыми v лежит на прямой
      let bestU = null, bestD = null, bestLen = 0, uDist = Infinity;
      for(let i=0;i<nbl.length;i++) for(let m=i+1;m<nbl.length;m++){
        const A = nbl[i][1], B = nbl[m][1];
        const AB = new THREE.Vector3().subVectors(B, A);
        const L = AB.length();
        if(L < 1e-6) continue;
        const d = AB.clone().multiplyScalar(1/L);
        const s = new THREE.Vector3().subVectors(v, A).dot(d);
        if(s <= 1e-6 || s >= L - 1e-6) continue;
        const F = A.clone().addScaledVector(d, s);
        if(F.distanceTo(v) > TOL) continue;
        if(L > bestLen){ bestLen = L; bestD = d; }
        for(const [k, P] of [nbl[i], nbl[m]]){
          const dist = P.distanceTo(v);
          if(dist < uDist){ uDist = dist; bestU = k; }
        }
      }
      if(!bestU) continue;
      const u = nb.get(bestU), d = bestD;
      const onLine = X => {
        const w = new THREE.Vector3().subVectors(X, v);
        return w.addScaledVector(d, -w.dot(d)).length() < TOL;
      };
      let ok = true;
      for(const r of ve.tris){
        const o = r.t*9;
        const a = V(pos, o + ((r.j+1)%3)*3), b = V(pos, o + ((r.j+2)%3)*3);
        const ka = keyOf(a.x,a.y,a.z), kb = keyOf(b.x,b.y,b.z);
        if(ka === bestU || kb === bestU) continue; // треугольник на ребре v-u схлопнется
        if(!onLine(a) && !onLine(b)){
          // b должна лежать в плоскости, натянутой на прямую и точку a
          const nrm = new THREE.Vector3().subVectors(a, v).cross(d);
          const L = nrm.length();
          if(L < 1e-9 || Math.abs(new THREE.Vector3().subVectors(b, v).dot(nrm)) / L > TOL){ ok = false; break; }
        }
        // обход не должен вывернуться
        const nOld = new THREE.Vector3().subVectors(a, v).cross(new THREE.Vector3().subVectors(b, v));
        const nNew = new THREE.Vector3().subVectors(a, u).cross(new THREE.Vector3().subVectors(b, u));
        if(nNew.length() > 1e-6 && nOld.dot(nNew) <= 0){ ok = false; break; }
      }
      if(!ok) continue;
      for(const r of ve.tris){
        const o = r.t*9 + r.j*3;
        pos[o] = u.x; pos[o+1] = u.y; pos[o+2] = u.z;
        touched[r.t] = 1;
      }
      n++;
    }
    if(!n) break;
    total += n;
    mesh.geometry.attributes.position.needsUpdate = true;
    cleanupMesh();
  }
  return total;
}
// Щель-трещина от булевых: петля из нескольких почти коллинеарных точек на
// ребре (площадь ~0, периметр доли мм) — не дырка, а осколок. Закрываем
// веером (петли boundaryLoops уже развёрнуты наружу). Настоящие дыры не трогаем
function closeSliverHoles(){
  const loops = boundaryLoops().filter(L => {
    if(L.length > 8) return false;
    const ar = new THREE.Vector3();
    for(let i=1;i+1<L.length;i++) ar.add(new THREE.Vector3().subVectors(L[i], L[0]).cross(new THREE.Vector3().subVectors(L[i+1], L[0])));
    let per = 0;
    for(let i=0;i<L.length;i++) per += L[i].distanceTo(L[(i+1)%L.length]);
    return ar.length()/2 < 0.05 && per < 2;
  });
  if(!loops.length) return 0;
  const pos = mesh.geometry.attributes.position.array;
  const add = [];
  const merge = new Map(); // ключ вершины -> куда стянуть
  for(const L of loops){
    let per = 0;
    for(let i=0;i<L.length;i++) per += L[i].distanceTo(L[(i+1)%L.length]);
    // трещина в сотые мм из коллинеарных точек: треугольник нулевой площади
    // cleanupMesh выбросит — такие точки просто стягиваем в одну
    if(per < 0.05){ for(const P of L) merge.set(keyOf(P.x,P.y,P.z), L[0]); continue; }
    for(let i=1;i+1<L.length;i++)
      for(const P of [L[0], L[i], L[i+1]]) add.push(P.x, P.y, P.z);
  }
  if(merge.size) for(let i=0;i<pos.length;i+=3){
    const T = merge.get(keyOf(pos[i], pos[i+1], pos[i+2]));
    if(T){ pos[i] = T.x; pos[i+1] = T.y; pos[i+2] = T.z; }
  }
  const out = new Float32Array(pos.length + add.length);
  out.set(pos); out.set(add, pos.length);
  setMeshFromArray(out);
  return loops.length;
}
// Сварка только краёв трещин: вершины открытых рёбер (у ребра один
// треугольник), стоящие ближе eps друг к другу, сводятся в одну. Общая сварка
// 0.012 мм трогала и здоровые места (вырез 200–250° получал дыры)
function weldOpenVertices(eps){
  const pos = mesh.geometry.attributes.position.array, cnt = new Map(), ends = new Map();
  for(let o=0;o<pos.length;o+=9){
    const ux=pos[o+3]-pos[o], uy=pos[o+4]-pos[o+1], uz=pos[o+5]-pos[o+2];
    const vx=pos[o+6]-pos[o], vy=pos[o+7]-pos[o+1], vz=pos[o+8]-pos[o+2];
    if(Math.hypot(uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx) < 1e-6) continue;
    for(let e=0;e<3;e++){
      const o1=o+e*3, o2=o+((e+1)%3)*3;
      const k1=keyOf(pos[o1],pos[o1+1],pos[o1+2]), k2=keyOf(pos[o2],pos[o2+1],pos[o2+2]);
      if(k1 === k2) continue;
      const ek = k1<k2 ? k1+'|'+k2 : k2+'|'+k1;
      cnt.set(ek, (cnt.get(ek)||0) + 1);
      ends.set(k1, [pos[o1],pos[o1+1],pos[o1+2]]); ends.set(k2, [pos[o2],pos[o2+1],pos[o2+2]]);
    }
  }
  const open = new Map(); // ключ -> позиция
  for(const [ek, c] of cnt){ if(c !== 1) continue; for(const k of ek.split('|')) open.set(k, ends.get(k)); }
  if(open.size < 2) return 0;
  const grid = new Map(), target = new Map();
  const cell = (x,y,z) => Math.floor(x/eps)+','+Math.floor(y/eps)+','+Math.floor(z/eps);
  for(const [k, p] of open){
    let hit = null;
    const ci = Math.floor(p[0]/eps), cj = Math.floor(p[1]/eps), ck = Math.floor(p[2]/eps);
    for(let a=-1;a<=1 && !hit;a++) for(let b=-1;b<=1 && !hit;b++) for(let c=-1;c<=1 && !hit;c++){
      for(const r of grid.get((ci+a)+','+(cj+b)+','+(ck+c)) || [])
        if(Math.abs(r[0]-p[0]) <= eps && Math.abs(r[1]-p[1]) <= eps && Math.abs(r[2]-p[2]) <= eps){ hit = r; break; }
    }
    if(hit){ target.set(k, hit); continue; }
    const cc = cell(p[0], p[1], p[2]);
    let arr = grid.get(cc); if(!arr){ arr = []; grid.set(cc, arr); }
    arr.push(p);
  }
  if(!target.size) return 0;
  for(let i=0;i<pos.length;i+=3){
    const T = target.get(keyOf(pos[i], pos[i+1], pos[i+2]));
    if(T){ pos[i] = T[0]; pos[i+1] = T[1]; pos[i+2] = T[2]; }
  }
  mesh.geometry.attributes.position.needsUpdate = true;
  return target.size;
}
// рёбра с одним треугольником — по тем же ключам, по которым рисуются рёбра
function openEdgeCount(){
  if(geomRustOn()) return geomCoreCall('zc_open_edge_count', mesh.geometry.attributes.position.array); // то же на Rust (core/), бит в бит
  const pos = mesh.geometry.attributes.position.array, cnt = new Map();
  for(let o=0;o<pos.length;o+=9){
    // вырожденный треугольник (площадь 0) — не грань, как в extractEdges
    const ux=pos[o+3]-pos[o], uy=pos[o+4]-pos[o+1], uz=pos[o+5]-pos[o+2];
    const vx=pos[o+6]-pos[o], vy=pos[o+7]-pos[o+1], vz=pos[o+8]-pos[o+2];
    if(Math.hypot(uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx) < 1e-6) continue;
    for(let e=0;e<3;e++){
    const o1=o+e*3, o2=o+((e+1)%3)*3;
    const k1=keyOf(pos[o1],pos[o1+1],pos[o1+2]), k2=keyOf(pos[o2],pos[o2+1],pos[o2+2]);
    if(k1 === k2) continue;
    const ek = k1<k2 ? k1+'|'+k2 : k2+'|'+k1;
    cnt.set(ek, (cnt.get(ek)||0) + 1);
    }
  }
  let n = 0; for(const c of cnt.values()) if(c === 1) n++;
  return n;
}
// turnedEdgeCount: рёбра ровно на двух треугольниках, которые обходят его в
// одну сторону — один вывернут. Бит в бит с turned_edge_count (cracks.rs)
function turnedEdgeCount(pos){
  if(geomRustOn()) return geomCoreCall('zc_turned_edge_count', pos);
  const cnt = new Map();
  for(let o=0;o<pos.length;o+=9){
    const k = [0, 3, 6].map(j => keyOf(pos[o+j], pos[o+j+1], pos[o+j+2]));
    for(let e=0;e<3;e++){
      const a = k[e], b = k[(e+1)%3];
      if(a === b) continue;
      const ek = a < b ? a+'|'+b : b+'|'+a;
      let c = cnt.get(ek); if(!c) cnt.set(ek, c = [0, 0]);
      c[0]++; c[1] += a < b ? 1 : -1;
    }
  }
  let n = 0; for(const c of cnt.values()) if(c[0] === 2 && c[1] !== 0) n++;
  return n;
}
// Лоскут-игла, прилипший к ребру: треугольник нулевой высоты, чья длинная
// сторона — ребро, у которого уже три треугольника, а две короткие — ничьи.
// Его рёбра рисовались обрывками у выреза. Лишний треугольник выбрасываем
function dropFlapSlivers(){
  const pos = mesh.geometry.attributes.position.array, nT = pos.length/9;
  const key = (o) => keyOf(pos[o], pos[o+1], pos[o+2]);
  const ek = (a, b) => a < b ? a+'|'+b : b+'|'+a;
  const cnt = new Map();
  for(let t=0;t<nT;t++) for(let e=0;e<3;e++){
    const k = ek(key(t*9+e*3), key(t*9+((e+1)%3)*3));
    cnt.set(k, (cnt.get(k)||0) + 1);
  }
  const keep = [];
  let dropped = 0;
  for(let t=0;t<nT;t++){
    const o = t*9;
    const P = j => new THREE.Vector3(pos[o+j*3], pos[o+j*3+1], pos[o+j*3+2]);
    let e0 = 0, Lm = -1;
    for(let e=0;e<3;e++){ const L = P(e).distanceTo(P((e+1)%3)); if(L > Lm){ Lm = L; e0 = e; } }
    const h = Lm > 1e-9 ? new THREE.Vector3().subVectors(P(1), P(0)).cross(new THREE.Vector3().subVectors(P(2), P(0))).length() / Lm : 0;
    const kL = ek(key(o+e0*3), key(o+((e0+1)%3)*3));
    const k1 = ek(key(o+((e0+1)%3)*3), key(o+((e0+2)%3)*3)), k2 = ek(key(o+((e0+2)%3)*3), key(o+e0*3));
    if(h < 0.02 && cnt.get(kL) >= 3 && cnt.get(k1) === 1 && cnt.get(k2) === 1){ dropped++; continue; }
    for(let j=0;j<9;j++) keep.push(pos[o+j]);
  }
  if(dropped) setMeshFromArray(new Float32Array(keep));
  return dropped;
}
function healAll(){
  if(geomRustOn()){ // весь ремонт — один вызов ядра на Rust, бит в бит
    const out = geomCoreRun('zc_heal_all', mesh.geometry.attributes.position.array);
    if(out) setMeshFromArray(out);
    return;
  }
  weldVertices(0.0015); // полтора кванта: сшивает только «расщеплённые» точки
  cleanupMesh();
  healCoplanarOverlaps(); // самый дорогой проход — ровно один раз
  // Т-стыки: healTJunctions чинит ≤16 за вызов. Потолок 40 проходов (640
  // стыков) не хватал на вырез сразу нескольких областей (шесть сегментов
  // обода — 108 дыр оставалось); цикл и так выходит, когда сетка сошлась
  healTJLoop(250);
  healCracks();
  removeInvertedShells();
}
// Добивка после сшивки Т-стыков (общая для healAll и гравировки текста)
function healCracks(){
  if(geomRustOn()){ // вся добивка — один вызов ядра на Rust, бит в бит
    const out = geomCoreRun('zc_heal_cracks', mesh.geometry.attributes.position.array);
    if(out) setMeshFromArray(out);
    return;
  }
  // Трещины вдоль рёбер: точки пересечения у соседних граней после булевых
  // расходятся на сотые мм (65.59 и 65.60), обе стороны ребра остаются
  // «граничными» — рёбра рисовались обрывками линий вокруг выреза. Если после
  // сшивки такие остались — сварка крупнее (0.012 мм, на порядок мельче шага
  // 0.1) и досшивка. Только при трещинах: сварка «на всякий случай» ломала
  // здоровый вырез (у хорды 20–60° появлялись дыры)
  if(openEdgeCount() > 0 && weldOpenVertices(0.012)){
    healTJLoop(250);
  }
  if(dropFlapSlivers()) cleanupMesh();
  // соседние щели влияют друг на друга (закрыли одну — другая сменила
  // обход), поэтому несколько проходов до исчезновения
  for(let i=0;i<4 && closeSliverHoles();i++) cleanupMesh();
}
// знаковый объём меша по массиву позиций (дивергентная формула)
function meshVolumeOf(arr){
  let v = 0;
  for(let i=0;i<arr.length;i+=9)
    v += (arr[i]   * (arr[i+4]*arr[i+8] - arr[i+5]*arr[i+7])
        - arr[i+1] * (arr[i+3]*arr[i+8] - arr[i+5]*arr[i+6])
        + arr[i+2] * (arr[i+3]*arr[i+7] - arr[i+4]*arr[i+6])) / 6;
  return v;
}
// рёбра, на которых сходятся больше двух треугольников (касание углом, как
// у диагоналей пиксельного шрифта): тело замкнуто, но не «многообразно» —
// для печати такое место неоднозначно
function nonManifoldEdgeCount(){
  if(geomRustOn()) return geomCoreCall('zc_non_manifold_edge_count', mesh.geometry.attributes.position.array); // то же на Rust (core/), бит в бит
  const pos = mesh.geometry.attributes.position.array, cnt = new Map();
  for(let o=0;o<pos.length;o+=9) for(let e=0;e<3;e++){
    const o1=o+e*3, o2=o+((e+1)%3)*3;
    const k1=keyOf(pos[o1],pos[o1+1],pos[o1+2]), k2=keyOf(pos[o2],pos[o2+1],pos[o2+2]);
    if(k1 === k2) continue;
    const ek = k1<k2 ? k1+'|'+k2 : k2+'|'+k1;
    cnt.set(ek, (cnt.get(ek)||0) + 1);
  }
  let n = 0; for(const c of cnt.values()) if(c > 2) n++;
  return n;
}
// Загиб на Т-стыке: вершина r соседа u лежит на ребре x–y треугольника t,
// а u и t — через общее ребро a–b — смотрят в разные стороны и накрывают
// друг друга (u = кусок t, вывернутый наизнанку). Сетка замкнута, но
// folded_edges > 0 — так бывало на краю полосы накатки на стенке колпака
// (треугольнички 0.04 мм). Ремонт: t режем в точке r на два; тот, что
// совпадает с u обратным обходом, выпадает вместе с u; соседа w через
// ребро x–y тоже режем в r — стык честный, сетка остаётся замкнутой.
// Только щепки (площадь u < 0.05 мм²); за проход — непересекающиеся пары
function repairFoldPairs(pos, maxPasses = 4){
  if(geomRustOn()){ // то же на Rust (core/), бит в бит: Err ядра — там, где JS бросает исключение
    const n = geomCoreCall('zc_repair_fold_pairs', pos, maxPasses), X = geomCore.exports, st = X.zc_stat();
    if(st === 1) throw new Error('repairFoldPairs: a degenerate triangle has no third vertex');
    if(st === 2) return pos;
    return new Float32Array(X.memory.buffer, X.zc_out(), n).slice();
  }
  let cur = pos;
  for(let pass = 0; pass < maxPasses; pass++){
    const nT = cur.length / 9, P = new Map(), T = [];
    for(let t = 0; t < nT; t++){
      const k = [];
      for(let j = 0; j < 3; j++){
        const o = t*9 + j*3, kk = keyOf(cur[o], cur[o+1], cur[o+2]);
        if(!P.has(kk)) P.set(kk, [cur[o], cur[o+1], cur[o+2]]);
        k.push(kk);
      }
      T.push(k);
    }
    const half = new Map();
    for(let t = 0; t < nT; t++) for(let e = 0; e < 3; e++) half.set(T[t][e] + '>' + T[t][(e+1)%3], t);
    const nrm = t => {
      const [p, q, r] = T[t].map(k => P.get(k));
      const u = [q[0]-p[0], q[1]-p[1], q[2]-p[2]], v = [r[0]-p[0], r[1]-p[1], r[2]-p[2]];
      return [u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]];
    };
    // r на отрезке x–y (не в концах), с допуском 0.002 мм
    const onSeg = (r, x, y) => {
      const d = [y[0]-x[0], y[1]-x[1], y[2]-x[2]], L2 = d[0]*d[0] + d[1]*d[1] + d[2]*d[2];
      if(!(L2 > 0)) return false;
      const s = ((r[0]-x[0])*d[0] + (r[1]-x[1])*d[1] + (r[2]-x[2])*d[2]) / L2;
      if(s <= 1e-6 || s >= 1 - 1e-6) return false;
      return Math.hypot(x[0] + s*d[0] - r[0], x[1] + s*d[1] - r[1], x[2] + s*d[2] - r[2]) < 0.002;
    };
    const drop = new Set(), add = [], used = new Set();
    for(let t = 0; t < nT; t++){
      if(used.has(t)) continue;
      const nt = nrm(t), lt = Math.hypot(...nt);
      if(lt < 1e-12) continue;
      for(let e = 0; e < 3 && !used.has(t); e++){
        const a = T[t][e], b = T[t][(e+1)%3], u = half.get(b + '>' + a);
        if(u == null || used.has(u)) continue;
        const nu = nrm(u), lu = Math.hypot(...nu);
        if(lu < 1e-12 || lu / 2 > 0.5) continue; // бит в бит с ядром (afterbool.rs)
        if((nt[0]*nu[0] + nt[1]*nu[1] + nt[2]*nu[2]) / (lt * lu) > -0.98) continue;
        const r = T[u].find(k => k !== a && k !== b);
        // ребро t (не a–b), на котором лежит r
        for(let f = 0; f < 3; f++){
          if(f === e) continue;
          const x = T[t][f], y = T[t][(f+1)%3], o = T[t][(f+2)%3];
          if(!onSeg(P.get(r), P.get(x), P.get(y))) continue;
          const w = half.get(y + '>' + x);
          if(w == null || w === u || used.has(w)) break;
          const z = T[w].find(k => k !== x && k !== y);
          const parts = [[x, r, o], [r, y, o]];
          const us = new Set(T[u]);
          const keep = parts.filter(p => !(p.every(k => us.has(k))));
          if(keep.length !== 1) break; // не тот случай — t не накрывает u
          drop.add(t); drop.add(u); drop.add(w);
          add.push(keep[0], [y, r, z], [r, x, z]);
          for(const q of [t, u, w]) used.add(q);
          break;
        }
      }
    }
    if(!drop.size) break;
    const out = [];
    for(let t = 0; t < nT; t++) if(!drop.has(t)) for(const k of T[t]) out.push(...P.get(k));
    for(const tri of add) for(const k of tri) out.push(...P.get(k));
    cur = new Float32Array(out);
  }
  return cur;
}
// Т-стыки на треугольниках нулевой площади. Булева на длинных узких гранях
// (стенка Shell 1 × 69 мм под узором из тысяч клеток) отдаёт сетку, где
// точка лежит на середине чужого ребра, а к ней прилеплен вырожденный
// треугольник (a b c), c — между a и b. Формально сетка замкнута, но чистка
// выбрасывает вырожденные — и на их месте щели (кольцо сот: 96 открытых
// рёбер, после лечения 6 и загиб). Ремонт: соседа за длинной стороной (b a d)
// режем в точке c на (b c d) + (c a d) и вырожденный убираем — стык честный.
// Перед этим вершины ближе ключа редактора сварены (weldTinyEdges): иначе
// «средняя» точка у самого конца давала новые вырожденные без конца
function resolveDegenerate(arr){
  const P = new Map(), tris = [];
  const K = o => { const k = keyOf(arr[o], arr[o+1], arr[o+2]); if(!P.has(k)) P.set(k, [arr[o], arr[o+1], arr[o+2]]); return k; };
  for(let o=0;o<arr.length;o+=9) tris.push([K(o), K(o+3), K(o+6)]);
  const alive = [], em = new Map();
  const addE = i => { const t = tris[i]; for(let e=0;e<3;e++) em.set(t[e] + '>' + t[(e+1)%3], i); };
  const delE = i => { const t = tris[i]; for(let e=0;e<3;e++){ const k = t[e] + '>' + t[(e+1)%3]; if(em.get(k) === i) em.delete(k); } };
  const cross = t => { const a = P.get(t[0]), b = P.get(t[1]), c = P.get(t[2]);
    const ux = b[0]-a[0], uy = b[1]-a[1], uz = b[2]-a[2], vx = c[0]-a[0], vy = c[1]-a[1], vz = c[2]-a[2];
    return Math.hypot(uy*vz-uz*vy, uz*vx-ux*vz, ux*vy-uy*vx); };
  const len = (k1, k2) => { const a = P.get(k1), b = P.get(k2); return Math.hypot(a[0]-b[0], a[1]-b[1], a[2]-b[2]); };
  for(let i=0;i<tris.length;i++){
    const t = tris[i];
    alive[i] = !(t[0] === t[1] || t[1] === t[2] || t[0] === t[2]);
    if(alive[i]) addE(i);
  }
  const queue = [];
  for(let i=0;i<tris.length;i++) if(alive[i] && cross(tris[i]) < 1e-6) queue.push(i);
  let fixed = 0, guard = queue.length * 20 + 100;
  while(queue.length && guard-- > 0){
    const i = queue.pop();
    if(!alive[i]) continue;
    const t = tris[i];
    if(cross(t) >= 1e-6) continue;
    let li = 0, lm = -1;
    for(let e=0;e<3;e++){ const L = len(t[e], t[(e+1)%3]); if(L > lm){ lm = L; li = e; } }
    const a = t[li], b = t[(li+1)%3], c = t[(li+2)%3];
    const j = em.get(b + '>' + a);
    if(j === undefined || !alive[j] || j === i) continue;
    const t2 = tris[j], ib = t2.indexOf(b), d = t2[(ib+2)%3];
    if(t2[(ib+1)%3] !== a || d === c) continue;
    delE(i); delE(j); alive[i] = false; alive[j] = false;
    for(const nt of [[b, c, d], [c, a, d]]){
      const k = tris.length; tris.push(nt); alive[k] = true; addE(k);
      if(cross(nt) < 1e-6) queue.push(k);
    }
    fixed++;
  }
  if(!fixed) return arr;
  const out = [];
  for(let i=0;i<tris.length;i++) if(alive[i]) for(const k of tris[i]) out.push(...P.get(k));
  return new Float32Array(out);
}
function foldedEdgeCount(pos){
  const edges = new Map(), N = [];
  const a = new THREE.Vector3(), b = new THREE.Vector3(), c = new THREE.Vector3();
  for(let t=0;t<pos.length/9;t++){
    const o = t*9;
    a.fromArray(pos, o); b.fromArray(pos, o+3); c.fromArray(pos, o+6);
    const n = new THREE.Vector3().subVectors(b, a).cross(new THREE.Vector3().subVectors(c, a));
    N.push(n.lengthSq() > 1e-18 ? n.normalize() : null);
    for(let e=0;e<3;e++){
      const o1 = o + e*3, o2 = o + ((e+1)%3)*3;
      const k1 = keyOf(pos[o1], pos[o1+1], pos[o1+2]), k2 = keyOf(pos[o2], pos[o2+1], pos[o2+2]);
      if(k1 === k2) continue;
      const k = k1 < k2 ? k1+'|'+k2 : k2+'|'+k1;
      const L = edges.get(k); if(L) L.push(t); else edges.set(k, [t]);
    }
  }
  let n = 0;
  for(const L of edges.values()) if(L.length === 2 && N[L[0]] && N[L[1]] && N[L[0]].dot(N[L[1]]) < -0.98) n++;
  return n;
}
// Загиб — треугольник лёг на соседа в той же плоскости (как в foldKinds),
// обе третьи вершины по одну сторону общего ребра a–b. Ребро
// переворачивается: (a b r1) + (b a r2) → (a r2 r1) + (r2 b r1). Берётся,
// только если оба новых не вырождены, смотрят как больший из старых и ребра
// r1–r2 ещё нет. Ребро r1–r2 уже есть, а у a (или b) ровно три
// треугольника — «шатёр» нулевой высоты: вершина уходит, три треугольника
// становятся одним (r1 r2 b) или (a r2 r1). До четырёх проходов; null — нечего.
// Бит в бит с flip_folds (core/src/afterbool.rs)
function flipFolds(pos){
  if(geomRustOn()) return geomCoreRun('zc_flip_folds', pos); // то же на Rust (core/)
  let cur = pos, any = false;
  for(let pass = 0; pass < 4; pass++){
    const nT = cur.length / 9, P = new Map(), T = [];
    for(let t = 0; t < nT; t++){
      const k = [];
      for(let j = 0; j < 3; j++){
        const o = t*9 + j*3, kk = keyOf(cur[o], cur[o+1], cur[o+2]);
        if(!P.has(kk)) P.set(kk, [cur[o], cur[o+1], cur[o+2]]);
        k.push(kk);
      }
      T.push(k);
    }
    const half = new Map(), valence = new Map();
    for(let t = 0; t < nT; t++) for(let e = 0; e < 3; e++){
      half.set(T[t][e] + '>' + T[t][(e+1)%3], t);
      valence.set(T[t][e], (valence.get(T[t][e]) || 0) + 1);
    }
    const cr = (a, b, c) => {
      const u = [b[0]-a[0], b[1]-a[1], b[2]-a[2]], v = [c[0]-a[0], c[1]-a[1], c[2]-a[2]];
      return [u[1]*v[2]-u[2]*v[1], u[2]*v[0]-u[0]*v[2], u[0]*v[1]-u[1]*v[0]];
    };
    const dt = (a, b) => a[0]*b[0] + a[1]*b[1] + a[2]*b[2];
    const raw = t => cr(P.get(T[t][0]), P.get(T[t][1]), P.get(T[t][2]));
    const unit = t => { const n = raw(t), l2 = dt(n, n); if(!(l2 > 1e-18)) return null; const s = 1 / Math.sqrt(l2); return [n[0]*s, n[1]*s, n[2]*s]; };
    const off = (t, s, ns) => {
      const b = P.get(T[s][0]);
      let m = 0;
      for(let j = 0; j < 3; j++){
        const a = P.get(T[t][j]);
        const d = Math.abs((a[0]-b[0])*ns[0] + (a[1]-b[1])*ns[1] + (a[2]-b[2])*ns[2]);
        if(d > m) m = d;
      }
      return m;
    };
    const used = new Set(), add = [];
    for(let t = 0; t < nT; t++){
      if(used.has(t)) continue;
      const nt = unit(t);
      if(!nt) continue;
      for(let e = 0; e < 3; e++){
        const a = T[t][e], b = T[t][(e+1)%3], u = half.get(b + '>' + a);
        if(u == null || u === t || used.has(u)) continue;
        const nu = unit(u);
        if(!nu) continue;
        if(dt(nt, nu) >= -0.98 || !(off(t, u, nu) < 0.01 && off(u, t, nt) < 0.01)) continue;
        const r1 = T[t][(e+2)%3], r2 = T[u].find(k => k !== a && k !== b);
        if(r2 == null || r1 === r2) continue;
        const big = dt(raw(t), raw(t)) >= dt(raw(u), raw(u)) ? nt : nu;
        if(half.has(r1 + '>' + r2) || half.has(r2 + '>' + r1)){
          // шатёр: третий треугольник вершины a — с ребром r1→r2, у b — с r2→r1
          let done = false;
          for(const [v, we, tri] of [[a, r1 + '>' + r2, [r1, r2, b]], [b, r2 + '>' + r1, [a, r2, r1]]]){
            const w = half.get(we);
            if(w == null || valence.get(v) !== 3 || w === t || w === u || used.has(w) || !T[w].includes(v)) continue;
            const nn = cr(P.get(tri[0]), P.get(tri[1]), P.get(tri[2]));
            if(!(dt(nn, nn) > 1e-18 && dt(nn, big) > 0)) continue;
            used.add(t); used.add(u); used.add(w);
            add.push(tri);
            done = true;
            break;
          }
          if(done) break;
          continue;
        }
        const n1 = cr(P.get(a), P.get(r2), P.get(r1)), n2 = cr(P.get(r2), P.get(b), P.get(r1));
        if(!(dt(n1, n1) > 1e-18 && dt(n2, n2) > 1e-18)) continue;
        if(!(dt(n1, big) > 0 && dt(n2, big) > 0)) continue;
        used.add(t); used.add(u);
        add.push([a, r2, r1], [r2, b, r1]);
        break;
      }
    }
    if(!add.length) break;
    const out = [];
    for(let t = 0; t < nT; t++) if(!used.has(t)) for(const k of T[t]) out.push(...P.get(k));
    for(const tri of add) for(const k of tri) out.push(...P.get(k));
    cur = new Float32Array(out);
    any = true;
  }
  return any ? cur : null;
}
// Рёбра с треугольниками навстречу (как foldedEdgeCount) — на два вида.
// Загиб: треугольники лежат друг на друге (каждая вершина одного ближе
// 0.01 мм к плоскости другого) — плёнка или вывернутый треугольник, изъян.
// Клин: расходятся заметнее — честное тонкое лезвие материала.
// [загибы, клинья]. Бит в бит с fold_kinds (core/src/afterbool.rs)
// fixFolds: треугольник, сложенный на соседа в той же плоскости, — лестница
// retileFolds(pos): кусок плоскости с загибом — замостить заново.
//
// Зачем. Правка (сдвиг ребра, выдавливание) двигает вершину, которая лежит
// внутри плоской грани, а разбивка грани остаётся прежней: вершина переходит
// хорду веера, и две дольки веера оказываются навстречу друг другу — плёнка
// нулевой толщины. Переворот ребра тут не помогает (четырёхугольник
// невыпуклый, а то и самопересекающийся), парный ремонт — тоже (перекрытие
// частичное). Лечит только новая разбивка: взять кусок плоскости целиком,
// оставить его границу как есть и замостить внутренность заново
// (THREE.ShapeUtils.triangulateShape — earcut с дырами).
//
// Кусок — связные по ребру треугольники одной плоскости (ключ плоскости, как
// в healCoplanarOverlaps). Граница — рёбра куска, у которых внутри куска один
// хозяин: по ним пришиты стенки, поэтому они сохраняются дословно, и дыр не
// появляется. Порядок обхода — по треугольникам и рёбрам, а не перебором
// Map: иначе обход петель (а с ним и замощение) зависел бы от порядка ключей.
//
// Ворота внутри: площадь замощения обязана совпасть с площадью петель
// (контур минус дыры). Не совпала — контур сам себя пересекает и область
// неоднозначна: вершина уехала за дальнее ребро узкой грани (стенка толщиной
// 0.4 мм). Там порчена не разбивка, а геометрия, и кусок
// остаётся как был — пусть команда честно откажет.
//
// Исключение — волосок (заход 70): средняя ширина куска (площадь долек на
// полупериметр петель) меньше 0.01 мм. Щепка-полоска, веер от вершины почти
// на одной прямой с остальными: поворот FINAL на 30° округляет точки до
// 0.001 мм и переворачивает часть долек. Замостить её нечем, она
// выбрасывается целиком, шов зашивает healTJLoop за свечой.
// Бит в бит с retile_folds (core/src/retile.rs)
// local — седьмая свеча (заход 70): кусок, который целиком не замостить или
// замостить только с вырожденными дольками, замащивается местно — загнутые
// дольки и одно, два, три кольца соседей (как retile_folds_local)
function retileFolds(pos, local){
  if(geomRustOn()) return geomCoreRun('zc_retile_folds', pos, local ? 1 : 0); // то же на Rust (core/), бит в бит
  const nT = pos.length / 9;
  if(!nT) return null;
  const rk = x => Number.isNaN(x) ? 'NaN' : Math.round(x);
  const KS = [], NN = [], PK = [], PN = [];
  for(let t=0;t<nT;t++){
    const o = t*9, f = i => pos[o+i];
    KS.push([keyOf(f(0),f(1),f(2)), keyOf(f(3),f(4),f(5)), keyOf(f(6),f(7),f(8))]);
    const ux = f(3)-f(0), uy = f(4)-f(1), uz = f(5)-f(2);
    const vx = f(6)-f(0), vy = f(7)-f(1), vz = f(8)-f(2);
    const nx = uy*vz - uz*vy, ny = uz*vx - ux*vz, nz = ux*vy - uy*vx;
    const l2 = nx*nx + ny*ny + nz*nz;
    if(!(l2 > 1e-18)){ NN.push(null); PK.push(null); PN.push([0,0,0]); continue; }
    const l = Math.sqrt(l2);
    NN.push([nx/l, ny/l, nz/l]);
    let cx = nx/l, cy = ny/l, cz = nz/l;
    if(cx < -1e-4 || (Math.abs(cx) <= 1e-4 && (cy < -1e-4 || (Math.abs(cy) <= 1e-4 && cz < 0)))){ cx = -cx; cy = -cy; cz = -cz; }
    const d = cx*f(0) + cy*f(1) + cz*f(2);
    PK.push(rk(cx*200)+','+rk(cy*200)+','+rk(cz*200)+','+rk(d*20));
    PN.push([cx, cy, cz]);
  }
  const EK = (a, b) => a < b ? a+'|'+b : b+'|'+a;
  const owners = new Map();
  for(let t=0;t<nT;t++) for(let e=0;e<3;e++){
    const a = KS[t][e], b = KS[t][(e+1)%3];
    if(a === b) continue;
    const k = EK(a, b), L = owners.get(k);
    if(L) L.push(t); else owners.set(k, [t]);
  }
  // самая дальняя вершина t от плоскости s (как в foldKinds)
  const far = (t, s, ns) => {
    const A = t*9, B = s*9;
    let m = 0;
    for(let j=0;j<3;j++){
      const d = (pos[A+j*3] - pos[B]) * ns[0] + (pos[A+j*3+1] - pos[B+1]) * ns[1] + (pos[A+j*3+2] - pos[B+2]) * ns[2];
      if(Math.abs(d) > m) m = Math.abs(d);
    }
    return m;
  };
  const folded = [], isFolded = new Array(nT).fill(false);
  for(let t=0;t<nT;t++) for(let e=0;e<3;e++){
    const a = KS[t][e], b = KS[t][(e+1)%3];
    if(a === b) continue;
    const L = owners.get(EK(a, b));
    if(L.length !== 2) continue;
    const u = L[0] === t ? L[1] : L[0], na = NN[t], nb = NN[u];
    if(!na || !nb) continue;
    if(na[0]*nb[0] + na[1]*nb[1] + na[2]*nb[2] >= -0.98) continue;
    if(far(t, u, nb) >= 0.01 || far(u, t, na) >= 0.01) continue;
    if(!isFolded[t]){ isFolded[t] = true; folded.push(t); }
  }
  if(!folded.length) return null;
  // базис плоскости затравки и плоские координаты по карте coord (как to2s)
  const basis = seed => {
    const n = PN[seed], z = Math.abs(n[2]) < 0.9 ? [0,0,1] : [1,0,0];
    let u = [z[1]*n[2] - z[2]*n[1], z[2]*n[0] - z[0]*n[2], z[0]*n[1] - z[1]*n[0]];
    const ul = Math.sqrt(u[0]*u[0] + u[1]*u[1] + u[2]*u[2]), su = 1 / (ul === 0 ? 1 : ul);
    u = [u[0]*su, u[1]*su, u[2]*su];
    const v = [n[1]*u[2] - n[2]*u[1], n[2]*u[0] - n[0]*u[2], n[0]*u[1] - n[1]*u[0]];
    return [u, v];
  };
  const area2 = p => { let s = 0; for(let i=0;i<p.length;i++){ const q = p[(i+1)%p.length]; s += p[i][0]*q[1] - q[0]*p[i][1]; } return s / 2; };
  const inside = (p, poly) => {
    let c = false;
    for(let i=0;i<poly.length;i++){
      const a = poly[i], b = poly[(i+1)%poly.length];
      if((a[1] > p[1]) !== (b[1] > p[1])){
        const x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
        if(x > p[0]) c = !c;
      }
    }
    return c;
  };
  // замостить кусок comp заново: {tris, wantCcw, coord} | 'hair' | null
  const tile = (comp, seed, allowHair) => {
    // координата ключа — из долек самого куска (заход 70): в ячейке 0.001 мм
    // бывают разные точные вершины (бит в бит с retile.rs)
    const coord = new Map();
    for(const t of comp) for(let j=0;j<3;j++){
      const o = t*9 + j*3;
      if(!coord.has(KS[t][j])) coord.set(KS[t][j], [pos[o], pos[o+1], pos[o+2]]);
    }
    // рёбра куска: сколько хозяев внутри куска
    const cnt = new Map();
    for(const t of comp) for(let e=0;e<3;e++){
      const a = KS[t][e], b = KS[t][(e+1)%3];
      if(a === b) continue;
      const k = EK(a, b);
      cnt.set(k, (cnt.get(k) || 0) + 1);
    }
    for(const c of cnt.values()) if(c > 2) return null;   // ребро у трёх долек — кусок не поверхность
    // граница — в порядке обхода треугольников
    const border = [], seenE = new Set();
    for(const t of comp) for(let e=0;e<3;e++){
      const a = KS[t][e], b = KS[t][(e+1)%3];
      if(a === b) continue;
      const k = EK(a, b);
      if(cnt.get(k) !== 1 || seenE.has(k)) continue;
      seenE.add(k);
      border.push([a, b]);
    }
    if(!border.length) return null;
    const adj = new Map(), starts = [], seenV = new Set();
    for(const [a, b] of border){
      for(const [x, y] of [[a, b], [b, a]]){ const L = adj.get(x); if(L) L.push(y); else adj.set(x, [y]); }
      for(const k of [a, b]) if(!seenV.has(k)){ seenV.add(k); starts.push(k); }
    }
    for(const L of adj.values()) if(L.length !== 2) return null;   // вершина с тремя границами
    const loops = [], onLoop = new Set();
    let broke = false;
    for(const start of starts){
      if(onLoop.has(start)) continue;
      const lp = [start];
      onLoop.add(start);
      let prev = start, cur = adj.get(start)[0];
      while(cur !== start){
        lp.push(cur);
        onLoop.add(cur);
        const nb = adj.get(cur), nxt = nb[0] === prev ? nb[1] : nb[0];
        prev = cur; cur = nxt;
        if(lp.length > border.length){ broke = true; break; }
      }
      if(broke) break;
      loops.push(lp);
    }
    if(broke || !loops.length) return null;
    // плоские координаты — тот же базис, что в healCoplanarOverlaps
    const [u, v] = basis(seed);
    const to2 = k => { const q = coord.get(k); return [q[0]*u[0] + q[1]*u[1] + q[2]*u[2], q[0]*v[0] + q[1]*v[1] + q[2]*v[2]]; };
    const lp2 = loops.map(l => l.map(to2));
    // кто в кого вложен: нечётная глубина — дыра
    const depth = lp2.map((l, i) => lp2.filter((o, j) => j !== i && inside(l[0], o)).length);
    // куда смотрит кусок: знак суммы площадей его долек в этой плоскости
    let s2 = 0;
    for(const t of comp){
      const a = to2(KS[t][0]), b = to2(KS[t][1]), c = to2(KS[t][2]);
      s2 += (b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0]);
    }
    const wantCcw = s2 >= 0;
    const newTris = [];
    let ok = true;
    for(let i=0;i<loops.length && ok;i++){
      if(depth[i] % 2 === 1) continue;
      const holes = [];
      for(let j=0;j<loops.length;j++) if(depth[j] === depth[i] + 1 && inside(lp2[j][0], lp2[i])) holes.push(j);
      const v2 = p => new THREE.Vector2(p[0], p[1]);
      const faces = THREE.ShapeUtils.triangulateShape(lp2[i].map(v2), holes.map(j => lp2[j].map(v2)));
      if(!faces || !faces.length){ ok = false; break; }
      const all = loops[i].slice();
      for(const j of holes) for(const k of loops[j]) all.push(k);
      for(const f of faces){
        if(f[0] >= all.length || f[1] >= all.length || f[2] >= all.length){ ok = false; break; }
        newTris.push([all[f[0]], all[f[1]], all[f[2]]]);
      }
    }
    // волосок: кусок нулевой ширины (средняя ширина — площадь долек на
    // полупериметр петель — меньше 0.01 мм) выбрасывается целиком, шов
    // зашивает healTJLoop за свечой (бит в бит с retile_folds)
    const hair = () => {
      let a = 0;
      for(const t of comp){
        const a0 = to2(KS[t][0]), b0 = to2(KS[t][1]), c0 = to2(KS[t][2]);
        a += Math.abs((b0[0]-a0[0])*(c0[1]-a0[1]) - (b0[1]-a0[1])*(c0[0]-a0[0])) / 2;
      }
      let per = 0;
      for(const l of lp2) for(let i=0;i<l.length;i++){
        const x = l[i], y = l[(i+1)%l.length];
        per += Math.sqrt((y[0]-x[0])*(y[0]-x[0]) + (y[1]-x[1])*(y[1]-x[1]));
      }
      return per > 0 && a / (per / 2) < 0.01;
    };
    if(!ok || !newTris.length) return allowHair && hair() ? 'hair' : null;
    // площадь замощения против площади петель
    let got = 0;
    for(const t of newTris){
      const a = to2(t[0]), b = to2(t[1]), c = to2(t[2]);
      got += Math.abs((b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0])) / 2;
    }
    let want = 0;
    for(let i=0;i<loops.length;i++){
      const a = Math.abs(area2(lp2[i]));
      if(depth[i] % 2 === 0) want += a; else want -= a;
    }
    if(Math.abs(got - want) > 1e-9 + 1e-6 * Math.abs(want)) return allowHair && hair() ? 'hair' : null;
    // вырожденные дольки (|u×v| < 1e-6, как в openEdgeCount): такой кусок
    // сначала пробуют местной заплаткой, не вышло — берут как раньше
    // (бит в бит с retile.rs); пропуск вершин на прямой законен
    let degen = false;
    for(const t of newTris){
      const a = coord.get(t[0]), b = coord.get(t[1]), c = coord.get(t[2]);
      const ux = b[0]-a[0], uy = b[1]-a[1], uz = b[2]-a[2];
      const vx = c[0]-a[0], vy = c[1]-a[1], vz = c[2]-a[2];
      if(Math.hypot(uy*vz - uz*vy, uz*vx - ux*vz, ux*vy - uy*vx) < 1e-6){ degen = true; break; }
    }
    return {tris: newTris, wantCcw, coord, degen};
  };
  const drop = new Array(nT).fill(false), done = new Array(nT).fill(false);
  const add = [];
  const put = (part, r, seed) => {
    for(const t of part) drop[t] = true;
    const [u, v] = basis(seed);
    const to2 = k => { const q = r.coord.get(k); return [q[0]*u[0] + q[1]*u[1] + q[2]*u[2], q[0]*v[0] + q[1]*v[1] + q[2]*v[2]]; };
    for(const t of r.tris){
      const a = to2(t[0]), b = to2(t[1]), c = to2(t[2]);
      const ccw = (b[0]-a[0])*(c[1]-a[1]) - (b[1]-a[1])*(c[0]-a[0]) >= 0;
      for(const j of (ccw === r.wantCcw ? [0,1,2] : [0,2,1])){
        const q = r.coord.get(t[j]);
        add.push(q[0], q[1], q[2]);
      }
    }
  };
  let changed = false;
  for(const seed of folded){
    const gk = PK[seed];
    if(gk === null || done[seed]) continue;
    // кусок: связные по ребру треугольники той же плоскости
    const comp = [seed];
    done[seed] = true;
    for(let i=0;i<comp.length;i++){
      const t = comp[i];
      for(let e=0;e<3;e++){
        const a = KS[t][e], b = KS[t][(e+1)%3];
        if(a === b) continue;
        for(const s of owners.get(EK(a, b))) if(s !== t && !done[s] && PK[s] === gk){ done[s] = true; comp.push(s); }
      }
    }
    const r = tile(comp, seed, true);
    if(r === 'hair') for(const t of comp) drop[t] = true;
    else if(r && (!r.degen || !local)) put(comp, r, seed);
    else if(!local) continue;
    else {
      // местная заплатка (заход 70): загнутые дольки куска и одно, два, три
      // кольца соседей по ребру внутри куска — по номерам; только чистая
      const inc = new Set(comp);
      let sub = comp.filter(t => isFolded[t]), took = false;
      for(let ring=0;ring<3;ring++){
        const ins = new Set(sub), grow = sub.slice();
        for(const t of sub) for(let e=0;e<3;e++){
          const a = KS[t][e], b = KS[t][(e+1)%3];
          if(a === b) continue;
          for(const s of owners.get(EK(a, b))) if(inc.has(s) && !ins.has(s)){ ins.add(s); grow.push(s); }
        }
        grow.sort((x, y) => x - y);
        sub = grow;
        if(sub.length >= comp.length) break;
        const rs = tile(sub, seed, false);
        if(rs && rs !== 'hair' && !rs.degen){ put(sub, rs, seed); took = true; break; }
      }
      if(!took){
        if(r) put(comp, r, seed); else continue;
      }
    }
    changed = true;
  }
  if(!changed) return null;
  const out = new Float32Array(nT*9 - drop.filter(Boolean).length*9 + add.length);
  let w = 0;
  for(let t=0;t<nT;t++) if(!drop[t]) for(let i=0;i<9;i++) out[w++] = pos[t*9+i];
  for(const x of add) out[w++] = x;
  return out;
}

// лечилок по порядку: переворот ребра (flipFolds), ремонт пары щепка-на-грани
// (repairFoldPairs, им в заходе 50 вылечилось зеркало), аннигиляция
// копланарных слоёв (healCoplanarOverlaps), переворот щепки высотой до
// 0.05 мм (flipNeedles) и сварка вершин ближе 3 мкм (weldVertices). Каждая
// берётся только если загибов стало строго меньше, а открытых,
// немногообразных рёбер и объёма не хуже; после каждой удачи пробуем
// остальные снова. Было только flipFolds — на сложенной плёнке от среза,
// правки шага и сдвига ребра он отдаёт null, и загибы доезжали до экспорта.
//
// Последние две свечи — из захода 67, обе по зондам стресса: дно кармана
// после shell_body на шестерне (щепка 17 мм высотой 18 мкм — переворот с
// порогом 0.01 мм в tidySlivers её пропускает) и грань z = 70 после
// extrude_face (два треугольника на одной площади 1.28 мм² навстречу друг
// другу: их третьи вершины разъехались на 2.8 мкм, а сварка в healAll идёт
// с порогом 1.5 мкм).
//
// Шестая свеча — из захода 69: retileFolds замащивает заново весь кусок
// плоскости, в котором есть загиб (границу куска сохраняет дословно, внутрь
// кладёт earcut с дырами), а за ней идёт healTJLoop — earcut пропускает
// вершины на прямой, и без него на их месте остаются Т-стыки. Это лечит
// плёнку, которой не берут ни переворот, ни пара: вершина, поехавшая внутри
// плоской грани, перешла хорду её веера, и две дольки веера оказались
// навстречу (shelf --seed 3 --first 12, 5 загибов -> 0; plate --seed 3
// --first 12, 2 -> 0). Там, где контур куска сам себя пересекает (вершина
// уехала за дальнее ребро стенки толщиной 0.4 мм), кусок не трогается —
// порчена геометрия, а не разбивка, и команда честно отказывает.
//
// Побочно эта свеча закрыла открытый баг №3 — зеркало с объединением на
// четырёх перекрытых копиях полки (final --seed 2 --first 0). Булева
// по-прежнему отдаёт там 12 открытых рёбер, но перепланировка снимает
// загибы, а healTJLoop и cleanupMesh за ней зашивают и рёбра: 192066
// треугольников, 294911.177 мм³, открытых 0.
//
// Седьмая свеча — из захода 70: retileFolds(pos, true) замащивает местно
// кусок, который целиком не замостить или замостить только с вырожденными
// дольками (срез FINAL после зеркала, final --seed 19 --first 17).
// Восьмая — flipFoldNeedles: вывернутая игла вдоль ребра стыка двух граней
// (final --seed 16 --first 11)
// Девятая — weldFoldVertices(0.003): «щель» объединения, двойная плёнка
// между вершинами, разошедшимися на 0.5–2 мкм (final --seed 5 --first 9)
// Десятая — weldFoldVertices(0.006): игла у вершины на сгибе, отошедшей от
// соседней на 4.5–5 мкм (перенос копией, final --seed 32 --first 14)
// Одиннадцатая — collapseFoldRidges: кромка лезвия, торчащего из-под копии
// на 20 мкм, перекошена округлением до сетки 0.001 мм — ребро пары
// стягивается (копия копии final --seed 35 --first 7)
// Двенадцатая — refanSliverStrips: полоса игл вдоль острого ребра
// режется по ушам (зеркало с Join на FINAL, final --seed 37 --first 19)
//
// Зовут импорт, выдавливание, правки граней и рёбер
// (список FOLD_GUARD в zcExec) и переносы тела
// (бит в бит с fix_folds в doc.rs)
// Сначала лестница на окне вокруг загибов (foldWindow); не сняла всех —
// прежняя по всему телу продолжает с того, что оставило окно (как fix_folds)
// Подрезать торчащие кончики лезвий, когда лестница не помогла, а тело цело;
// берётся, только если тело признаёт check (бит в бит с fix_tips в doc.rs)
function fixTips(film, check){
  const was = mesh.geometry.attributes.position.array;
  if(!geomRustOn() || !foldKinds(was)[0] || openEdgeCount() + nonManifoldEdgeCount() > 0) return;
  const m = geomCoreRun('zc_trim_fold_tips', was);
  if(!m) return;
  setMeshFromArray(m);
  cleanupMesh();
  const now = mesh.geometry.attributes.position.array;
  if(!foldKinds(now)[0] && !(openEdgeCount() + nonManifoldEdgeCount()) && (film || !(geomCoreCall('zc_has_film', now) > 0)) && check(now)) return;
  setMeshFromArray(was);
}
// сошлось ли тело m с объединением частей — списков треугольников (is_union)
function isUnion(lists, m){
  let n = 0;
  for(const l of lists) n += l.length * 9;
  const a = new Float32Array(n + m.length);
  let o = 0;
  for(const l of lists) for(const t of l) for(const p of t){ a[o++] = p.x; a[o++] = p.y; a[o++] = p.z; }
  a.set(m, o);
  return geomCoreCall('zc_union_misses', a, n) <= JOIN_RAY_MISSES;
}
function fixFolds(film = false){
  profT('ladder window', () => foldLadder(true, film));
  if(foldKinds(mesh.geometry.attributes.position.array)[0]) profT('ladder body', () => foldLadder(false, film));
}
// Журнал времени во вкладке — замер без MCP и его 120 с: zcProfLog = []
// включает (в консоли или javascript_tool), null — выключен; записи
// [имя, мс]. Только диагностика, на геометрию не влияет
let zcProfLog = null, zcProfT0 = 0;
// отметка: время с прошлой отметки (name null — только старт)
function profMark(name){
  if(!zcProfLog) return;
  const t = performance.now();
  if(name) zcProfLog.push(['@' + name, Math.round(t - zcProfT0)]);
  zcProfT0 = t;
}
function profT(name, f){
  if(!zcProfLog) return f();
  const t = performance.now(), r = f();
  zcProfLog.push([name, Math.round(performance.now() - t)]);
  return r;
}
// Проходы лестницы: local — свечи на окне (все на каждом проходе), иначе —
// по всему телу, после шестого прохода только одиннадцатая (как fold_ladder)
function foldLadder(local, film = false){
  // каждый проход обязан убавить загибы (как fix_folds).
  // Счёт принятой свечи — счёт сетки следующего прохода (не пересчитываем)
  let got = null;
  for(let pass=0; pass<12; pass++){
    const keep = mesh.geometry.attributes.position.array.slice();
    const f0 = got ? got[0] : foldKinds(keep)[0];
    if(!f0) return;
    const o0 = got ? got[1] : openEdgeCount(), n0 = got ? got[2] : nonManifoldEdgeCount(), v0 = got ? got[3] : meshVolumeOf(keep);
    const tol = 0.05 > Math.abs(v0) * 1e-5 ? 0.05 : Math.abs(v0) * 1e-5;
    // свечи берут src — окно или всё тело (как cands в fix_folds)
    const cands = [
      src => { const m = flipFolds(src); if(!m) return false; setMeshFromArray(m); return true; },
      // исключение — свеча не взялась (в fold_ladder: .ok()); иначе вся
      // лестница обрывалась, и вкладка отказывала там, где сервер делал
      // (копия копии final --seed 35 --first 7, вершина без пары)
      src => { let m; try{ m = repairFoldPairs(src, 4); }catch(e){ return false; } if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
      src => { healCoplanarOverlaps();
              const m = mesh.geometry.attributes.position.array;
              if(m.length === src.length && m.every((x, i) => x === src[i])) return false;
              cleanupMesh(); return true; },
      src => { const m = flipNeedles(src, 0.05, 12); if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
      src => { if(!weldVertices(0.003)) return false; cleanupMesh(); return true; },
      src => { const m = retileFolds(src); if(!m) return false; setMeshFromArray(m); healTJLoop(42); cleanupMesh(); return true; },
      src => { const m = retileFolds(src, true); if(!m) return false; setMeshFromArray(m); healTJLoop(42); cleanupMesh(); return true; },
      src => { const m = flipFoldNeedles(src); if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
      src => { const m = weldFoldVertices(src, 0.003); if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
      src => { const m = weldFoldVertices(src, 0.006); if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
      src => { const m = collapseFoldRidges(src); if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
      src => { const m = refanSliverStrips(src); if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
      // загиб «бантиком» — только на Rust (cut_folds), и только если плёнки
      // не осталось (ниже)
      src => { const m = geomRustOn() ? geomCoreRun('zc_cut_folds', src) : null; if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
      // двойная стенка у нахлёста копии на тело — только на Rust (cancel_fold_walls)
      src => { const m = geomRustOn() ? geomCoreRun('zc_cancel_fold_walls', src) : null; if(!m) return false; setMeshFromArray(m); cleanupMesh(); return true; },
    ];
    const win = local ? foldWindow(keep, FOLD_RINGS) : null;
    const src = win && win[1].length ? win[0] : keep, rest = win && win[1].length ? win[1] : null;
    let ok = false;
    for(let ci=0; ci<cands.length; ci++){
      if(!local && pass >= 6 && ci !== 10) continue;
      // копия: weldVertices правит сетку на месте (pos.set), и отклонённая
      // сварка портила src — а с ним следующие свечи и откат к keep (в
      // проходе по телу src === keep). Копия перенеса копией final --seed 35
      // --first 7 выходила из лестницы с 1586 рёбрами на трёх гранях, на
      // сервере — целой (ядро сетку не трогает)
      setMeshFromArray(src.slice());
      if(!profT((local ? 'w' : 'b') + pass + ' c' + ci, () => cands[ci](src))) continue;
      const tc = zcProfLog ? performance.now() : 0;
      try{
      if(rest){
        const r = mesh.geometry.attributes.position.array;
        // вне окна загибов нет: окно не убавило их — не склеиваем (как fold_ladder)
        if(foldKinds(r)[0] >= f0) continue;
        const x = new Float32Array(rest.length + r.length);
        x.set(rest, 0); x.set(r, rest.length);
        setMeshFromArray(x);
      }
      const m = mesh.geometry.attributes.position.array;
      const f = foldKinds(m)[0];
      if(f >= f0) continue;
      const o = openEdgeCount(); if(o > o0) continue;
      const n = nonManifoldEdgeCount(); if(n > n0) continue;
      // свеча не вправе вывернуть треугольник (как в fold_ladder)
      const t = turnedEdgeCount(m); if(t > 0 && t > turnedEdgeCount(keep)) continue;
      if(ci >= 12 && !film && geomCoreCall('zc_has_film', m) > 0) continue;
      const v = meshVolumeOf(m);
      if(Math.abs(v - v0) <= tol){ ok = true; got = [f, o, n, v]; break; }
      } finally { if(zcProfLog) zcProfLog.push([(local ? 'w' : 'b') + pass + ' check', Math.round(performance.now() - tc)]); }
    }
    if(!ok){ setMeshFromArray(keep); return; }
  }
}
// колец соседей вокруг загибов в окне лестницы (FOLD_RINGS в doc.rs)
const FOLD_RINGS = 3;
// foldGap: вектор щели первого загиба — две копии тела легли гранями ближе
// 0.01 мм, и ступенька с мостиком между уровнями смотрят навстречу. Нормаль
// большего треугольника пары, умноженная на расстояние до самой дальней от
// его плоскости вершины меньшего (со знаком): на столько сдвинуть копию,
// чтобы грани совпали. Первый — по порядку треугольников и рёбер.
// null — загибов нет. Бит в бит с fold_gap (core/src/afterbool.rs)
function foldGap(pos){
  if(geomRustOn()){ // то же на Rust (core/), бит в бит
    if(!geomCoreCall('zc_fold_gap', pos)) return null;
    const X = geomCore.exports;
    return [X.zc_gap(0), X.zc_gap(1), X.zc_gap(2)];
  }
  const nT = pos.length / 9, K = [], N = [], AR = [], edges = new Map();
  for(let t=0;t<nT;t++){
    const o = t*9, f = i => pos[o+i];
    const u0 = f(3) - f(0), u1 = f(4) - f(1), u2 = f(5) - f(2);
    const v0 = f(6) - f(0), v1 = f(7) - f(1), v2 = f(8) - f(2);
    const n0 = u1*v2 - u2*v1, n1 = u2*v0 - u0*v2, n2 = u0*v1 - u1*v0;
    const l2 = n0*n0 + n1*n1 + n2*n2, l = Math.sqrt(l2);
    AR.push(l);
    if(l2 > 1e-18){ const s = 1 / l; N.push([n0*s, n1*s, n2*s]); } else N.push(null);
    const k = [0, 1, 2].map(j => keyOf(pos[o+j*3], pos[o+j*3+1], pos[o+j*3+2]));
    K.push(k);
    for(let e=0;e<3;e++){
      const a = k[e], b = k[(e+1)%3];
      if(a === b) continue;
      const ek = a < b ? a+'|'+b : b+'|'+a;
      const L = edges.get(ek); if(L) L.push(t); else edges.set(ek, [t]);
    }
  }
  const far = (t, s, ns) => {
    const A = t*9, B = s*9;
    let m = 0;
    for(let j=0;j<3;j++){
      const d = (pos[A+j*3] - pos[B]) * ns[0] + (pos[A+j*3+1] - pos[B+1]) * ns[1] + (pos[A+j*3+2] - pos[B+2]) * ns[2];
      if(Math.abs(d) > Math.abs(m)) m = d;
    }
    return m;
  };
  for(let t=0;t<nT;t++) for(let e=0;e<3;e++){
    const a = K[t][e], b = K[t][(e+1)%3];
    if(a === b) continue;
    const L = edges.get(a < b ? a+'|'+b : b+'|'+a);
    if(L.length !== 2 || L[0] !== t) continue;
    const u = L[1], na = N[t], nb = N[u];
    if(!na || !nb) continue;
    if(na[0]*nb[0] + na[1]*nb[1] + na[2]*nb[2] >= -0.98) continue;
    const dt = far(t, u, nb), du = far(u, t, na);
    if(Math.abs(dt) >= 0.01 || Math.abs(du) >= 0.01) continue;
    return AR[t] >= AR[u] ? [na[0]*du, na[1]*du, na[2]*du] : [nb[0]*dt, nb[1]*dt, nb[2]*dt];
  }
  return null;
}
function foldKinds(pos, mark = null){
  if(mark === null && geomRustOn()){ // то же на Rust (core/), бит в бит
    const n = geomCoreCall('zc_fold_kinds', pos);
    return [n, geomCore.exports.zc_stat()];
  }
  const edges = new Map(), N = [];
  const a = new THREE.Vector3(), b = new THREE.Vector3(), c = new THREE.Vector3();
  for(let t=0;t<pos.length/9;t++){
    const o = t*9;
    a.fromArray(pos, o); b.fromArray(pos, o+3); c.fromArray(pos, o+6);
    const n = new THREE.Vector3().subVectors(b, a).cross(new THREE.Vector3().subVectors(c, a));
    N.push(n.lengthSq() > 1e-18 ? n.normalize() : null);
    for(let e=0;e<3;e++){
      const o1 = o + e*3, o2 = o + ((e+1)%3)*3;
      const k1 = keyOf(pos[o1], pos[o1+1], pos[o1+2]), k2 = keyOf(pos[o2], pos[o2+1], pos[o2+2]);
      if(k1 === k2) continue;
      const k = k1 < k2 ? k1+'|'+k2 : k2+'|'+k1;
      const L = edges.get(k); if(L) L.push(t); else edges.set(k, [t]);
    }
  }
  // наибольшее расстояние вершин треугольника t до плоскости треугольника s
  const off = (t, s, ns) => {
    const A = t*9, B = s*9;
    let m = 0;
    for(let j=0;j<3;j++){
      const d = Math.abs((pos[A+j*3] - pos[B]) * ns.x + (pos[A+j*3+1] - pos[B+1]) * ns.y + (pos[A+j*3+2] - pos[B+2]) * ns.z);
      if(d > m) m = d;
    }
    return m;
  };
  // ворота по углу (заход 70): загиб — только при растворе меньше 3°, иначе
  // нарезанное булевой честное лезвие (FINAL: 6.6…7.7°) считалось загибом
  // по абсолютному порогу 0.01 мм (бит в бит с fold_kinds, FOLD_COS)
  const FOLD_COS = 0.9986295347545738;
  let folds = 0, wedges = 0;
  for(const L of edges.values()) if(L.length === 2 && N[L[0]] && N[L[1]]){
    const d = N[L[0]].dot(N[L[1]]);
    if(d >= -0.98) continue;
    if(d < -FOLD_COS && off(L[0], L[1], N[L[1]]) < 0.01 && off(L[1], L[0], N[L[0]]) < 0.01){
      folds++;
      if(mark){ mark[L[0]] = true; mark[L[1]] = true; }
    } else wedges++;
  }
  return [folds, wedges];
}
// Окно лестницы лечилок: треугольники загибов и rings колец соседей по
// вершинам (ключ — сетка 0.001 мм), и остальное тело; оба куска — в порядке
// треугольников. Лечилки обходят всё тело на каждый запуск: на копии копии
// FINAL — 11–14 с на попытку (final --seed 35 --first 7). null — загибов
// нет. Бит в бит с fold_window (core/src/afterbool.rs)
function foldWindow(pos, rings){
  if(geomRustOn()){ // то же на Rust (core/), бит в бит
    const n = geomCoreCall('zc_fold_window', pos, rings);
    if(!n) return null;
    const X = geomCore.exports, w = X.zc_stat(), all = new Float32Array(X.memory.buffer, X.zc_out(), n);
    return [all.slice(0, w), all.slice(w)];
  }
  const only = foldTris(pos);
  if(!only.some(x => x)) return null;
  const nt = pos.length / 9, ids = new Map(), corner = new Array(nt * 3);
  for(let c=0; c<nt*3; c++){
    const o = c*3, k = keyOf(pos[o], pos[o+1], pos[o+2]);
    let i = ids.get(k);
    if(i === undefined){ i = ids.size; ids.set(k, i); }
    corner[c] = i;
  }
  const nv = ids.size, vt = Array.from({length: nv}, () => []);
  for(let t=0; t<nt; t++) for(let j=0;j<3;j++) vt[corner[t*3+j]].push(t);
  const inset = new Uint8Array(nv);
  let front = [];
  for(let t=0; t<nt; t++) if(only[t]) for(let j=0;j<3;j++){ const v = corner[t*3+j]; if(!inset[v]){ inset[v] = 1; front.push(v); } }
  for(let r=0; r<rings; r++){
    const next = [];
    for(const v of front) for(const t of vt[v]) for(let j=0;j<3;j++){ const c = corner[t*3+j]; if(!inset[c]){ inset[c] = 1; next.push(c); } }
    front = next;
  }
  let ns = 0;
  const w = new Uint8Array(nt);
  for(let t=0; t<nt; t++) if(inset[corner[t*3]] || inset[corner[t*3+1]] || inset[corner[t*3+2]]){ w[t] = 1; ns++; }
  const sub = new Float32Array(ns * 9), rest = new Float32Array((nt - ns) * 9);
  let a = 0, b = 0;
  for(let t=0; t<nt; t++){
    if(w[t]){ sub.set(pos.subarray(t*9, t*9+9), a); a += 9; }
    else { rest.set(pos.subarray(t*9, t*9+9), b); b += 9; }
  }
  return [sub, rest];
}
// треугольники, входящие хоть в одну пару загиба (как fold_tris)
function foldTris(pos){
  const m = new Array(pos.length / 9).fill(false);
  foldKinds(pos, m);
  return m;
}
// «Плавник»: две иглы (высота над длинной стороной < 0.001 мм) на общем
// ребре, сложенные друг на друга (нормали навстречу, как в foldedEdgeCount),
// — обе выбрасываются, Т-стыки зашивает вызывающий. null — плавников нет.
// Бит в бит с ядром (drop_needle_fins)
function dropNeedleFins(pos){
  if(geomRustOn()) return geomCoreRun('zc_drop_needle_fins', pos); // то же на Rust (core/)
  const nT = pos.length / 9, edges = new Map(), N = [], thin = [];
  for(let t=0;t<nT;t++){
    const o = t*9, f = i => pos[o+i];
    const ux = f(3)-f(0), uy = f(4)-f(1), uz = f(5)-f(2);
    const vx = f(6)-f(0), vy = f(7)-f(1), vz = f(8)-f(2);
    const wx = f(6)-f(3), wy = f(7)-f(4), wz = f(8)-f(5);
    const nx = uy*vz - uz*vy, ny = uz*vx - ux*vz, nz = ux*vy - uy*vx;
    const l2 = nx*nx + ny*ny + nz*nz, l = Math.sqrt(l2);
    if(l2 > 1e-18){ const s = 1 / (l === 0 ? 1 : l); N.push([nx*s, ny*s, nz*s]); } else N.push(null);
    const len = (x, y, z) => Math.sqrt(x*x + y*y + z*z);
    const m = Math.max(len(ux, uy, uz), len(vx, vy, vz), len(wx, wy, wz));
    thin.push(m > 0 && l / m < 1e-3);
    for(let e=0;e<3;e++){
      const o1 = o + e*3, o2 = o + ((e+1)%3)*3;
      const k1 = keyOf(pos[o1], pos[o1+1], pos[o1+2]), k2 = keyOf(pos[o2], pos[o2+1], pos[o2+2]);
      if(k1 === k2) continue;
      const k = k1 < k2 ? k1+'|'+k2 : k2+'|'+k1;
      const L = edges.get(k); if(L) L.push(t); else edges.set(k, [t]);
    }
  }
  const drop = new Uint8Array(nT);
  let any = false;
  for(const L of edges.values()){
    if(L.length !== 2 || !thin[L[0]] || !thin[L[1]]) continue;
    const a = N[L[0]], b = N[L[1]];
    if(a && b && a[0]*b[0] + a[1]*b[1] + a[2]*b[2] < -0.98){ drop[L[0]] = drop[L[1]] = 1; any = true; }
  }
  if(!any) return null;
  const out = [];
  for(let t=0;t<nT;t++) if(!drop[t]) for(let i=0;i<9;i++) out.push(pos[t*9+i]);
  return new Float32Array(out);
}
// Булева тела модели pos (Float32Array) с телом tris ([[V,V,V]…]) и починка
// результата: сварка микрорёбер и разрез соседей у вырожденных, затем
// чистка (finish). Если вышел дефект — пробует и прежний путь (выбросить
// вырожденные и лечить) и берёт тот, где дефектов меньше. Возвращает
// массив сетки; текущая сетка (mesh) по ходу меняется. round: false — второе
// тело из точек самой модели (призма лоскута): округление сдвинуло бы его
// стенки с рёбер контура на доли микрона
function solidBoolMesh(pos, tris, op, round){
  const q3 = x => Math.round(x*1000)/1000;
  const body = [];
  for(let i=0;i<pos.length;i+=9)
    body.push([new THREE.Vector3(pos[i],pos[i+1],pos[i+2]), new THREE.Vector3(pos[i+3],pos[i+4],pos[i+5]),
               new THREE.Vector3(pos[i+6],pos[i+7],pos[i+8])]);
  const R = t => round ? t.map(v => new THREE.Vector3(q3(v.x), q3(v.y), q3(v.z))) : t;
  const bop = op === 'cut' ? 'subtract' : op === 'intersect' ? 'intersect' : 'union';
  const tool = tris.map(R);
  geomLastEngine = 'exact';
  let out = engineBooleanOrNull(body, tool, bop);
  if(!out) out = meshBoolean(body, tool, bop);
  if(!out.length) throw new Error('the result is empty');
  if(geomRustOn()){ // весь ремонт после булевой — один вызов ядра, бит в бит
    // хвост не трогает тело вдали от инструмента: тело и рамка инструмента
    // едут в ядро вместе с результатом (solid_bool_finish_local)
    geomCoreGuides();
    const X = geomCore.exports;
    const lo = [Infinity, Infinity, Infinity], hi = [-Infinity, -Infinity, -Infinity];
    for(const t of tool) for(const v of t){
      lo[0] = Math.min(lo[0], v.x); lo[1] = Math.min(lo[1], v.y); lo[2] = Math.min(lo[2], v.z);
      hi[0] = Math.max(hi[0], v.x); hi[1] = Math.max(hi[1], v.y); hi[2] = Math.max(hi[2], v.z);
    }
    const bp = X.zc_body(pos.length); // может нарастить память — вид сразу
    new Float32Array(X.memory.buffer, bp, pos.length).set(pos);
    const r = geomCoreRun('zc_solid_bool_finish_local', out, lo.concat(hi));
    if(X.zc_stat() === 0){
      setMeshFromArray(r || new Float32Array(0));
      return mesh.geometry.attributes.position.array;
    }
  }
  // Т-стыки на вырожденных треугольниках — сначала сварка микрорёбер, потом
  // честный разрез соседа (resolveDegenerate). Если результат с дефектом —
  // пробуем и прежний путь (выбросить вырожденные и лечить) и берём тот, где
  // дефектов меньше: сначала открытые и немногообразные рёбра, потом загибы
  const finish = arr => {
    setMeshFromArray(arr); cleanupMesh();
    if(openEdgeCount() > 0) healAll();
    // чистка щепок — до тех пор, пока есть что убирать: после одного прохода
    // оставались 2 щепки, их убирал уже следующий проход при открытии файла
    // («Cleaned 2 sliver triangles from this file» при каждой загрузке)
    for(let k=0; k<4 && tidySlivers() > 0; k++);
    // загибы на Т-стыках щепок — ремонт; берём, только если сетка осталась
    // замкнутой и загибов стало меньше
    const f0 = foldedEdgeCount(mesh.geometry.attributes.position.array);
    if(f0 > 0){
      const keepA = mesh.geometry.attributes.position.array.slice();
      setMeshFromArray(repairFoldPairs(keepA)); cleanupMesh();
      if(openEdgeCount() || nonManifoldEdgeCount() || foldedEdgeCount(mesh.geometry.attributes.position.array) >= f0) setMeshFromArray(keepA);
    }
    const m = mesh.geometry.attributes.position.array;
    return {arr: m, bad: (openEdgeCount() + nonManifoldEdgeCount()) * 1000 + foldedEdgeCount(m)};
  };
  let fixedOut = out;
  try{ fixedOut = resolveDegenerate(weldTinyEdges(out)); }catch(err){ console.warn('resolveDegenerate failed', err); }
  let best = finish(fixedOut);
  // Прежний путь — только когда у нового сетка открыта/немногообразна или
  // модель небольшая: на большой (кольцо сот на колпаке — 80 тысяч
  // треугольников) его лечение щелей шло минутами ради одного загиба
  const openBad = best.bad >= 1000, small = out.length / 9 < 40000;
  if(best.bad > 0 && fixedOut !== out && (openBad || small)){ const alt = finish(out); if(alt.bad < best.bad) best = alt; }
  return best.arr;
}
// ---------- движки булевых: boolmesh (ядро на Rust) и Manifold (C++ в wasm) ----------
// boolmesh — Manifold, переписанный на чистом Rust (крейт boolmesh, MPL-2.0),
// внутри zc_core.wasm: тот же код считает и документ на сервере, поэтому
// вкладка с boolmesh = модель агента бит в бит. Вход готовит ядро (склейка по
// keyOf, вывернутые треугольники, проверка 2-многообразия); не взял —
// null, и считает meshBoolean. Нужно загруженное ядро (geomRustOn).
function boolmeshBooleanOrNull(aTris, bTris, op){
  if(!geomRustOn()) return null;
  const X = geomCore.exports, nA = aTris.length * 9, n = 1 + nA + bTris.length * 9;
  const sp = X.zc_seg(n);
  const S = new Float64Array(X.memory.buffer, sp, n);
  S[0] = nA;
  let i = 1;
  for(const T of [aTris, bTris]) for(const t of T) for(const v of t){ S[i++] = v.x; S[i++] = v.y; S[i++] = v.z; }
  let len;
  try{ len = X.zc_manifold_boolean(op === 'union' ? 0 : op === 'intersect' ? 2 : 1); }catch(err){ return geomCoreTrap(err); }
  const st = X.zc_stat();
  if(st !== 0 && st !== 2) return null;
  // 2 — boolmesh добавил загибов, и ядро посчитало точным движком
  // (boolmesh_or_exact: блок встык в свой карман)
  boolmeshUsedExact = st === 2;
  return new Float32Array(X.memory.buffer, X.zc_out(), len).slice();
}
let boolmeshUsedExact = false;
// Все копии массива разом, с одним округлением в конце (join_copies в ядре):
// base — тело, body — копируемая часть (числа по 9 на треугольник), mats —
// матрицы, attempt — попытка (0…JOIN_ATTEMPTS-1). null — ядра нет или вход не годится: соединять по одной
const JOIN_ATTEMPTS = 4, JOIN_RAY_MISSES = 2;
function joinCopiesOrNull(base, body, mats, attempt){
  if(!geomRustOn() || GEOM_BOOL_ENGINE !== 'boolmesh') return null;
  const X = geomCore.exports, n = 2 + base.length + body.length + mats.length * 16;
  const sp = X.zc_seg(n), S = new Float64Array(X.memory.buffer, sp, n);
  S[0] = base.length; S[1] = body.length;
  S.set(base, 2); S.set(body, 2 + base.length);
  mats.forEach((M, i) => S.set(M.elements, 2 + base.length + body.length + i * 16));
  let len;
  try{ len = X.zc_join_copies(attempt); }catch(err){ return geomCoreTrap(err); }
  if(X.zc_stat() !== 0) return null;
  return new Float32Array(X.memory.buffer, X.zc_out(), len).slice();
}
// Булева выбранным движком: boolmesh или Manifold; null — движок exact или
// вход не годится, тогда считает meshBoolean. Ставит geomLastEngine
function engineBooleanOrNull(aTris, bTris, op){
  if(GEOM_BOOL_ENGINE === 'boolmesh'){
    const arr = boolmeshBooleanOrNull(aTris, bTris, op);
    if(arr){ geomLastEngine = boolmeshUsedExact ? 'exact' : 'boolmesh'; return arr; }
  } else if(GEOM_BOOL_ENGINE === 'manifold' && manifoldLib){
    const arr = manifoldBooleanOrNull(aTris, bTris, op);
    if(arr){ geomLastEngine = 'manifold'; return arr; }
  }
  return null;
}
// ---------- Manifold на C++ (vendor/manifold.js + .wasm), для сравнения ----------
// Manifold (Apache-2.0) по построению выдаёт замкнутое многообразное тело —
// без щелей и рёбер на трёх гранях, которые наш meshBoolean оставляет и
// которые потом лечит починка. Включается GEOM_BOOL_ENGINE = 'manifold' и
// грузится по требованию (manifoldLoad — асинхронно, дальше вызовы
// синхронные). Вход — наши треугольники: вершины склеиваются по keyOf (как
// во всём ядре), вырожденные (две вершины в одной) выбрасываются. Тело не
// замкнуто или Manifold отказал — null, и считает meshBoolean
let GEOM_BOOL_ENGINE = 'exact';  // 'exact' — meshBoolean, 'boolmesh' — ядро на Rust, 'manifold' — Manifold C++
// Ядро на Rust (крейт core/, собран в WebAssembly — zc_core.wasm): те же
// функции, что здесь, бит в бит: healTJunctions, cleanupMesh и их общий
// цикл healTJLoop. GEOM_RUST
// включает его там, где оно загружено (geomCoreLoad); не загрузилось — JS
let GEOM_RUST = false, geomCore = null, geomCoreLoading = null, geomCoreModule = null;
function geomCoreLoad(){
  if(geomCore) return Promise.resolve(geomCore);
  if(!geomCoreLoading)
    geomCoreLoading = fetch('zc_core.wasm')
      .then(r => { if(!r.ok) throw new Error('zc_core.wasm: HTTP ' + r.status); return r.arrayBuffer(); })
      .then(b => WebAssembly.instantiate(b))
      .then(w => { geomCoreModule = w.module; geomCore = w.instance; return geomCore; })
      .catch(err => { geomCoreLoading = null; throw err; });
  return geomCoreLoading;
}
// Сбой движка внутри ядра — ловушка wasm: отказ (null), как на сервере (engine
// в manifold_bool.rs). Экземпляр после неё ненадёжен — берём чистый
function geomCoreTrap(err){
  console.warn('boolean engine failed:', err && err.message || err);
  if(typeof geomCoreModule !== 'undefined' && geomCoreModule) geomCore = new WebAssembly.Instance(geomCoreModule);
  return null;
}
// ядро включено и загружено (в тестах без браузера GEOM_RUST нет — JS)
function geomRustOn(){
  return typeof GEOM_RUST !== 'undefined' && GEOM_RUST && !!geomCore;
}
// вызов функции ядра над сеткой: вход — в буфер ядра, ответ — копией
// (память ядра может вырасти при следующем вызове); null — сетка та же
// то же, что geomCoreRun, но ответ — число (счёт, длина в zc_out)
function geomCoreCall(fn, pos, arg){
  const X = geomCore.exports;
  const p = X.zc_in(pos.length);
  new Float32Array(X.memory.buffer, p, pos.length).set(pos);
  return arg === undefined ? X[fn]() : X[fn](arg);
}
function geomCoreRun(fn, pos, arg){
  const X = geomCore.exports;
  const p = X.zc_in(pos.length);
  new Float32Array(X.memory.buffer, p, pos.length).set(pos);
  const n = arg === undefined ? X[fn]() : Array.isArray(arg) ? X[fn](...arg) : X[fn](arg);
  if(!n) return null;
  return new Float32Array(X.memory.buffer, X.zc_out(), n).slice();
}
let geomLastEngine = '';         // чем посчитана последняя булева solidBoolMesh
let manifoldLib = null, manifoldLoading = null;
function manifoldLoad(){
  if(manifoldLib) return Promise.resolve(manifoldLib);
  if(!manifoldLoading)
    manifoldLoading = import('./vendor/manifold.js')
      .then(m => m.default())
      .then(w => { w.setup(); manifoldLib = w; return w; })
      .catch(err => { manifoldLoading = null; throw err; });
  return manifoldLoading;
}
function manifoldOf(tris){
  const ids = new Map(), vp = [], tv = [];
  for(const t of tris){
    const c = [0, 0, 0];
    for(let j=0;j<3;j++){
      const v = t[j], k = keyOf(v.x, v.y, v.z);
      let id = ids.get(k);
      if(id === undefined){ id = vp.length / 3; ids.set(k, id); vp.push(v.x, v.y, v.z); }
      c[j] = id;
    }
    if(c[0] === c[1] || c[1] === c[2] || c[2] === c[0]) continue;
    tv.push(c[0], c[1], c[2]);
  }
  // Каждое ребро — ровно у двух треугольников, обходящих его навстречу.
  // Тела, касающиеся ребром (кольцо копий куба), после склейки вершин дают
  // ребро на четырёх гранях: Manifold такое принимал и терял объём (кольцо
  // из четырёх кубов — минус шестая куба) — такой вход отдаём meshBoolean
  const nV = vp.length / 3, uses = new Map();
  for(let i=0;i<tv.length;i+=3) for(let j=0;j<3;j++){
    const a = tv[i+j], b = tv[i+(j+1)%3], k = a < b ? a * nV + b : b * nV + a;
    uses.set(k, (uses.get(k) || 0) + (a < b ? 1 : 1000));
  }
  for(const u of uses.values()) if(u !== 1001) throw new Error('input is not a closed 2-manifold');
  const mesh = new manifoldLib.Mesh({numProp: 3, vertProperties: new Float32Array(vp), triVerts: new Uint32Array(tv)});
  return new manifoldLib.Manifold(mesh);
}
// Булева двух тел массивом сетки, как meshBoolean, но Manifold, если он
// включён и загружен; отказал — meshBoolean. Чем посчитано — geomLastEngine
function meshBooleanAuto(aTris, bTris, op){
  geomLastEngine = 'exact';
  const arr = engineBooleanOrNull(aTris, bTris, op);
  if(arr) return arr;
  return meshBoolean(aTris, bTris, op);
}
function manifoldBooleanOrNull(aTris, bTris, op){
  let a = null, b = null, r = null;
  try{
    a = manifoldOf(aTris); b = manifoldOf(bTris);
    r = op === 'subtract' ? a.subtract(b) : op === 'intersect' ? a.intersect(b) : a.add(b);
    const m = r.getMesh(), np = m.numProp, P = m.vertProperties, T = m.triVerts;
    const out = new Float32Array(T.length * 3);
    for(let i=0;i<T.length;i++){
      const o = T[i] * np;
      out[i*3] = P[o]; out[i*3+1] = P[o+1]; out[i*3+2] = P[o+2];
    }
    return out;
  }catch(err){
    console.warn('Manifold boolean failed, using meshBoolean:', err && err.message || err);
    return null;
  }finally{
    if(r) r.delete();
    if(b) b.delete();
    if(a) a.delete();
  }
}

// ---------- Фаска и скругление рёбер: булевы по порядкам рёбер ----------
// Тяжёлая часть Ctrl+B (bevelTool.roundOn): инструменты (призмы рёбер, шарики
// и торы углов) строит страница — им нужен луч по сетке, — а булевы, ремонт
// после них и проверка целости идут здесь, на странице или в потоке.
// base — сетка до фаски; tools — [{tris, union}] по рёбрам; corners — так же
// для углов (после всех рёбер); orders — порядки рёбер (номера в tools):
// порядок булевых важен, берём первый, при котором тело не порвалось.
// Ответ: {arr, broken, order, engine} или {needPage: true}, если точная
// булева отказала — тогда страница считает прежним путём (там есть BSP).
// Рёбер от BEVEL_BATCH_FROM — отказ бракует только этот порядок: запасной
// путь по одному ребру шёл бы часами
const BEVEL_BATCH_FROM = 32; // с какого числа рёбер фаска идёт пачками
// Ряд инструментов — пачками, пачка — одна булева. Габариты в пачке не
// касаются; в более раннюю пачку ребро уходит, если не задевает по пути
// пачек с другой операцией. На плите 850 рёбер, по одному каждый порядок
// шёл больше минуты. Бит в бит с batches (src/bevel_edges.rs)
function bevelBatches(list){
  if(list.length < BEVEL_BATCH_FROM) return list.map(t => [t]);
  const out = [], boxes = [];
  for(const t of list){
    const b = [Infinity, Infinity, Infinity, -Infinity, -Infinity, -Infinity];
    for(const tri of t.tris) for(const v of tri){
      const p = [v.x, v.y, v.z];
      for(let k=0;k<3;k++){ b[k] = Math.min(b[k], p[k] - 0.01); b[k+3] = Math.max(b[k+3], p[k] + 0.01); }
    }
    const apart = x => x[0] > b[3] || b[0] > x[3] || x[1] > b[4] || b[1] > x[4] || x[2] > b[5] || b[2] > x[5];
    let to = -1;
    for(let g=out.length-1; g>=0; g--){
      const free = boxes[g].every(apart);
      if(!out[g][0].union === !t.union){ if(free) to = g; }
      else if(!free) break;
    }
    if(to < 0){ out.push([t]); boxes.push([b]); }
    else { out[to].push(t); boxes[to].push(b); }
  }
  return out;
}
function bevelRoundCore(base, tools, corners, orders){
  const h0 = meshHealthOf(base);
  const big = t => new THREE.Vector3().subVectors(t[1],t[0])
    .cross(new THREE.Vector3().subVectors(t[2],t[0])).length() > 1e-6;
  const many = tools.length >= BEVEL_BATCH_FROM;
  // чистка крошек не вправе открыть тело: следующая булева его не примет
  const sift = r => {
    const f = r.filter(big);
    return many && f.length < r.length && openEdgesOfTris(f) ? r : f;
  };
  let broken = '', engine = '';
  order: for(let oi=0; oi<orders.length; oi++){
    let body = [];
    for(let i=0;i<base.length;i+=9)
      body.push([new THREE.Vector3(base[i],base[i+1],base[i+2]),
                 new THREE.Vector3(base[i+3],base[i+4],base[i+5]),
                 new THREE.Vector3(base[i+6],base[i+7],base[i+8])]);
    for(const pack of bevelBatches(orders[oi].map(i => tools[i])).concat(bevelBatches(corners))){
      const op = pack[0].union ? 'union' : 'subtract';
      if(pack.length > 1){
        const r = exactBool(body, pack.flatMap(t => t.tris), op, true);
        if(r){ engine = geomLastEngine; body = sift(r); continue; }
      }
      for(const tool of pack){
        const r = exactBool(body, tool.tris, op, true);
        if(!r){
          if(!many) return {needPage: true};
          broken = 'the boolean refused';
          setMeshFromArray(base);
          continue order;
        }
        engine = geomLastEngine;
        body = sift(r);
      }
    }
    const q = x => Math.round(x*1000)/1000;
    const arr = new Float32Array(body.length * 9);
    let k = 0;
    for(const t of body) for(const v of t){ arr[k++] = q(v.x); arr[k++] = q(v.y); arr[k++] = q(v.z); }
    if(geomRustOn()){ // healAfterBool и уборка ниже — один вызов ядра, бит в бит
      geomCoreGuides();
      setMeshFromArray(geomCoreRun('zc_bevel_finish', arr) || new Float32Array(0));
    } else {
    setMeshFromArray(arr);
    healAfterBool();
    // стык нескольких скруглений: убрать вершины-разрезы на прямых и
    // заново сшить Т-стыки, иначе грани расползаются на треугольники.
    // Уборка — косметика, и она не вправе портить тело: на коробке с
    // крюками она выкидывала 454 вершины и съедала кусок ребра крюка
    // далеко от скругления (−58 мм³, дыры). Испортила (дыры, рёбра на три
    // грани, объём) — возвращаем сетку как была после булевой
    {
      const pre = mesh.geometry.attributes.position.array.slice();
      const bad = pos => ({open: openEdgeCount(), nm: nonManifoldEdgeCount(), vol: meshVolumeOf(pos)});
      const b0 = bad(pre);
      if(collapseCollinearVertices()){
        healTJLoop(40);
        removeInvertedShells();
        const b1 = bad(mesh.geometry.attributes.position.array);
        if(b1.open > b0.open || b1.nm > b0.nm || Math.abs(b1.vol - b0.vol) > Math.max(0.05, Math.abs(b0.vol) * 1e-5))
          setMeshFromArray(pre);
      }
    }
    // загибы (две иглы друг на друге у торца фаски — косое ребро крыши
    // полки, 1 мм) — тот же ремонт, что у solidBoolMesh; берём, только если
    // сетка осталась замкнутой, загибов меньше и объём тот же. Бит в бит с ядром
    {
      const cur = mesh.geometry.attributes.position.array.slice(), f0 = foldedEdgeCount(cur);
      if(f0 > 0){
        const o0 = openEdgeCount(), n0 = nonManifoldEdgeCount(), v0 = meshVolumeOf(cur);
        try{
          setMeshFromArray(repairFoldPairs(cur)); cleanupMesh();
          const m = mesh.geometry.attributes.position.array;
          if(!(openEdgeCount() <= o0 && nonManifoldEdgeCount() <= n0 && foldedEdgeCount(m) < f0 &&
               Math.abs(meshVolumeOf(m) - v0) <= Math.max(0.05, Math.abs(v0) * 1e-5))) setMeshFromArray(cur);
        }catch(err){ setMeshFromArray(cur); }
      }
    }
    // остались загибы — плавник из двух игл: выбросить и зашить Т-стыки
    {
      const cur = mesh.geometry.attributes.position.array.slice(), f1 = foldedEdgeCount(cur);
      const r = f1 > 0 ? dropNeedleFins(cur) : null;
      if(r){
        const o0 = openEdgeCount(), n0 = nonManifoldEdgeCount(), v0 = meshVolumeOf(cur);
        setMeshFromArray(r); healTJLoop(60); cleanupMesh();
        const m = mesh.geometry.attributes.position.array;
        if(!(openEdgeCount() <= o0 && nonManifoldEdgeCount() <= n0 && foldedEdgeCount(m) < f1 &&
             Math.abs(meshVolumeOf(m) - v0) <= Math.max(0.05, Math.abs(v0) * 1e-5))) setMeshFromArray(cur);
      }
    }
    tidyAfterBool();
    }
    // Скругление не вправе рвать тело: много рёбер разом (17 по углам
    // полки) давали дыры, а окно молча показывало и принимало результат —
    // выкружки выходили обрывками. Стало хуже, чем до, — OK закрыт
    const h1 = meshHealthOf(mesh.geometry.attributes.position.array);
    broken = (h1.open > h0.open || h1.nm > h0.nm)
      ? [h1.open > h0.open ? (h1.open - h0.open) + ' open edges' : '', h1.nm > h0.nm ? (h1.nm - h0.nm) + ' edges on three faces' : ''].filter(Boolean).join(', ')
      : '';
    if(!broken) return {arr: mesh.geometry.attributes.position.array, broken: '', order: oi, engine};
  }
  return {arr: mesh.geometry.attributes.position.array, broken, order: orders.length - 1, engine};
}

// ---------- Текст на грани: врезка контура и вдавливание ----------
// Тяжёлая часть placeTextAt — здесь, чтобы считать в потоке. Линии контура
// (guides) страница добавляет до вызова: guideLock в чистке держит их точки.
// segs — [[A, B]…] (THREE.Vector3): отрезки контура букв по строкам/столбцам.
// Врезка режет грань сотнями хорд: остаются Т-стыки и щепки (у «CLIFFORDS
// BAR» на пластине — 433 немногообразных ребра и 7921 щепка) — тот же ремонт,
// что у гравировки, плюс чистка щепок
function textCarveCore(segs){
  if(geomRustOn()){ // рез, ремонт, перерез углов и заливка дыр — один вызов ядра, бит в бит
    const pre = [segs.length];
    for(const [A, B] of segs) pre.push(A.x, A.y, A.z, B.x, B.y, B.z);
    geomCoreGuides(pre);
    const out = geomCoreRun('zc_text_carve', mesh.geometry.attributes.position.array);
    if(out) setMeshFromArray(out);
    return;
  }
  // wholeLine 'outline': режет всех, кого сегмент задел, с узким прилипанием
  const inKeep = mesh.geometry.attributes.position.array.slice();
  const badIn = openEdgeCount() + nonManifoldEdgeCount();
  splitMeshByChords(segs, 'outline');
  const repair = () => {
    for(let i = 0; i < 80; i++){
      const len0 = mesh.geometry.attributes.position.array.length;
      cleanupMesh(); healCoplanarOverlaps(); healTJunctions();
      if(mesh.geometry.attributes.position.array.length === len0) break;
    }
    healCracks();
    removeInvertedShells();
    tidySlivers();
    // после чистки щепок могут остаться единичные швы — закрываем их
    if(openEdgeCount() || nonManifoldEdgeCount()){
      cleanupMesh(); healTJunctions(); healCracks(); removeInvertedShells();
    }
  };
  // Угол буквы, попавший на сторону длинного треугольника крышки, рез
  // иногда пропускает: вершины на конце отрезка нет, отрезок не накрыт
  // рёбрами, и заливка протекает (дырка «A» на плитке — в букву). Сразу
  // повторный рез не помогает (мешают Т-стыки), после ремонта — ставит угол.
  // true — что-то перерезали, нужен ещё ремонт
  const recutMissing = () => {
    const Q = 0.002, qk = (x, y, z) => Math.round(x/Q) + ',' + Math.round(y/Q) + ',' + Math.round(z/Q);
    const arr = mesh.geometry.attributes.position.array, have = new Set();
    for(let i = 0; i < arr.length; i += 3) have.add(qk(arr[i], arr[i+1], arr[i+2]));
    const has = P0 => {
      const x = Math.round(P0.x/Q), y = Math.round(P0.y/Q), z = Math.round(P0.z/Q);
      for(let a=-1;a<=1;a++) for(let b=-1;b<=1;b++) for(let c=-1;c<=1;c++) if(have.has((x+a)+','+(y+b)+','+(z+c))) return true;
      return false;
    };
    const miss = segs.filter(([A, B]) => !has(A) || !has(B));
    splitMeshByChords(miss, 'outline');
    return miss.length > 0;
  };
  // дырка в 3–4 точки в плоскости грани (повторный рез иногда теряет один
  // треугольник 1.4 × 0.15 мм — closeSliverHoles такие не берёт по периметру)
  const fillFlatHoles = () => {
    const add = [];
    for(const L of boundaryLoops()){
      if(L.length > 4) continue;
      const nn = new THREE.Vector3().subVectors(L[1], L[0]).cross(new THREE.Vector3().subVectors(L[2], L[0]));
      if(nn.length() < 1e-9) continue;
      nn.normalize();
      if(L.some(P => Math.abs(nn.dot(new THREE.Vector3().subVectors(P, L[0]))) > 1e-3)) continue;
      for(let i = 1; i + 1 < L.length; i++) for(const P of [L[0], L[i], L[i+1]]) add.push(P.x, P.y, P.z);
    }
    if(!add.length) return;
    const pos = mesh.geometry.attributes.position.array, out = new Float32Array(pos.length + add.length);
    out.set(pos); out.set(add, pos.length);
    setMeshFromArray(out);
    cleanupMesh();
  };
  repair();
  for(let pass = 0; pass < 3; pass++){
    const keep = mesh.geometry.attributes.position.array.slice(), bad0 = openEdgeCount() + nonManifoldEdgeCount();
    if(!recutMissing()) break;
    repair();
    if(openEdgeCount() + nonManifoldEdgeCount() > bad0) fillFlatHoles();
    if(openEdgeCount() + nonManifoldEdgeCount() > bad0){ setMeshFromArray(keep); break; }
  }
  // Врезка контура тело рвать не должна: хорды его только дробят, объём при
  // этом не меняется вовсе. На FINAL, объединённом со своей копией, врезка
  // «ZC» в грань, часть которой ушла внутрь материала второй копии, давала
  // 107 открытых рёбер и +331 мм³ — откат в цикле перереза такого не ловит,
  // он сравнивает с состоянием уже после первого реза. Хуже входа — не берём
  // вовсе (бит в бит с text_carve в core/src/text.rs)
  if(openEdgeCount() + nonManifoldEdgeCount() > badIn) setMeshFromArray(inKeep);
}
// вдавленный текст: одно честное вычитание тела букв, как commitPocketCSG.
// false — точная булева отказала (страница посчитает с запасным BSP)
function textEngraveCore(letters){
  const pos = mesh.geometry.attributes.position.array;
  const body = [];
  for(let i=0;i<pos.length;i+=9)
    body.push([new THREE.Vector3(pos[i],pos[i+1],pos[i+2]),
               new THREE.Vector3(pos[i+3],pos[i+4],pos[i+5]),
               new THREE.Vector3(pos[i+6],pos[i+7],pos[i+8])]);
  const res = exactBool(body, letters, 'subtract', true);
  if(!res) return false;
  textEngraveFinish(res);
  return true;
}
function textEngraveFinish(res){
  const q = x => Math.round(x*1000)/1000;
  const arr = [];
  for(const t of res){
    const ar = new THREE.Vector3().subVectors(t[1],t[0])
      .cross(new THREE.Vector3().subVectors(t[2],t[0])).length();
    if(ar < 1e-6) continue;
    for(const vv of t) arr.push(q(vv.x), q(vv.y), q(vv.z));
  }
  setMeshFromArray(new Float32Array(arr));
  cleanupMesh();
  if(openEdgeCount() || nonManifoldEdgeCount()){
    // Т-стыков после булевой у текста сотни (healTJunctions чинит до 16 за
    // вызов) — гоняем до полной сходимости. healCoplanarOverlaps
    // обязателен: при сквозной гравировке (глубина = толщине тела) дно
    // призмы копланарно задней грани — без взаимной подрезки остаются
    // мембраны и вывернутые куски
    for(let i=0;i<80;i++){
      const len0 = mesh.geometry.attributes.position.array.length;
      cleanupMesh(); healCoplanarOverlaps(); healTJunctions();
      if(mesh.geometry.attributes.position.array.length === len0) break;
    }
    // трещины у букв (на Z калибровочного куба оставалось 39 открытых рёбер)
    healCracks();
    removeInvertedShells();
  }
  tidyAfterBool();
}
// ---------- перенос, зеркало и массив тела: геометрия ----------
function mirrorMatrix(P, n){
  const u = n.clone().normalize(), d = 2 * u.dot(P);
  return new THREE.Matrix4().set(
    1-2*u.x*u.x, -2*u.x*u.y, -2*u.x*u.z, d*u.x,
    -2*u.y*u.x, 1-2*u.y*u.y, -2*u.y*u.z, d*u.y,
    -2*u.z*u.x, -2*u.z*u.y, 1-2*u.z*u.z, d*u.z,
    0, 0, 0, 1);
}
// треугольники тела через матрицу, координаты до 0.001 мм (как у булевых);
// у зеркала (det < 0) обход разворачивается — нормали снова наружу
// До 0.001 мм и дальше во float32, как хранится сама модель: копия, которая
// ложится на оригинал (зеркало буквы на сетке шрифта), иначе расходилась с
// ним на 2e-7 мм (7.576 в double против 7.57600021 из сетки) — булева
// оставляла двойные грани и щели (plate: 20 открытых рёбер)
function bodyTrisTransformed(pos, tris, M, shift = [0, 0, 0], pin = true){
  const flip = M.determinant() < 0, q3 = x => Math.fround(Math.round(x*1000) / 1000), v = new THREE.Vector3(), out = [];
  // грань на плоскости зеркала (все три вершины сдвигаются отражением меньше
  // чем на 0.01 мм) остаётся где была — отражение ложится на неё вершина в
  // вершину, и булева склеивает; иначе округлённые вершины грани отражались
  // мимо себя на 1…2 мкм и давали плёнку (бит в бит с doc.rs, заход 70)
  const fixed = new Set(), key = (a, o) => (a[o] + 0) + ',' + (a[o+1] + 0) + ',' + (a[o+2] + 0);
  if(flip && pin) for(const t of tris){
    let on = true;
    for(let k=0;k<3 && on;k++){
      const o = t*9 + k*3;
      v.fromArray(pos, o).applyMatrix4(M);
      const dx = v.x - pos[o], dy = v.y - pos[o+1], dz = v.z - pos[o+2];
      on = dx*dx + dy*dy + dz*dz < 1e-4;
    }
    if(on) for(let k=0;k<3;k++) fixed.add(key(pos, t*9 + k*3));
  }
  for(const t of tris){
    const p = [0, 1, 2].map(k => {
      const o = t*9 + k*3;
      if(fixed.has(key(pos, o))) return new THREE.Vector3(pos[o], pos[o+1], pos[o+2]);
      v.fromArray(pos, o).applyMatrix4(M);
      return new THREE.Vector3(q3(v.x + shift[0]), q3(v.y + shift[1]), q3(v.z + shift[2]));
    });
    out.push(flip ? [p[0], p[2], p[1]] : p);
  }
  return out;
}
// Хвост лечилок после переноса, зеркала и массива — над текущей сеткой; из
// нескольких путей берётся тот, где меньше разрывов, при равенстве — загибов.
// usedBool — тело вышло из булевой (бит в бит с settle в doc.rs)
function settleMesh(usedBool){
  // Хвост после булевой считается дважды — с лечилкой и без, — и берётся тот,
  // у кого меньше открытых и немногообразных рёбер (при равенстве — загибов).
  // healAll бралась без всякой проверки, а она не всегда лечит: на зеркале
  // FINAL булева отдавала 6 открытых рёбер при нуле немногообразных, а
  // лечилка выменивала 3 открытых на 21 немногообразное и 89 загибов — и
  // tidyAfterBool из такого уже не выбирался, хотя без лечилки он закрывает
  // всё. Но и выбросить её нельзя: на переносе копией она сама открытых рёбер
  // не убирает, зато после неё tidyAfterBool убирает все три. Поэтому решает
  // не она сама, а итог хвоста (бит в бит с applyBodyTransform в doc.rs)
  const finishTail = () => {
    if(usedBool){
      profT('tidyAfterBool', () => tidyAfterBool()); // копии срослись — щепки по линии стыка
      profT('fixFoldPairs', () => fixFoldPairs());   // и сложенные лоскуты, которые булева оставила
    }
    return mesh.geometry.attributes.position.array.slice();
  };
  const score = () => [openEdgeCount() + nonManifoldEdgeCount(), foldKinds(mesh.geometry.attributes.position.array)[0]];
  const m2 = mesh.geometry.attributes.position.array.slice();
  // лечилка не вправе менять объём: на массиве полого цилиндра она закрывала
  // 6 дыр ценой внутренних стенок, и до Т-стыков с иглами, которые берут те
  // же дыры, не доходило (cylinder --wide 51100002; бит в бит с doc.rs)
  const v0 = meshVolumeOf(m2);
  const whole = () => sameVolume(v0, meshVolumeOf(mesh.geometry.attributes.position.array));
  let healed = null, hs = null;
  if(openEdgeCount() > 0){
    // хвост с лечилкой дочищается, только если она не прибавила открытых и
    // немногообразных рёбер (на 35/07 — 3 → 1279, и чистка шла впустую;
    // бит в бит с applyBodyTransform в doc.rs)
    const t0 = openEdgeCount() + nonManifoldEdgeCount();
    profT('healAll', () => healAll());
    if(!(mesh.geometry.attributes.position.array.length === m2.length &&
         mesh.geometry.attributes.position.array.every((x, i) => x === m2[i])) &&
       openEdgeCount() + nonManifoldEdgeCount() <= t0 && whole()){
      healed = finishTail(); hs = score();
    }
    setMeshFromArray(m2);
  }
  // та же лечилка без сокращения встречных копланарных граней — только когда
  // обычная оставила тело порванным: у стенки бывает законный встречный
  // треугольник в той же плоскости (final --seed 103 --first 18; бит в бит
  // с doc.rs)
  let healed2 = null, hs2 = null;
  if(openEdgeCount() > 0 && (!healed || hs[0] > 0) && geomRustOn()){
    const t0 = openEdgeCount() + nonManifoldEdgeCount();
    const h = geomCoreRun('zc_heal_all_keep_coplanar', m2);
    if(h){
      setMeshFromArray(h);
      if(openEdgeCount() + nonManifoldEdgeCount() <= t0 && whole()){ healed2 = finishTail(); hs2 = score(); }
    }
    setMeshFromArray(m2);
  }
  // третий хвост — сшивка Т-стыков: поворот на 180° свёл округлением две
  // вершины булевой в 0.7 мкм друг от друга в одну точку, и осталось
  // длинное ребро против трёх коротких на той же прямой (final --seed 13
  // --first 8; healAll делала из 4 открытых 67)
  // — только когда два прежних хвоста оставили тело порванным (иначе он
  // выигрывал на загибах там, где всё и так цело, и стоил секунды)
  const less = (a, b) => a[0] < b[0] || (a[0] === b[0] && a[1] < b[1]);
  let best = finishTail(), bs = score();
  if(healed && less(hs, bs)){ best = healed; bs = hs; }
  // поверх лучшего, уже вычищенного хвоста: второй tidyAfterBool на FINAL — секунды
  setMeshFromArray(best.slice());
  if(bs[0] > 0 && openEdgeCount() > 0){
    profT('healTJLoop', () => { healTJLoop(42); cleanupMesh(); });
    const t = mesh.geometry.attributes.position.array;
    if(!(t.length === best.length && t.every((x, i) => x === best[i]))){
      const ts = score();
      if(less(ts, bs)){ best = t.slice(); bs = ts; }
    }
  }
  // четвёртый — сварка краёв дыр ближе 1.1 мкм: поворот на 30° клал на
  // одну прямую вершины щепки в микроне друг от друга, и оставались дыры-
  // треугольники, которых Т-стыки не берут (final --seed 60 --first 15;
  // бит в бит с doc.rs)
  setMeshFromArray(best.slice());
  if(bs[0] > 0 && openEdgeCount() > 0 && weldOpenVertices(0.0011)){
    cleanupMesh();
    const ts = score();
    if(less(ts, bs)){ best = mesh.geometry.attributes.position.array.slice(); bs = ts; }
  }
  // пятый — игла у края дыры: режется сосед иглы, игла уходит, и Т-стык
  // зашивается (final --seed 89 --first 11; бит в бит с doc.rs)
  setMeshFromArray(best.slice());
  if(bs[0] > 0 && openEdgeCount() > 0 && geomRustOn()){
    const r = geomCoreRun('zc_resolve_needles', mesh.geometry.attributes.position.array);
    if(r){
      setMeshFromArray(r); cleanupMesh(); healTJLoop(42);
      const ts = score();
      if(less(ts, bs)){ best = mesh.geometry.attributes.position.array.slice(); bs = ts; }
    }
  }
  // шестой — гроздь игл у дыры долой: иглы шумом f32 считались гранями и
  // затыкали Т-стыки (final --seed 103 --first 11; бит в бит с doc.rs)
  setMeshFromArray(best.slice());
  if(bs[0] > 0 && openEdgeCount() > 0 && geomRustOn()){
    const r = geomCoreRun('zc_drop_hole_needles', mesh.geometry.attributes.position.array);
    if(r){
      setMeshFromArray(r); cleanupMesh(); healTJLoop(42);
      const ts = score();
      if(less(ts, bs)){ best = mesh.geometry.attributes.position.array.slice(); bs = ts; }
    }
  }
  // лечилка без копланарного шага — против итога всех хвостов и только если
  // дыр у неё строго меньше: по загибам до лестницы её не судить
  // (final --seed 60 --first 15; бит в бит с doc.rs)
  if(healed2 && hs2[0] < bs[0]){ best = healed2; bs = hs2; }
  // сетка до лечилок, края дыр сварены шире (2.5 мкм), и Т-стыки — только
  // когда все хвосты оставили тело порванным и разрывов стало строго меньше
  // (поворот копии на 90°, final --seed 171 --first 13; бит в бит с doc.rs)
  if(bs[0] > 0){
    setMeshFromArray(m2.slice());
    if(openEdgeCount() > 0 && weldOpenVertices(0.0025)){
      cleanupMesh(); healTJLoop(42); cleanupMesh();
      const w = finishTail(), ts = score();
      if(ts[0] < bs[0]){ best = w; bs = ts; }
    }
  }
  // сама булева без чистки — последней, против итога всех хвостов: чистка
  // бывает хуже булевой (final --seed 94 --first 14: 0 загибов против 3),
  // но раньше Т-стыков она отнимала у них дыру; и только безупречная, без
  // дыр и загибов: с загибами тело из неё рвал следующий поворот (бит в бит
  // с doc.rs)
  if(usedBool && (bs[0] > 0 || bs[1] > 0)){
    setMeshFromArray(m2.slice());
    const rs = score();
    if(rs[0] === 0 && rs[1] === 0){ best = m2.slice(); bs = rs; }
  }
  setMeshFromArray(best);
}
// объём тот же с точностью до починки: 0.1% и 0.5 мм³
function sameVolume(a, b){ return Math.abs(a - b) <= Math.max(0.5, Math.abs(a) * 1e-3); }
// Починить промежуточное тело массива; объём меняться не вправе; целое возвращается как есть. Портит
// текущую сетку — вызывающий её возвращает (бит в бит с mend в doc.rs)
// check — верно ли собрано тело (fixTips); null — сверить не с чем
function mendTris(list, usedBool, check = null){
  const score = () => [openEdgeCount() + nonManifoldEdgeCount(), foldKinds(mesh.geometry.attributes.position.array)[0]];
  const arr = new Float32Array(list.length * 9);
  let o = 0;
  for(const t of list) for(const p of t){ arr[o++] = p.x; arr[o++] = p.y; arr[o++] = p.z; }
  setMeshFromArray(arr);
  const s0 = score();
  if(s0[0] === 0 && s0[1] === 0) return {list, s: s0};
  const v0 = meshVolumeOf(arr); // чистка может править arr на месте
  cleanupMesh();
  settleMesh(usedBool);
  if(foldKinds(mesh.geometry.attributes.position.array)[0] > 0){ fixFolds(); if(check) fixTips(false, check); }
  const s1 = score();
  if(!(s1[0] < s0[0] || (s1[0] === s0[0] && s1[1] < s0[1])) || !sameVolume(v0, meshVolumeOf(mesh.geometry.attributes.position.array))) return {list, s: s0};
  // −0 → 0: лечилки вкладки и сервера расходились знаком нуля
  return {list: trisOfArray(mesh.geometry.attributes.position.array.map(x => x + 0)), s: s1};
}
function trisOfArray(a){
  const V = o => new THREE.Vector3(a[o], a[o+1], a[o+2]), out = [];
  for(let o=0;o<a.length;o+=9) out.push([V(o), V(o+3), V(o+6)]);
  return out;
}
// Сдвиги копии массива, мм; на тяжёлом теле — только первые восемь (бит в
// бит с NUDGES в doc.rs)
const PATTERN_NUDGES = [
  [0.001, 0, 0], [0, 0.001, 0], [0, 0, 0.001], [-0.001, 0, 0], [0, -0.001, 0], [0, 0, -0.001],
  [0.001, 0.001, 0.001], [-0.001, -0.001, -0.001],
  [0.002, 0, 0], [0, 0.002, 0], [0, 0, 0.002], [-0.002, 0, 0], [0, -0.002, 0], [0, 0, -0.002],
  [0.005, 0, 0], [0, 0.005, 0], [0, 0, 0.005], [-0.005, 0, 0], [0, -0.005, 0], [0, 0, -0.005]];
const PATTERN_NUDGE_HEAVY = 20000;
// щепка у порога площади после округления до f32 перестала быть гранью и
// открыла три ребра: одна её вершина отходит на доли микрона, ключ прежний,
// грани вокруг остаются гранями и смотрят туда же (бит в бит с lift_slivers
// в doc.rs); exact — те же углы до округления; null — отводить нечего
const LIFT_STEP = 1 / 65536;
function liftSlivers(src, exact){
  const out = src.slice();
  const crs = (m, t) => {
    const o = t * 9;
    const ux = m[o+3]-m[o], uy = m[o+4]-m[o+1], uz = m[o+5]-m[o+2], vx = m[o+6]-m[o], vy = m[o+7]-m[o+1], vz = m[o+8]-m[o+2];
    return [uy*vz - uz*vy, uz*vx - ux*vz, ux*vy - uy*vx];
  };
  const flat = n => Math.hypot(n[0], n[1], n[2]) < 1e-6;
  const key = c => keyOf(out[c*3], out[c*3+1], out[c*3+2]);
  const bad = [];
  for(let t=0;t<out.length/9;t++) if(flat(crs(out, t)) && !flat(crs(exact, t))) bad.push(t);
  if(!bad.length) return null;
  const on = new Map();
  for(const t of bad) for(let j=0;j<3;j++) on.set(key(t*3+j), []);
  for(let c=0;c<out.length/3;c++){ const l = on.get(key(c)); if(l) l.push(c); }
  const lift = t => {
    for(let j=0;j<3;j++){
      const o = (t*3+j)*3, p = [out[o], out[o+1], out[o+2]], k = key(t*3+j), around = on.get(k);
      const old = around.map(c => [out[c*3], out[c*3+1], out[c*3+2]]);
      for(let n=1;n<=4;n++) for(const s of APART.slice(1, 7)){
        const q = p.map((x, i) => Math.fround(x + s[i]*n*LIFT_STEP));
        if(keyOf(q[0], q[1], q[2]) !== k) continue;
        for(const c of around) out.set(q, c*3);
        if(around.every(c => {
          const f = Math.floor(c / 3), a = crs(exact, f), b = crs(out, f);
          return flat(a) || (!flat(b) && a[0]*b[0] + a[1]*b[1] + a[2]*b[2] > 0);
        })) return;
      }
      around.forEach((c, i) => out.set(old[i], c*3));
    }
  };
  for(const t of bad) if(flat(crs(out, t))) lift(t);
  return out;
}
// перенесённое тело без единого дефекта — первое из трёх, а нет такого —
// перенесённое без округления и починенное, хоть лучшее из них; оно и остаётся
// текущей сеткой; false — не вышло ничего (бит в бит с moved_whole в doc.rs)
const APART = [[0, 0, 0], [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1],
  [2, 0, 0], [-2, 0, 0], [0, 2, 0], [0, -2, 0], [0, 0, 2], [0, 0, -2]];
function movedWhole(pos, M){
  const flip = M.determinant() < 0, v = new THREE.Vector3(), one = new Map();
  const now = mesh.geometry.attributes.position.array;
  let raw = null, grid = null, best = null;
  for(let o=0;o<pos.length;o+=3){
    const k = keyOf(pos[o], pos[o+1], pos[o+2]);
    if(!one.has(k)) one.set(k, o);
  }
  for(const [same, round] of [[false, false], [true, false], [true, true]]){
    const f = round ? x => Math.fround(Math.round(x*1000) / 1000) + 0 : x => Math.fround(x) + 0;
    const out = new Float32Array(pos.length);
    let i = 0;
    for(let t=0;t<pos.length;t+=9) for(const k of flip ? [0, 6, 3] : [0, 3, 6]){
      const o = t + k;
      v.fromArray(pos, same ? one.get(keyOf(pos[o], pos[o+1], pos[o+2])) : o).applyMatrix4(M);
      out[i++] = f(v.x); out[i++] = f(v.y); out[i++] = f(v.z);
    }
    if(!raw) raw = out.slice();
    if(round) grid = out.slice();
    setMeshFromArray(out);
    if(openEdgeCount() + nonManifoldEdgeCount() === 0 && foldKinds(out)[0] === 0) return true;
  }
  // разные вершины остаются разными: попавшая на чужое место отходит на 1 мкм
  const to = new Map(), busy = new Set(), ap = new Float32Array(pos.length), exact = new Float64Array(pos.length);
  let i = 0;
  for(let t=0;t<pos.length;t+=9) for(const k of flip ? [0, 6, 3] : [0, 3, 6]){
    const key = keyOf(pos[t+k], pos[t+k+1], pos[t+k+2]);
    let q = to.get(key);
    if(!q){
      v.fromArray(pos, one.get(key)).applyMatrix4(M);
      const f = s => [Math.fround(v.x + s[0]*0.001) + 0, Math.fround(v.y + s[1]*0.001) + 0, Math.fround(v.z + s[2]*0.001) + 0];
      q = APART.map(f).find(c => !busy.has(keyOf(c[0], c[1], c[2]))) || f([0, 0, 0]);
      busy.add(keyOf(q[0], q[1], q[2]));
      q.exact = [v.x, v.y, v.z];
      to.set(key, q);
    }
    exact.set(q.exact, i);
    ap[i++] = q[0]; ap[i++] = q[1]; ap[i++] = q[2];
  }
  setMeshFromArray(ap.slice());
  if(openEdgeCount() + nonManifoldEdgeCount() === 0 && foldKinds(ap)[0] === 0) return true;
  const mended = a => {
    const r = mendTris(trisOfArray(a), true);
    const w = new Float32Array(r.list.length * 9);
    let j = 0;
    for(const t of r.list) for(const p of t){ w[j++] = p.x; w[j++] = p.y; w[j++] = p.z; }
    if(r.s[0] !== 0 || r.s[1] !== 0){
      if(!best || less(r.s, best.s)) best = {s: r.s, w};
      return false;
    }
    setMeshFromArray(w);
    return true;
  };
  const less = (a, b) => a[0] < b[0] || (a[0] === b[0] && a[1] < b[1]);
  const up = liftSlivers(ap, exact);
  if(up){
    setMeshFromArray(up.slice());
    if(openEdgeCount() + nonManifoldEdgeCount() === 0 && foldKinds(up)[0] === 0) return true;
    if(mended(up)) return true;
  }
  if(mended(raw)) return true;
  const cut = geomRustOn() ? geomCoreRun('zc_resolve_needles', ap) : null;
  if(cut && mended(cut)) return true;
  // веер игл нулевой высоты вдоль сгиба: только здесь, не свечой лестницы (см. doc.rs)
  const fan = geomRustOn() ? geomCoreRun('zc_drop_fold_fans', raw) : null;
  if(fan && mended(fan)) return true;
  // веер игл тоньше микрона на плоской грани: на сетке 0.001 мм схлопывается
  if(mended(grid)) return true;
  // целого не вышло — лучшее из починенных, если оно лучше нынешнего
  if(!best) return false;
  setMeshFromArray(now);
  if(!less(best.s, [openEdgeCount() + nonManifoldEdgeCount(), foldKinds(now)[0]])) return false;
  setMeshFromArray(best.w);
  return true;
}
// все копии массива разом (joinCopiesOrNull); null — копии ничего не касаются
// или тело вышло с дырами либо загибами (бит в бит с join_whole в doc.rs);
// grid — нужно тело на сетке 0.001 (перенос копией); целое без сетки (spare)
// берётся, только если ни одна попытка на неё не легла
const JOIN_GRID_FOLDS = 20, JOIN_EXTRA = [5, 7, 9, 17, 19, 4, 8, 11, 14, 18], JOIN_EXTRA_BAD = 10;
// последние попытки — копия дальше, на 0.02 и 0.05 мм (JOIN_FAR в doc.rs)
const JOIN_FAR = [20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35];
function joinWhole(pos, body, cur, mats, grid = false, first = true, extra = false){ // first, extra — см. doc.rs
  if(!geomRustOn()) return null;
  const v = new THREE.Vector3(), part = new Float64Array(body.length * 9);
  body.forEach((t, i) => { for(let k=0;k<9;k++) part[i*9+k] = pos[t*9+k]; });
  const seen = cur.map(t => new THREE.Box3().setFromPoints(t));
  const touch = mats.some(M => {
    const pb = new THREE.Box3(), bs = [];
    for(let o=0;o<part.length;o+=9){
      const b = new THREE.Box3();
      for(let k=0;k<9;k+=3) b.expandByPoint(v.fromArray(part, o+k).applyMatrix4(M));
      bs.push(b); pb.union(b);
    }
    pb.expandByScalar(0.01);
    const hit = seen.some(b => b.intersectsBox(pb));
    for(const b of bs) seen.push(b);
    return hit;
  });
  if(!touch) return null;
  const base = new Float64Array(cur.length * 9);
  let o = 0;
  for(const t of cur) for(const p of t){ base[o++] = p.x; base[o++] = p.y; base[o++] = p.z; }
  let v0 = null, least = Infinity, spare = null;
  if(!first){
    const u = profT('bool', () => joinCopiesOrNull(base, part, mats, 0));
    if(!u) return null;
    v0 = meshVolumeOf(u);
    least = 0;
  }
  // копия встала гранью к грани и не срослась — между ними плёнка: такое тело
  // берётся, если без неё не вышло ни у одной попытки (has_film в ядре)
  let filmed = null, film0 = null;
  const film = a => geomCoreCall('zc_has_film', a) > 0 && !(film0 ??= geomCoreCall('zc_has_film', pos) > 0);
  // ни first, ни extra — только далёкие сдвиги JOIN_FAR
  for(const k of first || extra ? [...(first ? [0, 1, 2, 3] : []), ...JOIN_EXTRA] : JOIN_FAR){
    if(k === JOIN_EXTRA[0] && (!extra || grid || least > JOIN_EXTRA_BAD)) return spare || filmed;
    const u = profT('bool', () => joinCopiesOrNull(base, part, mats, k));
    if(!u){ if(k === 0) return null; continue; }
    const vol = meshVolumeOf(u);
    if(v0 === null) v0 = vol;
    if(!sameVolume(v0, vol)) continue;
    const good = a => { // лучами: лечилки тоже теряют куски
      const r = mendTris(trisOfArray(a), true, m => geomCoreCall('zc_joined_misses', m) <= JOIN_RAY_MISSES);
      if(r.s[0] !== 0 || r.s[1] !== 0) return {bad: r.s[0] + r.s[1]};
      const out = new Float32Array(r.list.length * 9);
      let i = 0;
      for(const t of r.list) for(const p of t){ out[i++] = p.x; out[i++] = p.y; out[i++] = p.z; }
      return geomCoreCall('zc_joined_misses', out) <= JOIN_RAY_MISSES ? {list: r.list, out} : {bad: Infinity};
    };
    const w = good(u);
    if(!w.list){ least = Math.min(least, w.bad); continue; }
    // то же тело на сетке 0.001, если и оно безупречно: следующий перенос
    // не сдвинет вершины друг на друга (бит в бит с join_whole в doc.rs)
    // (больше JOIN_GRID_FOLDS загибов лечилки не снимали — берём без сетки)
    const gp = w.out.map(x => Math.fround(Math.round(x*1000) / 1000) + 0);
    const g = foldKinds(gp)[0] > JOIN_GRID_FOLDS ? null : good(gp);
    const on = g && g.list ? g : w;
    if(film(on.out)){ if(first || extra) filmed = filmed || on.list; if(k === 0) least = 0; continue; }
    if(on === g || !grid || k === 0) return on.list;
    spare = spare || w.list;
  }
  return filmed;
}
// тело с копией осталось с дефектами — соединить без промежуточного
// округления (joinWhole); true — вышло целым и принято. Массив (many) это уже
// пробовал — ему только далёкие сдвиги (бит в бит с doc.rs)
function joinTail(pos, body, mats, many = false){
  const now = mesh.geometry.attributes.position.array;
  if(!geomRustOn()) return false;
  const bad = openEdgeCount() + nonManifoldEdgeCount() + foldKinds(now)[0];
  if(bad === 0) return false;
  // зеркалу далёкий сдвиг не годится: половины разошлись бы от плоскости
  const cur = trisOfArray(pos), turn = mats[0].determinant() > 0;
  const whole = (many ? null : joinWhole(pos, body, cur, mats, turn))
    || (turn && bad <= JOIN_EXTRA_BAD ? joinWhole(pos, body, cur, mats, false, false, false) : null);
  if(!whole){ setMeshFromArray(now); return false; }
  const w = new Float32Array(whole.length * 9);
  let i = 0;
  for(const t of whole) for(const p of t){ w[i++] = p.x; w[i++] = p.y; w[i++] = p.z; }
  setMeshFromArray(w);
  geomLastEngine = 'boolmesh';
  return true;
}
// Перенос, зеркало и массив тела — вся геометрия, без страницы: считается и
// здесь, и в фоновом потоке (geom-worker.js). pos — модель, body — номера
// треугольников тела, mats — по матрице на копию, keep — оригинал остаётся;
// many — массив: тело чинится после каждой копии; pin — грани на плоскости
// зеркала остаются где были; join — тело с дефектами соединить заново.
// Ответ — {arr, engine, gap}, arr остаётся текущей сеткой; gap — щель до
// лестницы лечилок (fold_gap0 в doc.rs)
let bodyMoveOne = {pos: null, one: null}; // повторы bodyMove берут готовое
// quick — чем заменить тяжёлое порванное зеркало до соединения заново;
// join 'stop' — порванное не лечить, отказ (бит в бит с doc.rs)
function bodyMove(pos, body, mats, keep, many = mats.length > 1, pin = true, extra = many, join = true, quick = null){
  // копия всей модели из утопленных друг в друга тел: копируется и
  // соединяется цельное тело (unite_shells в ядре, бит в бит с doc.rs)
  if(keep && body.length === pos.length / 9 && geomRustOn()){
    if(bodyMoveOne.pos !== pos) bodyMoveOne = {pos, one: geomCoreRun('zc_unite_shells', pos)};
    if(bodyMoveOne.one){ pos = bodyMoveOne.one; body = Array.from({length: pos.length / 9}, (_, i) => i); }
  }
  const nT = pos.length / 9;
  setMeshFromArray(pos);
  profMark(null);
  const inBody = new Uint8Array(nT);
  for(const t of body) inBody[t] = 1;
  const V = (arr, o) => new THREE.Vector3(arr[o], arr[o+1], arr[o+2]);
  let cur = [];
  for(let t=0;t<nT;t++) if(keep || !inBody[t]) cur.push([V(pos, t*9), V(pos, t*9+3), V(pos, t*9+6)]);
  const boxOf = list => { const b = new THREE.Box3(); for(const t of list) for(const p of t) b.expandByPoint(p); return b; };
  let usedBool = false;
  const parts = [cur]; // тело и копии до булевой — с ними сверяется итог
  let one = false;
  try{
    // массив: сначала все копии разом, с одним округлением в конце; тело не
    // вышло безупречным — копии по одной
    const whole = many && (pin || extra) ? joinWhole(pos, body, cur, mats, false, pin, extra) : null;
    if(whole){ one = true; cur = whole; usedBool = geomLastEngine = 'boolmesh'; }
    for(const M of whole ? [] : mats){
    let piece = bodyTrisTransformed(pos, body, M, [0, 0, 0], pin);
    // копию массива порвало округление при повороте — сначала починить
    if(many) piece = mendTris(piece, false).list;
    parts.push(piece);
    // булева — только если габарит копии задевает хоть один треугольник
    const pb = boxOf(piece).expandByScalar(0.01), tb0 = new THREE.Box3();
    const touches = cur.some(t => { tb0.makeEmpty(); tb0.expandByPoint(t[0]); tb0.expandByPoint(t[1]); tb0.expandByPoint(t[2]); return tb0.intersectsBox(pb); });
    if(touches && many){
      // массив: следующую копию — только к целому телу, иначе 1–3 разрыва
      // к пятой копии рвали всё. Не починилось — копия коснулась тела ровно
      // по ребру или легла гранью на грань: сдвиг копии на микроны (бит в
      // бит с apply_body_transform в doc.rs)
      const join = p => mendTris(trisOfArray(profT('bool', () => meshBooleanAuto(cur, p, 'union'))), true, m => isUnion([cur, p], m));
      let best = join(piece);
      const tries = cur.length + piece.length > PATTERN_NUDGE_HEAVY ? 8 : PATTERN_NUDGES.length;
      for(const [i, s] of PATTERN_NUDGES.slice(0, tries).entries()){
        // зеркалу: восемь сдвигов не приблизили к целому — остальные не помогут
        if(best.s[0] === 0 && best.s[1] === 0 || !pin && i === 8 && best.s[0] + best.s[1] > 5) break;
        const p2 = mendTris(bodyTrisTransformed(pos, body, M, s, pin), false).list;
        let u;
        try { u = join(p2); } catch(e){ continue; }
        if(u.s[0] < best.s[0] || (u.s[0] === best.s[0] && u.s[1] < best.s[1])) best = u;
      }
      usedBool = geomLastEngine;
      cur = best.list;
    } else if(touches){
      const arr = profT('bool', () => meshBooleanAuto(cur, piece, 'union'));
      usedBool = geomLastEngine;
      cur = [];
      for(let o=0;o<arr.length;o+=9) cur.push([V(arr, o), V(arr, o+3), V(arr, o+6)]);
    } else cur = cur.concat(piece);
  }
  } finally { if(many) setMeshFromArray(pos); } // дальше всё решается по старой сетке
  if(!cur.length) throw new Error('the result is empty');
  profMark('pieces+bool');
  const arr = new Float32Array(cur.length * 9);
  let o = 0;
  for(const t of cur) for(const p of t){ arr[o++] = p.x; arr[o++] = p.y; arr[o++] = p.z; }
  const arr0 = arr.slice(), vol0 = meshVolumeOf(arr); // чистка правит на месте
  setMeshFromArray(arr);
  cleanupMesh();
  profMark('cleanup');
  settleMesh(usedBool);
  profMark('tails');
  // загибы, которых до команды не было (поворот на произвольный угол
  // выворачивает щепку округлением), — та же лестница, что у импорта и
  // выдавливания (бит в бит с applyBodyTransform в doc.rs)
  // («до» — по снимку и только если после они вообще есть)
  const folds1 = foldKinds(mesh.geometry.attributes.position.array)[0];
  let gap = null, joined = false, tried = false;
  const worse = folds1 > 0 && folds1 > foldKinds(pos)[0];
  if(worse){
    gap = foldGap(mesh.geometry.attributes.position.array);
    // зеркало порвано, и загибов десятки: лестница такое не собирает —
    // сначала соединение без округления (бит в бит с doc.rs)
    if((join === 'torn' || join === 'stop') && keep && usedBool && !many && folds1 > JOIN_GRID_FOLDS && geomRustOn() && openEdgeCount() + nonManifoldEdgeCount() > 0){
      if(join === 'stop') throw new Error('the joined body is torn');
      // тяжёлое: соединение и лестница — минуты, а сдвиг плоскости на микрон
      // даёт целое тело намного раньше (зеркало shelf --wide 8780000000001)
      if(quick && nT > PATTERN_NUDGE_HEAVY){
        const now = mesh.geometry.attributes.position.array, q = quick();
        if(q) return q;
        setMeshFromArray(now);
      }
      joined = joinTail(pos, body, mats, many);
      tried = !joined;
      if(joined){ usedBool = 'boolmesh'; gap = null; }
    }
  }
  if(worse && !joined){
    // зеркало с копией: стенки поперёк плоскости её сдвиг не разводит —
    // лестница ещё раз, плёнку можно оставить (бит в бит с doc.rs)
    // плёнка, бывшая в теле до копии, свечам не помеха (бит в бит с doc.rs)
    const film = geomRustOn() && geomCoreCall('zc_has_film', pos) > 0;
    const was = keep && !film && geomRustOn() && mats[0].determinant() < 0 ? mesh.geometry.attributes.position.array.slice() : null;
    fixFolds(film);
    if(keep && usedBool && !one) fixTips(film, a => isUnion(parts, a));
    const m = mesh.geometry.attributes.position.array;
    if(was && foldKinds(m)[0]){
      setMeshFromArray(was);
      fixFolds(true);
      if(foldKinds(mesh.geometry.attributes.position.array)[0]) setMeshFromArray(m);
    }
    // и чистка с мелкой сваркой: обычная закрывает настоящие щели уже
    // 0.01 мм (бит в бит с doc.rs)
    if(keep && usedBool && geomRustOn() && foldKinds(mesh.geometry.attributes.position.array)[0]){
      const old = mesh.geometry.attributes.position.array;
      const torn = () => openEdgeCount() + nonManifoldEdgeCount() > 0;
      setMeshFromArray(arr0.slice());
      cleanupMesh();
      let ok = !torn();
      if(ok){
        geomCoreGuides();
        const f = geomCoreRun('zc_tidy_after_bool_fine', mesh.geometry.attributes.position.array);
        if(f) setMeshFromArray(f);
        fixFoldPairs();
        fixFolds();
        const q = mesh.geometry.attributes.position.array;
        ok = !torn() && !foldKinds(q)[0] && sameVolume(vol0, meshVolumeOf(q));
      }
      if(!ok) setMeshFromArray(old);
    }
  }
  // лечилки не вправе менять объём: лучше честные разрывы, чем другое тело
  if(!joined && !sameVolume(vol0, meshVolumeOf(mesh.geometry.attributes.position.array))){
    setMeshFromArray(arr0);
    gap = null;
  }
  // простой перенос всего тела порвал его, хвосты не справились — везём без
  // округления, точки одного ключа как одну (бит в бит с doc.rs)
  const broken = () => openEdgeCount() + nonManifoldEdgeCount() > 0 || foldKinds(mesh.geometry.attributes.position.array)[0] > 0;
  if(!many && !keep && !usedBool && mats.length === 1 && body.length === nT && broken()){
    const now = mesh.geometry.attributes.position.array;
    if(movedWhole(pos, mats[0])) gap = null;
    else setMeshFromArray(now);
  }
  // перенос или зеркало с копией так и остались с дефектами — соединить без
  // промежуточного округления, как массив (бит в бит с doc.rs)
  if(join === true && keep && usedBool && joinTail(pos, body, mats, many)){ usedBool = 'boolmesh'; gap = null; }
  profMark('folds');
  return {arr: mesh.geometry.attributes.position.array, engine: usedBool || '', gap, tried};
}
// bodyMove с повторами: retry {kind: 'mirror', P, n} — сдвиги плоскости
// (mirror_body в doc.rs), {kind: 'slit', d} — сдвиги копии на щель
// (transform_body в doc.rs), null — без повторов. Ответ — {arr, engine, mats}:
// mats — матрицы, с которыми вышло лучшее тело, по ним едут линии и покраска
function bodyMoveBest(pos, body, mats, keep, many, retry){
  bodyMoveOne = {pos: null, one: null}; // массив могли править на месте
  const bad = () => openEdgeCount() + nonManifoldEdgeCount();
  const folds = () => foldKinds(mesh.geometry.attributes.position.array)[0];
  const slit = !!retry && retry.kind === 'slit';
  const mir = !!retry && retry.kind === 'mirror';
  const take = (r, m, f, b) => ({arr: r.arr.slice(), engine: r.engine, mats: m, f, b});
  // половина с плоскостью, сдвинутой на 0.001 мм; из потока приходят простые
  // числа, не векторы
  const film = a => geomRustOn() && geomCoreCall('zc_has_film', a) > 0;
  const shifted = (sg, join) => {
    const P = retry.P, n = new THREE.Vector3(retry.n.x, retry.n.y, retry.n.z);
    const m = [mirrorMatrix(new THREE.Vector3(P.x + sg * 0.001 * n.x, P.y + sg * 0.001 * n.y, P.z + sg * 0.001 * n.z), n)];
    let r;
    try { r = bodyMove(pos, body, m, true, undefined, undefined, undefined, join); } catch(e){ return null; }
    const c = take(r, m, folds(), bad());
    c.clean = !c.f && !c.b && (!film(c.arr) || film(pos));
    return c;
  };
  const quick = () => {
    for(const sg of [1, -1]){ const c = shifted(sg, 'stop'); if(c && c.clean) return c; }
    return null;
  };
  const r0 = bodyMove(pos, body, mats, keep, many, true, many, mir ? 'torn' : !slit, mir ? quick : null);
  if(r0.mats){ setMeshFromArray(r0.arr); return r0; }
  const f1 = folds();
  if(zcProfLog) zcProfLog.push(['-> folds ' + f1 + ' holes ' + bad(), 0]);
  if(!retry) return take(r0, mats, f1, 0);
  let best = take(r0, mats, f1, bad());
  if(retry.kind === 'mirror'){
    // Копия легла гранью на грань оригинала (наклонная канавка FINAL):
    // точки сетки на наклонной плоскости вразброс ±0.5 мкм, булева
    // оставляет вперемешку куски обеих граней — загибы, которых не берёт
    // лечилка. Плоскость сдвигается на 0.001 мм по нормали (в обе
    // стороны), и объединение повторяется. Берётся, только если загибов
    // меньше, а дыр не больше (бит в бит с mirror_body в doc.rs)
    const f0 = f1 > 0 ? foldKinds(pos)[0] : 0;
    // соединение заново (joinTail) для готового ответа — тело то же, что в
    // bodyMove: утопленные друг в друга одним целым
    const tail = b => {
      if(!b.engine || b.f + b.b === 0) return b;
      setMeshFromArray(b.arr);
      const u = body.length === pos.length / 9 && bodyMoveOne.pos === pos ? bodyMoveOne.one : null;
      if(!joinTail(u || pos, u ? Array.from({length: u.length / 9}, (_, i) => i) : body, b.mats)) return b;
      return take({arr: mesh.geometry.attributes.position.array, engine: 'boolmesh'}, b.mats, folds(), bad());
    };
    // сначала сдвиги без соединения заново: безупречное тело выходит за
    // секунды (бит в бит с doc.rs)
    const sides = [];
    if(f1 > f0) for(const sg of [1, -1]){
      const c = shifted(sg, false);
      if(!c) continue;
      if(c.clean) return c;
      sides.push(c);
    }
    if(!r0.tried) best = tail(best);
    if(!(best.f > f0)) return best;
    const bad1 = best.b;
    for(const s of sides){
      const c = tail(s);
      if(c.f < best.f && c.b <= bad1){
        best = c;
        if(!c.f) break;   // вторую сторону не считаем
      }
    }
    // загибы остались — половины чинятся до и после булевой, грани на
    // плоскости отражаются вместе со всеми (бит в бит с doc.rs)
    if(best.f > f0){
      let r = null;
      try { r = bodyMove(pos, body, mats, true, true, false, best.f <= JOIN_EXTRA_BAD); } catch(e){}
      if(r){
        const f2 = folds(), b2 = bad();
        if(f2 < best.f && b2 <= best.b) best = take(r, mats, f2, b2);
      }
    }
    return best;
  }
  // Копия легла гранью ближе 0.01 мм к грани оригинала: булева отдаёт
  // тонкую воздушную щель — загиб, которого не берёт ни одна лечилка.
  // Сварка: копия сдвигается на эту щель (в обе стороны, до 0.001) и
  // объединяется заново — грани совпадают, булева сливает их сама.
  // Берётся, только если загибов меньше, а дыр не больше (бит в бит с
  // transform_body в doc.rs). Сдвиг дешевле, чем соединять заново, и чаще
  // помогает — joinTail после него и один раз
  // загибов нет, а дыры есть — щель та, что была до лестницы (35/07)
  const g = f1 > 0 ? (f1 > foldKinds(pos)[0] ? foldGap(r0.arr) : null) : r0.gap && best.b > 0 ? r0.gap : null;
  if(g){
    const d = retry.d;
    // Щель бывает неровной (наклонная стенка FINAL гуляет на 6 мкм,
    // final --seed 21 --first 8): если сдвиг на щель не снял всё, копия
    // заходит в стенку на 0.01 мм дальше совпадения — к оригиналу, то
    // есть против проекции сдвига на щель; эта попытка первая (бит в
    // бит с doc.rs)
    const gl = Math.sqrt(g[0] * g[0] + g[1] * g[1] + g[2] * g[2]);
    const dg = d.x * g[0] + d.y * g[1] + d.z * g[2];
    const over = (gl + 0.01) / gl;
    const tries = [];
    if(gl > 1e-9 && dg !== 0) tries.push([dg > 0 ? -1 : 1, over]);
    tries.push([1, 1], [-1, 1]);
    // последней — перекрытие в другую сторону (final --seed 35 --first 7)
    if(gl > 1e-9 && dg !== 0) tries.push([dg > 0 ? 1 : -1, over]);
    for(const [sg, mk] of tries){
      const q = k => Math.round(([d.x, d.y, d.z][k] + sg * (g[k] * mk)) * 1000) / 1000;
      const m = [new THREE.Matrix4().makeTranslation(q(0), q(1), q(2))];
      if(zcProfLog) zcProfLog.push(['retry ' + sg + ' x' + mk.toFixed(3), 0]);
      let r;
      try { r = bodyMove(pos, body, m, true, undefined, undefined, undefined, false); } catch(e){ continue; }
      const f2 = folds(), b2 = bad();
      if(zcProfLog) zcProfLog.push(['-> folds ' + f2 + ' holes ' + b2, 0]);
      // лучшая — меньше дыр, при равных — меньше загибов (как doc.rs)
      if(b2 < best.b || (b2 === best.b && f2 < best.f)){
        best = take(r, m, f2, b2);
        if(!f2 && !b2) break;   // вторую сторону не считаем
      }
    }
  }
  setMeshFromArray(best.arr);
  if(best.engine && joinTail(pos, body, mats)){ best.arr = mesh.geometry.attributes.position.array; best.engine = 'boolmesh'; }
  return best;
}
