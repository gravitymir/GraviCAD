"""Замер на агентах (идея Sculta): сколько задач агент решает через наш MCP.

Агент — Claude Code в режиме без окна (`claude -p`), видит только сервер
ZeroCAD: встроенные инструменты (файлы, Bash, веб) выключены, другие MCP —
тоже. Задача — обычная фраза пользователя; после ответа агента скрипт сам
спрашивает модель (get_state) и сверяет объём, размеры и закрытость тела.

Сервер — тестовый (ZEROCAD_TEST=1), модель без вкладки (?headless=1):
    python tests/agent_bench/bench.py --models haiku,sonnet [--tasks hard | plate_hole,...] [--runs 2]

Отчёт — exports/agent_bench/<дата>.json и таблица в консоли: решено,
ходов, вызовов инструментов, стоимость, время. Каждый прогон тратит
запросы к модели — по умолчанию одна попытка на задачу.
"""
import argparse, json, math, os, shutil, subprocess, sys, tempfile, time, urllib.request

URL = 'http://127.0.0.1:9012/mcp?headless=1'
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def call(tool, args=None):
    body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {'name': tool, 'arguments': args or {}}}
    req = urllib.request.Request(URL, json.dumps(body).encode(), {'Content-Type': 'application/json'})
    r = json.load(urllib.request.urlopen(req, timeout=300))['result']
    text = r['content'][0]['text']
    if r.get('isError'):
        raise RuntimeError(text)
    return json.loads(text)


def dims(st):
    return sorted(b - a for a, b in zip(st['bbox_min'], st['bbox_max']))


def near(x, want, rel):
    return abs(x - want) <= abs(want) * rel


# Каждая задача: фраза агенту и проверка состояния модели после него.
# Проверка возвращает '' (решено) или причину провала.
def chk(vol=None, vol_rel=0.02, size=None, size_tol=0.05, extra=None):
    def f(st):
        why = []
        if st['open_edges'] or st['nonmanifold_edges']:
            why.append(f"not closed: open {st['open_edges']}, nonmanifold {st['nonmanifold_edges']}")
        if size is not None:
            d = dims(st)
            if any(abs(a - b) > size_tol for a, b in zip(d, sorted(size))):
                why.append(f'size {[round(x, 2) for x in d]} != {sorted(size)}')
        if vol is not None and not near(st['volume_mm3'], vol, vol_rel):
            why.append(f"volume {st['volume_mm3']} != {round(vol, 1)} ±{vol_rel:.0%}")
        if extra:
            e = extra(st)
            if e:
                why.append(e)
        return '; '.join(why)
    return f


def printable(st):
    d = call('inspect')
    return '' if d['printable'] else 'inspect: ' + d['summary']


TASKS = {
    'plate_hole': ('Make a plate 40 × 30 × 10 mm with a through hole of 6 mm diameter in the middle of the large face.',
                   chk(40 * 30 * 10 - math.pi * 9 * 10, 0.01, [40, 30, 10])),
    'cube_chamfer': ('Make a 20 mm cube and chamfer its four vertical edges by 2 mm.',
                     chk(8000 - 4 * 2 * 20, 0.002, [20, 20, 20])),
    'open_box': ('Make an open-top box: outside 50 × 50 × 30 mm (30 is the height), walls and bottom 2 mm thick.',
                 chk(50 * 50 * 30 - 46 * 46 * 28, 0.01, [50, 50, 30])),
    'cylinder_pocket': ('Make a cylinder 30 mm in diameter and 20 mm tall with a blind hole 10 mm in diameter and 10 mm deep in the centre of its top.',
                        chk(math.pi * 225 * 20 - math.pi * 25 * 10, 0.015, [30, 30, 20])),
    'raised_fillet': ('Make a 30 mm cube, raise its top by another 10 mm, then round the top edges of the block with a 2 mm fillet.',
                      chk(None, size=[30, 30, 40], extra=lambda st: '' if 35850 < st['volume_mm3'] < 35990 else f"volume {st['volume_mm3']} not 36000 minus a 2 mm fillet")),
    'l_bracket': ('Make an L bracket from two 40 × 20 × 4 mm plates meeting at a right angle along a 20 mm edge (outer corner square), with a 5 mm hole through the middle of each leg.',
                  chk(2 * 40 * 20 * 4 - 20 * 4 * 4 - 2 * math.pi * 6.25 * 4, 0.02, [20, 40, 40], 0.1, printable)),
}

