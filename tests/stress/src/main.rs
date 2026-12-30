//! Стресс-прогон на Rust: то же, что tests/mcp/stress.py (там описание
//! проверок), с теми же зёрнами и тем же отчётом, но без Python и со своим
//! сервером:
//!
//!   cargo run --release --manifest-path tests/stress/Cargo.toml -- --wide --seed 21 --runs 6
//!
//! Без --url собирает zerocad, поднимает его на свободном порту во временной
//! папке и останавливает в конце, поэтому копии можно запускать рядом.
//! Код завершения: 0 — сбоев нет, 1 — есть сбои (SLOW тоже сбой), 2 — прогон
//! не состоялся (сервер, ключи, модель не собралась).
mod json;
mod ops;
mod pyrand;
mod server;

use json::J;
use ops::{Tri, round};
use pyrand::Rng;
use server::Server;
use std::time::Instant;

/// цепочка раздула сетку: дальше каждый шаг — минуты
const TOO_BIG: usize = 400000;
const HELP: &str = "stress [--wide] [--seed 1] [--first 0] [--runs 20] [--steps 3, с --wide 6] [--models a,b] [--ops a,b]
       [--report exports/stress_report.json] [--url http://127.0.0.1:9012/mcp [--tab]] [--server zerocad.exe]";

struct Args {
    wide: bool,
    tab: bool,
    seed: u64,
    first: u64,
    runs: u64,
    steps: usize,
    models: Vec<String>,
    ops: String,
    report: String,
    url: Option<String>,
    server: Option<String>,
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        wide: false,
        tab: false,
        seed: 1,
        first: 0,
        runs: 20,
        steps: 0,
        models: Vec::new(),
        ops: String::new(),
        report: "exports/stress_report.json".into(),
        url: None,
        server: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let (k, mut given) = match k.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (k, None),
        };
        match k.as_str() {
            "--wide" => a.wide = true,
            "--tab" => a.tab = true,
            "--help" | "-h" => {
                println!("{HELP}");
                std::process::exit(0);
            }
            _ => {
                let v = given.take().or_else(|| it.next()).ok_or_else(|| format!("{k}: нужно значение\n{HELP}"))?;
                let num = || v.parse::<u64>().map_err(|_| format!("{k}: нужно целое, а не {v}"));
                match k.as_str() {
                    "--seed" => a.seed = num()?,
                    "--first" => a.first = num()?,
                    "--runs" => a.runs = num()?,
                    "--steps" => a.steps = num()? as usize,
                    "--models" => a.models = v.split(',').map(String::from).collect(),
                    "--ops" => a.ops = v,
                    "--report" => a.report = v,
                    "--url" => a.url = Some(v),
                    "--server" => a.server = Some(v),
                    _ => return Err(format!("неизвестный ключ {k}\n{HELP}")),
                }
            }
        }
    }
    if a.steps == 0 {
        a.steps = if a.wide { 6 } else { 3 };
    }
    if a.models.is_empty() {
        a.models = ops::BASE.map(String::from).to_vec();
        if a.wide {
            a.models.push("final".into());
            a.models.extend(ops::WIDE.map(String::from));
        }
    }
    if let Some(m) = a.models.iter().find(|m| ops::model(m).is_none()) {
        return Err(format!("нет модели {m}"));
    }
    if ops::kinds(a.wide, &a.ops).is_empty() {
        return Err(format!("--ops {}: нет таких операций", a.ops));
    }
    if a.tab && a.url.is_none() {
        return Err("--tab: вкладка есть только у запущенного сервера, нужен --url".into());
    }
    Ok(a)
}

fn mesh_now(s: &Server) -> Result<Vec<Tri>, String> {
    let r = s.call("export_stl", &obj! {"name" => "stress_now"})?;
    // модель пустая (вырез убрал всё) — прогон закончен
    let Some(p) = r.ok().and_then(|r| r.get("path").and_then(J::s).map(String::from)) else { return Ok(Vec::new()) };
    let d = std::fs::read(s.dir.join(&p)).map_err(|e| format!("{p}: {e}"))?;
    let n = d.get(80..84).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).ok_or("STL короче заголовка")?;
    let t = d.get(84..84 + 50 * n).ok_or("STL оборван")?;
    Ok(t.chunks(50).map(|c| std::array::from_fn(|i| f32::from_le_bytes(c[12 + 4 * i..16 + 4 * i].try_into().unwrap()) as f64)).collect())
}

