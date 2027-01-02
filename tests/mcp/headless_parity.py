"""Сверка «вкладка = сервер»: одна и та же цепочка команд считается вкладкой
(/mcp) и документом на сервере без вкладки (/mcp?headless=1, src/doc.rs);
ответы и STL должны совпасть до байта.

Вкладка должна считать булевы тем же движком, что сервер, — boolmesh, он у
вкладки по умолчанию (свежая вкладка). С zc.boolEngine('exact') сверка даёт
сотни ложных расхождений; с 'manifold' скрипт остановится.
Только на тестовом сервере:

    python tests/mcp/headless_parity.py [--url http://127.0.0.1:9012/mcp]
"""
import base64
import json
import sys
import time
import urllib.request

URL = 'http://127.0.0.1:9012/mcp'
if '--url' in sys.argv:
    URL = sys.argv[sys.argv.index('--url') + 1]


# только читают — после таймаута вкладки их можно спросить ещё раз
READ_ONLY = {'get_state', 'get_history', 'export_stl', 'get_measurements', 'get_paints'}


def call(tool, args, headless):
    """вкладка ещё занята прошлой командой («is still running» — эта не
    выполнялась) — ждём и спрашиваем снова; чтение после «did not answer» —
    тоже. Изменяющий шаг с «did not answer» возвращается как есть"""
    while True:
        r = call_once(tool, args, headless)
        if headless or not isinstance(r, dict):
            return r
        e = r.get('error', '')
        if 'is still running' in e or ('did not answer' in e and tool in READ_ONLY):
            wait_tab_idle()
            continue
        return r


