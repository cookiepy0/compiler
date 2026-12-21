// Camada de nuvens: imagem real do satelite GOES-16 (banda 13, infravermelho limpo)
// obtida via NASA GIBS WMS em EPSG:4326 (mesma projecao equirretangular do app),
// recolorida para a paleta AMOLED. Fallback procedural se nao houver rede.

use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LON_MIN: f32 = -75.0;
pub const LON_MAX: f32 = -33.0;
pub const LAT_MIN: f32 = -35.0;
pub const LAT_MAX: f32 = 6.0;
pub const GW: usize = 1024;
pub const GH: usize = 1024;

pub const GIBS_URL: &str = "https://gibs.earthdata.nasa.gov/wms/epsg4326/best/wms.cgi?SERVICE=WMS&REQUEST=GetMap&LAYERS=GOES-East_ABI_Band13_Clean_Infrared&STYLE=&FORMAT=image/png&WIDTH=1024&HEIGHT=1024&CRS=EPSG:4326&BBOX=-35,-75,6,-33&VERSION=1.3.0";

pub struct CloudField {
    pub density: Vec<u8>,
    pub storm: Vec<u8>,
    pub source: &'static str,
    pub stamp: String,
}

pub fn utc_hm() -> String {
    let s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = s % 86400;
    format!("{:02}:{:02} UTC", s / 3600, (s % 3600) / 60)
}

fn iso_hour(epoch: i64) -> String {
    let days = epoch.div_euclid(86400);
    let secs = epoch.rem_euclid(86400);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02}T{:02}:00:00Z", y, m, d, secs / 3600)
}

fn blur3(a: &mut [u8], w: usize, h: usize) {
    let mut tmp = vec![0u8; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let xm = x.saturating_sub(1);
            let xp = (x + 1).min(w - 1);
            let s = a[row + xm] as u32 + 2 * a[row + x] as u32 + a[row + xp] as u32;
            tmp[row + x] = (s / 4) as u8;
        }
    }
    for y in 0..h {
        let ym = y.saturating_sub(1) * w;
        let yc = y * w;
        let yp = (y + 1).min(h - 1) * w;
        for x in 0..w {
            let s = tmp[ym + x] as u32 + 2 * tmp[yc + x] as u32 + tmp[yp + x] as u32;
            a[yc + x] = (s / 4) as u8;
        }
    }
}

impl CloudField {
    pub fn sample(&self, lon: f32, lat: f32) -> (f32, f32) {
        if lon < LON_MIN || lon > LON_MAX || lat < LAT_MIN || lat > LAT_MAX {
            return (0.0, 0.0);
        }
        let u = (((lon - LON_MIN) / (LON_MAX - LON_MIN)) * GW as f32) as usize;
        let v = (((LAT_MAX - lat) / (LAT_MAX - LAT_MIN)) * GH as f32) as usize;
        let i = v.min(GH - 1) * GW + u.min(GW - 1);
        (self.density[i] as f32 / 255.0, self.storm[i] as f32 / 255.0)
    }

    pub fn fetch() -> CloudField {
        match Self::fetch_real() {
            Some(f) => f,
            None => {
                let mut f = Self::synthetic();
                f.source = "simulado (offline)";
                f
            }
        }
    }