/// здоровье и отпечаток модели: треугольники, объём, круглые грани
struct State {
    h: [i64; 4],
    print: String,
}

fn state(s: &Server) -> Result<State, String> {
    // операция убрала всё тело — get_state отказывает («модели нет»); это
    // пустое состояние, а не срыв прогона (так же и в stress.py)
    let r = s.call("get_state", &obj! {})?.unwrap_or(obj! {});
    let n = |k: &str| r.get(k).and_then(J::f).unwrap_or(0.0) as i64;
    let or_null = |v: Option<&J>| v.cloned().unwrap_or(J::Null);
    let rf: Vec<J> = r
        .get("round_faces")
        .map_or(&[][..], J::arr)
        .iter()
        .map(|f| J::Arr(vec![or_null(f.get("kind")), or_null(f.get("hole")), or_null(f.get("diameter").or_else(|| f.get("diameter1"))), or_null(f.get("triangles"))]))
        .collect();
    let volume = match r.get("volume_mm3") {
        Some(J::Num(v)) => J::Num(round(*v, 2)),
        Some(v) => v.clone(),
        None => J::Int(0),
    };
    let h = ["open_edges", "nonmanifold_edges", "folded_edges", "thin_wedges"].map(n);
    Ok(State { h, print: J::Arr(vec![or_null(r.get("triangles")), volume, J::Arr(rf)]).dump(false) })
}

fn ok_steps(s: &Server) -> Result<Vec<J>, String> {
    let h = s.call("get_history", &obj! {})?.unwrap_or(obj! {});
    Ok(h.get("steps").map_or(&[][..], J::arr).iter().filter(|st| st.get("status").and_then(J::s) == Some("ok")).cloned().collect())
}

/// последний шаг истории с числом, которое можно поменять: правка и возврат
fn edit_args(s: &Server, rng: &mut Rng) -> Result<Option<(J, J)>, String> {
    for st in ok_steps(s)?.iter().rev() {
        let arg = |k: &str| st.get("args").and_then(|a| a.get(k)).filter(|v| v.f().is_some()).cloned();
        let keys: Vec<&str> = ["distance", "size", "diameter", "depth", "thickness", "r1", "r2", "height"].into_iter().filter(|k| arg(k).is_some()).collect();
        if keys.is_empty() {
            continue;
        }
        let k = rng.choice(&keys);
        let old = arg(k).unwrap();
        let new = round(old.f().unwrap() * rng.uniform(0.7, 1.3), 2);
        let i = st.get("index").cloned().ok_or("шаг без index")?;
        return Ok(Some((obj! {"index" => Raw(i.clone()), "args" => obj! {k => new}}, obj! {"index" => Raw(i), "args" => obj! {k => Raw(old)}})));
    }
    Ok(None)
}

/// готовое значение JSON внутри obj!
struct Raw(J);
impl From<Raw> for J {
    fn from(r: Raw) -> J {
        r.0
    }
}