def call_once(tool, args, headless):
    body = {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call', 'params': {'name': tool, 'arguments': args}}
    req = urllib.request.Request(URL + ('?headless=1' if headless else ''), json.dumps(body).encode(),
                                 {'Content-Type': 'application/json'})
    r = json.load(urllib.request.urlopen(req, timeout=300))['result']
    text = r['content'][0]['text']
    if r.get('isError'):
        return {'error': text}
    return json.loads(text)


def slow_tab(r):
    """Вкладка не уложилась в срок ответа (фоновая, скрытая или машина под
    нагрузкой) — это не расхождение геометрии"""
    e = r.get('error', '') if isinstance(r, dict) else ''
    return 'did not answer' in e or 'is still running' in e


def wait_tab_idle(limit=900):
    """дождаться, пока вкладка досчитает команду, на которой вышел срок"""
    t0 = time.time()
    while time.time() - t0 < limit:
        if not slow_tab(call_once('get_state', {}, False)):
            return
        time.sleep(3)
    sys.exit('the tab is still busy after %d s' % limit)


def stl_of(headless, name):
    """export_stl: сервер пишет файл в exports/ — берём байты оттуда"""
    r = call('export_stl', {'name': name}, headless)
    if 'path' not in r:
        sys.exit('export_stl %s (%s): %s' % (name, 'server' if headless else 'tab', json.dumps(r)[:400]))
    return open(r['path'], 'rb').read(), r


def tidy(tool, r):
    """export_3mf: внутри — время сохранения; сравниваем саму модель 3MF.
    Замеры: без номеров (см. цепочку замеров)"""
    if tool == 'save_file' and r.get('path', '').endswith('.zcad'):
        # в проекте — время сохранения и подложка Trace (у вкладки — объект)
        return {k: v for k, v in r.items() if k != 'bytes'}
    if tool in ('export_3mf', 'save_file') and r.get('path', '').endswith('.3mf'):
        import zipfile
        with zipfile.ZipFile(r['path']) as z:
            xml = z.read('3D/3dmodel.model').decode()
        return {'model_3mf': xml, 'painted': xml.count('paint_color=')}
    if tool in ('export_glb', 'save_file') and r.get('path', '').lower().endswith(('.glb', '.obj', '.step')):
        # сам файл, а не путь: GLB, OBJ, STEP — байт в байт (у STEP без
        # строки FILE_NAME — в ней время записи)
        import hashlib
        data = open(r['path'], 'rb').read()
        if r['path'].lower().endswith('.step'):
            data = chr(10).encode().join(l for l in data.split(chr(10).encode()) if not l.startswith(b'FILE_NAME('))
        return dict(r, path=None, sha1=hashlib.sha1(data).hexdigest())
    if tool == 'get_measurements' and 'measurements' in r:
        return {'measurements': [{k: v for k, v in m.items() if k != 'id'} for m in r['measurements']]}
    return r


def foreign_3mf(path):
    """чужой 3MF (как из слайсера): сжатый, в сантиметрах, деталь — составной
    объект со сдвигом и масштабом, координаты с лишними знаками"""
    import zipfile
    v = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]
    t = [(0, 2, 1), (0, 3, 2), (4, 5, 6), (4, 6, 7), (0, 1, 5), (0, 5, 4), (1, 2, 6), (1, 6, 5), (2, 3, 7), (2, 7, 6), (3, 0, 4), (3, 4, 7)]
    xml = ['<?xml version="1.0" encoding="UTF-8"?>',
           '<model unit="centimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>',
           '<object id="1" type="model"><mesh><vertices>']
    xml += ['<vertex x="%s" y="%s" z="%s"/>' % (x * 1.33333337, y * 2.2222221, z * 0.7777777) for x, y, z in v]
    xml += ['</vertices><triangles>'] + ['<triangle v1="%d" v2="%d" v3="%d"/>' % f for f in t]
    xml += ['</triangles></mesh></object>',
            '<object id="2" type="model"><components><component objectid="1" transform="1.5 0 0 0 1.5 0 0 0 1.5 0.12345 -0.5 0"/></components></object>',
            '</resources><build><item objectid="2" transform="1 0 0 0 1 0 0 0 1 1 1 0"/></build></model>']
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml', '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr('_rels/.rels', '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr('3D/3dmodel.model', chr(10).join(xml))


foreign_3mf('exports/parity_foreign.3mf')


def open_3mf(path):
    """открытая сетка: куб 40 мм без верхней грани (у точной булевой вход
    должен быть замкнут — здесь она отказывает, и считает запасной BSP)"""
    import zipfile
    v = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]
    t = [(0, 2, 1), (0, 3, 2), (0, 1, 5), (0, 5, 4), (1, 2, 6), (1, 6, 5), (2, 3, 7), (2, 7, 6), (3, 0, 4), (3, 4, 7)]
    xml = ['<?xml version="1.0" encoding="UTF-8"?>',
           '<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>',
           '<object id="1" type="model"><mesh><vertices>']
    xml += ['<vertex x="%d" y="%d" z="%d"/>' % (x * 40, y * 40, z * 40) for x, y, z in v]
    xml += ['</vertices><triangles>'] + ['<triangle v1="%d" v2="%d" v3="%d"/>' % f for f in t]
    xml += ['</triangles></mesh></object></resources><build><item objectid="1"/></build></model>']
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml', '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr('_rels/.rels', '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr('3D/3dmodel.model', chr(10).join(xml))


open_3mf('exports/parity_open_box.3mf')


def sliver_3mf(path):
    """куб 40 мм с «крышкой» на ребре верх/перед: её вершина на 0.0003 мм от
    ребра и после округления до 0.001 ложится на него (почти плоские
    треугольники из Blender) — импорт должен залечить Т-стык"""
    import zipfile
    v = [(0, 0, 0), (40, 0, 0), (40, 40, 0), (0, 40, 0), (0, 0, 40), (40, 0, 40), (40, 40, 40), (0, 40, 40), (20, -0.0003, 40.0003)]
    t = [(0, 2, 1), (0, 3, 2), (4, 8, 6), (8, 5, 6), (4, 6, 7), (4, 5, 8), (0, 1, 5), (0, 5, 4), (1, 2, 6), (1, 6, 5), (2, 3, 7), (2, 7, 6), (3, 0, 4), (3, 4, 7)]
    xml = ['<?xml version="1.0" encoding="UTF-8"?>',
           '<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>',
           '<object id="1" type="model"><mesh><vertices>']
    xml += ['<vertex x="%s" y="%s" z="%s"/>' % p for p in v]
    xml += ['</vertices><triangles>'] + ['<triangle v1="%d" v2="%d" v3="%d"/>' % f for f in t]
    xml += ['</triangles></mesh></object></resources><build><item objectid="1"/></build></model>']
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml', '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr('_rels/.rels', '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr('3D/3dmodel.model', chr(10).join(xml))


sliver_3mf('exports/parity_sliver.3mf')


def touching_3mf(path):
    """два касающихся объекта (кубы 20 мм бок о бок, общая грань x = 20) и
    третий отдельно: касающийся становится отдельной деталью, без сварки"""
    import zipfile
    t = [(0, 2, 1), (0, 3, 2), (4, 5, 6), (4, 6, 7), (0, 1, 5), (0, 5, 4), (1, 2, 6), (1, 6, 5), (2, 3, 7), (2, 7, 6), (3, 0, 4), (3, 4, 7)]
    def box(x0, sx, name, oid):
        v = [(x0 + x * sx, y * 20, z * 20) for x, y, z in [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]]
        return (['<object id="%d" name="%s" type="model"><mesh><vertices>' % (oid, name)] +
                ['<vertex x="%s" y="%s" z="%s"/>' % p for p in v] + ['</vertices><triangles>'] +
                ['<triangle v1="%d" v2="%d" v3="%d"/>' % f for f in t] + ['</triangles></mesh></object>'])
    xml = ['<?xml version="1.0" encoding="UTF-8"?>',
           '<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources>']
    xml += box(0, 20, 'wall', 1) + box(20, 6, 'tab &amp; co', 2) + box(60, 20, 'far', 3)
    xml += ['</resources><build><item objectid="1"/><item objectid="2"/><item objectid="3"/></build></model>']
    with zipfile.ZipFile(path, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml', '<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>')
        z.writestr('_rels/.rels', '<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>')
        z.writestr('3D/3dmodel.model', chr(10).join(xml))


touching_3mf('exports/parity_touching.3mf')


def clean_zcad(path):
    """проект без имён деталей и хотспотов: new_shape их не сбрасывает (ни
    вкладка, ни документ), и цепочка имён начинает с него, а не с остатков"""
    import base64, struct
    v = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)]
    t = [(0, 2, 1), (0, 3, 2), (4, 5, 6), (4, 6, 7), (0, 1, 5), (0, 5, 4), (1, 2, 6), (1, 6, 5), (2, 3, 7), (2, 7, 6), (3, 0, 4), (3, 4, 7)]
    f = [c * 10.0 for tri in t for i in tri for c in v[i]]
    mesh = base64.b64encode(struct.pack('<%df' % len(f), *f)).decode()
    json.dump({'format': 'zerocad', 'version': 1, 'shape': 'cube', 'mesh': mesh, 'parts': [], 'hotspots': []},
              open(path, 'w'))


clean_zcad('exports/parity_clean.zcad')


def session_seq():
    try:
        line = urllib.request.urlopen(URL.replace('/mcp', '/api/session?seq=1'), timeout=60).read().decode()
        return line.split(' ')[0]
    except Exception:
        return ''


def hard_of(headless, seq0=None):
    """жёсткие рёбра и эскизы проекта из общего сеанса (вкладка пишет с
    округлением до 6 знаков и досылает сеанс с задержкой): ждём, пока номер
    сеанса сменится с seq0 и затихнет на 1 с"""
    if not headless:
        t0, last, still = time.time(), session_seq(), time.time()
        while time.time() - t0 < 15:
            time.sleep(0.25)
            cur = session_seq()
            if cur != last:
                last, still = cur, time.time()
            elif cur != seq0 and time.time() - still > 1.0:
                break
    req = urllib.request.Request(URL.replace('/mcp', '/api/session'))
    d = json.load(urllib.request.urlopen(req, timeout=60))
    d = d.get('project', d) if isinstance(d, dict) else {}
    def r6(v):
        if isinstance(v, float):
            return round(v, 6)
        if isinstance(v, list):
            return [r6(x) for x in v]
        if isinstance(v, dict):
            return {k: r6(x) for k, x in v.items()}
        return v
    return ([[round(x, 6) for x in h['a'] + h['b']] for h in (d.get('hard') or [])], d.get('sketches') or [],
            r6(d.get('surfs') or []), r6(d.get('paints') or []))


# цепочки: каждая начинается с new_shape
CHAINS = [
    # дно кармана FINAL выдавлено выше края: призма на 0.01 в стенки (обе стороны)
    [('import_3mf', {'path': 'tests/fixtures/bench_final.3mf'}),
     ('extrude_face', {'point': [12.725, 229.0, 38.6038], 'normal': [0, 1, 0], 'distance': 5.68}),
     ('get_state', {})],
    # тор и конус кромок bevel_outline по записанным цилиндрам
    [('new_shape', {'shape': 'cylinder', 'size': 30, 'height': 20}),
     ('bevel_outline', {'point': [15, 15, 20], 'size': 2, 'segments': 4}),
     ('new_shape', {'shape': 'cube', 'size': 40}),
     ('add_hole', {'point': [20, 20, 40], 'diameter': 12, 'through': True}),
     ('bevel_outline', {'point': [5, 5, 40], 'size': 1, 'segments': 1, 'outlines': 'holes'}),
     ('bevel_outline', {'point': [5, 5, 0], 'normal': [0, 0, -1], 'size': 1.5, 'segments': 3, 'outlines': 'holes'}),
     ('get_state', {})],
    # круглые грани нарисованных кругов и прямых труб (запись при
    # draw_circle и add_sweep): round_faces в get_state должны совпасть
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('draw_circle', {'center': [20, 20, 40], 'normal': [0, 0, 1], 'radius': 5}),
     ('cut_through', {'point': [20, 20, 40]}),
     ('draw_circle', {'center': [0, 20, 20], 'normal': [-1, 0, 0], 'radius': 4}),
     ('extrude_face', {'point': [0, 20, 20], 'distance': 6}),
     ('add_sweep', {'path': [[10, 5, 40], [10, 5, 50], [10, 5, 60]], 'radius': [3, 3, 2]}),
     ('add_sweep', {'path': [[-5, 35, 10], [45, 35, 10]], 'radius': 2, 'operation': 'cut'}),
     ('get_state', {}), ('undo', {}), ('get_state', {})],
    # inspect (core/src/inspect.rs): вкладка зовёт ядро в wasm, документ —
    # то же ядро нативно; ответы должны совпасть целиком
    [('new_shape', {'shape': 'cube', 'size': 30}),
     ('shell_body', {'thickness': 0.5}), ('inspect', {'bed': [25, 25, 25]}),
     ('new_shape', {'shape': 'cube', 'size': 20}),
     ('add_frustum', {'from': [15, 10, 15], 'to': [35, 10, 15], 'r1': 3, 'r2': 3, 'operation': 'join'}),
     ('add_frustum', {'from': [10, 10, 25], 'to': [10, 10, 30], 'r1': 3, 'r2': 3, 'operation': 'join'}),
     ('inspect', {'min_wall': 1.2, 'max_overhang_deg': 50}),
     ('new_shape', {'shape': 'sphere', 'size': 20}), ('inspect', {})],
    # выбор по смыслу (src/select.rs ↔ zcSelect): верх, вертикальные рёбра,
    # обвод верха, покраска и вырез по сторонам — без единой координаты
    [('new_shape', {'shape': 'cube', 'size': 30}),
     ('draw_circle', {'center': [15, 15, 30], 'normal': [0, 0, 1], 'radius': 6}),
     ('extrude_face', {'face': 'top', 'distance': 4}),
     ('bevel_edges', {'edges': 'vertical', 'size': 2, 'segments': 1}),
     ('bevel_edges', {'edges': 'bottom_rim', 'size': 1, 'segments': 3}),
     ('paint_face', {'face': 'left', 'filament': 3}),
     ('extrude_face', {'face': 'right', 'distance': -2})],
    [('new_shape', {'shape': 'cube', 'size': 20}),
     ('add_frustum', {'from': [10, 10, -5], 'to': [10, 10, 25], 'r1': 6, 'r2': 6, 'segments': 24, 'operation': 'cut'}),
     ('add_frustum', {'from': [2, 3, 4], 'to': [18, 15, 22], 'r1': 4, 'r2': 7, 'segments': 16, 'operation': 'join'}),
     ('get_state', {}), ('undo', {}), ('get_state', {}),
     ('add_frustum', {'from': [10, 10, 20], 'to': [10, 10, 28], 'r1': 5, 'r2': 2, 'segments': 12})],
    [('new_shape', {'shape': 'cube', 'size': 33.5}),
     ('add_frustum', {'from': [0, 0, 0], 'to': [34, 34, 34], 'r1': 3, 'r2': 3, 'segments': 48, 'operation': 'cut'}),
     ('add_frustum', {'from': [17, -5, 17], 'to': [17, 40, 17], 'r1': 8, 'r2': 8, 'segments': 32, 'operation': 'intersect'}),
     ('add_frustum', {'from': [17, 17, 30], 'to': [17, 17, 50], 'r1': 0, 'r2': 6, 'segments': 7, 'operation': 'join'})],
    [('new_shape', {'shape': 'cube'}),
     ('add_frustum', {'from': [20, 20, 0], 'to': [20, 20, 40], 'r1': 25, 'r2': 25, 'segments': 64, 'operation': 'new'}),
     ('add_frustum', {'from': [20, 20, -1], 'to': [20, 20, 41], 'r1': 10, 'r2': 10, 'segments': 40, 'operation': 'cut'}),
     ('add_frustum', {'from': [20, 20, 40], 'to': [20, 20, 40], 'r1': 1, 'r2': 1}),           # ошибка: концы совпали
     ('add_frustum', {'from': [0, 0, 0], 'to': [1, 1, 1], 'r1': 0, 'r2': 0}),                  # ошибка: радиусы
     ('undo', {}), ('undo', {}), ('undo', {})],                                                  # третий — ошибка
    # формы new_shape: размеры на краях ползунка (дробный, больше предела,
    # отрицательный, строкой), высота цилиндра с шагом 0.5, булевы на них
    [('new_shape', {'shape': 'sphere', 'size': 37.4}),
     ('add_frustum', {'from': [18, 18, -5], 'to': [18, 18, 45], 'r1': 6, 'r2': 6, 'segments': 20, 'operation': 'cut'}),
     ('new_shape', {'shape': 'pyramid', 'size': 500}),
     ('add_frustum', {'from': [80, 80, 0], 'to': [80, 80, 170], 'r1': 30, 'r2': 10, 'segments': 36, 'operation': 'intersect'}),
     ('new_shape', {'shape': 'cylinder', 'size': 62, 'height': 17.3}),
     ('add_frustum', {'from': [31, 31, 17], 'to': [31, 31, 30], 'r1': 12, 'r2': 12, 'segments': 24}),
     ('new_shape', {'shape': 'cylinder', 'size': -3, 'height': 0.6}),
     ('new_shape', {'shape': 'cylinder', 'size': '12.5'}),
     ('get_state', {})],
    [('new_shape', {'shape': 'gear'}),
     ('add_frustum', {'from': [0, 0, -1], 'to': [0, 0, 12], 'r1': 20, 'r2': 20, 'segments': 30, 'operation': 'cut'}),
     ('new_shape', {'shape': 'gear', 'size': 60}),
     ('add_frustum', {'from': [25, 0, 5.5], 'to': [40, 0, 5.5], 'r1': 3, 'r2': 3, 'segments': 16, 'operation': 'cut'}),
     ('new_shape', {'shape': 'torus'}),                                                          # ошибка: нет такой формы
     ('new_shape', {'shape': 'sphere'})],
    # тела из профилей и отверстия
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('add_revolve', {'base': [20, 20, 40], 'profile': [[0, 0], [8, 0], [10, 5], [6, 12], [0, 14]], 'segments': 40}),
     ('add_revolve', {'base': [-5, 20, 20], 'axis': [1, 0, 0], 'profile': [[0, 0], [6, 0], [6, 50], [0, 50]], 'segments': 24, 'operation': 'cut'}),
     ('add_revolve', {'profile': [[0, 0], [5, 0], [0, 0.00001], [0, 3]]}),                        # ошибка: вдоль оси
     ('add_revolve', {'profile': [[1, 0], [5, 0], [0, 3]]}),                                       # ошибка: не на оси
     ('add_hole', {'point': [10, 10, 40], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 10}),
     ('add_hole', {'point': [30, 10, 40], 'diameter': 4, 'type': 'counterbore', 'head_diameter': 8, 'head_depth': 3, 'through': True}),
     ('add_hole', {'point': [10, 30, 40], 'diameter': 5, 'type': 'countersink', 'head_diameter': 10, 'angle': 90, 'depth': 12, 'tip': True, 'segments': 20}),
     ('add_hole', {'point': [0, 20, 20], 'normal': [-1, 0, 0], 'diameter': 3, 'depth': 5}),
     ('add_hole', {'point': [100, 100, 100], 'diameter': 3, 'depth': 5}),                           # ошибка: нет грани
     ('get_history', {})],
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('add_sweep', {'path': [[-5, 20, 20], [10, 20, 30], [30, 20, 30], [45, 25, 20]], 'radius': [3, 4, 4, 2], 'segments': 16, 'operation': 'cut'}),
     ('add_sweep', {'path': [[20, -5, 10], [20, 45, 10]], 'radius': 3, 'side_radius': 6, 'side': [1, 0, 0], 'operation': 'cut'}),
     ('add_sweep', {'path': [[0, 0, 40], [40, 40, 40]], 'radius': 0}),                              # ошибка: радиус
     ('loft_profiles', {'profile_a': [[10, 10, 40], [30, 10, 40], [30, 30, 40], [10, 30, 40]],
                        'profile_b': [[20, 15, 55], [25, 25, 55], [15, 25, 55]]}),
     ('loft_profiles', {'profile_a': [[15, 15, -1], [25, 15, -1], [25, 25, -1], [15, 25, -1]],
                        'profile_b': [[20, 20, 20], [24, 20, 20], [22, 24, 20]], 'operation': 'cut'}),
     ('revolve_profile', {'profile': [[50, 20, 0], [60, 20, 0], [60, 20, 10], [50, 20, 10]], 'axis_point': [20, 20, 0],
                          'axis_direction': [0, 0, 1], 'angle': 270, 'segments': 36}),
     ('revolve_profile', {'profile': [[20, 20, 41], [20, 20, 48], [26, 20, 44]], 'axis_point': [20, 20, 0],
                          'axis_direction': [0, 0, 1], 'angle': -90}),
     ('sweep_profile', {'profile': [[-2, 18, 18], [-2, 22, 18], [-2, 22, 22], [-2, 18, 22]],
                        'path': [[-2, 20, 20], [20, 20, 20], [20, 20, 45]], 'operation': 'cut'}),
     ('sweep_profile', {'profile': [[20, -4, 5], [20, -2, 5], [20, -2, 8], [20, -4, 8]],
                        'path': [[-3, -3, 6], [43, -3, 6], [43, 43, 6], [-3, 43, 6]], 'closed': True}),
     ('revolve_profile', {'profile': [[0, 0, 0], [1, 0, 0], [1, 0, 1]], 'axis_point': [0, 0, 0], 'axis_direction': [0, 0, 1],
                          'operation': 'cut'}),                                                       # крошечный вырез у угла (−0.5 мм³)
     ('get_history', {})],
    # преобразования тела, укладка на стол, срез
    [('new_shape', {'shape': 'cube', 'size': 20}),
     ('transform_body', {'move': [25, 0, 0], 'copies': 2}),                                         # копии врозь — без булевой
     ('transform_body', {'body_point': [10, 10, 20], 'move': [10, 0, 0], 'copies': 1}),            # касаются — объединение
     ('mirror_body', {'body_point': [10, 10, 20], 'plane_point': [0, 0, 0], 'plane_normal': [1, 0, 0]}),
     ('transform_body', {'body_point': [60, 10, 20], 'scale': 0.5}),
     ('transform_body', {'body_point': [60, 10, 10], 'rotate': {'axis': [0, 0, 1], 'angle': 30}}),
     ('pattern_body', {'body_point': [-10, 10, 20], 'count': 5, 'axis_point': [-40, 10, 0], 'angle': 120}),
     ('transform_body', {'move': [1, 0, 0], 'scale': 2}),                                          # ошибка: и то и другое
     ('transform_body', {'move': [1, 0, 0], 'copies': 200}),                                       # ошибка: копий много
     ('lay_flat', {'point': [10, 0, 10], 'normal': [0, -1, 0]}),
     ('lay_flat', {'point': [10, 10, 0], 'normal': [0, 0, -1]}),                                   # ошибка: грань ушла при укладке
     ('cut_plane', {'point': [0, 0, 12], 'normal': [0, 0, 1]}),
     ('cut_plane', {'point': [0, 0, 500], 'normal': [0, 0, 1]}),                                   # ошибка: мимо тела
     ('undo', {}), ('get_history', {})],
    # круговой массив с починкой между копиями и сдвигом копии (стресс --wide)
    [('new_shape', {'shape': 'cylinder', 'size': 40}),
     ('pattern_body', {'axis_point': [13.109, -3.8674, 40.0], 'axis': [0, 1, 0], 'count': 5, 'angle': 360})],
    [('new_shape', {'shape': 'pyramid', 'size': 40}),
     ('bevel_edges', {'edges': 'bottom_rim', 'size': 1.28, 'segments': 1}),
     ('extrude_face', {'point': [11.6617, 8.2594, 16.5194], 'normal': [0.0, -0.8944, 0.4472], 'distance': 5.3}),
     ('extrude_face', {'point': [38.8885, 9.4297, 2.224], 'normal': [0.8944, 0.0, 0.4472], 'distance': -1.88}),
     ('shell_body', {'thickness': 2.4, 'open_faces': [{'point': [32.472, 4.3519, 16.6446], 'normal': [0.9129, 0.1826, 0.3652]}]}),
     ('pattern_body', {'axis_point': [34.0224, 15.6585, 7.7074], 'axis': [0.8944, 0.0, 0.4472], 'count': 5, 'angle': 90})],
    [('new_shape', {'shape': 'cylinder', 'size': 40, 'height': 15}),
     ('add_hole', {'point': [20, 20, 15], 'normal': [0, 0, 1], 'diameter': 24, 'depth': 15}),
     ('bevel_outline', {'point': [4, 20, 15], 'normal': [0, 0, 1], 'size': 1, 'segments': 3, 'outlines': 'all'}),
     ('pattern_body', {'axis_point': [13.7257, 26.5536, 0.0], 'axis': [0, 0, 1], 'count': 4, 'angle': 90}),
     ('add_text', {'text': 'R8', 'center': [8.9707, 49.274, 10.917], 'normal': [-0.5555, 0.8315, 0.0], 'height': 7.5, 'depth': 0.34}),
     ('extrude_face', {'point': [2.611, 23.0498, 15.0], 'normal': [0.0, 0.0, 1.0], 'distance': 1.58}),
     ('add_sweep', {'path': [[11.5847, 45.6145, 2.0], [11.5847, 45.6145, -9.4741], [11.5847, 26.6663, -9.4741], [7.0016, 26.6663, -11.7657]], 'radius': 2.89, 'segments': 16, 'operation': 'join'}),
     ('pattern_body', {'axis_point': [13.7908, 51.8928, 16.8326], 'axis': [0, 0, 1], 'count': 2, 'angle': 360})],
    [('new_shape', {'shape': 'pyramid', 'size': 40}),
     ('lay_flat', {'point': [18.6137, 7.899, 15.798], 'normal': [0.0, -0.8944, 0.4472]}),
     ('extrude_face', {'point': [24.8276, 10.9275, 3.9578], 'normal': [0.8944, -0.4, -0.2], 'distance': 2.28}),
     ('extrude_face', {'point': [39.7222, 39.07, 15.5256], 'normal': [-0.0, 0.8944, 0.4472], 'distance': -4.74}),
     ('shell_body', {'thickness': 1.9, 'open_faces': [{'point': [32.6827, 42.5653, -1.9746], 'normal': [-0.0, 0.8944, 0.4472]}]}),
     ('bevel_edges', {'points': [[40.0, 37.8885, 17.8885]], 'size': 0.56, 'segments': 4}),
     ('pattern_body', {'axis_point': [12.0875, 12.3624, 13.6683], 'axis': [0, 0, 1], 'count': 5, 'angle': 150})],
    # зеркало: половины чинятся до и после булевой (стресс --wide)
    [('new_shape', {'shape': 'pyramid', 'size': 40}),
     ('loft_profiles', {'profile_a': [[42.2174, 26.9224, 0.5], [42.2174, 19.6096, 0.5], [34.9046, 19.6096, 0.5], [34.9046, 26.9224, 0.5]], 'profile_b': [[42.3634, 27.0684, -7.5393], [42.3634, 19.4636, -7.5393], [34.7586, 19.4636, -7.5393], [34.7586, 27.0684, -7.5393]], 'operation': 'cut'}),
     ('cut_plane', {'point': [23.1791, 37.2315, 5.537], 'normal': [0, -1, 0]}),
     ('mirror_body', {'plane_point': [2.7654, 38.4402, 3.1196], 'plane_normal': [0.0, 0.8944, 0.4472], 'mode': 'join'})],
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('loft_profiles', {'profile_a': [[8, -1, 8], [41, -1, 8], [41, 41, 8], [8, 41, 8]], 'profile_b': [[8, -1, 41], [41, -1, 41], [41, 41, 41], [8, 41, 41]], 'operation': 'cut'}),
     ('add_hole', {'point': [24, 12, 8], 'normal': [0, 0, 1], 'diameter': 5, 'depth': 8}),
     ('add_hole', {'point': [24, 28, 8], 'normal': [0, 0, 1], 'diameter': 5, 'depth': 8}),
     ('bevel_edges', {'points': [[8, 20, 8]], 'size': 3, 'segments': 6}),
     ('bevel_edges', {'edges': 'all', 'size': 0.31, 'segments': 3}),
     ('move_edge', {'point': [12.584, 0.02, 7.775], 'distance': 0.9, 'end': 'face'}),
     ('mirror_body', {'plane_point': [37.4979, 0.0, 2.6765], 'plane_normal': [0, 1, 0], 'mode': 'join'})],
    [('new_shape', {'shape': 'gear'}),
     ('move_edge', {'point': [-1.3615, 2.0965, 0.0], 'distance': 0.73, 'end': 'straight'}),
     ('lay_flat', {'point': [5.3243, 5.0816, -0.3586], 'normal': [0.0218, 0.0204, -0.9996]}),
     ('cut_plane', {'point': [-33.2915, 15.343, 2.4984], 'normal': [0, -1, 0]}),
     ('cut_through', {'point': [5.2498, 15.343, 9.5288], 'normal': [0.0, -1.0, 0.0]}),
     ('bevel_edges', {'edges': 'vertical', 'size': 0.31, 'segments': 2}),
     ('mirror_body', {'plane_point': [-58.6101, 18.4638, 2.9877], 'plane_normal': [0, 1, 0], 'mode': 'join'})],
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('extrude_face', {'point': [37.0598, 28.0789, 0.0], 'normal': [0.0, 0.0, -1.0], 'distance': 5.51}),
     ('move_edge', {'point': [20.0, 40.0, 40.0], 'distance': 1.41, 'end': 'straight'}),
     ('add_sweep', {'path': [[2.0, 17.9183, 18.4418], [-9.4847, 17.9183, 18.4418], [-9.4847, 17.9183, -0.5276], [-11.4109, 14.0658, -0.5276]], 'radius': 1.45, 'segments': 16, 'operation': 'cut'}),
     ('mirror_body', {'plane_point': [13.9839, 40.612, 25.1668], 'plane_normal': [0.0, 0.9997, -0.0243], 'mode': 'join'})],
    # грань с наклонными стенками, вдавленная внутрь, — булевой (patch_walls_lean)
    [('new_shape', {'shape': 'pyramid', 'size': 40}),
     ('extrude_face', {'point': [7.7717, 20.1685, 0.0], 'normal': [0.0, 0.0, -1.0], 'distance': -4.01}),
     ('transform_body', {'move': [-3.99, 2.78, -1.31]}),
     ('pattern_body', {'axis_point': [5.0359, 26.9129, 16.7417], 'axis': [-0.8944, 0.0, 0.4472], 'count': 5, 'angle': 360})],
    [('new_shape', {'shape': 'pyramid', 'size': 40}),
     ('extrude_face', {'point': [27.0058, 29.2764, 21.4472], 'normal': [0.0, 0.8944, 0.4472], 'distance': -5.08}),
     ('pattern_body', {'axis_point': [26.8375, 6.8529, 13.7058], 'axis': [0.0, -0.8944, 0.4472], 'count': 5, 'angle': 150})],
    [('new_shape', {'shape': 'pyramid', 'size': 40}),
     ('extrude_face', {'point': [8.8715, 30.5164, 0.0], 'normal': [0.0, 0.0, -1.0], 'distance': -5.08}),
     ('transform_body', {'rotate': {'axis': [1, 0, 0], 'angle': 180}}),
     ('transform_body', {'rotate': {'axis': [0, 0, 1], 'angle': 90}}),
     ('pattern_body', {'axis_point': [3.4729, 6.7994, 34.9], 'axis': [0.0, 0.0, 1.0], 'count': 4, 'angle': 90})],
    # массив: все копии разом (joinCopiesOrNull), в том числе со второй попытки
    [('new_shape', {'shape': 'sphere', 'size': 40}),
     ('cut_plane', {'point': [20, 20, 20], 'normal': [0, 0, -1]}),
     ('shell_body', {'thickness': 1.0}),
     ('pattern_body', {'axis_point': [25.0008, 36.3233, 28.5563], 'axis': [0, 1, 0], 'count': 4, 'angle': 150}),
     ('pattern_body', {'axis_point': [39.5863, 12.326, 23.667], 'axis': [0, 0, 1], 'count': 2, 'angle': 360}),
     ('shell_body', {'thickness': 0.9}),
     ('pattern_body', {'axis_point': [6.6057, 10.8518, 29.9321], 'axis': [0.6826, 0.56, -0.4696], 'count': 3, 'angle': 90})],
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('cut_plane', {'point': [20, 20, 6], 'normal': [0, 0, 1]}),
     ('add_hole', {'point': [8, 8, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('add_hole', {'point': [8, 20, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('add_hole', {'point': [8, 32, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('add_hole', {'point': [20, 8, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('add_hole', {'point': [20, 20, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('add_hole', {'point': [20, 32, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('add_hole', {'point': [32, 8, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('add_hole', {'point': [32, 20, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('add_hole', {'point': [32, 32, 6], 'normal': [0, 0, 1], 'diameter': 6, 'depth': 6}),
     ('extrude_face', {'point': [0.0, 13.6046, 0.8223], 'normal': [-1.0, 0.0, 0.0], 'distance': 2.77}),
     ('pattern_body', {'axis_point': [10.8529, -3.7951, 6.0], 'axis': [0, 1, 0], 'count': 5, 'angle': 360}),
     ('extrude_face', {'point': [10.1765, 15.4654, 13.9077], 'normal': [0.5882, 0.0005, 0.8087], 'distance': -4.65}),
     ('pattern_body', {'axis_point': [15.8345, 11.8959, -9.3302], 'axis': [0, 1, 0], 'count': 5, 'angle': 360}),
     ('transform_body', {'move': [-3.28, -1.9, -4.11]})],
    [('new_shape', {'shape': 'gear'}),
     ('extrude_face', {'point': [41.3998, -10.709, 11.0], 'normal': [-0.0, 0.0, 1.0], 'distance': -5.27}),
     ('edit_step', {'index': 1, 'args': {'distance': -6.2}}),
     ('edit_step', {'index': 1, 'args': {'distance': -5.27}}),
     ('add_hole', {'point': [-56.0404, 14.0739, 5.7], 'normal': [0.0, 0.0, 1.0], 'diameter': 4.6, 'depth': 1.9}),
     ('add_sweep', {'path': [[62.2245, -4.7452, 2.0], [62.2245, -4.7452, -9.9294], [62.2245, -24.6041, -9.9294], [52.1336, -24.6041, -14.9749]], 'radius': 2.97, 'segments': 16, 'operation': 'cut'}),
     ('pattern_body', {'axis_point': [-11.2344, -53.534, 0.0], 'axis': [0, 1, 0], 'count': 5, 'angle': 360})],
    # перенос: копия — без промежуточного округления, сдвиг — вершина как одна точка
    [('new_shape', {'shape': 'sphere', 'size': 40}),
     ('shell_body', {'thickness': 1.8, 'open_faces': [{'point': [27.4709, 1.8016, 23.2674], 'normal': [0.2889, -0.9524, 0.0975]}]}),
     ('mirror_body', {'plane_point': [26.8752, 19.238, 36.8096], 'plane_normal': [-0.29, 0.0284, -0.9566], 'mode': 'flip'}),
     ('pattern_body', {'axis_point': [42.5653, 6.1003, 43.7783], 'axis': [0, 0, 1], 'count': 4, 'angle': 90}),
     ('transform_body', {'move': [-0.24, 4.48, 4.53], 'copies': 1})],
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('loft_profiles', {'profile_a': [[8, -1, 8], [41, -1, 8], [41, 41, 8], [8, 41, 8]], 'profile_b': [[8, -1, 41], [41, -1, 41], [41, 41, 41], [8, 41, 41]], 'operation': 'cut'}),
     ('add_hole', {'point': [24, 12, 8], 'normal': [0, 0, 1], 'diameter': 5, 'depth': 8}),
     ('add_hole', {'point': [24, 28, 8], 'normal': [0, 0, 1], 'diameter': 5, 'depth': 8}),
     ('bevel_edges', {'points': [[8, 20, 8]], 'size': 3, 'segments': 6}),
     ('shell_body', {'thickness': 2.0, 'open_faces': [{'point': [14.0834, 19.716, 8.0], 'normal': [0.0, 0.0, 1.0]}]}),
     ('pattern_body', {'axis_point': [10.1043, 37.0086, 0.0], 'axis': [0, 1, 0], 'count': 5, 'angle': 360}),
     ('shell_body', {'thickness': 2.3}),
     ('pattern_body', {'axis_point': [20.623, 16.2648, -7.3112], 'axis': [0, 1, 0], 'count': 5, 'angle': 90}),
     ('transform_body', {'move': [4.48, -2.33, -4.25], 'copies': 1})],
    [('new_shape', {'shape': 'cylinder', 'size': 40, 'height': 15}),
     ('add_hole', {'point': [20, 20, 15], 'normal': [0, 0, 1], 'diameter': 24, 'depth': 15}),
     ('bevel_outline', {'point': [4, 20, 15], 'normal': [0, 0, 1], 'size': 1, 'segments': 3, 'outlines': 'all'}),
     ('pattern_body', {'axis_point': [29.3347, 2.3514, 5.8361], 'axis': [0.4423, -0.8969, 0.0], 'count': 3, 'angle': 150}),
     ('extrude_face', {'point': [15.7065, 19.9055, 24.6023], 'normal': [-0.8663, -0.4272, 0.2588], 'distance': -5.14}),
     ('mirror_body', {'plane_point': [26.4338, 38.8917, 5.5263], 'plane_normal': [0, 0, 1], 'mode': 'join'}),
     ('shell_body', {'thickness': 2.3, 'open_faces': [{'point': [9.4121, 16.8607, 2.568], 'normal': [0.835, 0.2419, 0.4942]}]}),
     ('transform_body', {'move': [2.81, -4.7, 0.5]})],
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('pattern_body', {'axis_point': [31.3638, 217.8122, 0.0], 'axis': [0.0, 0.0, -1.0], 'count': 4, 'angle': 90}),
     ('extrude_face', {'point': [77.6478, 27.8672, 0.0], 'normal': [0.0, 0.0, -1.0], 'distance': 3.64}),
     ('transform_body', {'move': [-1.48, 4.51, 1.19], 'copies': 1}),
     ('transform_body', {'rotate': {'axis': [1, 0, 0], 'angle': 30}})],
    # pattern у команд-тел
    [('new_shape', {'shape': 'cylinder', 'size': 40, 'height': 10}),
     ('add_hole', {'point': [32, 20, 10], 'normal': [0, 0, 1], 'diameter': 3, 'depth': 5, 'pattern': {'count': 6, 'axis_point': [20, 20, 0]}}),
     ('add_frustum', {'from': [38, 20, 4], 'to': [46, 20, 4], 'r1': 2, 'r2': 1, 'segments': 12,
                      'pattern': {'count': 4.6, 'axis_point': [20, 20, 0], 'angle': 90}}),
     ('add_revolve', {'base': [20, 5, 10.5], 'axis': [0, 0, -1], 'profile': [[0, 0], [2, 0], [0, 3]], 'segments': 12, 'operation': 'cut',
                      'pattern': {'count': 3, 'axis_point': [20, 20, 0], 'axis': [0, 0, 1]}}),
     ('add_frustum', {'from': [0, 0, 0], 'to': [0, 0, 5], 'r1': 1, 'r2': 1, 'pattern': {'count': 1, 'axis_point': [0, 0, 0]}}),   # ошибка
     ('get_state', {'pattern': {'count': 3, 'axis_point': [0, 0, 0]}}),                            # ошибка: не поддерживает
     ('cut_plane', {'point': [20, 20, 6], 'normal': [0.3, 0, 1]})],
    # эскиз: линии, круги, кривые, изгиб; линии едут с телом и при срезе
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('draw_line', {'from': [5, 5, 40], 'to': [35, 35, 40]}),
     ('draw_line', {'from': [20, 20, 40], 'to': [38, 38, 40]}),                                   # часть ложится на прежнюю
     ('draw_line', {'from': [0, 0, 50], 'to': [10, 0, 50]}),                                      # в воздухе
     ('draw_line', {'from': [1, 1, 40], 'to': [1.02, 1, 40]}),                                    # короче 0.05 мм
     ('draw_circle', {'center': [12, 28, 40], 'normal': [0, 0, 1], 'radius': 6}),
     ('draw_circle', {'center': [0, 20, 20], 'normal': [-1, 0, 0], 'radius': 5.55555, 'segments': 12}),
     ('draw_curve', {'points': [[5, 32, 40], [15, 37, 40], [25, 31, 40], [35, 36, 40]]}),
     ('draw_curve', {'points': [[28, 6, 40], [36, 6, 40], [36, 14, 40]], 'closed': True, 'smooth': False}),
     ('draw_curve', {'points': [[40, 5, 35], [40, 20, 30], [40, 35, 35]], 'tension': 0.5, 'tolerance': 0.01}),
     ('bend_line', {'point': [20, 20, 40], 'through': [14, 26, 40]}),
     ('bend_line', {'point': [3, 3, 3], 'through': [4, 4, 4]}),                                   # ошибка: нет линии
     ('get_state', {}),
     ('transform_body', {'move': [50, 0, 0], 'copies': 1}),
     ('mirror_body', {'body_point': [70, 20, 40], 'plane_point': [100, 0, 0], 'plane_normal': [1, 0, 0], 'mode': 'flip'}),
     ('lay_flat', {'point': [0, 20, 20], 'normal': [-1, 0, 0]}),
     ('cut_plane', {'point': [0, 0, 25], 'normal': [0, 0, 1]}),
     ('undo', {}), ('get_history', {})],
    # выдавливание грани: подъём, карман (быстрый и булевой), насквозь, области
    # линий, бессмысленные операции, End size
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('extrude_face', {'point': [20, 20, 40], 'distance': 5}),
     ('draw_circle', {'center': [12, 12, 45], 'normal': [0, 0, 1], 'radius': 5}),
     ('extrude_face', {'point': [12, 12, 45], 'distance': -4}),
     ('draw_line', {'from': [25, 0, 45], 'to': [25, 40, 45]}),
     ('extrude_face', {'point': [32, 20, 45], 'distance': 3.33}),
     ('extrude_face', {'point': [32, 20, 48.3], 'distance': -10}),
     ('extrude_face', {'point': [20, 35, 45], 'distance': -3, 'operation': 'join'}),   # ошибка: добавить нечего
     ('extrude_face', {'point': [20, 35, 45], 'distance': 3, 'operation': 'cut'}),     # ошибка: резать нечего
     ('extrude_face', {'point': [0, 20, 20], 'normal': [-1, 0, 0], 'distance': 4, 'end_scale': 0.5}),
     ('extrude_face', {'point': [20, 0, 20], 'normal': [0, -1, 0], 'distance': -3, 'end_scale': 0.7}),
     ('extrude_face', {'point': [20, 20, 90], 'distance': 3}),                          # ошибка: нет грани
     ('extrude_face', {'point': [20, 35, 45], 'distance': 0.01}),                       # ошибка: расстояние
     ('extrude_face', {'point': [20, 35, 45], 'distance': 2, 'end_scale': 9}),          # ошибка: end_scale
     ('extrude_face', {'point': [40, 20, 20], 'normal': [1, 0, 0], 'distance': -0.05}),
     ('undo', {}), ('get_history', {})],
    # подъём сквозь чужое тело (союз), карман у стенки, цилиндр и шестерня
    # (запасной BSP — в цепочке с открытой коробкой ниже)
    [('new_shape', {'shape': 'cube', 'size': 30}),
     ('add_frustum', {'from': [15, 15, 30], 'to': [15, 15, 40], 'r1': 4, 'r2': 4}),
     ('extrude_face', {'point': [5, 5, 30], 'distance': 4}),
     ('extrude_face', {'point': [15, 15, 40], 'distance': -20}),
     ('new_shape', {'shape': 'cylinder', 'size': 30, 'height': 10}),
     ('extrude_face', {'point': [15, 15, 10], 'distance': 7.5}),
     ('extrude_face', {'point': [15, 15, 0], 'normal': [0, 0, -1], 'distance': -3}),
     ('new_shape', {'shape': 'gear'}),
     ('get_state', {})],
    # сквозной вырез: булевой, запасной хирургией, ошибки
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('draw_circle', {'center': [12, 12, 40], 'normal': [0, 0, 1], 'radius': 5}),
     ('cut_through', {'point': [12, 12, 40]}),
     ('draw_circle', {'center': [28, 28, 40], 'normal': [0, 0, 1], 'radius': 6}),
     ('extrude_face', {'point': [28, 28, 40], 'distance': -4}),
     ('cut_through', {'point': [28, 28, 36]}),
     ('draw_line', {'from': [10, 0, 10], 'to': [30, 0, 10]}),
     ('draw_line', {'from': [30, 0, 10], 'to': [30, 0, 30]}),
     ('draw_line', {'from': [30, 0, 30], 'to': [10, 0, 30]}),
     ('draw_line', {'from': [10, 0, 30], 'to': [10, 0, 10]}),
     ('cut_through', {'point': [20, 0, 20], 'normal': [0, -1, 0]}),
     ('cut_through', {'point': [20, 20, 90]}),                                          # ошибка: нет грани
     ('cut_through', {'point': [35, 5, 40]}),                                           # вся крышка
     ('undo', {}), ('get_history', {})],
    [('new_shape', {'shape': 'cylinder', 'size': 30, 'height': 10}),
     ('draw_circle', {'center': [15, 15, 10], 'normal': [0, 0, 1], 'radius': 4, 'segments': 24}),
     ('cut_through', {'point': [15, 15, 10]}),
     ('cut_through', {'point': [15, 15, 0], 'normal': [0, 0, -1]}),
     ('get_state', {})],
    # точная булева отказывает — запасная хирургия (контур в обратную грань)
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('extrude_face', {'point': [20, 20, 40], 'distance': 5}),
     ('draw_circle', {'center': [12, 12, 45], 'normal': [0, 0, 1], 'radius': 5}),
     ('extrude_face', {'point': [12, 12, 45], 'distance': -4}),
     ('draw_line', {'from': [25, 0, 45], 'to': [25, 40, 45]}),
     ('extrude_face', {'point': [32, 20, 45], 'distance': 3.33}),
     ('extrude_face', {'point': [32, 20, 48.3], 'distance': -10}),
     ('cut_through', {'point': [12, 12, 41]}),
     ('undo', {}), ('get_history', {})],
    # жёсткие рёбра пологих изломов (markNewFoldEdges): конус-вырез ~25°,
    # пологий цилиндр по ребру крышки, затем перенос с копией
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('add_frustum', {'from': [20, 20, 41], 'to': [20, 20, 33], 'r1': 17, 'r2': 0, 'segments': 24, 'operation': 'cut'}),
     ('add_frustum', {'from': [-5, 46, 46], 'to': [45, 46, 46], 'r1': 12, 'r2': 12, 'segments': 64, 'operation': 'cut'}),
     ('transform_body', {'move': [50, 0, 0], 'copies': 1})],
    # плоский текст: контур, выдавленный, вдавленный, диагонали (мостики),
    # ошибки; затем выдавливание области буквы
    [('new_shape', {'shape': 'cube', 'size': 60}),
     ('add_text', {'text': 'Ab-1', 'center': [30, 30, 60], 'normal': [0, 0, 1], 'height': 10}),
     ('add_text', {'text': 'XZ', 'center': [30, 0, 30], 'normal': [0, -1, 0], 'height': 12, 'depth': 1.5}),
     ('add_text', {'text': 'KV.', 'center': [60, 30, 30], 'normal': [1, 0, 0], 'height': 8, 'depth': -1}),
     ('add_text', {'text': 'O', 'center': [30, 45, 60], 'normal': [0, 0, 1], 'height': 7.77, 'depth': -2.04}),
     ('add_text', {'text': '   ', 'center': [30, 30, 60], 'normal': [0, 0, 1]}),               # ошибка: нечего печатать
     ('add_text', {'text': 'A{nope}', 'center': [30, 30, 60], 'normal': [0, 0, 1]}),           # ошибка: нет знака
     ('add_text', {'text': 'A', 'center': [30, 30, 90], 'normal': [0, 0, 1]}),                 # ошибка: нет грани
     ('add_text', {'text': 'A', 'center': [30, 30, 60], 'normal': [0, 0, 1], 'rotate': 15}),   # ошибка: rotate
     ('add_text', {'text': '{spiral}', 'center': [30, 30, 60], 'normal': [0, 0, 1]}),          # ошибка: знак без глубины
     ('get_state', {}), ('undo', {}), ('get_history', {})],
    # знаки на плоской грани
    [('new_shape', {'shape': 'cube', 'size': 60}),
     ('add_text', {'text': '{triskele}', 'center': [30, 30, 60], 'normal': [0, 0, 1], 'height': 20, 'depth': 1}),
     ('add_text', {'text': 'A{spiral}B', 'center': [30, 0, 30], 'normal': [0, -1, 0], 'height': 10, 'depth': -1}),
     ('add_text', {'text': '{swirl}', 'center': [60, 30, 30], 'normal': [1, 0, 0], 'height': 16, 'depth': 0.6}),
     ('get_state', {})],
    # текст по цилиндру и проекцией: выпуклый, вдавленный, контуром, поворот, ошибки
    [('new_shape', {'shape': 'cylinder', 'size': 40, 'height': 30}),
     ('add_text', {'text': 'WRAP', 'center': [20, 0, 15], 'normal': [0, -1, 0], 'height': 6, 'depth': 0.8,
                   'wrap': {'axis_point': [20, 20, 0], 'axis': [0, 0, 1]}}),
     ('add_text', {'text': 'IN', 'center': [40, 20, 15], 'normal': [1, 0, 0], 'height': 6, 'depth': -0.6,
                   'wrap': {'axis_point': [20, 20, 0]}}),
     ('add_text', {'text': 'OK', 'center': [0, 20, 15], 'normal': [-1, 0, 0], 'height': 5, 'wrap': {'axis_point': [20, 20, 0]}}),
     ('add_text', {'text': 'TOP', 'center': [20, 20, 35], 'normal': [0, 0, 1], 'height': 6, 'depth': 0.7, 'project': True, 'rotate': 30}),
     ('add_text', {'text': 'P', 'center': [12, 20, 35], 'normal': [0, 0, 1], 'height': 4, 'project': True}),
     ('add_text', {'text': 'TOO LONG A LINE', 'center': [20, 0, 15], 'normal': [0, -1, 0], 'height': 8, 'depth': 1,
                   'wrap': {'axis_point': [20, 20, 0]}}),                                        # ошибка: длиннее полуокружности
     ('add_text', {'text': 'X', 'center': [20, 0, 15], 'normal': [0, 0, 1], 'depth': 1, 'wrap': {'axis_point': [20, 20, 0]}}),  # ошибка
     ('add_text', {'text': 'X', 'center': [20, 0, 15], 'normal': [0, -1, 0], 'depth': 1, 'wrap': 5}),          # ошибка
     ('add_text', {'text': 'WIDE TEXT', 'center': [20, 20, 35], 'normal': [0, 0, 1], 'height': 12, 'depth': 1, 'project': True}),  # мимо
     ('add_text', {'text': '{spiral}', 'center': [20, 20, 35], 'normal': [0, 0, 1], 'project': True}),        # ошибка: знак без глубины
     ('add_text', {'text': 'X', 'center': [20, 0, 15], 'normal': [0, -1, 0], 'depth': 1, 'wrap': {'axis_point': [20, 20, 0]}, 'project': True}),
     ('get_state', {}), ('undo', {}), ('get_history', {})],
    # extrude_text: буква эскиза проекцией, вся строка по цилиндру, ошибки
    [('new_shape', {'shape': 'cylinder', 'size': 40, 'height': 30}),
     ('extrude_text', {'point': [20, 20, 30], 'distance': 1}),                                     # ошибка: эскизов нет
     ('add_text', {'text': 'OK', 'center': [0, 20, 15], 'normal': [-1, 0, 0], 'height': 5, 'wrap': {'axis_point': [20, 20, 0]}}),
     ('add_text', {'text': 'PH', 'center': [12, 20, 35], 'normal': [0, 0, 1], 'height': 4, 'project': True}),
     ('extrude_text', {'point': [10.72, 20, 30], 'distance': 0.8}),
     ('extrude_text', {'point': [0, 20, 15], 'distance': -0.5, 'whole': True}),
     ('extrude_text', {'point': [20, 20, 0], 'distance': 1}),                                      # ошибка: не на букве
     ('extrude_text', {'point': [10.72, 20, 30], 'distance': 0.01}),                               # ошибка: расстояние
     ('get_state', {}), ('get_history', {})],
    # фаска и скругление контура грани: хирургией, края отверстий булевой, ошибки
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('bevel_outline', {'point': [20, 20, 40], 'size': 2}),
     ('bevel_outline', {'point': [20, 20, 0], 'normal': [0, 0, -1], 'size': 3, 'segments': 6}),
     ('add_hole', {'point': [20, 20, 40], 'diameter': 10, 'through': True}),
     ('bevel_outline', {'point': [10, 10, 40], 'size': 1, 'outlines': 'holes'}),
     ('bevel_outline', {'point': [10, 10, 0], 'normal': [0, 0, -1], 'size': 1.2, 'segments': 4, 'outlines': 'holes'}),
     ('bevel_outline', {'point': [0, 20, 20], 'normal': [-1, 0, 0], 'size': 25}),                  # ошибка: размер
     ('bevel_outline', {'point': [0, 20, 20], 'normal': [-1, 0, 0], 'size': 0.05}),                # ошибка
     ('bevel_outline', {'point': [0, 20, 20], 'normal': [-1, 0, 0], 'size': 1, 'outlines': 'x'}),  # ошибка
     ('bevel_outline', {'point': [0, 20, 20], 'normal': [-1, 0, 0], 'size': 1, 'outlines': 'holes'}),  # ошибка: нет отверстий
     ('get_state', {}), ('undo', {}), ('get_history', {})],
    [('new_shape', {'shape': 'cylinder', 'size': 30, 'height': 12}),
     ('bevel_outline', {'point': [15, 15, 12], 'size': 1.5, 'segments': 5}),
     ('new_shape', {'shape': 'gear'}),
     ('bevel_outline', {'point': [0, 30, 11], 'size': 0.6}),
     ('get_state', {})],
    # фаска и скругление рёбер: одно ребро, ребро у фаски, вершина шариком, ошибки
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('bevel_edges', {'points': [[20, 0, 40]], 'size': 3, 'segments': 1}),
     ('bevel_edges', {'points': [[40, 20, 40]], 'size': 2, 'segments': 6}),
     ('bevel_edges', {'vertices': [[0, 40, 0]], 'size': 4, 'segments': 5}),
     ('bevel_edges', {'points': [[40, 40, 20]], 'size': 30}),                                        # ошибка: не помещается
     ('bevel_edges', {'points': [[20, 20, 20]], 'size': 1}),                                         # ошибка: нет ребра
     ('bevel_edges', {'points': [[40, 0, 0]], 'size': 1}),                                           # ошибка: угол
     ('bevel_edges', {'size': 1}),                                                                    # ошибка
     ('get_state', {}), ('undo', {}), ('get_history', {})],
    # вогнутое ребро (ступенька) — выкружка добавляет материал; два ребра разом.
    # Фаски верха ступеньки после выкружки ([40, 20, 50], [30, 0, 50]) точная
    # булева не берёт — обе стороны считают запасной BSP (roundOnPage)
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('draw_line', {'from': [20, 0, 40], 'to': [20, 40, 40]}),
     ('extrude_face', {'point': [30, 20, 40], 'distance': 10}),
     ('bevel_edges', {'points': [[20, 20, 40]], 'size': 2, 'segments': 4}),
     ('bevel_edges', {'points': [[0, 20, 0], [20, 0, 0]], 'size': 2.5, 'segments': 3}),
     ('bevel_edges', {'points': [[40, 20, 50]], 'size': 2, 'segments': 3}),
     ('bevel_edges', {'points': [[30, 0, 50]], 'size': 1.5, 'segments': 2}),
     ('get_state', {})],
    # оболочка: закрытая, с открытой гранью, с отверстием, цилиндр, ошибки
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('shell_body', {'thickness': 2, 'open_faces': [{'point': [20, 20, 40]}]}),
     ('undo', {}),
     ('add_hole', {'point': [20, 20, 40], 'diameter': 12, 'depth': 15}),
     ('shell_body', {'thickness': 1.5, 'open_faces': [{'point': [5, 5, 40], 'normal': [0, 0, 1]}, {'point': [0, 20, 20]}]}),
     ('shell_body', {'thickness': 0.05}),                                                       # ошибка
     ('shell_body', {'thickness': 1, 'open_faces': [{'point': [20, 20, 90]}]}),                 # ошибка: нет грани
     ('new_shape', {'shape': 'cube', 'size': 20}),
     ('shell_body', {'thickness': 12}),                                                         # ошибка: толще половины
     ('shell_body', {'thickness': 3}),
     ('new_shape', {'shape': 'cylinder', 'size': 30, 'height': 20}),
     ('shell_body', {'thickness': 2, 'open_faces': [{'point': [15, 15, 20]}]}),
     ('get_state', {}), ('get_history', {})],
    # сдвиг линии и ребра: V-канавка через всю грань, наружу, торцы Straight, ошибки;
    # undo после move_edge держит историю (раньше сворачивал её в base)
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('draw_line', {'from': [0, 20, 40], 'to': [40, 20, 40]}),
     ('move_edge', {'point': [20, 20, 40], 'distance': -3}),
     ('draw_line', {'from': [20, 0, 10], 'to': [20, 0, 30]}),
     ('move_edge', {'point': [20, 0, 20], 'distance': 2}),
     ('draw_line', {'from': [10, 40, 10], 'to': [30, 40, 10]}),
     ('move_edge', {'point': [20, 40, 10], 'distance': -1.5, 'end': 'straight'}),
     ('move_edge', {'point': [40, 30, 0], 'distance': -1}),
     ('move_edge', {'point': [20, 20, 20], 'distance': 1}),                                 # ошибка: нет линии
     ('move_edge', {'point': [20, 20, 40], 'distance': 0.01}),                              # ошибка
     ('move_edge', {'point': [0, 10, 40], 'distance': 1, 'end': 'x'}),                      # ошибка
     ('get_state', {}), ('undo', {}), ('get_history', {}), ('undo', {}), ('get_history', {})],
    # сброс скольжения конца (заход 68): фаска по контуру дна куба, затем сдвиг
    # ребра до грани. Сосед у конца — фасочная полоска шириной 0.72 мм при
    # сдвиге 1.67 мм, конец уезжал за её дальнее ребро и сшивал полоску
    # «бантиком» — плёнка нулевой толщины и отказ (стресс, зерно 300007).
    # Теперь скольжение у этого конца сбрасывается, и движки обязаны выбрать
    # один и тот же вариант: привес 54.403 мм³, загибов 0
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('bevel_outline', {'point': [14.3539, 18.8312, 0], 'normal': [0, 0, -1], 'size': 1.39, 'segments': 3}),
     ('move_edge', {'point': [20, 0.186, 0.695], 'distance': 1.67, 'end': 'face'}),
     ('get_state', {}), ('get_history', {}), ('undo', {}), ('get_state', {})],
    # перепланировка плоскости (заход 69): фаска по рёбрам, затем сдвиг ребра
    # — вершина едет внутри плоской грани и переходит хорду её веера, две
    # дольки оказываются навстречу. Кусок плоскости замащивается заново
    # (earcut с дырами) плюс Т-стыки: движки обязаны получить одну и ту же
    # разбивку, а не только одинаковый объём — потому и STL сравнивается
    [('import_3mf', {'path': 'tests/fixtures/bench_plate.3mf'}),
     ('bevel_edges', {'points': [[16.929, 205.571, 0.8]], 'size': 1.17, 'segments': 4}),
     ('move_edge', {'point': [21.0, 197.429, 0.8], 'distance': 1.04, 'end': 'face'}),
     ('get_state', {}), ('get_history', {}), ('undo', {}), ('get_state', {})],
    # лечилка загибов до приговора (заход 67): оболочка шестерни оставляет в
    # плоскости дна кармана щепку 17 мм высотой 18 мкм обратной ориентации,
    # её переворачивает flip_needles — и ответ пересчитывается заново
    # (retell). Движки обязаны и чинить одинаково, и числа отдать те же
    [('new_shape', {'shape': 'gear'}),
     ('cut_plane', {'point': [-67.1794, 19.6507, 6.065], 'normal': [0, 0, 1]}),
     ('transform_body', {'move': [-1.25, -3.22, -3.74], 'copies': 1}),
     ('shell_body', {'thickness': 2.3}),
     ('get_state', {}), ('get_history', {}), ('undo', {}), ('get_state', {})],
    # замеры: цвета по кругу, удаление по цвету (англ. и рус.), все разом.
    # Номера замеров (id) не сравниваются: вкладка ведёт счётчик в памяти
    # между прогонами, документ — от наибольшего номера в сеансе
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('clear_measurements', {}),
     ('add_measurement', {'a': [0, 0, 0], 'b': [40, 0, 40]}),
     ('add_measurement', {'a': [0.1234567, 1, 2], 'b': [3, 4.0000004, 5]}),
     ('add_measurement', {'a': [0, 0, 0]}),                                                    # ошибка
     ('add_measurement', {'a': [1, 2, 3], 'b': [1, 2, 3]}),
     ('get_measurements', {}),
     ('clear_measurements', {'which': 'red'}),
     ('add_measurement', {'a': [5, 5, 5], 'b': [6, 7, 8]}),
     ('clear_measurements', {'which': 'зелёный'}),
     ('clear_measurements', {'which': 'nothing'}),
     ('get_measurements', {}),
     ('clear_measurements', {'which': 'all'}),
     ('get_measurements', {})],
    # покраска: грань, грани списком, грань, разрезанная линией, грань после
    # выдавливания (находится лучом), скругление целиком, снятие, ошибки, 3MF
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('paint_face', {'point': [20, 20, 40], 'filament': 2}),
     ('paint_face', {'faces': [{'point': [0, 20, 20]}, {'point': [20, 0, 20], 'normal': [0, -1, 0]}], 'filament': 3}),
     ('draw_line', {'from': [40, 0, 20], 'to': [40, 40, 20]}),
     ('paint_face', {'point': [40, 20, 30], 'filament': 4.4}),
     ('extrude_face', {'point': [20, 20, 40], 'distance': 5}),
     ('get_paints', {}),
     ('paint_face', {'point': [0, 20, 20], 'filament': 1}),
     ('paint_face', {'point': [20, 20, 20], 'filament': 2}),                                   # ошибка: нет грани
     ('paint_face', {'point': [20, 20, 45], 'filament': 9}),                                   # ошибка
     ('paint_face', {'filament': 2}),                                                          # ошибка
     ('paint_face', {'faces': [], 'filament': 2}),                                             # ошибка
     ('export_3mf', {'name': 'parity_paint'}),
     ('undo', {}),
     ('get_paints', {}),
     ('new_shape', {'shape': 'cube', 'size': 40}),
     ('bevel_edges', {'points': [[20, 0, 40]], 'size': 3, 'segments': 4}),
     ('paint_face', {'point': [20, 0.8786797, 39.1213203], 'normal': [0, -0.7071068, 0.7071068], 'filament': 5}),
     ('paint_face', {'point': [20, 20, 40], 'filament': 6}),
     ('get_paints', {}),
     ('export_3mf', {'name': 'parity_paint2'}),
     ('get_state', {}), ('get_history', {})],
    # правка истории: размер отверстия, убранный ключ (шаг failed), снова
    # годный, удаление шага, отмена всей пересборки, шаг 0 (дальше грань
    # отверстия пропала — failed), ошибки
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('add_hole', {'point': [20, 20, 40], 'diameter': 12, 'depth': 15}),
     ('extrude_face', {'point': [40, 20, 20], 'distance': 5}),
     ('draw_line', {'from': [0, 0, 20], 'to': [0, 40, 20]}),
     ('bevel_edges', {'points': [[20, 0, 0]], 'size': 2, 'segments': 3}),
     ('edit_step', {'index': 1, 'args': {'diameter': 8}}),
     ('get_state', {}),
     ('edit_step', {'index': 2, 'args': {'distance': None}}),
     ('edit_step', {'index': 2, 'args': {'distance': 3, 'end_scale': 0.9}}),
     ('delete_step', {'index': 3}),
     ('get_state', {}),
     ('undo', {}),
     ('get_history', {}),
     ('edit_step', {'index': 0, 'args': {'size': 30}}),
     ('edit_step', {'index': 99, 'args': {'size': 30}}),                                       # ошибка
     ('edit_step', {'index': 1, 'args': [1]}),                                                  # ошибка
     ('delete_step', {'index': 0}),                                                             # ошибка
     ('delete_step', {'index': -1}),                                                            # ошибка
     ('get_state', {}), ('get_history', {})],
    # поворот тела в соседнее: цилиндр рядом с кубом ложится на бок и входит
    # в куб на 2 мм — объединение, объём меньше ровно на перекрытие; линия
    # на цилиндре едет с ним (баг «rotate повернул линии, но не сетку»)
    [('new_shape', {'shape': 'cube', 'size': 20}),
     ('add_frustum', {'from': [30, 10, 0], 'to': [30, 10, 24], 'r1': 4, 'r2': 4, 'segments': 24, 'operation': 'add'}),
     ('draw_line', {'from': [26, 10, 3], 'to': [26, 10, 20]}),
     ('transform_body', {'body_point': [30, 10, 24], 'rotate': {'axis': [0, 1, 0], 'angle': 90}}),
     ('transform_body', {'body_point': [42, 10, 12], 'rotate': {'axis': [1, 0, 0], 'angle': 45}, 'copies': 1}),
     ('get_state', {}), ('get_history', {})],
    # резак накрывает отдельное тело модели целиком: вырез, затем объединение,
    # которое поглощает тело (раньше булева смотрела только первую оболочку)
    [('new_shape', {'shape': 'cube', 'size': 20}),
     ('transform_body', {'move': [40, 0, 0], 'copies': 1}),
     ('sweep_profile', {'profile': [[35, -5, -5], [35, 25, -5], [35, 25, 25], [35, -5, 25]], 'path': [[35, 10, 10], [65, 10, 10]], 'operation': 'cut'}),
     ('undo', {}),
     ('add_frustum', {'from': [50, 10, -5], 'to': [50, 10, 25], 'r1': 15, 'r2': 15, 'segments': 24, 'operation': 'add'}),
     ('add_frustum', {'from': [-10, 10, 10], 'to': [-5, 10, 10], 'r1': 3, 'r2': 3, 'segments': 12, 'operation': 'cut'}),  # ошибка: мимо
     ('get_state', {}), ('get_history', {})],
    # открытие файлов: свой проект с историей, замерами и краской — обратно
    # через open_project и import_3mf (правка шага после открытия, отмены нет),
    # чужой 3MF — только сетка (отмены после импорта нет: новый документ),
    # ошибки путей
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('add_hole', {'point': [20, 20, 40], 'diameter': 10, 'depth': 12}),
     ('draw_line', {'from': [0, 0, 20], 'to': [0, 40, 20]}),
     ('add_measurement', {'a': [0, 0, 0], 'b': [40, 40, 40]}),
     ('paint_face', {'point': [20, 0, 20], 'filament': 3}),
     ('save_file', {'format': 'zcad', 'name': 'parity_open'}),
     ('save_file', {'format': '3mf', 'name': 'parity_open'}),
     ('new_shape', {'shape': 'sphere', 'size': 30}),
     ('open_project', {'path': 'parity_open.zcad'}),
     ('get_history', {}), ('get_measurements', {}), ('get_paints', {}),
     ('undo', {}),                                                                              # ошибка: отмены нет
     ('edit_step', {'index': 1, 'args': {'diameter': 6}}),
     ('get_state', {}),
     ('new_shape', {'shape': 'cylinder', 'size': 20, 'height': 10}),
     ('import_3mf', {'path': 'parity_open.3mf'}),
     ('get_history', {}), ('get_paints', {}),
     ('import_3mf', {'path': 'parity_foreign.3mf'}),
     ('get_history', {}), ('get_measurements', {}),
     ('add_hole', {'point': [21.2345, 21.6667, 11.667], 'diameter': 4, 'depth': 3}),
     ('undo', {}), ('undo', {}),                                                                 # вторая — ошибка: импорт обнулил стек
     ('get_state', {}),
     ('open_project', {'path': 'no_such_file.zcad'}),                                            # ошибка
     ('open_project', {'path': 'parity_open.3mf'}),                                              # ошибка
     ('import_3mf', {'path': 'parity_open.zcad'}),                                               # ошибка
     ('clear_measurements', {}),  # замер проекта перешёл бы в прогон сервера (new_shape их не трогает)
     ('get_state', {}), ('get_history', {})],
    # покраска и скругления едут вместе с телом: перенос копией, зеркало,
    # поворот, неравномерный масштаб (скругление уже не цилиндр — пропадает),
    # равномерный (радиус растёт)
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('bevel_edges', {'points': [[20, 0, 40]], 'size': 3, 'segments': 4}),
     ('paint_face', {'point': [20, 1.3654953, 39.4465779], 'normal': [0, -0.5555702, 0.8314696], 'filament': 5}),
     ('paint_face', {'point': [20, 20, 40], 'filament': 6}),
     ('paint_face', {'point': [0, 20, 20], 'filament': 3}),
     ('transform_body', {'move': [60, 0, 0], 'copies': 1}),
     ('get_paints', {}),
     ('mirror_body', {'body_point': [80, 20, 40], 'plane_point': [0, -10, 0], 'plane_normal': [0, 1, 0], 'mode': 'join'}),
     ('get_paints', {}),
     ('transform_body', {'body_point': [20, 20, 40], 'rotate': {'axis': [0, 0, 1], 'angle': 90}}),
     ('get_paints', {}),
     ('transform_body', {'body_point': [80, 20, 40], 'scale': [1, 1, 1.5]}),
     ('transform_body', {'body_point': [80, -40, 40], 'scale': 0.5}),
     ('get_paints', {}),
     ('undo', {}),
     ('get_paints', {}),
     ('export_3mf', {'name': 'parity_paint_move'}),
     ('get_state', {}), ('get_history', {})],
    # покраска тела целиком (body: true): грань поверх тела, филамент 1 на
    # грани тела, тело едет с переносом и выдавливанием; снятие тела снимает
    # и грани на нём; текст с глубиной 0.84 (не округляется до 0.8)
    [('new_shape', {'shape': 'cube', 'size': 20}),
     ('transform_body', {'move': [40, 0, 0], 'copies': 1}),
     ('paint_face', {'point': [50, 10, 20], 'normal': [0, 0, 1], 'filament': 4, 'body': True}),
     ('paint_face', {'point': [50, 10, 20], 'normal': [0, 0, 1], 'filament': 2}),
     ('paint_face', {'point': [50, 10, 0], 'normal': [0, 0, -1], 'filament': 1}),
     ('paint_face', {'point': [10, 10, 20], 'filament': 1}),
     ('get_paints', {}),
     ('extrude_face', {'point': [50, 10, 20], 'normal': [0, 0, 1], 'distance': 5}),
     ('transform_body', {'body_point': [50, 10, 25], 'move': [0, 30, 0]}),
     ('get_paints', {}),
     ('export_3mf', {'name': 'parity_paint_body'}),
     ('undo', {}), ('get_paints', {}),
     ('add_text', {'text': 'HI', 'center': [10, 10, 20], 'normal': [0, 0, 1], 'height': 8, 'depth': -0.84}),
     ('paint_face', {'faces': [{'point': [10, 10, 0]}, {'point': [50, 10, 0]}], 'filament': 6, 'body': True}),
     ('get_paints', {}),
     ('paint_face', {'point': [10, 10, 0], 'filament': 1, 'body': True}),
     ('export_3mf', {'name': 'parity_paint_body2'}),
     ('get_state', {}), ('get_history', {})],
    # многодетальный 3MF: касающийся объект — отдельная деталь (своя сетка и
    # филамент), красится только целиком, уходит в 3MF своим объектом, в STL —
    # вместе; K кладёт детали вместе с телом; свой 3MF открывается с деталями
    [('new_shape', {'shape': 'cube', 'size': 10}),
     ('import_3mf', {'path': 'parity_touching.3mf'}),
     ('paint_face', {'point': [23, 10, 20], 'filament': 4}),                                   # ошибка: деталь — только целиком
     ('paint_face', {'point': [23, 10, 20], 'filament': 4, 'body': True}),
     ('paint_face', {'faces': [{'point': [26, 10, 10]}, {'point': [70, 10, 20], 'normal': [0, 0, 1]}], 'filament': 2, 'body': True}),
     ('paint_face', {'point': [10, 10, 20], 'filament': 7}),
     ('get_state', {}), ('get_paints', {}),
     ('export_3mf', {'name': 'parity_touching_out'}),
     ('extrude_face', {'point': [10, 10, 20], 'normal': [0, 0, 1], 'distance': 3}),
     ('undo', {}), ('undo', {}),
     ('lay_flat', {'point': [0, 10, 10], 'normal': [-1, 0, 0]}),
     ('export_3mf', {'name': 'parity_touching_out2'}),
     ('import_3mf', {'path': 'parity_touching_out2.3mf'}),
     ('get_state', {}), ('get_history', {})],
    # запасной BSP: в модели открытая сетка (коробка без крышки) — точная
    # булева не берёт ничего. Карман и подъём на цилиндре рядом, вдавленный
    # текст на стенке коробки и на цилиндре, фаска дна коробки; выдавливание
    # стенки коробки BSP ломает — откат с ошибкой
    [('new_shape', {'shape': 'cube', 'size': 10}),
     ('import_3mf', {'path': 'parity_open_box.3mf'}),
     ('extrude_face', {'point': [40, 20, 20], 'distance': -5}),                                # ошибка: BSP ломает
     ('add_frustum', {'from': [80, 20, 0], 'to': [80, 20, 20], 'r1': 10, 'r2': 10, 'segments': 24, 'operation': 'add'}),
     ('extrude_face', {'point': [80, 20, 20], 'distance': -3}),
     ('extrude_face', {'point': [80, 20, 17], 'distance': 6}),
     ('add_text', {'text': 'AB', 'center': [20, 0, 20], 'normal': [0, -1, 0], 'height': 8, 'depth': -1}),
     ('add_text', {'text': 'C', 'center': [80, 20, 23], 'normal': [0, 0, 1], 'height': 6, 'depth': -0.6}),
     ('bevel_edges', {'points': [[20, 0, 0]], 'size': 2, 'segments': 3}),
     ('undo', {}),
     ('save_file', {'format': 'step', 'name': 'parity_open'}),                                  # ошибка: не замкнуто
     ('get_state', {}), ('get_history', {})],
    # экспорт GLB, OBJ, STEP и имена деталей (узлы GLB): куб и цилиндр рядом,
    # скругление, капот, колесо, хотспот, ошибки имени и точки
    [('open_project', {'path': 'parity_clean.zcad'}),
     ('new_shape', {'shape': 'cube', 'size': 40}),
     ('bevel_edges', {'points': [[20, 0, 40]], 'size': 3, 'segments': 4}),
     ('add_frustum', {'from': [70, 20, 0], 'to': [70, 20, 12.5], 'r1': 12, 'r2': 12, 'segments': 32, 'operation': 'add'}),
     ('export_glb', {}),
     ('name_part', {'name': 'hood', 'point': [20, 20, 41]}),
     ('name_part', {'name': 'wheel-fl', 'point': [70, 20, 13]}),
     ('name_part', {'name': 'hotspot-engine', 'point': [20.123, 20, 55.5]}),
     ('name_part', {'name': 'hood', 'point': [5, 5, 40]}),
     ('name_part', {'name': 'spoiler', 'point': [20, 20, 41]}),                               # ошибка: имя
     ('name_part', {'name': 'roof', 'point': [20, 20, 90]}),                                   # ошибка: далеко
     ('export_glb', {'name': 'parity_car'}),
     ('save_file', {'format': 'glb', 'name': 'parity_car'}),
     ('save_file', {'format': 'obj', 'name': 'parity_car'}),
     ('save_file', {'format': 'step', 'name': 'parity_car'}),
     ('save_file', {'format': '.STEP'}),
     ('save_file', {'format': 'dxf'}),                                                         # ошибка
     ('new_shape', {'shape': 'sphere', 'size': 30}),   # имена деталей новую форму не переживают
     ('name_part', {'name': 'hood', 'point': [15, 15, 30]}),     # в списке только 'hood'
     ('get_state', {}), ('get_history', {})],
    # STEP с точными поверхностями: отверстие с зенковкой, фаска, наклон тела,
    # шар, гравировка — файлы байт в байт (core/src/step.rs в обеих сборках)
    [('open_project', {'path': 'parity_clean.zcad'}),
     ('new_shape', {'shape': 'cube', 'size': 40}),
     ('add_hole', {'point': [20, 20, 40], 'diameter': 8, 'through': True}),
     ('save_file', {'format': 'step', 'name': "parity_step_hole"}),
     ('bevel_edges', {'points': [[20, 0, 40]], 'size': 3, 'segments': 8}),
     ('add_frustum', {'from': [20, 20, 36], 'to': [20, 20, 41], 'r1': 4, 'r2': 9, 'segments': 48, 'operation': 'cut'}),
     ('save_file', {'format': 'step', 'name': 'parity_step_cone'}),
     ('add_text', {'text': 'AB', 'center': [20, 0, 20], 'normal': [0, -1, 0], 'height': 8, 'depth': -1}),
     ('save_file', {'format': 'step', 'name': 'parity_step_text'}),
     ('transform_body', {'rotate': {'axis': [1, 0, 0], 'angle': 33}}),
     ('save_file', {'format': 'step', 'name': 'parity_step_tilt'}),
     ('new_shape', {'shape': 'sphere', 'size': 30}),
     ('save_file', {'format': 'step', 'name': 'parity_step_ball'}),
     ('get_state', {})],
    # узоры на гранях куба: соты, рельеф сот (seed), вдавленный меандр, вихри
    # с поворотом, накатка; ошибки полосы и вида
    [
     ('new_shape', {"shape": "cube", "size": 40}),
     ('add_pattern', {"kind": "honeycomb", "center": [20, 20, 40], "normal": [0, 0, 1], "length": 30, "height": 20, "cell": 6, "line": 1, "depth": 0.6}),
     ('add_pattern', {"kind": "honeycomb_relief", "center": [40, 20, 20], "normal": [1, 0, 0], "length": 30, "height": 25, "cell": 8, "line": 1, "depth": 0.8, "seed": 7}),
     ('add_pattern', {"kind": "meander", "center": [20, 0, 20], "normal": [0, -1, 0], "length": 34, "height": 14, "cell": 1.5, "line": 0.8, "depth": -0.6}),
     ('add_pattern', {"kind": "symbol", "symbol": "swirl", "spin": "random", "center": [0, 20, 20], "normal": [-1, 0, 0], "length": 30, "height": 30, "cell": 9, "line": 0.8, "depth": 0.5}),
     ('add_pattern', {"kind": "knurl", "center": [20, 40, 20], "normal": [0, 1, 0], "length": 30, "height": 20, "cell": 3, "depth": 0.5}),
     ('add_pattern', {"kind": "honeycomb", "center": [20, 20, 40], "normal": [0, 0, 1], "length": 1, "height": 20, "cell": 6, "line": 1, "depth": 0.6}),
     ('add_pattern', {"kind": "zigzag", "center": [20, 20, 40], "normal": [0, 0, 1], "length": 30, "height": 20, "cell": 6, "line": 1, "depth": 0.6}),
     ('get_state', {}),
     ('get_history', {})],
    # узоры на цилиндре: прямая накатка обёрткой, кольцо сот без шва,
    # трискель проекцией на торец с отверстием (onto_point, обход дыры), соты
    # ячейками с поворотом; ошибки: длиннее окружности, кольцо без wrap
    [
     ('new_shape', {"shape": "cylinder", "size": 40, "height": 30}),
     ('add_pattern', {"kind": "knurl", "style": "straight", "angle": 20, "center": [40, 20, 8], "normal": [1, 0, 0], "wrap": {"axis_point": [20, 20, 0]}, "length": 40, "height": 10, "cell": 3, "depth": 0.5}),
     ('add_pattern', {"kind": "honeycomb", "ring": True, "center": [40, 20, 22], "normal": [1, 0, 0], "wrap": {"axis_point": [20, 20, 0], "axis": [0, 0, 1]}, "height": 10, "cell": 5, "line": 0.8, "depth": -0.5}),
     ('add_hole', {"point": [20, 20, 30], "diameter": 8, "depth": 10}),
     ('add_pattern', {"kind": "triskele", "turns": 1.5, "center": [20, 20, 40], "normal": [0, 0, 1], "project": True, "onto_point": [30, 20, 30], "skip_missing": True, "length": 30, "height": 30, "cell": 10, "line": 0.8, "depth": -0.4}),
     ('add_pattern', {"kind": "honeycomb", "fill": "cells", "center": [20, 8, 40], "normal": [0, 0, 1], "project": True, "rotate": 15, "length": 26, "height": 8, "cell": 4, "line": 0.8, "depth": 0.4}),
     ('add_pattern', {"kind": "honeycomb", "center": [40, 20, 15], "normal": [1, 0, 0], "wrap": {"axis_point": [20, 20, 0]}, "length": 200, "height": 10, "cell": 5, "line": 0.8, "depth": 0.5}),
     ('add_pattern', {"kind": "honeycomb", "ring": True, "center": [40, 20, 15], "normal": [1, 0, 0], "height": 10, "cell": 5, "line": 0.8, "depth": 0.5}),
     ('get_state', {}),
     ('get_history', {}),
    ],
    # текстура по поверхности: все шесть процедурных текстур, проекции
    # triplanar / cubic / planar, область под точкой, маска низа, поворот,
    # сдвиг, инверсия, симметрия, без перехода; ошибки
    [
     ('new_shape', {"shape": "cube", "size": 30}),
     ('texture_surface', {"texture": "voronoi", "depth": 0.4, "resolution": 1.2, "size": 5}),
     ('undo', {}),
     ('texture_surface', {"texture": "noise", "depth": -0.3, "resolution": 1.5, "projection": "cubic", "seed": 3, "mask_bottom_deg": 30}),
     ('undo', {}),
     ('texture_surface', {"texture": "hex", "depth": 0.5, "resolution": 1, "point": [15, 15, 30], "rotation": 20, "offset_u": 0.3, "transition": 2}),
     ('texture_surface', {"texture": "brick", "depth": -0.4, "resolution": 1.5, "projection": "planar_xz", "point": [15, 0, 15], "size_u": 8, "size_v": 4, "invert": True}),
     ('texture_surface', {"texture": "knurl", "depth": 0.3, "resolution": 1.5, "projection": "planar_yz", "point": [30, 15, 15], "symmetric": True, "transition": 0}),
     ('texture_surface', {"texture": "wood", "depth": 0.3, "resolution": 2, "point": [0, 15, 15], "seed": 5}),
     ('texture_surface', {"texture": "marble", "depth": 0.3}),
     ('texture_surface', {"texture": "noise", "depth": 0}),
     ('texture_surface', {"texture": "noise", "depth": 0.3, "resolution": 0.05}),
     ('texture_surface', {"texture": "noise", "depth": 0.3, "mask_bottom_deg": 180}),
     ('texture_surface', {"texture": "noise", "depth": 0.3, "resolution": 0.2, "max_triangles": 1000}),
     ('get_history', {})],
    # текстура на цилиндре (cylindrical, маски верха и низа) и шаре (spherical)
    [
     ('new_shape', {"shape": "cylinder", "size": 30, "height": 20}),
     ('texture_surface', {"texture": "knurl", "depth": 0.4, "resolution": 1, "projection": "cylindrical", "mask_top_deg": 45, "mask_bottom_deg": 45, "size": 4}),
     ('new_shape', {"shape": "sphere", "size": 30}),
     ('texture_surface', {"texture": "voronoi", "depth": -0.5, "resolution": 1.5, "projection": "spherical", "size": 6, "seed": 2}),
     ('get_state', {}),
     ('get_history', {})],
    # импорт сетки, у которой округление до 0.001 сплющило крышку на ребре:
    # Т-стык залечен, тело замкнуто; потом вырез поперёк того ребра
    [('import_3mf', {'path': 'parity_sliver.3mf'}),
     ('get_state', {}),
     ('add_frustum', {'from': [20, -5, 40], 'to': [20, 5, 40], 'r1': 6, 'r2': 6, 'segments': 24, 'operation': 'cut'}),
     ('get_state', {}),
     ('get_history', {})],
    # стенки сквозного выреза и кармана над воздухом шире на 0.01 мм
    # (patchAirWiden): цилиндр с конусом сбоку — вырез всего верха; куб —
    # карман целой грани
    [('new_shape', {'shape': 'cylinder', 'size': 40}),
     ('add_frustum', {'from': [35.6272, 24.8517, 2.9498], 'to': [42.4448, 27.1657, 2.9498], 'r1': 4.1, 'r2': 1.1, 'segments': 24, 'operation': 'add'}),
     ('cut_through', {'point': [30.0158, 21.1823, 40], 'normal': [0, 0, 1]}),
     ('get_state', {}),
     ('new_shape', {'shape': 'cube', 'size': 40}),
     ('extrude_face', {'point': [22.6, 0, 22.58], 'normal': [0, -1, 0], 'distance': -3.89}),
     ('get_state', {})],
    # этап 4, фаза 1: круглые грани записями — get_state (round_faces) и
    # покраска всей круглой грани (бок цилиндра, стенка отверстия с зенковкой)
    [('new_shape', {'shape': 'cube', 'size': 40}),
     ('add_hole', {'point': [10, 10, 40], 'normal': [0, 0, 1], 'diameter': 5, 'depth': 8}),
     ('add_hole', {'point': [30, 10, 40], 'normal': [0, 0, 1], 'type': 'countersink', 'diameter': 3.4, 'head_diameter': 6, 'through': True}),
     ('add_hole', {'point': [30, 30, 40], 'normal': [0, 0, 1], 'type': 'counterbore', 'diameter': 4.5, 'head_diameter': 8, 'head_depth': 4, 'depth': 12, 'tip': True}),
     ('add_frustum', {'from': [10, 30, 40], 'to': [10, 30, 50], 'r1': 6, 'r2': 3, 'operation': 'join'}),
     ('add_revolve', {'base': [20, 20, 0], 'axis': [0, 1, 0], 'profile': [[0, -5], [3, -5], [3, 2], [1.5, 6], [0, 6]], 'segments': 32, 'operation': 'cut'}),
     ('get_state', {}),
     ('paint_face', {'point': [28.4637, 9.317, 12.9], 'normal': [0.8906, 0.4547, 0], 'filament': 2}),
     ('new_shape', {'shape': 'cylinder', 'size': 30}),
     ('paint_face', {'point': [30, 15, 20], 'normal': [1, 0, 0], 'filament': 3}),
     ('get_state', {}),
     ('new_shape', {'shape': 'sphere', 'size': 30}),
     ('get_state', {})],
    # сварка щели (заход 55): копия ложится гранью в 8 мкм над ступенькой
    # оригинала; копия сдвигается на щель и объединяется заново — вкладка и
    # документ обязаны выбрать один сдвиг и одну сетку
    [('import_3mf', {'path': 'tests/fixtures/bench_final.3mf'}),
     ('add_frustum', {'from': [-1.6, 219.7041, 35.8837], 'to': [5.6, 219.7041, 35.8837], 'r1': 3.4, 'r2': 1.2, 'segments': 24, 'operation': 'add'}),
     ('transform_body', {'move': [-0.08, -4.47, 1.28], 'copies': 1}),
     ('get_state', {})],
    # блок встык в свой карман (заход 59): boolmesh добавил загибов — ядро
    # досчитывает точным движком; вкладка (wasm) и документ — одна сетка
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('edit_step', {'index': 1, 'args': {'filament': 2}}),
     ('get_state', {})],
    # плёнка у копии: дополнительные направления сдвига (JOIN_EXTRA)
    [('import_3mf', {'path': 'tests/fixtures/bench_plate.3mf'}),
     ('mirror_body', {'plane_point': [10.143, 112.6926, 0.8013], 'plane_normal': [1, 0, 0], 'mode': 'join'}),
     ('pattern_body', {'axis_point': [2.3507, 61.6647, 0.0], 'axis': [0.0, 0.0, -1.0], 'count': 5, 'angle': 150}),
     ('get_state', {})],
    # целое тело без сетки 0.001 после зеркала
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('cut_plane', {'point': [61.3885, 80.9781, 2.0], 'normal': [0, 1, 0]}),
     ('pattern_body', {'axis_point': [107.1, 37.15, 32.5884], 'axis': [0, 0, 1], 'count': 4, 'angle': 90}),
     ('mirror_body', {'plane_point': [85.2334, 10.4959, 27.9283], 'plane_normal': [0.5, -0.866, 0.0], 'mode': 'join'}),
     ('get_state', {})],
    [('import_3mf', {'path': 'tests/fixtures/bench_plate.3mf'}),
     ('extrude_face', {'point': [1.5411, 8.4487, 0.6], 'normal': [0.0, 0.0, 1.0], 'distance': 5.61}),
     ('pattern_body', {'axis_point': [22.8791, 64.799, 0.0], 'axis': [0, 1, 0], 'count': 4, 'angle': 90}),
     ('mirror_body', {'plane_point': [14.3634, 139.2543, 12.0752], 'plane_normal': [0, 1, 0], 'mode': 'join'}),
     ('get_state', {})],
    # оболочка, у которой карман ушёл за дно полости: отказ; тоньше — проходит
    [('new_shape', {'shape': 'pyramid', 'size': 40}),
     ('add_hole', {'point': [16.3914, 2.5052, 5.0104], 'normal': [0.0, -0.8944, 0.4472], 'diameter': 4.2, 'depth': 5.4}),
     ('shell_body', {'thickness': 0.9}),
     ('shell_body', {'thickness': 0.3}),
     ('get_state', {})],
    # поворот на 90° полки из четырёх копий: вершины в доле микрона и щепка
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('pattern_body', {'axis_point': [56.7741, 19.7872, 65.5947], 'axis': [0, 1, 0], 'count': 4, 'angle': 360}),
     ('transform_body', {'rotate': {'axis': [1, 0, 0], 'angle': 180}}),
     ('transform_body', {'rotate': {'axis': [0, 0, 1], 'angle': 90}}),
     ('get_state', {})],
    # перенос копией: щель снимает сдвиг, соединять заново незачем
    [('new_shape', {'shape': 'gear'}),
     ('shell_body', {'thickness': 1.4, 'open_faces': [{'point': [-3.4059, 61.6312, 11.0], 'normal': [0.0, 0.0, 1.0]}]}),
     ('transform_body', {'rotate': {'axis': [0, 0, 1], 'angle': 30}}),
     ('transform_body', {'rotate': {'axis': [0, 1, 0], 'angle': 30}}),
     ('mirror_body', {'plane_point': [-34.8776, 22.4326, 19.286], 'plane_normal': [0, 1, 0], 'mode': 'join'}),
     ('transform_body', {'move': [-1.1, 0.51, 2.7], 'copies': 1}),
     ('get_state', {})],
    # перенос копией полки: сдвиг не помогает, тело соединяется заново
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('transform_body', {'move': [3.0, 2.6, -0.61], 'copies': 1}),
     ('cut_plane', {'point': [110.1, 146.2119, 14.1296], 'normal': [1, 0, 0]}),
     ('cut_plane', {'point': [2.0, 152.0043, 50.5863], 'normal': [0, -1, 0]}),
     ('mirror_body', {'plane_point': [27.1122, 227.0, 58.899], 'plane_normal': [1, 0, 0], 'mode': 'join'}),
     ('transform_body', {'move': [-0.34, 2.55, 4.95], 'copies': 1}),
     ('get_state', {})],
    # сдвиг ребра выворачивал треугольник, массив рвался (bracket --wide 30900017)
    [
        ('new_shape', {"shape": "cube", "size": 40}),
        ('loft_profiles', {"profile_a": [[8, -1, 8], [41, -1, 8], [41, 41, 8], [8, 41, 8]], "profile_b": [[8, -1, 41], [41, -1, 41], [41, 41, 41], [8, 41, 41]], "operation": "cut"}),
        ('add_hole', {"point": [24, 12, 8], "normal": [0, 0, 1], "diameter": 5, "depth": 8}),
        ('add_hole', {"point": [24, 28, 8], "normal": [0, 0, 1], "diameter": 5, "depth": 8}),
        ('bevel_edges', {"points": [[8, 20, 8]], "size": 3, "segments": 6}),
        ('pattern_body', {"axis_point": [12.6295, 19.6334, 8.0], "axis": [0, 1, 0], "count": 3, "angle": 360}),
        ('move_edge', {"point": [21.867, 4.2745, 8.0], "distance": 0.69, "end": "straight"}),
        ('pattern_body', {"axis_point": [34.0343, 7.5409, 10.2255], "axis": [0, 1, 0], "count": 4, "angle": 90}),
    ],
    # перенос копией: целое тело без сетки лучше рваного (shelf --wide 30600017)
    [
        ('import_3mf', {"path": "tests/fixtures/bench_shelf.3mf"}),
        ('loft_profiles', {"profile_a": [[28.4643, 154.3051, 1.5], [28.4643, 161.2489, 1.5], [21.5205, 161.2489, 1.5], [21.5205, 154.3051, 1.5]], "profile_b": [[28.9215, 153.8479, 6.0826], [28.9215, 161.7061, 6.0826], [21.0633, 161.7061, 6.0826], [21.0633, 153.8479, 6.0826]], "operation": "join"}),
        ('pattern_body', {"axis_point": [75.3524, 247.0, 15.7404], "axis": [0.0, 1.0, 0.0], "count": 5, "angle": 150}),
        ('mirror_body', {"plane_point": [80.1347, 121.9195, 34.3675], "plane_normal": [1, 0, 0], "mode": "flip"}),
        ('mirror_body', {"plane_point": [136.8968, 188.0391, 71.7782], "plane_normal": [0, 1, 0], "mode": "join"}),
        ('transform_body', {"move": [0.95, 1.64, 0.8], "copies": 1}),
        ('transform_body', {'rotate': {'axis': [0, 0, 1], 'angle': 90}}),
        ('get_state', {}),
    ],
    # фаска 850 рёбер пачками (plate --wide 33300000)
    [
        ('import_3mf', {"path": "tests/fixtures/bench_plate.3mf"}),
        ('bevel_edges', {"edges": "all", "size": 0.1, "segments": 3}),
        ('get_state', {}),
    ],
    # массив полого цилиндра из копий: лечилка не вправе менять объём
    # (cylinder --wide 51100002)
    [
        ('new_shape', {"shape": "cylinder", "size": 40}),
        ('shell_body', {"thickness": 1.5}),
        ('pattern_body', {"axis_point": [15.5716, 37.9383, 6.7239], "axis": [0, 1, 0], "count": 5, "angle": 360}),
        ('pattern_body', {"axis_point": [15.4189, 25.596, -9.9858], "axis": [0, 1, 0], "count": 5, "angle": 90}),
        ('get_state', {}),
    ],
    # сдвиг ребра сквозь чужую стенку — отказ (cylinder --wide 50200009)
    [
        ('new_shape', {"shape": "cylinder", "size": 40}),
        ('mirror_body', {"plane_point": [3.6992, 8.4739, 38.3988], "plane_normal": [-0.8315, -0.5556, 0.0], "mode": "join"}),
        ('move_edge', {"point": [-6.772, -21.0735, 40.0], "distance": 1.91, "end": "straight"}),
        ('get_state', {}),
        ('pattern_body', {"axis_point": [12.5149, 38.5348, 9.1633], "axis": [-0.3214, 0.9469, 0.0], "count": 5, "angle": 150}),
        ('get_state', {}),
    ],
    # укладка на грань рвала тело поворотом (ring, gear, shelf, cube --wide)
    [
        ('new_shape', {'shape': 'cylinder', 'size': 40, 'height': 15}),
        ('add_hole', {'point': [20, 20, 15], 'normal': [0, 0, 1], 'diameter': 24, 'depth': 15}),
        ('bevel_outline', {'point': [4, 20, 15], 'normal': [0, 0, 1], 'size': 1, 'segments': 3, 'outlines': 'all'}),
        ('lay_flat', {'point': [13.5474, 8.7336, 0.0], 'normal': [0.0, 0.0, -1.0]}),
        ('mirror_body', {'plane_point': [1.9004, 11.5798, 9.2045], 'plane_normal': [0, 0, 1], 'mode': 'join'}),
        ('lay_flat', {'point': [29.5902, 27.1456, 9.4106], 'normal': [-0.8193, -0.5734, 0.0]}),
        ('get_state', {}),
    ],
    [
        ('new_shape', {'shape': 'gear'}),
        ('lay_flat', {'point': [-46.7049, -52.1369, 2.3396], 'normal': [-0.6561, -0.7547, 0.0]}),
        ('extrude_face', {'point': [34.1873, -22.431, 48.67], 'normal': [0.6561, 0.7547, -0.0], 'distance': 3.57}),
        ('pattern_body', {'axis_point': [-8.7073, 0.2815, 26.897], 'axis': [-0.6561, -0.7547, -0.0], 'count': 4, 'angle': 360}),
        ('bevel_outline', {'point': [12.0444, -17.7602, 25.0042], 'normal': [-0.6561, -0.7546, 0.0], 'size': 0.79, 'segments': 3}),
        ('lay_flat', {'point': [-9.6679, 20.4632, -30.5141], 'normal': [0.6561, 0.7547, 0.0]}),
        ('get_state', {}),
    ],
    [
        ('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
        ('shell_body', {'thickness': 1.4}),
        ('mirror_body', {'plane_point': [0.0, 47.7003, 56.0871], 'plane_normal': [0, 0, 1], 'mode': 'join'}),
        ('lay_flat', {'point': [3.2262, 199.6244, 2.7738], 'normal': [0.7071, 0.0, 0.7071]}),
        ('get_state', {}),
    ],
    [
        ('new_shape', {'shape': 'cube', 'size': 40}),
        ('add_text', {'text': 'ZC', 'center': [39.5104, 1.3492, 40.0], 'normal': [0.0, 0.0, 1.0], 'height': 4.0, 'depth': 0.51}),
        ('pattern_body', {'axis_point': [34.9431, 0.0, 29.9501], 'axis': [0, 1, 0], 'count': 2, 'angle': 150}),
        ('bevel_outline', {'point': [2.8157, 0.0, 7.9417], 'normal': [0.0, -1.0, 0.0], 'size': 0.36, 'segments': 1}),
        ('lay_flat', {'point': [53.6509, 38.3018, 67.4338], 'normal': [0.866, -0.0, 0.5]}),
        ('get_state', {}),
    ],
    # выдавливание сквозь соседа и копия гранью к грани (pyramid --wide)
    [
        ('new_shape', {'shape': 'pyramid', 'size': 40}),
        ('add_hole', {'point': [37.374, 32.1074, 5.2521], 'normal': [0.8944, -0.0, 0.4472], 'diameter': 5.3, 'depth': 2.7}),
        ('bevel_edges', {'edges': 'along_x', 'size': 1.06, 'segments': 1}),
        ('extrude_face', {'point': [18.1899, 7.06, 14.12], 'normal': [0.0, -0.8944, 0.4472], 'distance': -5.23}),
        ('revolve_profile', {'profile': [[14.992, 19.8796, 27.748], [14.992, 21.6082, 27.748], [12.3753, 21.6082, 29.0563], [12.3753, 19.8796, 29.0563]], 'axis_point': [14.0976, 18.686, 28.1952], 'axis_direction': [-0.8944, 0.0, 0.4472], 'segments': 32, 'operation': 'join'}),
        ('pattern_body', {'axis_point': [15.8691, 24.2558, 0.0], 'axis': [0.0, 0.0, -1.0], 'count': 5, 'angle': 150}),
        ('get_state', {}),
    ],
    [
        ('new_shape', {'shape': 'pyramid', 'size': 40}),
        ('lay_flat', {'point': [12.4995, 18.6573, 24.9989], 'normal': [-0.8944, 0.0, 0.4472]}),
        ('undo', {}),
        ('cut_through', {'point': [22.1857, 39.1882, 1.6237], 'normal': [0.0, 0.8944, 0.4472]}),
        ('extrude_face', {'point': [5.9164, 12.5398, 1.0883], 'normal': [0.9129, 0.1826, -0.3651], 'distance': 4.03}),
        ('pattern_body', {'axis_point': [19.2434, 22.8529, 28.6081], 'axis': [0.9129, 0.1826, -0.3651], 'count': 5, 'angle': 90}),
        ('get_state', {}),
    ],
    [
        ('new_shape', {'shape': 'pyramid', 'size': 40}),
        ('pattern_body', {'axis_point': [6.5609, 13.2409, 13.1219], 'axis': [0, 1, 0], 'count': 2, 'angle': 360}),
        ('add_text', {'text': 'OK', 'center': [-9.7515, 25.6686, -2.4188], 'normal': [0.0, 0.8944, -0.4472], 'height': 7.6, 'depth': 0.7}),
        ('transform_body', {'move': [0.41, 4.08, 2.75], 'copies': 1}),
        ('get_state', {}),
    ],
    [
        ('new_shape', {'shape': 'pyramid', 'size': 40}),
        ('shell_body', {'thickness': 1.3}),
        ('bevel_outline', {'point': [8.0748, 6.2685, 9.6308], 'normal': [0.0, 0.8944, -0.4472], 'size': 0.72, 'segments': 2, 'outlines': 'holes'}),
        ('cut_through', {'point': [8.816, 20.5537, 1.3], 'normal': [0.0, 0.0, 1.0]}),
        ('pattern_body', {'axis_point': [6.7241, 27.1807, 10.5419], 'axis': [0, 1, 0], 'count': 2, 'angle': 360}),
        ('mirror_body', {'plane_point': [31.1652, 3.3734, 3.8407], 'plane_normal': [0.0, 0.8944, -0.4472], 'mode': 'join'}),
        ('get_state', {}),
    ],
    # модель из утопленных друг в друга тел (шаг 5 их срезал): копия, массив,
    # зеркало берут её одним телом (unite_shells); --wide shelf 49800011, 41300009
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('delete_step', {'index': 5}),
     ('transform_body', {'move': [4.09, -4.83, 3.67], 'copies': 1})],
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('delete_step', {'index': 5}),
     ('mirror_body', {'plane_point': [109.3, 100, 20], 'plane_normal': [1, 0, 0], 'mode': 'join'})],
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('delete_step', {'index': 5}),
     ('pattern_body', {'axis_point': [62.1276, 159.2988, 0.0], 'axis': [0, 0, 1], 'count': 3, 'angle': 360})],
    # призма выдавливания у наклонной стенки: щель, второй заход; --wide shelf 69200006
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('add_hole', {'point': [105.6037, 222.0025, 2.5037], 'normal': [-0.7071, 0.0, 0.7071], 'diameter': 3.4, 'depth': 3.3}),
     ('cut_through', {'point': [67.125, 67.9468, 2.0], 'normal': [-0.0, 0.0, 1.0]}),
     ('extrude_face', {'point': [49.6962, 245.0, 52.6455], 'normal': [0.0, -1.0, 0.0], 'distance': 1.11}),
     ('bevel_edges', {'points': [[0.0, 36.0, 19.0]], 'size': 0.41, 'segments': 1}),
     ('transform_body', {'move': [0.61, -4.38, 2.35], 'copies': 1})],
    # копия массива гранью к своей грани: далёкие сдвиги; --wide gear 69400016
    [('new_shape', {'shape': 'gear'}),
     ('extrude_face', {'point': [-35.5402, 11.2718, 11.0], 'normal': [0.0, 0.0, 1.0], 'distance': 5.69}),
     ('transform_body', {'rotate': {'axis': [1, 0, 0], 'angle': 30}}),
     ('lay_flat', {'point': [18.3974, 5.9517, 2.1442], 'normal': [-0.0001, 0.5006, -0.8657]}),
     ('loft_profiles', {'profile_a': [[-27.4687, 63.864, 7.0866], [-27.4687, 63.8617, 4.0984], [-30.1765, 62.598, 4.0994], [-30.1765, 62.6003, 7.0876]], 'profile_b': [[-29.8024, 70.5731, 7.8036], [-29.8024, 70.5697, 3.3709], [-33.8192, 68.6951, 3.3724], [-33.8192, 68.6985, 7.8051]], 'operation': 'cut'}),
     ('pattern_body', {'axis_point': [53.5416, 25.2762, 16.7374], 'axis': [0, 1, 0], 'count': 2, 'angle': 360})],
    # вырез глубже тела и обратно: --wide grid 70400018
    [('new_shape', {'shape': 'cube', 'size': 20}),
     ('extrude_face', {'point': [10, 10, 20], 'normal': [0, 0, 1], 'distance': -5}),
     ('edit_step', {'index': 1, 'args': {'distance': -25}}),
     ('edit_step', {'index': 1, 'args': {'distance': -5}})],
    # загибы «бантиком» у стыка грань к грани на наклоне; --wide plate 67700013
    [('import_3mf', {'path': 'tests/fixtures/bench_plate.3mf'}),
     ('pattern_body', {'axis_point': [9.0602, 67.9357, 0.0], 'axis': [0, 0, 1], 'count': 2, 'angle': 360}),
     ('pattern_body', {'axis_point': [12.857, 190.5242, 9.2766], 'axis': [0, 1, 0], 'count': 5, 'angle': 150}),
     ('mirror_body', {'plane_point': [2.1451, 56.9995, 17.2751], 'plane_normal': [0, 1, 0], 'mode': 'join'})],
    # настоящая щель 9 мкм в теле: чистка с мелкой сваркой; --wide final 8090000000002
    [('import_3mf', {'path': 'tests/fixtures/bench_final.3mf'}),
     ('mirror_body', {'plane_point': [25.3703, 232.0256, 25.1], 'plane_normal': [0, 0, -1], 'mode': 'join'}),
     ('transform_body', {'rotate': {'axis': [0, 0, 1], 'angle': 30}}),
     ('transform_body', {'move': [-0.67, 0.62, -2.48], 'copies': 1})],
    # зеркальная копия встала стенкой на стенку с нахлёстом; --wide plate 8620000000018
    [('import_3mf', {'path': 'tests/fixtures/bench_plate.3mf'}),
     ('pattern_body', {'axis_point': [1.6487, 156.1519, 0.6], 'axis': [0, 1, 0], 'count': 5, 'angle': 150}),
     ('mirror_body', {'plane_point': [-14.7214, 103.0506, -8.1584], 'plane_normal': [0, 1, 0], 'mode': 'join'})],
    # веер игл тоньше микрона на плоской грани: поворот давал загибы; --wide shelf 9040000000010
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('pattern_body', {'axis_point': [47.9462, 76.133, 0.0], 'axis': [0, 1, 0], 'count': 3, 'angle': 360}),
     ('cut_plane', {'point': [2.0, 53.9003, 6.4458], 'normal': [0, -1, 0]}),
     ('pattern_body', {'axis_point': [49.8209, 67.6745, -3.247], 'axis': [0, 1, 0], 'count': 2, 'angle': 360}),
     ('lay_flat', {'point': [-6.8574, 174.3905, -9.8926], 'normal': [0.7071, 0.0, -0.7071]})],
    # кончик лезвия копии торчит из-под тела; --wide gear 8950000000019, final 8970000000008
    [('new_shape', {'shape': 'gear'}),
     ('pattern_body', {'axis_point': [14.5664, 26.8062, 0.0], 'axis': [0, 0, 1], 'count': 4, 'angle': 150}),
     ('move_edge', {'point': [-55.896, 42.1205, 11.0], 'distance': 1.36, 'end': 'face'}),
     ('extrude_face', {'point': [-21.2539, 73.2612, 0.0], 'normal': [0.0, 0.0, -1.0], 'distance': -2.78}),
     ('transform_body', {'move': [3.55, 1.81, 2.46], 'copies': 1})],
    [('import_3mf', {'path': 'tests/fixtures/bench_final.3mf'}),
     ('move_edge', {'point': [2.0, 79.0, 36.567], 'distance': -1.05, 'end': 'face'}),
     ('transform_body', {'move': [0.2, -3.37, 0.73], 'copies': 1})],
    # тяжёлое порванное зеркало: сдвиг плоскости раньше соединения заново; --wide shelf 8780000000001
    [('import_3mf', {'path': 'tests/fixtures/bench_shelf.3mf'}),
     ('mirror_body', {'plane_point': [89.1215, 247.0, 19.2224], 'plane_normal': [0.0, 1.0, 0.0], 'mode': 'join'}),
     ('transform_body', {'rotate': {'axis': [0, 1, 0], 'angle': 90}}),
     ('pattern_body', {'axis_point': [19.55, 137.2238, 64.6844], 'axis': [-1.0, 0.0, 0.0], 'count': 5, 'angle': 360}),
     ('mirror_body', {'plane_point': [65.0431, 305.7787, 87.55], 'plane_normal': [1, 0, 0], 'mode': 'join'})],
    # грань вытянута сквозь копию на теле в 115 тысяч треугольников; --wide final 8500000000006
    [('import_3mf', {'path': 'tests/fixtures/bench_final.3mf'}),
     ('transform_body', {'move': [2.64, 4.16, -2.67], 'copies': 1}),
     ('extrude_face', {'point': [7.3509, 161.6761, 0.0], 'normal': [0.0, 0.0, -1.0], 'distance': 1.88}),
     ('transform_body', {'move': [-3.88, -1.41, -1.75], 'copies': 1})],
    # веер игл нулевой высоты вдоль сгиба: поворот давал загиб; --wide cylinder 8360000000018
    [('new_shape', {'shape': 'cylinder', 'size': 40}),
     ('lay_flat', {'point': [32.596, 35.4981, 0.042], 'normal': [0.6593, 0.7518, 0.0]}),
     ('add_hole', {'point': [28.357, 35.4329, 39.5741], 'normal': [-0.0981, 0.0861, 0.9914], 'diameter': 2.4, 'depth': 5.5}),
     ('cut_through', {'point': [26.2574, 14.5205, 1.8009], 'normal': [0.2877, -0.2523, -0.9239]}),
     ('lay_flat', {'point': [9.108, 3.2426, 9.6348], 'normal': [0.6946, -0.6092, 0.3827]})],
    # зеркало: сдвиг плоскости раньше соединения заново; --wide final 8070000000006
    [('import_3mf', {'path': 'tests/fixtures/bench_final.3mf'}),
     ('add_hole', {'point': [1.0478, 41.9522, 68.0522], 'normal': [-0.7071, -0.7071, 0.0], 'diameter': 5.7, 'depth': 4.8}),
     ('mirror_body', {'plane_point': [88.8384, 119.6243, 1.2363], 'plane_normal': [0.866, -0.5, 0.0004], 'mode': 'join'})],
    # добавка в короткой шейке: торец веером, вывернутая диагональ; --wide pyramid 76000000
    [('new_shape', {'shape': 'pyramid', 'size': 40}),
     ('mirror_body', {'plane_point': [21.5794, 19.7255, 36.8411], 'plane_normal': [0, 0, 1], 'mode': 'join'}),
     ('bevel_edges', {'edges': 'along_x', 'size': 0.98, 'segments': 1}),
     ('pattern_body', {'axis_point': [35.7309, 36.6106, 65.1435], 'axis': [0, 0, 1], 'count': 3, 'angle': 90}),
     ('transform_body', {'move': [1.23, -1.63, -1.91], 'copies': 1}),
     ('edit_step', {'index': 2, 'args': {'size': 1.05}}),
     ('edit_step', {'index': 2, 'args': {'size': 1.05, 'segments': 5}})],
]

