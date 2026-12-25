//! JSON так, как его читает и пишет Python: целые отдельно от дробных, порядок
//! ключей сохраняется, строки — ASCII. Отчёты двух стрессов сравнимы побайтно.

#[derive(Clone, Debug, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Int(i64),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl From<f64> for J { fn from(x: f64) -> J { J::Num(x) } }
impl From<i64> for J { fn from(x: i64) -> J { J::Int(x) } }
impl From<usize> for J { fn from(x: usize) -> J { J::Int(x as i64) } }
impl From<bool> for J { fn from(x: bool) -> J { J::Bool(x) } }
impl From<&str> for J { fn from(x: &str) -> J { J::Str(x.into()) } }
impl From<String> for J { fn from(x: String) -> J { J::Str(x) } }
impl From<[f64; 3]> for J { fn from(x: [f64; 3]) -> J { J::Arr(x.iter().map(|&v| J::Num(v)).collect()) } }
impl From<[i64; 3]> for J { fn from(x: [i64; 3]) -> J { J::Arr(x.iter().map(|&v| J::Int(v)).collect()) } }
impl<T: Into<J>> From<Vec<T>> for J { fn from(x: Vec<T>) -> J { J::Arr(x.into_iter().map(Into::into).collect()) } }

/// объект по порядку: obj![k => v, …]
#[macro_export]
macro_rules! obj {
    ($($k:expr => $v:expr),* $(,)?) => { $crate::json::J::Obj(vec![$(($k.to_string(), $crate::json::J::from($v))),*]) };
}

/// repr(float) Python
pub fn repr(x: f64) -> String {
    let a = x.abs();
    if a != 0.0 && !(1e-4..1e16).contains(&a) {
        let s = format!("{x:e}");
        let (m, e) = s.split_once('e').unwrap();
        let (sign, d) = if let Some(d) = e.strip_prefix('-') { ('-', d) } else { ('+', e) };
        return format!("{m}e{sign}{d:0>2}");
    }
    let s = format!("{x}");
    if s.contains('.') { s } else { s + ".0" }
}

