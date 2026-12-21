// Orbitas reais: TLEs baixados do Celestrak (ISS + satelites meteorologicos)
// e propagacao kepleriana simples para posicao subponto (lat/lon/altitude).

use std::f64::consts::PI;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct Sat {
    pub name: String,
    pub inc: f64,
    pub raan: f64,
    pub ecc: f64,
    pub argp: f64,
    pub m0: f64,
    pub n: f64, // rev/dia
    pub epoch: f64, // unix seg
    pub col: (f32, f32, f32),
    pub tag: &'static str,
}

impl Sat {
    pub fn subpoint(&self, now_unix: f64) -> (f32, f32, f32) {
        let dt_days = (now_unix - self.epoch) / 86400.0;
        // elementos medios derivados do TLE
        let mu = 398600.4418_f64;
        let n_rad_s = self.n * 2.0 * PI / 86400.0;
        let a = (mu / (n_rad_s * n_rad_s)).cbrt();
        let m = self.m0 + 2.0 * PI * self.n * dt_days;
        let e = self.ecc;
        let mut ea = m;
        for _ in 0..4 {
            ea -= (ea - e * ea.sin() - m) / (1.0 - e * ea.cos());
        }
        let xv = a * (ea.cos() - e);
        let yv = a * (1.0 - e * e).sqrt() * ea.sin();
        let v = yv.atan2(xv);
        let r = (xv * xv + yv * yv).sqrt();
        let (u, raan, inc) = (self.argp + v, self.raan, self.inc);
        let x = r * (raan.cos() * u.cos() - raan.sin() * u.sin() * inc.cos());
        let y = r * (raan.sin() * u.cos() + raan.cos() * u.sin() * inc.cos());
        let z = r * (u.sin() * inc.sin());
        let jd = now_unix / 86400.0 + 2440587.5;
        let gmst = (280.46061837 + 360.98564736629 * (jd - 2451545.0)).rem_euclid(360.0).to_radians();
        let ra = y.atan2(x);
        let lon = (ra - gmst).rem_euclid(2.0 * PI);
        let lon = if lon > PI { lon - 2.0 * PI } else { lon };
        let lat = z.atan2((x * x + y * y).sqrt());
        (lon as f32 * 180.0 / PI as f32, lat as f32 * 180.0 / PI as f32, (r - 6371.0) as f32)
    }
}

pub fn now_unix() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_pair(a: &str, l1s: &str, l2s: &str) -> Option<(String, Sat)> {
    let l1: Vec<char> = l1s.chars().collect();
    let l2: Vec<char> = l2s.chars().collect();
    if l1.len() < 50 || l2.len() < 60 {
        return None;
    }
    let f = |c: &[char], s: usize, e: usize| -> f64 {
        c[s..e].iter().collect::<String>().trim().parse::<f64>().unwrap_or(0.0)
    };
    let name = a.lines().next().unwrap_or("").trim().to_string();
    let inc = f(&l2, 8, 16).to_radians();
    let raan = f(&l2, 17, 25).to_radians();
    let ecc = format!("0.{}", l2[26..33].iter().collect::<String>().trim()).parse::<f64>().unwrap_or(0.0);
    let argp = f(&l2, 34, 42).to_radians();
    let m0 = f(&l2, 43, 51).to_radians();
    let n = f(&l2, 52, 63);
    // epoca no TLE (linha 1, colunas 19-32)
    let l1s: String = l1.iter().collect();
    let epoch = l1s.get(18..32).and_then(|s| {
        let yy: i64 = s.get(0..2)?.trim().parse().ok()?;
        let doy: f64 = s.get(2..14)?.trim().parse().ok()?;
        let year = if yy < 57 { 2000 + yy } else { 1900 + yy };
        Some(days_from_civil(year, 1, 1) as f64 * 86400.0 + (doy - 1.0) * 86400.0)
    })?;
    if n <= 0.0 {
        return None;
    }
    Some((
        name.clone(),
        Sat { name, inc, raan, ecc, argp, m0, n, epoch, col: (0.9, 0.9, 0.9), tag: "" },
    ))
}

