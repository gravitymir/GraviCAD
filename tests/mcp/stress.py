"""Стресс-прогон: случайные операции на настоящих моделях, документ сервера.

    python tests/mcp/stress.py [--url http://127.0.0.1:9012/mcp] [--runs 20] [--steps 3] [--seed 1] [--models cube,shelf]

На каждой модели — runs прогонов по steps случайных операций (выдавливание,
сквозной вырез, отверстие, фаски, текст, срез, конус, оболочка, сдвиг ребра,
зеркало, перенос/поворот, вращение, протяжка и лофт профиля, отмена, правка
шага; --ops — только выбранные виды из KINDS). Точки берутся с
настоящих граней и острых рёбер текущей сетки (export_stl). После каждой
операции сравнивается здоровье тела:
  BROKEN — стало больше открытых или немногообразных рёбер (тело испорчено);
  FOLDS  — стало больше загибов (изъянов: треугольник поверх соседа);
  честные тонкие клинья (thin_wedges) — не сбой, считаются в итоге отдельно;
  SLOW   — операция дольше 20 с (цепочка идёт дальше, остальные сбои её
           обрывают);
  UNDO   — после отмены модель или круглые грани (round_faces) не те, что
           были до отменённой операции;
  EDIT   — edit_step поменял число шага и вернул его, а модель или круглые
           грани не вернулись и повторная пересборка с теми же числами даёт
           другое. Если повтор совпал, сетка файла просто не равна своей
           истории (собрана старым движком) — это считается отдельно
           (model != its history), не сбой: строка DRIFT и раздел drifts
           отчёта с цепочкой.
Время операций дольше 10 с — в разделе slow_ops отчёта.
Если не собралась сама модель (нет файла для import_3mf), модель
пропускается с криком: прогон по сетке прошлого прогона ничего не значит.
Отказ команды (ошибка) — не сбой: инструмент честно сказал «нельзя».
Каждый сбой печатается с моделью, зерном и всей цепочкой — повторить:
--models <модель> --first <прогон> --runs 1 (зерно 100016 — --first 16;
с --wide и --steps, если они были). Итог — exports/stress_report.json (сбои
и отказы с текстом ошибки); --report — свой файл на каждое зерно.
--wide — усиленный стресс: ещё модели (WIDE_MODELS), ещё операции
(WIDE_KINDS: круговой массив, положить на грань, удалить шаг, фаска по
смыслу рёбер, фаска краёв отверстий, труба) и цепочки по 6 шагов. Без него
выбор операций прежний: старые зёрна повторяются.
Только тестовый сервер (ZEROCAD_TEST=1)."""
import argparse, json, math, os, random, struct, sys, time, urllib.request

ap = argparse.ArgumentParser()
ap.add_argument('--url', default='http://127.0.0.1:9012/mcp')
ap.add_argument('--runs', type=int, default=20)
ap.add_argument('--first', type=int, default=0, help='начать с этого прогона (зерно seed*100000 + first)')
ap.add_argument('--steps', type=int, default=0, help='шагов в цепочке; 0 — 3, с --wide 6')
ap.add_argument('--seed', type=int, default=1)
ap.add_argument('--models', default='', help='через запятую; пусто — пять обычных, с --wide все')
ap.add_argument('--ops', default='', help='только эти виды операций, через запятую (KINDS)')
ap.add_argument('--wide', action='store_true', help='усиленный: больше моделей и операций, цепочки длиннее')
ap.add_argument('--report', default='exports/stress_report.json', help='куда писать итог (от корня проекта)')
ap.add_argument('--tab', action='store_true', help='во вкладке, а не в документе сервера')
A = ap.parse_args()
A.steps = A.steps or (6 if A.wide else 3)
URL = A.url + ('' if A.tab else '?headless=1')
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def call(tool, args):
    b = json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {'name': tool, 'arguments': args}}).encode()
    r = json.load(urllib.request.urlopen(urllib.request.Request(URL, b, {'Content-Type': 'application/json'}), timeout=900))['result']
    t = r['content'][0]['text']
    return {'error': t} if r.get('isError') else json.loads(t)