impl J {
    pub fn get(&self, k: &str) -> Option<&J> {
        match self {
            J::Obj(o) => o.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn push(&mut self, k: &str, v: impl Into<J>) {
        if let J::Obj(o) = self {
            o.push((k.into(), v.into()));
        }
    }
    pub fn f(&self) -> Option<f64> {
        match self {
            J::Int(x) => Some(*x as f64),
            J::Num(x) => Some(*x),
            _ => None,
        }
    }
    pub fn s(&self) -> Option<&str> {
        if let J::Str(s) = self { Some(s) } else { None }
    }
    pub fn arr(&self) -> &[J] {
        if let J::Arr(a) = self { a } else { &[] }
    }
    /// json.dumps(x) или json.dump(x, indent=1)
    pub fn dump(&self, indent: bool) -> String {
        let mut o = String::new();
        self.write(&mut o, if indent { Some(0) } else { None });
        o
    }
    fn write(&self, o: &mut String, ind: Option<usize>) {
        let nl = |o: &mut String, n: usize| {
            o.push('\n');
            o.push_str(&" ".repeat(n));
        };
        let sep = |o: &mut String, i: usize| {
            if i > 0 {
                o.push_str(if ind.is_some() { "," } else { ", " });
            }
            if let Some(n) = ind {
                nl(o, n + 1);
            }
        };
        match self {
            J::Null => o.push_str("null"),
            J::Bool(b) => o.push_str(if *b { "true" } else { "false" }),
            J::Int(x) => o.push_str(&x.to_string()),
            J::Num(x) => o.push_str(&repr(*x)),
            J::Str(s) => quote(s, o),
            J::Arr(a) if a.is_empty() => o.push_str("[]"),
            J::Obj(a) if a.is_empty() => o.push_str("{}"),
            J::Arr(a) => {
                o.push('[');
                for (i, v) in a.iter().enumerate() {
                    sep(o, i);
                    v.write(o, ind.map(|n| n + 1));
                }
                if let Some(n) = ind {
                    nl(o, n);
                }
                o.push(']');
            }
            J::Obj(a) => {
                o.push('{');
                for (i, (k, v)) in a.iter().enumerate() {
                    sep(o, i);
                    quote(k, o);
                    o.push_str(": ");
                    v.write(o, ind.map(|n| n + 1));
                }
                if let Some(n) = ind {
                    nl(o, n);
                }
                o.push('}');
            }
        }
    }
    pub fn parse(s: &str) -> Result<J, String> {
        let mut p = P { b: s.as_bytes(), i: 0 };
        let v = p.value()?;
        p.ws();
        if p.i < p.b.len() { Err(format!("лишнее после JSON на {}", p.i)) } else { Ok(v) }
    }
}

fn quote(s: &str, o: &mut String) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            ' '..='\u{7e}' => o.push(c),
            _ => c.encode_utf16(&mut [0; 2]).iter().for_each(|u| o.push_str(&format!("\\u{u:04x}"))),
        }
    }
    o.push('"');
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn peek(&self) -> u8 {
        self.b.get(self.i).copied().unwrap_or(0)
    }
    fn lit(&mut self, w: &str, v: J) -> Result<J, String> {
        if self.b[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            return Ok(v);
        }
        Err(format!("плохой JSON на {}", self.i))
    }
    fn value(&mut self) -> Result<J, String> {
        self.ws();
        match self.peek() {
            b'n' => self.lit("null", J::Null),
            b't' => self.lit("true", J::Bool(true)),
            b'f' => self.lit("false", J::Bool(false)),
            b'"' => Ok(J::Str(self.string()?)),
            b'[' => {
                self.i += 1;
                let mut a = Vec::new();
                loop {
                    self.ws();
                    match self.peek() {
                        b']' => break,
                        b',' if !a.is_empty() => self.i += 1,
                        _ => {}
                    }
                    a.push(self.value()?);
                }
                self.i += 1;
                Ok(J::Arr(a))
            }
            b'{' => {
                self.i += 1;
                let mut a = Vec::new();
                loop {
                    self.ws();
                    match self.peek() {
                        b'}' => break,
                        b',' if !a.is_empty() => self.i += 1,
                        _ => {}
                    }
                    self.ws();
                    let k = self.string()?;
                    self.ws();
                    self.lit(":", J::Null)?;
                    a.push((k, self.value()?));
                }
                self.i += 1;
                Ok(J::Obj(a))
            }
            _ => {
                let s = self.i;
                while matches!(self.peek(), b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                    self.i += 1;
                }
                let t = std::str::from_utf8(&self.b[s..self.i]).unwrap();
                if let (false, Ok(x)) = (t.contains(['.', 'e', 'E']), t.parse()) {
                    return Ok(J::Int(x));
                }
                t.parse().map(J::Num).map_err(|_| format!("плохой JSON на {s}"))
            }
        }
    }
    fn hex4(&mut self) -> Result<u16, String> {
        let h = self.b.get(self.i..self.i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u16::from_str_radix(h, 16).ok());
        self.i += 4;
        h.ok_or_else(|| "плохой \\u".to_string())
    }
    fn string(&mut self) -> Result<String, String> {
        if self.peek() != b'"' {
            return Err(format!("ждали строку на {}", self.i));
        }
        self.i += 1;
        let mut o = Vec::new();
        loop {
            let c = *self.b.get(self.i).ok_or("строка оборвана")?;
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(o).map_err(|e| e.to_string()),
                b'\\' => {
                    let e = self.peek();
                    self.i += 1;
                    let ch = match e {
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'u' => {
                            let mut u = vec![self.hex4()?];
                            if (0xd800..0xdc00).contains(&u[0]) && self.b[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                u.push(self.hex4()?);
                            }
                            char::decode_utf16(u).next().unwrap().unwrap_or('\u{fffd}')
                        }
                        e => e as char,
                    };
                    o.extend(ch.to_string().bytes());
                }
                c => o.push(c),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_look_like_python() {
        for (x, s) in [(5.0, "5.0"), (-0.0, "-0.0"), (1e-5, "1e-05"), (1.5e16, "1.5e+16"), (0.0001, "0.0001"), (32975.53, "32975.53")] {
            assert_eq!(repr(x), s);
        }
    }
    #[test]
    fn dump_and_parse_round_trip() {
        let t = r#"{"a": [1, 2.5, [], {}], "b": "\u0434\n\"", "c": null, "d": true}"#;
        assert_eq!(J::parse(t).unwrap().dump(false), t);
        assert_eq!(J::parse("[1,{\"a\":2}]").unwrap().dump(true), "[\n 1,\n {\n  \"a\": 2\n }\n]");
        assert!(J::parse("[1,").is_err() && J::parse("{\"a\" 1}").is_err());
    }
}