def holes(n, d, tol=0.1):
    # n отверстий диаметра d (по записям круглых граней get_state)
    def f(st):
        h = [r for r in st.get('round_faces', []) if r.get('hole') and r.get('kind') == 'cylinder' and abs(r.get('diameter', 0) - d) <= tol]
        return '' if len(h) == n else f'{len(h)} holes of {d} mm, want {n}'
    return f


def all_of(*fs):
    def f(st):
        return '; '.join(x for x in (g(st) for g in fs) if x)
    return f


def one_body_printable(st):
    d = call('inspect')
    bad = [f['kind'] for f in d['findings'] if f['kind'] in ('floating_part', 'bodies')]
    return 'inspect: ' + ', '.join(bad) if bad else ''


# Задачи потруднее: правка готовой модели, контур из линий, несколько
# элементов по размерам, срез под углом, ремонт по замечаниям inspect.
# setup — шаги до агента (готовая модель, которую он должен поправить)
HARD = {
    'edit_existing': ('The current model is a 40 × 30 × 10 mm plate with a 6 mm hole. Change it: the hole must be 8 mm and the plate 15 mm thick (still 40 × 30). Keep everything else.',
                      chk(40 * 30 * 15 - math.pi * 16 * 15, 0.01, [40, 30, 15], 0.05, holes(1, 8)),
                      [('new_shape', {'shape': 'cube', 'size': 10}), ('transform_body', {'scale': [4, 3, 1]}),
                       ('add_hole', {'point': [5, 5, 10], 'diameter': 6, 'through': True})]),
    'slot': ('Make a block 60 × 20 × 10 mm (10 is the height) with a slot cut through it from top to bottom: '
             'the slot is 6 mm wide and 30 mm long overall, with round ends, centred on the block and running along its length.',
             chk(60 * 20 * 10 - (24 * 6 + math.pi * 9) * 10, 0.01, [60, 20, 10])),
    'flange': ('Make a flange: a disc 60 mm in diameter and 8 mm thick; on top of it, a tube 20 mm tall with 30 mm outer diameter, '
               'coaxial with the disc. A 20 mm bore goes through the whole part along the axis. '
               'Add four 5 mm bolt holes through the disc on a 45 mm circle around the axis.',
               chk(math.pi * 900 * 8 + math.pi * 225 * 20 - math.pi * 100 * 28 - 4 * math.pi * 6.25 * 8, 0.02, [60, 60, 28], 0.1, holes(4, 5, 0.2))),
    'wedge': ('Make a 40 mm cube and cut it with one flat cut into a wedge: the cut goes from the top edge on the front side (the -Y side) '
              'down to the bottom edge on the back side, removing the upper back half.',
              chk(32000, 0.005, [40, 40, 40], 0.05,
                  lambda st: '' if call('inspect', {'max_overhang_deg': 89})['printable'] else 'not a solid wedge')),
    'hole_grid': ('Make a plate 80 × 40 × 5 mm with six through holes of 6 mm diameter in a grid of 3 along the length by 2 across, '
                  '20 mm apart in both directions, the grid centred on the plate.',
                  chk(80 * 40 * 5 - 6 * math.pi * 9 * 5, 0.01, [80, 40, 5], 0.05, holes(6, 6))),
    'fix_floating': ('Check the current model for 3D printing and fix what would make the print fail. Keep the parts and their sizes.',
                     chk(8000 + math.pi * 16 * 10, 0.02, None, 0.05, one_body_printable),
                     [('new_shape', {'shape': 'cube', 'size': 20}),
                      ('add_frustum', {'from': [10, 10, 26], 'to': [10, 10, 36], 'r1': 4, 'r2': 4, 'segments': 48, 'operation': 'join'})]),
}

ALL = {**TASKS, **HARD}
SETS = {'easy': list(TASKS), 'hard': list(HARD), 'all': list(ALL)}

SYSTEM = ('You are driving ZeroCAD, a mesh CAD editor, through its MCP tools. Build exactly what the user asks, '
          'then stop. Do not ask questions; there is nobody to answer.')


