//! Генератор случайных чисел Python (Mersenne Twister): тот же посев от числа
//! и от строки, те же random/uniform/choice/choices/randint. Нужен, чтобы
//! зёрна stress.py повторялись здесь бит в бит.

const N: usize = 624;
const M: usize = 397;

pub struct Rng {
    mt: [u32; N],
    i: usize,
}

impl Rng {
    /// random.Random(число)
    pub fn from_int(seed: u64) -> Rng {
        let mut key = vec![seed as u32];
        if seed >> 32 != 0 {
            key.push((seed >> 32) as u32);
        }
        Rng::by_array(&key)
    }
    /// random.Random('строка'): число из байтов строки и её SHA-512
    pub fn from_str(s: &str) -> Rng {
        let mut b = s.as_bytes().to_vec();
        b.extend(sha512(s.as_bytes()));
        let mut key: Vec<u32> = b.rchunks(4).map(|c| c.iter().fold(0, |a, &x| a << 8 | x as u32)).collect();
        while key.len() > 1 && key.last() == Some(&0) {
            key.pop();
        }
        Rng::by_array(&key)
    }
    fn by_array(key: &[u32]) -> Rng {
        let mut mt = [0u32; N];
        mt[0] = 19650218;
        for i in 1..N {
            mt[i] = 1812433253u32.wrapping_mul(mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_add(i as u32);
        }
        let (mut i, mut j) = (1, 0);
        for _ in 0..N.max(key.len()) {
            mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1664525)).wrapping_add(key[j]).wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..N - 1 {
            mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1566083941)).wrapping_sub(i as u32);
            i += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
        }
        mt[0] = 0x8000_0000;
        Rng { mt, i: N }
    }
    fn next(&mut self) -> u32 {
        if self.i >= N {
            for k in 0..N {
                let y = (self.mt[k] & 0x8000_0000) | (self.mt[(k + 1) % N] & 0x7fff_ffff);
                self.mt[k] = self.mt[(k + M) % N] ^ (y >> 1) ^ if y & 1 == 1 { 0x9908_b0df } else { 0 };
            }
            self.i = 0;
        }
        let mut y = self.mt[self.i];
        self.i += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }
    pub fn random(&mut self) -> f64 {
        let a = (self.next() >> 5) as f64;
        let b = (self.next() >> 6) as f64;
        (a * 67108864.0 + b) * (1.0 / 9007199254740992.0)
    }
    /// 0 <= r < n
    pub fn below(&mut self, n: usize) -> usize {
        let k = usize::BITS - n.leading_zeros();
        assert!((1..=32).contains(&k), "below({n})");
        loop {
            let r = (self.next() >> (32 - k)) as usize;
            if r < n {
                return r;
            }
        }
    }
    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.random()
    }
    pub fn randint(&mut self, a: i64, b: i64) -> i64 {
        a + self.below((b - a + 1) as usize) as i64
    }
    pub fn choice<T: Clone>(&mut self, v: &[T]) -> T {
        v[self.below(v.len())].clone()
    }
    /// choices(…, weights)[0] — номер
    pub fn weighted(&mut self, w: &[f64]) -> usize {
        let mut acc = 0.0;
        let cum: Vec<f64> = w
            .iter()
            .map(|x| {
                acc += x;
                acc
            })
            .collect();
        let x = self.random() * acc;
        cum[..w.len() - 1].partition_point(|&c| c <= x)
    }
}

fn sha512(msg: &[u8]) -> [u8; 64] {
    // постоянные — дробные части корней первых простых чисел (FIPS 180-4),
    // считаются здесь целочисленно, чтобы не держать таблицу из 80 чисел
    let primes: Vec<u128> = (2u128..).filter(|n| (2..*n).take_while(|d| d * d <= *n).all(|d| n % d != 0)).take(80).collect();
    let mut h: [u64; 8] = std::array::from_fn(|i| root_frac(primes[i], 2));
    let k: Vec<u64> = primes.iter().map(|&p| root_frac(p, 3)).collect();
    let mut m = msg.to_vec();
    m.push(0x80);
    while m.len() % 128 != 112 {
        m.push(0);
    }
    m.extend(((msg.len() as u128) * 8).to_be_bytes());
    for block in m.chunks(128) {
        let mut w = [0u64; 80];
        for (i, c) in block.chunks(8).enumerate() {
            w[i] = u64::from_be_bytes(c.try_into().unwrap());
        }
        for i in 16..80 {
            let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
            let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..80 {
            let s1 = v[4].rotate_right(14) ^ v[4].rotate_right(18) ^ v[4].rotate_right(41);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(k[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(28) ^ v[0].rotate_right(34) ^ v[0].rotate_right(39);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            v.rotate_right(1);
            v[4] = v[4].wrapping_add(t1);
            v[0] = t1.wrapping_add(s0).wrapping_add(maj);
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    }
    let mut out = [0u8; 64];
    for (i, x) in h.iter().enumerate() {
        out[i * 8..i * 8 + 8].copy_from_slice(&x.to_be_bytes());
    }
    out
}

/// первые 64 бита дробной части корня степени e из p: наибольшее x, что
/// x^e <= p·2^(64e); степени — в числах из 32-битных цифр
fn root_frac(p: u128, e: usize) -> u64 {
    let mul = |a: &[u64], b: &[u64]| {
        let mut r = vec![0u64; a.len() + b.len()];
        for (i, &x) in a.iter().enumerate() {
            let mut c = 0u64;
            for (j, &y) in b.iter().enumerate() {
                let t = r[i + j] + x * y + c;
                r[i + j] = t & 0xffff_ffff;
                c = t >> 32;
            }
            r[i + b.len()] += c;
        }
        r
    };
    let mut target = vec![0u64; 2 * e];
    target.push(p as u64);
    let mut x: u128 = 0;
    for bit in (0..70).rev() {
        let y = x | 1 << bit;
        let d = [y as u64 & 0xffff_ffff, (y >> 32) as u64 & 0xffff_ffff, (y >> 64) as u64];
        let mut q = d.to_vec();
        for _ in 1..e {
            q = mul(&q, &d);
        }
        let mut t = target.clone();
        t.resize(q.len(), 0);
        if q.iter().rev().le(t.iter().rev()) {
            x = y;
        }
    }
    x as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sha512_of_abc() {
        let hex: String = sha512(b"abc").iter().map(|b| format!("{b:02x}")).collect();
        assert!(hex.starts_with("ddaf35a193617abacc417349ae204131") && hex.ends_with("2a9ac94fa54ca49f"), "{hex}");
    }
    #[test]
    fn the_first_numbers_are_those_of_python() {
        // python -c "import random; print(random.Random(1).random(), random.Random('a').random())"
        assert_eq!(Rng::from_int(1).random(), 0.13436424411240122);
        assert_eq!(Rng::from_str("a").random(), PY_A);
    }
    const PY_A: f64 = 0.2720295377534757;
}