fails = 0
compared = 0
timeouts = 0
# сначала все цепочки во вкладке, потом все на сервере: документ пишет общий
# сеанс, и вкладка, подхватив его посреди своей цепочки, сбросила бы модель и
# стек отмены (так и было, пока прогоны чередовались)
outs = {False: [], True: []}
for headless in (False, True):
    if headless:
        # вкладка досылает свой сеанс с задержкой 0.6 с — документ подхватил бы
        # его посреди своей цепочки (для него это правка пользователя)
        time.sleep(3)
    # замеры живут поверх new_shape: оставшиеся от прошлой работы сбили бы
    # счёт удалённых в цепочке замеров
    if not headless:
        wait_tab_idle()
    call('clear_measurements', {}, headless)
    for k, chain in enumerate(CHAINS):
        seq0 = session_seq()
        rs = []
        for tool, args in chain:
            r = call(tool, args, headless)
            if not headless and slow_tab(r):
                # прежде такой шаг шёл в счёт расхождений («1 differ», а STL —
                # тот же: вкладка досчитала до выгрузки), а следующая команда
                # падала на «still running»
                print('chain %d: tab timeout on %s: %s' % (k, tool, r['error'][:200]))
                wait_tab_idle()
                r = {'tab_timeout': tool}
            if not headless and r.get('boolean') == 'manifold':
                sys.exit('the tab computes booleans with Manifold — run zc.boolEngine("boolmesh") in its console first')
            rs.append(tidy(tool, r))
        stl, _ = stl_of(headless, 'parity_%d_%s' % (k, 'srv' if headless else 'tab'))
        outs[headless].append((rs, stl, call('get_history', {}, headless), hard_of(headless, seq0)))