    fn fetch_real() -> Option<CloudField> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let base = now - now.rem_euclid(3600);
        // O servico GIBS nem sempre tem a hora mais recente para o recorte;
        // recua algumas horas ate achar uma imagem com nuvens.
        for off in [1i64, 2, 3, 4, 6, 8, 12, 18, 24] {
            if let Some(f) = Self::fetch_at(&iso_hour(base - off * 3600)) {
                return Some(f);
            }
        }
        None
    }

    fn fetch_at(time: &str) -> Option<CloudField> {
        let tmp = format!("/tmp/orbita_sat_{}.png", std::process::id());
        let url = format!("{}&TIME={}", GIBS_URL, time);
        let ok = Command::new("curl")
            .args([
                "-sS",
                "--connect-timeout",
                "8",
                "--max-time",
                "25",
                "-A",
                "OrbitaBrasil/1.0",
                "-o",
                tmp.as_str(),
                url.as_str(),
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            let _ = std::fs::remove_file(&tmp);
            return None;
        }
        let res = decode_png(&tmp);
        let _ = std::fs::remove_file(&tmp);
        let (sw, sh, rgba) = res?;
        let mut f = Self::from_rgba(&rgba, sw, sh)?;
        // imagem vazia/transparente: tenta uma hora anterior
        let mut sum = 0u64;
        let mut n = 0u64;
        for i in (0..f.density.len()).step_by(97) {
            sum += f.density[i] as u64;
            n += 1;
        }
        if n == 0 || sum / n < 3 {
            return None;
        }
        f.source = "GOES-16 · banda 13";
        f.stamp = format!("{} {}", &time[11..16], "UTC");
        Some(f)
    }

    fn from_rgba(rgba: &[u8], sw: usize, sh: usize) -> Option<CloudField> {
        if rgba.len() < sw * sh * 4 {
            return None;
        }
        let mut density = vec![0u8; GW * GH];
        let mut storm = vec![0u8; GW * GH];
        for y in 0..GH {
            let sy = (y * sh / GH).min(sh - 1);
            for x in 0..GW {
                let sx = (x * sw / GW).min(sw - 1);
                let i = (sy * sw + sx) * 4;
                let (r, g, b) = (rgba[i] as f32, rgba[i + 1] as f32, rgba[i + 2] as f32);
                let mx = r.max(g).max(b);
                let mn = r.min(g).min(b);
                let sat = mx - mn;
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                let mut dens = 0.0f32;
                let mut st = 0.0f32;
                if sat >= 28.0 {
                    // realce colorido = topos frios / convecção profunda
                    if r >= g && g >= b {
                        let t = g / r.max(1.0); // ~1 amarelo, ~0 vermelho
                        let s = if mx < 110.0 {
                            1.0
                        } else {
                            (0.95 - 0.40 * t).clamp(0.45, 1.0)
                        };
                        if s > 0.42 {
                            dens = 0.55 + 0.45 * s;
                            st = ((s - 0.45) / 0.55).clamp(0.0, 1.0);
                        } else {
                            dens = 0.7;
                        }
                    } else if g >= r && g >= b {
                        dens = if b > r { 0.62 } else { 0.72 };
                    } else {
                        dens = 0.60;
                    }
                }
                let gray = ((lum - 138.0) / 72.0).clamp(0.0, 1.0);
                let gd = gray.powf(0.75) * 0.9;
                if gd > dens {
                    dens = gd;
                    st = 0.0;
                }
                if st > 0.0 && dens < 0.55 {
                    dens = 0.55;
                }
                let k = y * GW + x;
                density[k] = (dens.clamp(0.0, 1.0) * 255.0) as u8;
                storm[k] = (st.clamp(0.0, 1.0) * 255.0) as u8;
            }
        }
        blur3(&mut density, GW, GH);
        blur3(&mut density, GW, GH);
        blur3(&mut storm, GW, GH);
        Some(CloudField {
            density,
            storm,
            source: "GOES-16 · banda 13",
            stamp: utc_hm(),
        })
    }

    pub fn synthetic() -> CloudField {
        let mut density = vec![0u8; GW * GH];
        let mut storm = vec![0u8; GW * GH];
        for y in 0..GH {
            for x in 0..GW {
                let fx = x as f32 / GW as f32 * 6.5;
                let fy = y as f32 / GH as f32 * 6.5;
                let v = (fx * 1.7).sin() * 0.45
                    + (fy * 1.3 + fx * 0.6).sin() * 0.45
                    + ((fx * 3.1 - fy * 1.9).sin() + (fy * 2.7 + 1.3).cos()) * 0.32;
                let d = ((v + 0.55) / 1.75).clamp(0.0, 1.0);
                let d2 = d * d * (3.0 - 2.0 * d) * 0.86;
                let k = y * GW + x;
                density[k] = (d2 * 255.0) as u8;
                if d2 > 0.62 {
                    let s = ((d2 - 0.62) / 0.38).powf(1.4).clamp(0.0, 1.0);
                    storm[k] = (s * 255.0) as u8;
                }
            }
        }
        blur3(&mut density, GW, GH);
        blur3(&mut storm, GW, GH);
        CloudField {
            density,
            storm,
            source: "simulado",
            stamp: utc_hm(),
        }
    }
}