/// случайный шаг истории, кроме первого (он и есть модель)
fn delete_args(s: &Server, rng: &mut Rng) -> Result<Option<J>, String> {
    let ok: Vec<J> = ok_steps(s)?.iter().filter_map(|st| st.get("index").cloned()).collect();
    Ok(if ok.len() > 1 { Some(obj! {"index" => Raw(rng.choice(&ok[1..]))}) } else { None })
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// собрать модель; Some(текст) — не собралась, прогон по чужой сетке не считаем
fn setup(s: &Server, m: &str) -> Result<Option<String>, String> {
    for (t, a) in ops::model(m).unwrap() {
        if let Err(e) = s.call(&t, &a)? {
            return Ok(Some(format!("{t} {}: {e}", a.dump(false))));
        }
    }
    let h = state(s)?.h;
    if ops::WIDE.contains(&m) && h[..3] != [0, 0, 0] {
        return Ok(Some(format!("сама модель нездорова: open {} nm {} folds {}", h[0], h[1], h[2])));
    }
    Ok(None)
}

#[derive(Default)]
struct Stats {
    ops: usize,
    refused: usize,
    ok: usize,
    wedges: usize,
    undo_checks: usize,
    edit_checks: usize,
    replay_drift: usize,
}

impl Stats {
    fn json(&self) -> J {
        obj! {"ops" => self.ops, "refused" => self.refused, "ok" => self.ok, "wedges" => self.wedges, "undo_checks" => self.undo_checks,
        "edit_checks" => self.edit_checks, "replay_drift" => self.replay_drift}
    }
}

fn run(a: &Args) -> Result<i32, String> {
    let report = server::root().join(&a.report);
    let s = match &a.url {
        Some(u) => Server::at_url(u, a.tab)?,
        None => Server::start(a.server.as_deref())?,
    };
    let kinds = ops::kinds(a.wide, &a.ops);
    let trace = std::env::var("STRESS_TRACE").is_ok_and(|v| !v.is_empty());
    let mut stats = Stats::default();
    // модель не равна своей истории; операции дольше 10 с
    let (mut drifts, mut slow_ops) = (Vec::<J>::new(), Vec::<J>::new());
    let (mut fails, mut refusals, mut setup_fails) = (Vec::<J>::new(), Vec::<J>::new(), Vec::<(String, String)>::new());
    let mut broken = 0;
    let mut by_tool: Vec<(&str, usize)> = Vec::new();
    for m in &a.models {
        for run in a.first..a.first + a.runs {
            let seed = a.seed * 100000 + run;
            // с --wide у каждой модели свои операции; без него — общие, как раньше
            let mut rng = if a.wide { Rng::from_str(&format!("{m} {seed}")) } else { Rng::from_int(seed) };
            if let Some(e) = setup(&s, m)? {
                println!("!! {m}: model setup failed, model skipped -- {e}");
                setup_fails.push((m.clone(), e));
                break;
            }
            let mut chain: Vec<J> = Vec::new();
            let mut prints: Vec<String> = Vec::new(); // отпечаток до каждой удачной операции
            let link = |t: &str, a: &J| J::Arr(vec![t.into(), a.clone()]);
            for step in 0..a.steps {
                let t = mesh_now(&s)?;
                if t.is_empty() || t.len() > TOO_BIG {
                    break;
                }
                let s0 = state(&s)?;
                let (tool, mut args) = ops::random_op(&t, &mut rng, &kinds);
                let mut back = None;
                if tool == "edit_step" {
                    let Some((to, from)) = edit_args(&s, &mut rng)? else { continue };
                    (args, back) = (to, Some(from));
                }
                if tool == "delete_step" {
                    let Some(d) = delete_args(&s, &mut rng)? else { continue };
                    args = d;
                }
                let t0 = Instant::now();
                let r = s.call(tool, &args)?;
                let dt = t0.elapsed().as_secs_f64();
                chain.push(link(tool, &args));
                if trace {
                    println!("    {m} {seed} {step} {tool} {}", args.dump(false));
                }
                stats.ops += 1;
                if let Err(e) = r {
                    stats.refused += 1;
                    refusals.push(obj! {"model" => m.as_str(), "seed" => seed as i64, "step" => step, "tool" => tool, "error" => cut(&e, 300), "chain" => chain.clone()});
                    match by_tool.iter_mut().find(|x| x.0 == tool) {
                        Some(x) => x.1 += 1,
                        None => by_tool.push((tool, 1)),
                    }
                    continue;
                }
                let s1 = state(&s)?;
                let (h0, h1) = (s0.h, s1.h);
                let mut what: Vec<String> = Vec::new();
                if h1[0] > h0[0] || h1[1] > h0[1] {
                    what.push(format!("BROKEN open {}->{} nm {}->{}", h0[0], h1[0], h0[1], h1[1]));
                    broken += 1;
                }
                if h1[2] > h0[2] {
                    what.push(format!("FOLDS {}->{}", h0[2], h1[2]));
                }
                if h1[3] > h0[3] {
                    stats.wedges += 1; // операция дала честный тонкий клин
                }
                // отмена: модель и круглые грани — ровно как до прошлой операции
                if tool == "undo" {
                    if let Some(want) = prints.pop() {
                        stats.undo_checks += 1;
                        if s1.print != want {
                            what.push(format!("UNDO differs: {} -> {}", cut(&want, 160), cut(&s1.print, 160)));
                        }
                    }
                } else {
                    prints.push(s0.print.clone());
                }
                // правка шага туда и обратно: модель и круглые грани возвращаются;
                // повтор возврата отличает «сетка файла не равна истории»
                // (replay_drift) от пересборки, которая не повторяется
                if let (Some(back), true) = (&back, what.is_empty()) {
                    stats.edit_checks += 1;
                    prints.push(s1.print.clone());
                    let rb = s.call("edit_step", back)?;
                    chain.push(link("edit_step", back));
                    let s2 = state(&s)?;
                    if let Err(e) = rb {
                        what.push(format!("EDIT back refused: {}", cut(&e, 120)));
                    } else if s2.print != s0.print {
                        let rc = s.call("edit_step", back)?;
                        chain.push(link("edit_step", back));
                        let s3 = state(&s)?;
                        prints.push(s2.print.clone());
                        if rc.is_err() || s3.print != s2.print {
                            what.push(format!("EDIT round trip differs: {} -> {}, replay again -> {}", cut(&s0.print, 160), cut(&s2.print, 160), cut(&s3.print, 160)));
                        } else {
                            stats.replay_drift += 1;
                            println!("{m:<8} seed {seed} step {step}  DRIFT {} -> {}", cut(&s0.print, 160), cut(&s2.print, 160));
                            drifts.push(obj! {"model" => m.as_str(), "seed" => seed as i64, "step" => step, "was" => s0.print.as_str(), "now" => s2.print.as_str(), "chain" => chain.clone()});
                        }
                    }
                }
                let bad = !what.is_empty();
                if dt > 10.0 {
                    slow_ops.push(obj! {"model" => m.as_str(), "seed" => seed as i64, "step" => step, "tool" => tool, "time" => round(dt, 1)});
                }
                if dt > 20.0 {
                    what.push(format!("SLOW {dt:.0} s"));
                }
                if !what.is_empty() {
                    println!("{m:<8} seed {seed} step {step}  {}  {tool} {}", what.join("; "), cut(&args.dump(false), 300));
                    fails.push(obj! {"model" => m.as_str(), "seed" => seed as i64, "step" => step, "what" => what, "chain" => chain.clone(), "time" => round(dt, 1)});
                }
                if bad {
                    break;
                }
                stats.ok += 1;
            }
        }
        println!("# {m} done: {}, fails so far {}", stats.json().dump(false), fails.len());
    }
    let n = fails.len();
    let sf: Vec<J> = setup_fails.iter().map(|(m, e)| obj! {"model" => m.as_str(), "error" => e.as_str()}).collect();
    let out = obj! {"stats" => stats.json(), "fails" => fails, "refusals" => refusals, "setup_fails" => sf, "drifts" => drifts, "slow_ops" => slow_ops};
    if let Some(d) = report.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    std::fs::write(&report, out.dump(true)).map_err(|e| format!("{}: {e}", report.display()))?;
    by_tool.sort_by_key(|x| std::cmp::Reverse(x.1));
    println!("refused by tool: {}", by_tool.iter().map(|(t, n)| format!("{t} {n}")).collect::<Vec<_>>().join(", "));
    for (m, e) in &setup_fails {
        println!("!! model {m} was NOT tested: {e}");
    }
    println!(
        "ops {}, ok {}, refused {}, thin wedges {}, undo checks {}, edit checks {} (model != its history {}), fails {n} (BROKEN {broken})",
        stats.ops, stats.ok, stats.refused, stats.wedges, stats.undo_checks, stats.edit_checks, stats.replay_drift
    );
    Ok(if !setup_fails.is_empty() || stats.ops == 0 { 2 } else { (n > 0) as i32 })
}

fn main() {
    // run вернулся — сервер уже остановлен (Drop), поэтому exit здесь безопасен
    let code = args().and_then(|a| run(&a)).unwrap_or_else(|e| {
        eprintln!("прогон не состоялся: {e}");
        2
    });
    std::process::exit(code);
}