fn curl_text(url: &str) -> Option<String> {
    let out = Command::new("curl")
        .args(["-sS", "--connect-timeout", "6", "--max-time", "12", "-A", "OrbitaBrasil/1.0", url])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

/// Baixa TLEs reais: ISS + grupo de satelites meteorologicos (NOAA, GOES, MetOp...).
pub fn fetch() -> Vec<Sat> {
    let mut out: Vec<Sat> = Vec::new();
    let sources = [
        ("https://celestrak.org/NORAD/elements/gp.php?CATNR=25544&FORMAT=tle", "ESTACAO"),
        ("https://celestrak.org/NORAD/elements/gp.php?GROUP=weather&FORMAT=tle", "METEO"),
        ("https://celestrak.org/NORAD/elements/gp.php?GROUP=resource&FORMAT=tle", "RECURSO"),
    ];
    for (url, tag) in sources.iter() {
        let Some(txt) = curl_text(url) else { continue };
        let lines: Vec<&str> = txt.lines().filter(|l| !l.trim().is_empty()).collect();
        let mut i = 0;
        while i + 2 < lines.len() {
            if !lines[i + 1].starts_with('1') || !lines[i + 2].starts_with('2') {
                i += 1;
                continue;
            }
            if let Some((name, mut s)) = parse_pair(lines[i], lines[i + 1], lines[i + 2]) {
                if !out.iter().any(|o| o.name == name) {
                    s.tag = tag;
                    out.push(s);
                }
            }
            i += 3;
        }
    }
    // selecao curada: ISS + meteorologicos mais relevantes
    let mut picked: Vec<Sat> = Vec::new();
    let prefer = ["ISS (ZARYA)", "NOAA 20", "NOAA 21", "NOAA 19", "GOES 16", "GOES 19", "METOP-C", "METOP-B", "CBERS-4A", "AMAZONIA 1", "TERRA", "AQUA"];
    for p in prefer.iter() {
        if let Some(s) = out.iter().find(|s| s.name.to_ascii_uppercase().starts_with(*p)) {
            picked.push(s.clone());
        }
    }
    for s in out.iter() {
        if picked.len() >= 10 {
            break;
        }
        if !picked.iter().any(|p| p.name == s.name) {
            picked.push(s.clone());
        }
    }
    picked.truncate(10);
    // cores/papeis
    for (i, s) in picked.iter_mut().enumerate() {
        let up = s.name.to_ascii_uppercase();
        if up.contains("ISS") {
            s.col = (1.0, 0.80, 0.42);
            s.tag = "TRIPULADA";
        } else if up.contains("GOES") {
            s.col = (0.55, 0.92, 1.0);
            s.tag = "GEO";
        } else if up.contains("NOAA") || up.contains("METOP") {
            s.col = (0.50, 0.95, 0.85);
            s.tag = "METEO";
        } else {
            s.col = [(1.0, 0.72, 0.45), (0.68, 0.86, 1.0), (0.92, 0.80, 1.0)][i % 3];
            s.tag = "OBS";
        }
    }
    picked
}

/// Fallback offline: elementos aproximados (usado so se o Celestrak falhar).
pub fn fallback() -> Vec<Sat> {
    vec![
        Sat {
            name: "ISS (ZARYA)".into(), inc: 51.64f64.to_radians(), raan: 20.0f64.to_radians(), ecc: 0.0006,
            argp: 40.0f64.to_radians(), m0: 10.0f64.to_radians(), n: 15.50, epoch: now_unix(),
            col: (1.0, 0.80, 0.42), tag: "TRIPULADA",
        },
        Sat {
            name: "NOAA 20".into(), inc: 98.74f64.to_radians(), raan: 100.0f64.to_radians(), ecc: 0.0002,
            argp: 90.0f64.to_radians(), m0: 200.0f64.to_radians(), n: 14.19, epoch: now_unix(),
            col: (0.50, 0.95, 0.85), tag: "METEO",
        },
    ]
}