# Настоящие модели лежат в git: tests/fixtures. Было exports/bench_*.3mf и
# ~/Downloads для final — папка exports в .gitignore, Downloads вообще не
# репозиторий, так что на второй машине три модели из шести не грузились.
FIX = 'tests/fixtures/'
MODELS = {
    'cube': [('new_shape', {'shape': 'cube', 'size': 40})],
    'cylinder': [('new_shape', {'shape': 'cylinder', 'size': 40})],
    'gear': [('new_shape', {'shape': 'gear'})],
    'shelf': [('import_3mf', {'path': FIX + 'bench_shelf.3mf'})],
    'plate': [('import_3mf', {'path': FIX + 'bench_plate.3mf'})],
    'final': [('import_3mf', {'path': FIX + 'bench_final.3mf'})],
}


def box(x0, y0, z0, x1, y1, z1, op):
    sq = lambda z: [[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]]
    return 'loft_profiles', {'profile_a': sq(z0), 'profile_b': sq(z1), 'operation': op}


def hole(x, y, z, d, depth):
    return 'add_hole', {'point': [x, y, z], 'normal': [0, 0, 1], 'diameter': d, 'depth': depth}


# Модели усиленного стресса: сфера и пирамида (кривые и косые грани), тонкие
# стенки, вогнутый угол со скруглением, кольцо, купол, плитка с отверстиями.
# Собираются командами, поэтому правка и удаление шага доходят и до них.
WIDE_MODELS = {
    'sphere': [('new_shape', {'shape': 'sphere', 'size': 40})],
    'pyramid': [('new_shape', {'shape': 'pyramid', 'size': 40})],
    'box': [('new_shape', {'shape': 'cube', 'size': 40}),
            ('shell_body', {'thickness': 2, 'open_faces': [{'point': [20, 20, 40], 'normal': [0, 0, 1]}]})],
    'bracket': [('new_shape', {'shape': 'cube', 'size': 40}), box(8, -1, 8, 41, 41, 41, 'cut'), hole(24, 12, 8, 5, 8), hole(24, 28, 8, 5, 8),
                ('bevel_edges', {'points': [[8, 20, 8]], 'size': 3, 'segments': 6})],
    'ring': [('new_shape', {'shape': 'cylinder', 'size': 40, 'height': 15}), hole(20, 20, 15, 24, 15),
             ('bevel_outline', {'point': [4, 20, 15], 'normal': [0, 0, 1], 'size': 1, 'segments': 3, 'outlines': 'all'})],
    'dome': [('new_shape', {'shape': 'sphere', 'size': 40}), ('cut_plane', {'point': [20, 20, 20], 'normal': [0, 0, -1]})],
    'grid': [('new_shape', {'shape': 'cube', 'size': 40}), ('cut_plane', {'point': [20, 20, 6], 'normal': [0, 0, 1]})]
            + [hole(x, y, 6, 6, 6) for x in (8, 20, 32) for y in (8, 20, 32)],
}
if not A.models:
    A.models = 'cube,cylinder,gear,shelf,plate' + (',final,' + ','.join(WIDE_MODELS) if A.wide else '')
MODELS.update(WIDE_MODELS)


def mesh_now():
    r = call('export_stl', {'name': 'stress_now'})
    if 'path' not in r:
        return []   # модель пустая (вырез убрал всё) — прогон закончен
    d = open(r['path'], 'rb').read()
    n = struct.unpack('<I', d[80:84])[0]
    return [struct.unpack('<9f', d[84 + 50 * i + 12:84 + 50 * i + 48]) for i in range(n)]


