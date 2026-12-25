//! Тестовый сервер GraviCAD: свой, в отдельной рабочей папке и на свободном
//! порту, или уже запущенный (--url). И вызов команды MCP по HTTP.
use crate::json::J;
use crate::obj;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub struct Server {
    host: String,
    target: String,
    child: Option<Child>,
    /// откуда считать пути, которые отдаёт сервер
    pub dir: PathBuf,
}

/// корень проекта: tests/stress/../..
pub fn root() -> PathBuf {
    let r = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // без приставки \\?\: сервер и cargo её не любят
    std::path::absolute(&r).map(|p| p.components().fold(PathBuf::new(), |mut a, c| {
        if c.as_os_str() == ".." { a.pop(); } else { a.push(c); }
        a
    })).unwrap_or(r)
}

fn no_ports(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::AddrInUse | std::io::ErrorKind::AddrNotAvailable)
}

impl Server {
    pub fn at_url(url: &str, tab: bool) -> Result<Server, String> {
        let rest = url.strip_prefix("http://").ok_or("--url: нужен http://…")?;
        let (host, path) = rest.split_once('/').unwrap_or((rest, "mcp"));
        let target = format!("/{path}{}", if tab { "" } else { "?headless=1" });
        let s = Server { host: host.into(), target, child: None, dir: root() };
        s.must_be_test()?;
        Ok(s)
    }

    /// свой сервер; exe — готовый, иначе собирается из исходников проекта
    pub fn start(exe: Option<&str>) -> Result<Server, String> {
        let root = root();
        let exe = match exe {
            Some(e) => PathBuf::from(e),
            None => build(&root)?,
        };
        let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| e.to_string())?.port();
        let dir = std::env::temp_dir().join(format!("gravicad-stress-{}-{port}", std::process::id()));
        let io = |what: &str, e: std::io::Error| format!("{what}: {e}");
        std::fs::create_dir_all(dir.join("exports")).map_err(|e| io("рабочая папка", e))?;
        // дальше Drop уберёт папку при любой ошибке
        let mut s = Server { host: format!("127.0.0.1:{port}"), target: "/mcp?headless=1".into(), child: None, dir };
        let fix = s.dir.join("tests/fixtures");
        std::fs::create_dir_all(&fix).map_err(|e| io("рабочая папка", e))?;
        for m in ["final", "plate", "shelf"] {
            let f = format!("bench_{m}.3mf");
            std::fs::copy(root.join("tests/fixtures").join(&f), fix.join(&f)).map_err(|e| io(&f, e))?;
        }
        // своя копия exe: пока она работает, сборке ничто не мешает
        let own = s.dir.join(if cfg!(windows) { "zerocad.exe" } else { "zerocad" });
        std::fs::copy(&exe, &own).map_err(|e| io(&exe.display().to_string(), e))?;
        let child = Command::new(&own)
            .current_dir(&s.dir)
            .env("PORT", port.to_string())
            .env("ZEROCAD_TEST", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| io("сервер не запустился", e))?;
        s.child = Some(child);
        for _ in 0..100 {
            if s.must_be_test().is_ok() {
                return Ok(s);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(format!("сервер на порту {port} не ответил за 10 с"))
    }

    /// стресс заменяет модель: только тестовый сервер
    fn must_be_test(&self) -> Result<(), String> {
        let b = self.http("GET", "/api/role", "")?;
        if b == b"test" { Ok(()) } else { Err(format!("{}: не тестовый сервер (нужен ZEROCAD_TEST=1)", self.host)) }
    }

    fn http(&self, method: &str, target: &str, body: &str) -> Result<Vec<u8>, String> {
        let io = |e: std::io::Error| format!("сервер {}: {e}", self.host);
        // кончились свободные порты: закрытые соединения держат их ещё пару
        // минут (10048 на ноутбуке при восьми прогонах сразу). Запрос не
        // отправлен — подождать и подключиться снова безопасно
        let t0 = std::time::Instant::now();
        let mut s = loop {
            match TcpStream::connect(&self.host) {
                Err(e) if no_ports(&e) && t0.elapsed() < Duration::from_secs(240) => std::thread::sleep(Duration::from_millis(500)),
                r => break r.map_err(io)?,
            }
        };
        s.set_read_timeout(Some(Duration::from_secs(900))).map_err(io)?;
        let head = format!("{method} {target} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", self.host, body.len());
        s.write_all(head.as_bytes()).and_then(|_| s.write_all(body.as_bytes())).map_err(io)?;
        // читаем ровно Content-Length и закрываем первыми: сервер этого ждёт
        let mut r = std::io::BufReader::new(s);
        let (mut len, mut status) = (None, String::new());
        loop {
            let mut l = String::new();
            if std::io::BufRead::read_line(&mut r, &mut l).map_err(io)? == 0 {
                return Err(format!("сервер {}: ответ оборван", self.host));
            }
            let l = l.trim();
            if status.is_empty() {
                status = l.to_string();
            } else if l.is_empty() {
                break;
            } else if let Some((k, v)) = l.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    len = v.trim().parse::<usize>().ok();
                }
            }
        }
        let mut b = vec![0; len.ok_or("ответ без Content-Length")?];
        r.read_exact(&mut b).map_err(io)?;
        if status.contains(" 200 ") { Ok(b) } else { Err(format!("сервер {}: {status}", self.host)) }
    }

    /// команда: Ok(Err(текст)) — отказ инструмента, Err — сервер не отвечает
    pub fn call(&self, tool: &str, args: &J) -> Result<Result<J, String>, String> {
        let q = obj! {"jsonrpc" => "2.0", "id" => 1i64, "method" => "tools/call", "params" => obj! {"name" => tool, "arguments" => args.clone()}};
        let b = String::from_utf8(self.http("POST", &self.target, &q.dump(false))?).map_err(|e| e.to_string())?;
        let r = J::parse(&b)?;
        let r = r.get("result").ok_or_else(|| format!("{tool}: ответ без result: {}", b.chars().take(300).collect::<String>()))?;
        let text = r.get("content").and_then(|c| c.arr().first()).and_then(|c| c.get("text")).and_then(J::s).ok_or("ответ без текста")?;
        if r.get("isError") == Some(&J::Bool(true)) {
            return Ok(Err(text.to_string()));
        }
        J::parse(text).map(Ok)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
        // папка своя (start), у --url это корень проекта — его не трогаем
        if self.dir != root() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

/// отладочная сборка, как у stress.py: порог SLOW и проверки переполнения те же
fn build(root: &Path) -> Result<PathBuf, String> {
    eprintln!("собираю сервер (cargo build)…");
    let out = root.join("target/stress");
    let st = Command::new("cargo").arg("build").current_dir(root).env("CARGO_TARGET_DIR", &out).status().map_err(|e| format!("cargo: {e}"))?;
    if !st.success() {
        return Err("сервер не собрался".into());
    }
    Ok(out.join("debug").join(if cfg!(windows) { "zerocad.exe" } else { "zerocad" }))
}
