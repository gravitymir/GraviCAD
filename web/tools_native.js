// MCP-команды, которые считает сам сервер — без открытой вкладки, ядром на
// Rust (крейт core/, собран в сервер нативно). Работают с файлами сеток на
// диске (STL, 3MF, проект .zcad), модель в редакторе не трогают. Файл — чистые данные, как tools.js:
// сервер вшивает его (src/main.rs) и добавляет эти команды к tools/list,
// `python assets/gen_help.py` вносит их в HELP.md.
const ZC_NATIVE_TOOLS = [
  {
    "name": "batch",
    "brief": "Run several commands in one call, in order; stops at the first error and names the step.",
    "description": "Run several model commands in one call, in order — each step is the same as calling that command on its own and becomes its own history step. All commands are checked to exist before the first step runs. The first error stops the batch: the answer names the step and the error, steps before it stay in the model (undo takes them back one by one), the rest do not run. Steps are answered briefly (no triangle count, bounding box or zero defect counters); the last step in full. screenshot and batch can not be steps. Example: steps [{command: new_shape, args: {shape: cube, size: 30}}, {command: extrude_face, args: {face: top, distance: 5}}, {command: bevel_edges, args: {edges: vertical, size: 2}}].",
    "inputSchema": {
      "type": "object",
      "properties": {
        "steps": {"type": "array", "maxItems": 100, "description": "up to 100 steps, each {command, args}", "items": {"type": "object", "properties": {"command": {"type": "string", "description": "command name"}, "args": {"type": "object", "description": "its arguments, as for a single call"}}, "required": ["command"]}}
      },
      "required": ["steps"]
    }
  },
  {
    "name": "help",
    "brief": "Full description and all parameters of a command — descriptions in this list are short.",
    "description": "The full description of a command and of each of its parameters (tools/list carries short ones to keep the list small). Without command: the usual route and the list of commands with their short descriptions. Works with no browser tab.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "command": {"type": "string", "description": "command name, e.g. bevel_edges"}
      },
      "required": []
    }
  },
  {
    "name": "mesh_check",
    "brief": "Check a mesh file (STL/3MF/zcad) without the editor: counts, volume, defects.",
    "description": "Check a mesh file (STL, 3MF or a GraviCAD .zcad project) without opening the editor (works with no browser tab): triangle count, volume (mm³), bounding box, open edges and edges shared by three or more faces (both 0 = a closed solid a slicer accepts), inverted edges (two triangles walk the edge the same way: one side faces inwards; printable needs 0), folded edges. The file is a path or a name in exports/.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "path": {"type": "string", "description": "mesh file (.stl, .3mf, .zcad): absolute path or a name in exports/"}
      },
      "required": ["path"]
    }
  },
  {
    "name": "mesh_repair",
    "brief": "Repair a mesh file without the editor; writes the result to exports/.",
    "description": "Repair a mesh file (STL, 3MF or .zcad) without opening the editor (works with no browser tab): the same repair the editor runs after a boolean — turn inverted faces outwards, weld split points, close cracks and T-junctions, drop slivers, unfold folded pairs. Writes the result to exports/ (STL, or 3MF with format) and reports the state before and after. The model in the editor is not touched.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "path": {"type": "string", "description": "mesh file (.stl, .3mf, .zcad): absolute path or a name in exports/"},
        "name": {"type": "string", "description": "name of the result in exports/ (default: <file>_repaired)"},
        "format": {"type": "string", "enum": ["stl", "3mf"], "description": "file type of the result (default stl)"}
      },
      "required": ["path"]
    }
  },
  {
    "name": "mesh_boolean",
    "brief": "Union/subtract/intersect two mesh files without the editor; writes the result to exports/.",
    "description": "Boolean of two closed solids from files (STL, 3MF or .zcad) without opening the editor (works with no browser tab): union, subtract (a minus b) or intersect, followed by the editor's repair. Writes the result to exports/ (STL, or 3MF with format). The model in the editor is not touched.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "a": {"type": "string", "description": "first solid (.stl, .3mf, .zcad): absolute path or a name in exports/"},
        "b": {"type": "string", "description": "second solid (.stl, .3mf, .zcad): absolute path or a name in exports/"},
        "op": {"type": "string", "enum": ["union", "subtract", "intersect"], "description": "operation; subtract is a minus b"},
        "name": {"type": "string", "description": "name of the result in exports/ (default: <a>_<op>_<b>)"},
        "format": {"type": "string", "enum": ["stl", "3mf"], "description": "file type of the result (default stl)"}
      },
      "required": ["a", "b", "op"]
    }
  }
]