for k, chain in enumerate(CHAINS):
    (ra, sa, ha, ea), (rb, sb, hb, eb) = outs[False][k], outs[True][k]
    compared += 1
    if ea != eb:
        fails += 1
        print('chain %d: hard edges, sketches, surfs or paints differ:' % k, json.dumps(ea)[:300], json.dumps(eb)[:300])
        # первое различие в каждом списке — начало у них часто общее
        for name, la, lb in zip(('hard', 'sketches', 'surfs', 'paints'), ea, eb):
            if la != lb:
                i = next((i for i, (x, y) in enumerate(zip(la, lb)) if x != y), min(len(la), len(lb)))
                print('  %s: %d vs %d items, first difference at %d:\n    tab    %s\n    server %s' % (
                    name, len(la), len(lb), i, json.dumps(la[i:i + 2])[:400], json.dumps(lb[i:i + 2])[:400]))
    for i, (x, y) in enumerate(zip(ra, rb)):
        if 'tab_timeout' in x:
            timeouts += 1
            continue
        compared += 1
        if x != y:
            fails += 1
            print('chain %d step %d %s:\n  tab    %s\n  server %s' % (k, i, chain[i][0], json.dumps(x)[:400], json.dumps(y)[:400]))
    compared += 1
    if sa != sb:
        fails += 1
        print('chain %d: STL differs (%d vs %d bytes)' % (k, len(sa), len(sb)))
    compared += 1
    if ha != hb:
        fails += 1
        print('chain %d: history differs:\n  tab    %s\n  server %s' % (k, json.dumps(ha)[:600], json.dumps(hb)[:600]))
    print('chain %d: %d steps, STL %d bytes, %s, hard edges %d, sketches %d, surfs %d, paints %d' % (k, len(chain), len(sa), 'same' if sa == sb else 'DIFFERENT', len(ea[0]), len(ea[1]), len(ea[2]), len(ea[3])))
print('%d comparisons, %d differ' % (compared, fails) + (', %d tab timeouts (step not compared)' % timeouts if timeouts else ''))
sys.exit(1 if fails else 0)