def run_one(model, task, prompt, work, timeout):
    setup = ALL[task][2] if len(ALL[task]) > 2 else [('new_shape', {'shape': 'sphere', 'size': 5})]  # чужая модель: старый результат не засчитается
    for n, x in setup:
        call(n, x)
    cfg = os.path.join(work, 'mcp.json')
    with open(cfg, 'w') as f:
        json.dump({'mcpServers': {'zerocad': {'type': 'http', 'url': URL}}}, f)
    exe = shutil.which('claude') or os.path.expanduser('~/.local/bin/claude.exe')
    cmd = [exe, '-p', prompt, '--model', model, '--mcp-config', cfg, '--strict-mcp-config',
           '--allowedTools', 'mcp__zerocad__*',
           '--disallowedTools', 'Bash', 'Read', 'Write', 'Edit', 'Glob', 'Grep', 'WebFetch', 'WebSearch', 'Agent', 'Task', 'NotebookEdit', 'TodoWrite',
           '--append-system-prompt', SYSTEM, '--output-format', 'stream-json', '--verbose', '--no-session-persistence']
    t0 = time.time()
    try:
        p = subprocess.run(cmd, cwd=work, capture_output=True, text=True, encoding='utf-8', timeout=timeout)
        out = p.stdout
    except subprocess.TimeoutExpired as e:
        out = (e.stdout or b'').decode('utf-8', 'replace') if isinstance(e.stdout, bytes) else (e.stdout or '')
    dt = time.time() - t0
    tools, errors, final = [], 0, {}
    for line in out.splitlines():
        try:
            ev = json.loads(line)
        except ValueError:
            continue
        if ev.get('type') == 'assistant':
            for c in ev['message'].get('content', []):
                if c.get('type') == 'tool_use':
                    tools.append(c['name'].split('__')[-1])
        elif ev.get('type') == 'user':
            for c in ev['message'].get('content', []) if isinstance(ev['message'].get('content'), list) else []:
                if c.get('type') == 'tool_result' and c.get('is_error'):
                    errors += 1
        elif ev.get('type') == 'result':
            final = ev
    st = call('get_state')
    why = ALL[task][1](st)
    return {'model': model, 'task': task, 'solved': not why, 'why': why, 'seconds': round(dt, 1),
            'turns': final.get('num_turns'), 'cost_usd': final.get('total_cost_usd'),
            'tool_calls': len(tools), 'tool_errors': errors, 'tools': tools,
            'volume_mm3': st['volume_mm3'], 'size': [round(x, 3) for x in dims(st)],
            'answer': (final.get('result') or '')[:400]}


def main():
    global URL
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--models', default='haiku')
    ap.add_argument('--tasks', default='all', help='task names, or a set: easy, hard, all')
    ap.add_argument('--runs', type=int, default=1)
    ap.add_argument('--url', default=URL)
    ap.add_argument('--timeout', type=int, default=600)
    a = ap.parse_args()
    URL = a.url
    role = urllib.request.urlopen(URL.split('/mcp')[0] + '/api/role', timeout=10).read().decode().strip()
    if role != 'test':
        print('not a test server (ZEROCAD_TEST=1) — the agent would replace the user model'); return 2
    tasks = [x for t in a.tasks.split(',') if t for x in SETS.get(t, [t])]
    for t in tasks:
        if t not in ALL:
            print('no task', t, '— have', ', '.join(ALL), 'or easy / hard / all'); return 2
    res = []
    work = tempfile.mkdtemp(prefix='zc_bench_')   # пустая папка: агенту нечего читать
    for m in a.models.split(','):
        for t in tasks:
            for _ in range(a.runs):
                r = run_one(m, t, ALL[t][0], work, a.timeout)
                res.append(r)
                print(f"{m:8} {t:16} {'ok ' if r['solved'] else 'FAIL'} {r['tool_calls']:3} calls {r['tool_errors']:2} err "
                      f"{r['turns'] or 0:3} turns ${r['cost_usd'] or 0:.3f} {r['seconds']:6.1f}s  {r['why']}", flush=True)
    print()
    for m in a.models.split(','):
        rs = [r for r in res if r['model'] == m]
        print(f"{m}: solved {sum(r['solved'] for r in rs)}/{len(rs)}, tool calls {sum(r['tool_calls'] for r in rs)}, "
              f"errors {sum(r['tool_errors'] for r in rs)}, ${sum(r['cost_usd'] or 0 for r in rs):.2f}, {sum(r['seconds'] for r in rs):.0f} s")
    os.makedirs(os.path.join(ROOT, 'exports', 'agent_bench'), exist_ok=True)
    path = os.path.join(ROOT, 'exports', 'agent_bench', time.strftime('%Y%m%d-%H%M%S') + '.json')
    with open(path, 'w', encoding='utf-8') as f:
        json.dump(res, f, ensure_ascii=False, indent=1)
    print('report:', path)
    shutil.rmtree(work, ignore_errors=True)


if __name__ == '__main__':
    sys.exit(main())