fn decode_png(path: &str) -> Option<(usize, usize, Vec<u8>)> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = png::Decoder::new(std::io::BufReader::new(file));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let w = info.width as usize;
    let h = info.height as usize;
    let mut out = Vec::with_capacity(w * h * 4);
    match info.color_type {
        png::ColorType::Rgba => out.extend_from_slice(bytes),
        png::ColorType::Rgb => {
            for px in bytes.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for &v in bytes {
                out.extend_from_slice(&[v, v, v, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for px in bytes.chunks_exact(2) {
                out.extend_from_slice(&[px[0], px[0], px[0], 255]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    if out.len() < w * h * 4 {
        return None;
    }
    Some((w, h, out))
}

// ---------------- agrupamento de nuvens (para clique e painel) ----------------

#[derive(Clone)]
pub struct Cluster {
    pub id: usize,
    pub lon: f32,
    pub lat: f32,
    /// raio caracteristico em graus (lat)
    pub radius: f32,
    pub area_km2: f32,
    pub storm: f32,
    pub peak: f32,
    pub cover: f32,
    pub cells: Vec<(u8, u8)>,
    /// arestas do contorno da celula: (cell_x, cell_y, lado 0=cima 1=direita 2=baixo 3=esquerda)
    pub edges: Vec<(u8, u8, u8)>,
}

const CW: usize = 128;
const CH: usize = 128;
const CELL: usize = GW / CW;

pub fn lon_to_cell(lon: f32) -> usize {
    (((lon - LON_MIN) / (LON_MAX - LON_MIN)) * (CW as f32)).clamp(0.0, CW as f32 - 0.001) as usize
}
pub fn lat_to_cell(lat: f32) -> usize {
    (((LAT_MAX - lat) / (LAT_MAX - LAT_MIN)) * (CH as f32)).clamp(0.0, CH as f32 - 0.001) as usize
}
pub fn cell_center(cx: usize, cy: usize) -> (f32, f32) {
    let lon = LON_MIN + (cx as f32 + 0.5) / CW as f32 * (LON_MAX - LON_MIN);
    let lat = LAT_MAX - (cy as f32 + 0.5) / CH as f32 * (LAT_MAX - LAT_MIN);
    (lon, lat)
}

/// Retangulo geografico de uma celula: ((lon_esq, lat_topo), (lon_dir, lat_base)).
pub fn cell_bounds(cx: u8, cy: u8) -> ((f32, f32), (f32, f32)) {
    let lon0 = LON_MIN + cx as f32 / CW as f32 * (LON_MAX - LON_MIN);
    let lon1 = LON_MIN + (cx as f32 + 1.0) / CW as f32 * (LON_MAX - LON_MIN);
    let lat0 = LAT_MAX - cy as f32 / CH as f32 * (LAT_MAX - LAT_MIN);
    let lat1 = LAT_MAX - (cy as f32 + 1.0) / CH as f32 * (LAT_MAX - LAT_MIN);
    ((lon0, lat0), (lon1, lat1))
}

/// Converte uma aresta do contorno (celula + lado) em coordenadas geograficas.
pub fn edge_segment(cx: u8, cy: u8, dir: u8) -> ((f32, f32), (f32, f32)) {
    let (x, y) = (cx as f32, cy as f32);
    let corner = |gx: f32, gy: f32| -> (f32, f32) {
        (
            LON_MIN + gx / CW as f32 * (LON_MAX - LON_MIN),
            LAT_MAX - gy / CH as f32 * (LAT_MAX - LAT_MIN),
        )
    };
    match dir {
        0 => (corner(x, y), corner(x + 1.0, y)),
        1 => (corner(x + 1.0, y), corner(x + 1.0, y + 1.0)),
        2 => (corner(x, y + 1.0), corner(x + 1.0, y + 1.0)),
        _ => (corner(x, y), corner(x, y + 1.0)),
    }
}

/// Separa "Tipo · detalhe" em (tipo, detalhe).
pub fn classify_parts(c: &Cluster) -> (&'static str, &'static str) {
    let s = classify(c);
    match s.split_once(" · ") {
        Some((a, b)) => (a, b),
        None => (s, ""),
    }
}

pub fn clusters(f: &CloudField) -> Vec<Cluster> {
    let mut cov = vec![0f32; CW * CH];
    let mut stm = vec![0f32; CW * CH];
    for cy in 0..CH {
        for cx in 0..CW {
            let (mut d, mut s, mut pk) = (0f32, 0f32, 0f32);
            for y in 0..CELL {
                let row = (cy * CELL + y) * GW + cx * CELL;
                for x in 0..CELL {
                    let dv = f.density[row + x] as f32 / 255.0;
                    let sv = f.storm[row + x] as f32 / 255.0;
                    d += dv;
                    s += sv;
                    if sv > pk {
                        pk = sv;
                    }
                }
            }
            let n = (CELL * CELL) as f32;
            let k = cy * CW + cx;
            cov[k] = d / n;
            stm[k] = (s / n) * 0.6 + pk * 0.4;
        }
    }
    let mut seen = vec![false; CW * CH];
    let mut mark = vec![0u16; CW * CH];
    let mut stamp: u16 = 0;
    let mut raw: Vec<Cluster> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for cy in 0..CH {
        for cx in 0..CW {
            let k = cy * CW + cx;
            if seen[k] || cov[k] < 0.46 {
                continue;
            }
            seen[k] = true;
            stack.clear();
            stack.push((cx, cy));
            let mut cells: Vec<(u8, u8)> = Vec::new();
            let (mut wsum, mut lon_s, mut lat_s, mut cov_s, mut st_s, mut peak, mut area) =
                (0f32, 0f32, 0f32, 0f32, 0f32, 0f32, 0f32);
            while let Some((x, y)) = stack.pop() {
                let kk = y * CW + x;
                cells.push((x as u8, y as u8));
                let (lon, lat) = cell_center(x, y);
                let w = cov[kk].max(0.05);
                wsum += w;
                lon_s += lon * w;
                lat_s += lat * w;
                cov_s += cov[kk];
                st_s += stm[kk];
                peak = peak.max(stm[kk]);
                let lon_span = (LON_MAX - LON_MIN) / CW as f32;
                let lat_span = (LAT_MAX - LAT_MIN) / CH as f32;
                area += 111.32 * lat_span * (111.32 * lon_span * lat.to_radians().cos().max(0.15));
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= CW as i32 || ny >= CH as i32 {
                        continue;
                    }
                    let nk = ny as usize * CW + nx as usize;
                    if !seen[nk] && cov[nk] >= 0.46 {
                        seen[nk] = true;
                        stack.push((nx as usize, ny as usize));
                    }
                }
            }
            let n = cells.len();
            if n < 6 {
                continue;
            }
            // contorno: lados de celula sem vizinho no mesmo agrupamento
            stamp = stamp.wrapping_add(1);
            if stamp == 0 {
                mark.fill(0);
                stamp = 1;
            }
            for &(x, y) in &cells {
                mark[y as usize * CW + x as usize] = stamp;
            }
            let mut edges: Vec<(u8, u8, u8)> = Vec::new();
            for &(x, y) in &cells {
                let xi = x as i32;
                let yi = y as i32;
                let has = |nx: i32, ny: i32| -> bool {
                    if nx < 0 || ny < 0 || nx >= CW as i32 || ny >= CH as i32 {
                        return false;
                    }
                    mark[ny as usize * CW + nx as usize] == stamp
                };
                if !has(xi, yi - 1) {
                    edges.push((x, y, 0));
                }
                if !has(xi + 1, yi) {
                    edges.push((x, y, 1));
                }
                if !has(xi, yi + 1) {
                    edges.push((x, y, 2));
                }
                if !has(xi - 1, yi) {
                    edges.push((x, y, 3));
                }
            }
            let cell_deg = (LAT_MAX - LAT_MIN) / CH as f32;
            raw.push(Cluster {
                id: 0,
                lon: lon_s / wsum,
                lat: lat_s / wsum,
                radius: ((n as f32 / std::f32::consts::PI).sqrt() * cell_deg * 1.25).max(0.55),
                area_km2: area,
                storm: st_s / n as f32,
                peak,
                cover: cov_s / n as f32,
                cells,
                edges,
            });
        }
    }
    raw.sort_by(|a, b| b.area_km2.partial_cmp(&a.area_km2).unwrap_or(std::cmp::Ordering::Equal));
    raw.truncate(32);
    for (i, c) in raw.iter_mut().enumerate() {
        c.id = i;
    }
    // ordena por id para exibicao
    raw.sort_by_key(|c| c.id);
    raw
}

pub fn storm_color(s: f32) -> (f32, f32, f32) {
    let s = s.clamp(0.0, 1.0);
    let yellow = (1.0, 0.86, 0.24);
    let orange = (1.0, 0.50, 0.12);
    let red = (1.0, 0.13, 0.16);
    if s < 0.5 {
        let t = s * 2.0;
        (
            yellow.0 + (orange.0 - yellow.0) * t,
            yellow.1 + (orange.1 - yellow.1) * t,
            yellow.2 + (orange.2 - yellow.2) * t,
        )
    } else {
        let t = (s - 0.5) * 2.0;
        (
            orange.0 + (red.0 - orange.0) * t,
            orange.1 + (red.1 - orange.1) * t,
            orange.2 + (red.2 - orange.2) * t,
        )
    }
}

pub fn classify(c: &Cluster) -> &'static str {
    if c.peak > 0.60 || (c.storm > 0.42 && c.cover > 0.55) {
        "Cumulonimbus · trovoada"
    } else if c.storm > 0.30 {
        "Cumulonimbus · chuva forte"
    } else if c.cover > 0.66 {
        "Nimbostratus · chuva"
    } else if c.cover > 0.52 {
        "Estratocúmulos"
    } else if c.cover > 0.38 {
        "Cúmulos · parcial"
    } else {
        "Cirrus · nuvens altas"
    }
}

/// Probabilidade estimada (0-100) de a nuvem atingir um ponto, com base na
/// distancia ao centro ponderada pelo raio e pela cobertura/conveccao da celula.
pub fn hit_prob(c: &Cluster, lon: f32, lat: f32) -> f32 {
    let dx = (lon - c.lon) * 0.94 * lat.to_radians().cos().max(0.3);
    let dy = lat - c.lat;
    let d = (dx * dx + dy * dy).sqrt();
    let sigma = c.radius * 0.62;
    let mut p = (-0.5 * (d / sigma).powi(2)).exp();
    p *= 0.72 + 0.28 * c.cover.min(1.0);
    p += 0.25 * c.storm * (-0.5 * (d / (c.radius * 1.15)).powi(2)).exp();
    (p * 100.0).clamp(0.0, 98.0)
}