def sub(a, b): return [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
def cross(a, b): return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
def norm(a):
    l = math.sqrt(sum(x * x for x in a))
    return [x / l for x in a] if l > 0 else [0, 0, 0]
def r4(v): return [round(x, 4) for x in v]


def face_point(T, rng):
    """точка на случайной грани (по площади) и её нормаль"""
    areas = []
    for t in T:
        n = cross(sub(t[3:6], t[0:3]), sub(t[6:9], t[0:3]))
        areas.append(math.sqrt(sum(x * x for x in n)))
    t = rng.choices(T, weights=areas)[0]
    u, v = rng.random(), rng.random()
    if u + v > 1:
        u, v = 1 - u, 1 - v
    p = [t[i] + u * (t[3 + i] - t[i]) + v * (t[6 + i] - t[i]) for i in range(3)]
    return r4(p), r4(norm(cross(sub(t[3:6], t[0:3]), sub(t[6:9], t[0:3]))))


def sharp_edge_point(T, rng):
    """середина случайного острого ребра (между гранями больше 20°)"""
    key = lambda p: tuple(round(x, 3) for x in p)
    E = {}
    for i, t in enumerate(T):
        P = [t[0:3], t[3:6], t[6:9]]
        for e in range(3):
            a, b = key(P[e]), key(P[(e + 1) % 3])
            E.setdefault((min(a, b), max(a, b)), []).append(i)
    N = [norm(cross(sub(t[3:6], t[0:3]), sub(t[6:9], t[0:3]))) for t in T]
    sharp = [(k, l) for k, l in E.items() if len(l) == 2 and sum(N[l[0]][j] * N[l[1]][j] for j in range(3)) < math.cos(math.radians(20))]
    if not sharp:
        return None
    (a, b), _ = rng.choice(sharp)
    return r4([(a[i] + b[i]) / 2 for i in range(3)])


def basis(n):
    """две касательные к нормали n"""
    a = [0, 1, 0] if abs(n[0]) > 0.9 else [1, 0, 0]
    u = norm(cross(n, a))
    return u, norm(cross(n, u))


def at(p, *terms):
    """p + сумма k·d по (d, k)"""
    q = list(p)
    for d, k in terms:
        q = [q[i] + d[i] * k for i in range(3)]
    return r4(q)


KINDS = ['extrude', 'extrude', 'cut_through', 'hole', 'bevel_edges', 'bevel_outline', 'text', 'cut_plane', 'frustum',
         'shell', 'move_edge', 'mirror', 'transform', 'revolve', 'sweep', 'loft', 'undo', 'edit_step']
WIDE_KINDS = ['pattern', 'lay_flat', 'delete_step', 'bevel_rim', 'bevel_holes', 'tube']
if A.wide:
    KINDS = KINDS + WIDE_KINDS
HEAVY = 20000     # треугольников: тяжелее — без оболочки и массива
TOO_BIG = 400000  # цепочка раздула сетку: дальше каждый шаг — минуты


def random_op(T, rng):
    kind = rng.choice([k for k in KINDS if k in A.ops.split(',')] if A.ops else KINDS)
    p, n = face_point(T, rng)
    u, v = basis(n)
    op = rng.choice(['join', 'cut'])
    if kind == 'undo':
        return 'undo', {}
    if kind == 'edit_step':
        return 'edit_step', {}   # шаг и новое число выбирает цикл (по истории)
    if kind == 'delete_step':
        return 'delete_step', {}   # шаг выбирает цикл (по истории)
    if kind == 'lay_flat':
        return 'lay_flat', {'point': p, 'normal': n}
    if kind == 'bevel_rim':
        return 'bevel_edges', {'edges': rng.choice(['top_rim', 'bottom_rim', 'front_rim', 'left_rim', 'vertical', 'along_x', 'all']),
                               'size': round(rng.uniform(0.3, 1.5), 2), 'segments': rng.randint(1, 4)}
    if kind == 'bevel_holes':
        return 'bevel_outline', {'point': p, 'normal': n, 'size': round(rng.uniform(0.2, 1), 2), 'segments': rng.randint(1, 3),
                                 'outlines': rng.choice(['holes', 'all'])}
    if kind == 'tube':
        r0, l1, l2 = round(rng.uniform(0.8, 3), 2), rng.uniform(5, 20), rng.uniform(3, 12)
        a = at(p, (n, -2))
        b = at(p, (n, l1 / 2))
        return 'add_sweep', {'path': [a, b, at(b, (u, l1)), at(b, (u, l1), (v, l2), (n, l2 / 2))], 'radius': r0, 'segments': 16,
                             'operation': op}
    if kind == 'pattern':
        if len(T) <= HEAVY:
            return 'pattern_body', {'axis_point': at(p, (u, rng.uniform(-10, 10))), 'axis': rng.choice([[0, 0, 1], [0, 1, 0], n]),
                                    'count': rng.randint(2, 5), 'angle': rng.choice([360, 360, 90, 150])}
        kind = 'transform'
    if kind == 'shell':
        if len(T) > HEAVY:       # оболочка тяжёлой сетки — минуты, не стресс
            kind = 'transform'
        else:
            a = {'thickness': round(rng.uniform(0.8, 3), 1)}
            if rng.random() < 0.7:
                a['open_faces'] = [{'point': p, 'normal': n}]
            return 'shell_body', a
    if kind == 'move_edge':
        e = sharp_edge_point(T, rng)
        if e:
            return 'move_edge', {'point': e, 'distance': round(rng.choice([-1, 1]) * rng.uniform(0.3, 2), 2),
                                 'end': rng.choice(['face', 'straight'])}
        kind = 'mirror'
    if kind == 'mirror':
        ax = rng.choice([[1, 0, 0], [0, 1, 0], [0, 0, 1], n])
        return 'mirror_body', {'plane_point': p, 'plane_normal': ax, 'mode': rng.choice(['join', 'join', 'flip'])}
    if kind == 'transform':
        if rng.random() < 0.5:
            a = {'move': [round(rng.uniform(-5, 5), 2) for _ in range(3)]}
            if rng.random() < 0.5:
                a['copies'] = 1
            return 'transform_body', a
        return 'transform_body', {'rotate': {'axis': rng.choice([[1, 0, 0], [0, 1, 0], [0, 0, 1]]), 'angle': rng.choice([30, 90, 180])}}
    if kind == 'revolve':
        r0, w, h = rng.uniform(1, 3), rng.uniform(1, 3), rng.uniform(1, 4)
        prof = [at(p, (u, r0), (n, -1)), at(p, (u, r0 + w), (n, -1)), at(p, (u, r0 + w), (n, h)), at(p, (u, r0), (n, h))]
        return 'revolve_profile', {'profile': prof, 'axis_point': p, 'axis_direction': n, 'segments': 32, 'operation': op}
    if kind == 'sweep':
        s0, l1, l2 = rng.uniform(1, 2.5), rng.uniform(5, 15), rng.uniform(3, 10)
        st = at(p, (n, 0.5))
        path = [st, at(st, (u, l1)), at(st, (u, l1), (v, l2))]
        prof = [at(st, (v, -s0 / 2), (n, -s0 / 2)), at(st, (v, s0 / 2), (n, -s0 / 2)), at(st, (v, s0 / 2), (n, s0 / 2)), at(st, (v, -s0 / 2), (n, s0 / 2))]
        return 'sweep_profile', {'profile': prof, 'path': path, 'operation': op}
    if kind == 'loft':
        a0, b0, h = rng.uniform(2, 8), rng.uniform(1, 8), rng.uniform(2, 8)
        pa, pb = at(p, (n, -0.5)), at(p, (n, h))
        sq = lambda c, s: [at(c, (u, -s / 2), (v, -s / 2)), at(c, (u, s / 2), (v, -s / 2)), at(c, (u, s / 2), (v, s / 2)), at(c, (u, -s / 2), (v, s / 2))]
        return 'loft_profiles', {'profile_a': sq(pa, a0), 'profile_b': sq(pb, b0), 'operation': op}
    if kind == 'extrude':
        return 'extrude_face', {'point': p, 'normal': n, 'distance': round(rng.choice([-1, 1]) * rng.uniform(0.5, 6), 2)}
    if kind == 'cut_through':
        return 'cut_through', {'point': p, 'normal': n}
    if kind == 'hole':
        return 'add_hole', {'point': p, 'normal': n, 'diameter': round(rng.uniform(2, 8), 1), 'depth': round(rng.uniform(1, 8), 1)}
    if kind == 'bevel_edges':
        e = sharp_edge_point(T, rng)
        if e:
            return 'bevel_edges', {'points': [e], 'size': round(rng.uniform(0.3, 2), 2), 'segments': rng.randint(1, 4)}
        kind = 'bevel_outline'
    if kind == 'bevel_outline':
        return 'bevel_outline', {'point': p, 'normal': n, 'size': round(rng.uniform(0.3, 1.5), 2), 'segments': rng.randint(1, 3)}
    if kind == 'text':
        return 'add_text', {'text': rng.choice(['AB', 'ZC', 'R8', 'OK']), 'center': p, 'normal': n,
                            'height': round(rng.uniform(3, 8), 1), 'depth': round(rng.choice([-1, 1]) * rng.uniform(0.3, 1), 2)}
    if kind == 'cut_plane':
        ax = rng.choice([[1, 0, 0], [0, 1, 0], [0, 0, 1], [-1, 0, 0], [0, -1, 0], [0, 0, -1], n])
        return 'cut_plane', {'point': p, 'normal': ax}
    h = round(rng.uniform(2, 10), 1)
    return 'add_frustum', {'from': r4([p[i] - n[i] * h / 2 for i in range(3)]), 'to': r4([p[i] + n[i] * h / 2 for i in range(3)]),
                           'r1': round(rng.uniform(1, 5), 1), 'r2': round(rng.uniform(0.5, 5), 1), 'segments': 24,
                           'operation': rng.choice(['cut', 'add'])}


def state():
    """здоровье и отпечаток модели: треугольники, объём, круглые грани"""
    s = call('get_state', {})
    rf = [(f.get('kind'), f.get('hole'), f.get('diameter', f.get('diameter1')), f.get('triangles')) for f in s.get('round_faces', [])]
    return {'h': (s.get('open_edges', 0), s.get('nonmanifold_edges', 0), s.get('folded_edges', 0), s.get('thin_wedges', 0)),
            'print': (s.get('triangles'), round(s.get('volume_mm3', 0), 2), rf)}


EDIT_KEYS = ('distance', 'size', 'diameter', 'depth', 'thickness', 'r1', 'r2', 'height')


def edit_args(rng):
    """последний шаг истории с числом, которое можно поменять: (index, key, old, new)"""
    h = call('get_history', {})
    for st in reversed(h.get('steps', [])):
        if st.get('status') != 'ok':
            continue
        keys = [k for k in EDIT_KEYS if isinstance(st.get('args', {}).get(k), (int, float))]
        if keys:
            k = rng.choice(keys)
            old = st['args'][k]
            return st['index'], k, old, round(old * rng.uniform(0.7, 1.3), 2)
    return None


def delete_args(rng):
    """случайный шаг истории, кроме первого (он и есть модель)"""
    ok = [st['index'] for st in call('get_history', {}).get('steps', []) if st.get('status') == 'ok']
    return {'index': rng.choice(ok[1:])} if len(ok) > 1 else None


drifts, slow_ops = [], []  # модель не равна своей истории; операции дольше 10 с
fails, refusals, stats = [], [], {'ops': 0, 'refused': 0, 'ok': 0, 'wedges': 0, 'undo_checks': 0, 'edit_checks': 0, 'replay_drift': 0}
setup_fails = []


def setup(m):
    """Собрать модель. Ошибку возвращаем: прогон по чужой сетке не считается.

    Было: результат команд MODELS[m] не проверялся. На машине без
    exports/bench_plate.3mf (папка exports в .gitignore, файлов в git нет)
    import_3mf молча отказывал, и 20 прогонов plate ехали по сетке,
    оставшейся от прошлого прогона: сбои копились каскадом (open 0 -> 3 ->
    6 -> 129 -> 470), а к самой модели отношения не имели."""
    for t, a in MODELS[m]:
        r = call(t, a)
        if 'error' in r:
            return '%s %s: %s' % (t, json.dumps(a), r['error'])
    h = state()['h']
    if m in WIDE_MODELS and any(h[:3]):
        return 'сама модель нездорова: open %d nm %d folds %d' % h[:3]
    return None


for m in A.models.split(','):
    for run in range(A.first, A.first + A.runs):
        seed = A.seed * 100000 + run
        # с --wide у каждой модели свои операции; без него — общие, как раньше
        rng = random.Random('%s %d' % (m, seed) if A.wide else seed)
        bad = setup(m)
        if bad:
            print('!! %s: model setup failed, model skipped -- %s' % (m, bad), flush=True)
            setup_fails.append({'model': m, 'error': bad})
            break
        chain, prints = [], []   # prints — отпечаток до каждой удачной операции
        for step in range(A.steps):
            T = mesh_now()
            if not T or len(T) > TOO_BIG:
                break
            s0 = state()
            tool, args = random_op(T, rng)
            back = None
            if tool == 'edit_step':
                e = edit_args(rng)
                if not e:
                    continue
                args = {'index': e[0], 'args': {e[1]: e[3]}}
                back = {'index': e[0], 'args': {e[1]: e[2]}}
            if tool == 'delete_step':
                args = delete_args(rng)
                if not args:
                    continue
            t0 = time.time()
            r = call(tool, args)
            dt = time.time() - t0
            chain.append([tool, args])
            if os.environ.get('STRESS_TRACE'):
                print('   ', m, seed, step, tool, json.dumps(args), flush=True)
            stats['ops'] += 1
            if 'error' in r:
                stats['refused'] += 1
                refusals.append({'model': m, 'seed': seed, 'step': step, 'tool': tool, 'error': r['error'][:300], 'chain': list(chain)})
                continue
            s1 = state()
            h0, h1 = s0['h'], s1['h']
            what = []
            if h1[0] > h0[0] or h1[1] > h0[1]:
                what.append('BROKEN open %d->%d nm %d->%d' % (h0[0], h1[0], h0[1], h1[1]))
            if h1[2] > h0[2]:
                what.append('FOLDS %d->%d' % (h0[2], h1[2]))
            slow = ['SLOW %.0f s' % dt] if dt > 20 else []
            if dt > 10:
                slow_ops.append({'model': m, 'seed': seed, 'step': step, 'tool': tool, 'time': round(dt, 1)})
            if h1[3] > h0[3]:
                stats['wedges'] += 1  # операция дала честный тонкий клин
            # отмена: модель и круглые грани — ровно как до прошлой операции
            if tool == 'undo' and prints:
                stats['undo_checks'] += 1
                want = prints.pop()
                if s1['print'] != want:
                    what.append('UNDO differs: %s -> %s' % (json.dumps(want)[:160], json.dumps(s1['print'])[:160]))
            elif tool != 'undo':
                prints.append(s0['print'])
            # правка шага туда и обратно: модель и круглые грани возвращаются
            if back and not what:
                stats['edit_checks'] += 1
                # каждая перестройка — свой шаг отмены, в порядке шагов:
                # до возврата числа модель была s1, до повторной пересборки — s2
                prints.append(s1['print'])
                rb = call('edit_step', back)
                chain.append(['edit_step', back])
                s2 = state()
                if 'error' in rb:
                    what.append('EDIT back refused: ' + rb['error'][:120])
                elif s2['print'] != s0['print']:
                    # Возврат числа — это пересборка истории с нуля. Модель
                    # могла лежать в файле из старого движка (plate: текст
                    # резал плитку мельче — 6754 треугольника против 3108,
                    # объём тот же). Ещё одна пересборка с теми же числами:
                    # совпала — сетка файла просто не равна истории (учёт
                    # replay_drift), не совпала — пересборка не повторяется.
                    rc = call('edit_step', back)
                    chain.append(['edit_step', back])
                    s3 = state()
                    prints.append(s2['print'])
                    if 'error' in rc or s3['print'] != s2['print']:
                        what.append('EDIT round trip differs: %s -> %s, replay again -> %s' % (
                            json.dumps(s0['print'])[:160], json.dumps(s2['print'])[:160], json.dumps(s3['print'])[:160]))
                    else:
                        stats['replay_drift'] += 1
                        drifts.append({'model': m, 'seed': seed, 'step': step, 'was': s0['print'], 'now': s2['print'], 'chain': list(chain)})
                        print('%-8s seed %d step %d  DRIFT %s -> %s' % (m, seed, step, json.dumps(s0['print'])[:160], json.dumps(s2['print'])[:160]), flush=True)
            bad = bool(what)
            what += slow
            if what:
                f = {'model': m, 'seed': seed, 'step': step, 'what': what, 'chain': list(chain), 'time': round(dt, 1)}
                fails.append(f)
                print('%-8s seed %d step %d  %s  %s %s' % (m, seed, step, '; '.join(what), tool, json.dumps(args)[:300]), flush=True)
            if bad:
                break
            stats['ok'] += 1
    print('# %s done: %s, fails so far %d' % (m, json.dumps(stats), len(fails)), flush=True)

json.dump({'stats': stats, 'fails': fails, 'refusals': refusals, 'setup_fails': setup_fails, 'drifts': drifts, 'slow_ops': slow_ops}, open(os.path.join(ROOT, A.report), 'w'), indent=1)
by_tool = {}
for f in refusals:
    by_tool[f['tool']] = by_tool.get(f['tool'], 0) + 1
print('refused by tool: ' + ', '.join('%s %d' % kv for kv in sorted(by_tool.items(), key=lambda kv: -kv[1])), flush=True)
for sf in setup_fails:
    print('!! model %s was NOT tested: %s' % (sf['model'], sf['error']), flush=True)
print('ops %d, ok %d, refused %d, thin wedges %d, undo checks %d, edit checks %d (model != its history %d), fails %d (BROKEN %d)' % (
      stats['ops'], stats['ok'], stats['refused'], stats['wedges'], stats['undo_checks'], stats['edit_checks'], stats['replay_drift'], len(fails),
      sum(1 for f in fails if any(w.startswith('BROKEN') for w in f['what']))))
