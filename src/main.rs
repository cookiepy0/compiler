mod clouds;
mod font;
mod geo;
mod geo_munis;
mod gfx;
mod net;
mod search;
mod tle;

use clouds::{CloudField, Cluster};
use gfx::*;
use minifb::{Key, MouseButton, MouseMode, Window, WindowOptions};
use net::Weather;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TAU: f32 = std::f32::consts::TAU;
const K: f32 = 0.94; // compressao horizontal (equirretangular)
const BASE_DEG: f32 = 44.0;
const PANEL_W: i32 = 440;

// Paleta AMOLED
const LAND: (f32, f32, f32) = (0.014, 0.028, 0.032);
const COAST_CORE: (f32, f32, f32) = (0.60, 1.0, 0.92);
const GLOW_TINT: (f32, f32, f32) = (0.06, 0.95, 0.72);
const STATE: (f32, f32, f32) = (0.05, 0.17, 0.15);
const CITY: (f32, f32, f32) = (0.35, 1.0, 0.85);
const AMBER: (f32, f32, f32) = (1.0, 0.76, 0.32);
const CYAN: (f32, f32, f32) = (0.38, 0.90, 1.0);

const TEXT: u32 = 0x7df2d6;
const TEXT_DIM: u32 = 0x3f9f90;
const TEXT_FAINT: u32 = 0x2b7268;
const TEXT_BRIGHT: u32 = 0xe2fff6;
const AMBER_U: u32 = 0xffc46a;
const AMBER_DIM: u32 = 0xa8823f;
const CYAN_U: u32 = 0x7fe6ff;
const STORM_UI: u32 = 0xff7a4a;

// retangulo da caixa de busca
const SB_X0: i32 = 20;
const SB_Y0: i32 = 86;
const SB_X1: i32 = 412;
const SB_Y1: i32 = 114;

enum Msg {
    Clouds(CloudField),
    Sats(Vec<tle::Sat>),
    Weather(u64, Option<Weather>),
}

#[derive(Clone)]
struct HitCity {
    idx: usize,
    name: &'static str,
    prob: f32,
    dist: f32,
    cap: bool,
}

struct CloudSel {
    cluster: Cluster,
    hits: Vec<HitCity>,
    safe: Vec<HitCity>,
    wx: Option<Weather>,
    wx_done: bool,
    wx_lat: f32,
    wx_lon: f32,
}

struct CitySel {
    idx: usize,
    wx: Option<Weather>,
    wx_done: bool,
}

#[derive(Clone, Copy)]
struct Cam {
    lon: f32,
    lat: f32,
    zoom: f32,
    tlon: f32,
    tlat: f32,
    tzoom: f32,
}

#[derive(Clone, Copy)]
struct View {
    w: f32,
    h: f32,
    lon: f32,
    lat: f32,
    scale: f32,
}

impl View {
    fn proj(&self, lon: f32, lat: f32) -> (f32, f32) {
        (
            (lon - self.lon) * self.scale * K + self.w * 0.5,
            (self.lat - lat) * self.scale + self.h * 0.5,
        )
    }
    fn unproj(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.lon + (x - self.w * 0.5) / (self.scale * K),
            self.lat - (y - self.h * 0.5) / self.scale,
        )
    }
}

struct Scene {
    w: usize,
    h: usize,
    cam: Cam,
    t: f32,
    paused: bool,
    fps: f32,
    mouse: Option<(f32, f32)>,
    dragging: bool,
    last_mouse: (f32, f32),
    press_pos: (f32, f32),
    press_moved: f32,
    mouse_down_prev: bool,
    map: Vec<u32>,
    map_key: (u32, u32, u32),
    glow: Vec<f32>,
    gw: usize,
    gh: usize,
    field: Option<CloudField>,
    clusters: Vec<Cluster>,
    sats: Vec<tle::Sat>,
    sats_loaded: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    cloud_sel: Option<CloudSel>,
    city_sel: Option<CitySel>,
    query: String,
    search_focus: bool,
    results: Vec<usize>,
    res_sel: usize,
}

fn request_weather(tx: Sender<Msg>, tag: u64, lat: f32, lon: f32) {
    std::thread::spawn(move || {
        let w = net::fetch_weather(lat, lon);
        let _ = tx.send(Msg::Weather(tag, w));
    });
}

fn cluster_hits(c: &Cluster) -> (Vec<HitCity>, Vec<HitCity>) {
    let mut all: Vec<HitCity> = Vec::new();
    for (idx, &(name, lat, lon, cap)) in geo_munis::MUNIS.iter().enumerate() {
        let dx = (lon - c.lon) * 0.94 * lat.to_radians().cos().max(0.3);
        let dy = lat - c.lat;
        let d = (dx * dx + dy * dy).sqrt();
        if d > c.radius * 3.4 {
            continue;
        }
        let p = clouds::hit_prob(c, lon, lat);
        all.push(HitCity { idx, name, prob: p, dist: d, cap });
    }
    let mut hits: Vec<HitCity> = all.iter().filter(|h| h.prob >= 50.0).cloned().collect();
    hits.sort_by(|a, b| {
        b.prob
            .partial_cmp(&a.prob)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.cap.cmp(&a.cap))
            .then_with(|| a.name.len().cmp(&b.name.len()))
    });
    hits.truncate(4);
    let mut safe: Vec<HitCity> = all
        .iter()
        .filter(|h| h.prob < 38.0 && !hits.iter().any(|x| x.name == h.name))
        .cloned()
        .collect();
    // cidades mais proximas fora do nucleo (capitais ganham pequena preferencia)
    safe.sort_by(|a, b| {
        let ka = a.dist - if a.cap { c.radius * 0.9 } else { 0.0 };
        let kb = b.dist - if b.cap { c.radius * 0.9 } else { 0.0 };
        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
    });
    safe.truncate(3);
    (hits, safe)
}

impl Scene {
    fn new(w: usize, h: usize) -> Self {
        let (tx, rx) = mpsc::channel();
        let tx1 = tx.clone();
        std::thread::spawn(move || {
            let f = CloudField::fetch();
            let _ = tx1.send(Msg::Clouds(f));
        });
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            let mut s = tle::fetch();
            if s.is_empty() {
                s = tle::fallback();
            }
            let _ = tx2.send(Msg::Sats(s));
        });
        Scene {
            w,
            h,
            cam: Cam { lon: -53.0, lat: -14.5, zoom: 1.0, tlon: -53.0, tlat: -14.5, tzoom: 1.0 },
            t: 0.0,
            paused: false,
            fps: 60.0,
            mouse: None,
            dragging: false,
            last_mouse: (0.0, 0.0),
            press_pos: (0.0, 0.0),
            press_moved: 0.0,
            mouse_down_prev: false,
            map: vec![0; w * h],
            map_key: (1, 1, 1),
            glow: vec![0.0; (w / 2 + 1) * (h / 2 + 1)],
            gw: w / 2 + 1,
            gh: h / 2 + 1,
            field: None,
            clusters: Vec::new(),
            sats: Vec::new(),
            sats_loaded: false,
            tx,
            rx,
            cloud_sel: None,
            city_sel: None,
            query: String::new(),
            search_focus: false,
            results: Vec::new(),
            res_sel: 0,
        }
    }

    fn resize(&mut self, w: usize, h: usize) {
        self.w = w;
        self.h = h;
        self.map = vec![0; w * h];
        self.gw = w / 2 + 1;
        self.gh = h / 2 + 1;
        self.glow = vec![0.0; self.gw * self.gh];
        self.map_key = (1, 1, 1);
    }

    fn base_scale(&self) -> f32 {
        self.w.min(self.h) as f32 / BASE_DEG
    }

    fn view(&self) -> View {
        View {
            w: self.w as f32,
            h: self.h as f32,
            lon: self.cam.lon,
            lat: self.cam.lat,
            scale: self.base_scale() * self.cam.zoom,
        }
    }

    fn reset(&mut self) {
        self.cam.tlon = -53.0;
        self.cam.tlat = -14.5;
        self.cam.tzoom = 1.0;
    }

    fn clamp_cam(&mut self) {
        self.cam.tlon = self.cam.tlon.clamp(-95.0, -15.0);
        self.cam.tlat = self.cam.tlat.clamp(-55.0, 15.0);
    }

    fn fly_to(&mut self, lon: f32, lat: f32, zoom: f32) {
        self.cam.tlon = lon;
        self.cam.tlat = lat;
        self.cam.tzoom = zoom.clamp(0.85, 26.0);
        self.clamp_cam();
    }

    fn zoom_at(&mut self, anchor: Option<(f32, f32)>, factor: f32) {
        let v = self.view();
        let (ax, ay) = anchor.unwrap_or((v.w * 0.5, v.h * 0.5));
        let (glon, glat) = v.unproj(ax, ay);
        let nz = (self.cam.tzoom * factor).clamp(0.85, 26.0);
        self.cam.tzoom = nz;
        let s = self.base_scale() * nz;
        self.cam.tlon = glon - (ax - v.w * 0.5) / (s * K);
        self.cam.tlat = glat + (ay - v.h * 0.5) / s;
        self.clamp_cam();
    }

    fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Clouds(f) => {
                    self.clusters = clouds::clusters(&f);
                    self.field = Some(f);
                    self.map_key = (1, 1, 1);
                }
                Msg::Sats(s) => {
                    self.sats = s;
                    self.sats_loaded = true;
                }
                Msg::Weather(tag, w) => {
                    if tag >= 2_000_000 {
                        let idx = (tag - 2_000_000) as usize;
                        if let Some(c) = &mut self.city_sel {
                            if c.idx == idx {
                                c.wx = w;
                                c.wx_done = true;
                            }
                        }
                    } else if tag >= 1_000_000 {
                        let idx = (tag - 1_000_000) as usize;
                        if let Some(c) = &mut self.cloud_sel {
                            if c.cluster.id == idx {
                                c.wx = w;
                                c.wx_done = true;
                            }
                        }
                    }
                }
            }
        }
    }

    fn refresh_results(&mut self) {
        let mut r = Vec::new();
        search::search(&self.query, &mut r);
        self.results = r;
        self.res_sel = 0;
    }

    fn select_cloud(&mut self, cluster: Cluster) {
        let (hits, safe) = cluster_hits(&cluster);
        let id = cluster.id;
        // ponto de clima: celula mais convectiva da nuvem (nao apenas o centroide)
        let (mut wlat, mut wlon, mut best) = (cluster.lat, cluster.lon, -1.0f32);
        if let Some(f) = &self.field {
            for &(cx, cy) in &cluster.cells {
                let (lo, la) = clouds::cell_center(cx as usize, cy as usize);
                let (d, s) = f.sample(lo, la);
                let score = s * 2.5 + d;
                if score > best {
                    best = score;
                    wlat = la;
                    wlon = lo;
                }
            }
        }
        self.cloud_sel = Some(CloudSel { cluster, hits, safe, wx: None, wx_done: false, wx_lat: wlat, wx_lon: wlon });
        request_weather(self.tx.clone(), 1_000_000 + id as u64, wlat, wlon);
    }

    fn select_city(&mut self, idx: usize, fly: bool) {
        let &(_, lat, lon, _) = &geo_munis::MUNIS[idx];
        // mantem a nuvem selecionada apenas se a cidade estiver na area dela
        if let Some(c) = &self.cloud_sel {
            if clouds::hit_prob(&c.cluster, lon, lat) < 18.0 {
                self.cloud_sel = None;
            }
        }
        self.city_sel = Some(CitySel { idx, wx: None, wx_done: false });
        request_weather(self.tx.clone(), 2_000_000 + idx as u64, lat, lon);
        if fly {
            let z = self.cam.tzoom.max(5.2);
            self.fly_to(lon, lat, z);
        }
    }

    fn clear_selection(&mut self) {
        self.cloud_sel = None;
        self.city_sel = None;
    }

    fn click(&mut self, mx: f32, my: f32) {
        // caixa de busca
        if mx >= SB_X0 as f32 && mx <= SB_X1 as f32 && my >= SB_Y0 as f32 && my <= SB_Y1 as f32 {
            self.search_focus = true;
            if self.results.is_empty() && !self.query.is_empty() {
                self.refresh_results();
            }
            return;
        }
        // lista de resultados
        if self.search_focus && !self.results.is_empty() {
            let n = self.results.len().min(6);
            for i in 0..n {
                let y0 = SB_Y1 + 3 + i as i32 * 20;
                if mx >= SB_X0 as f32 && mx <= (SB_X0 + 340) as f32 && my >= y0 as f32 && my < (y0 + 20) as f32 {
                    let idx = self.results[i];
                    self.select_city(idx, true);
                    self.search_focus = false;
                    return;
                }
            }
        }
        // painel aberto: fecha no [X] e consome cliques
        if self.cloud_sel.is_some() || self.city_sel.is_some() {
            let (x0, y0, x1, y1) = panel_rect(self.w, self.h, self);
            if mx >= x0 as f32 && mx <= x1 as f32 && my >= y0 as f32 && my <= y1 as f32 {
                if mx >= (x1 - 34) as f32 && my <= (y0 + 34) as f32 {
                    self.clear_selection();
                }
                return;
            }
        }
        self.search_focus = false;
        let v = self.view();
        let (lon, lat) = v.unproj(mx, my);
        // 1) nuvem?
        if let Some(f) = &self.field {
            let (d, _s) = f.sample(lon, lat);
            if d > 0.24 {
                let mut best: Option<(f32, usize)> = None;
                for (i, c) in self.clusters.iter().enumerate() {
                    let cp = v.proj(c.lon, c.lat);
                    let dx = cp.0 - mx;
                    let dy = cp.1 - my;
                    let r = (c.radius * v.scale).max(18.0);
                    let score = (dx * dx + dy * dy).sqrt() / r;
                    if best.map(|b| score < b.0).unwrap_or(true) {
                        best = Some((score, i));
                    }
                }
                if let Some((score, i)) = best {
                    if score < 3.2 {
                        let c = self.clusters[i].clone();
                        self.select_cloud(c);
                        return;
                    }
                }
            }
        }
        // 2) cidade?
        let mut best_city: Option<(f32, usize)> = None;
        for (i, &(_, clat, clon, cap)) in geo_munis::MUNIS.iter().enumerate() {
            let p = v.proj(clon, clat);
            let dx = p.0 - mx;
            let dy = p.1 - my;
            let d2 = dx * dx + dy * dy;
            if d2 > 144.0 {
                continue;
            }
            let score = d2.sqrt() - if cap { 2.5 } else { 0.0 };
            if best_city.map(|b| score < b.0).unwrap_or(true) {
                best_city = Some((score, i));
            }
        }
        if let Some((_, i)) = best_city {
            self.select_city(i, false);
            return;
        }
        self.clear_selection();
    }

    fn input(
        &mut self,
        mouse: Option<(f32, f32)>,
        scroll: f32,
        down: bool,
        pressed: &[Key],
        repeat: &[Key],
        held: &[Key],
        dt: f32,
    ) -> bool {
        self.mouse = mouse;
        let shift = held.contains(&Key::LeftShift) || held.contains(&Key::RightShift);

        for k in pressed {
            if *k == Key::Escape {
                if self.search_focus {
                    self.search_focus = false;
                } else if self.cloud_sel.is_some() || self.city_sel.is_some() {
                    self.clear_selection();
                } else {
                    return true;
                }
            }
        }

        if self.search_focus {
            let mut changed = false;
            for k in repeat {
                match *k {
                    Key::Backspace => {
                        if self.query.pop().is_some() {
                            changed = true;
                        }
                    }
                    Key::Up => {
                        if self.res_sel > 0 {
                            self.res_sel -= 1;
                        }
                    }
                    Key::Down => {
                        if self.res_sel + 1 < self.results.len() {
                            self.res_sel += 1;
                        }
                    }
                    _ => {
                        if let Some(c) = key_char(*k, shift) {
                            if self.query.len() < 26 {
                                self.query.push(c);
                                changed = true;
                            }
                        }
                    }
                }
            }
            if changed {
                self.refresh_results();
            }
            if pressed.contains(&Key::Enter) {
                if let Some(&idx) = self.results.get(self.res_sel) {
                    self.select_city(idx, true);
                    self.search_focus = false;
                }
            }
        } else {
            for k in pressed {
                match *k {
                    Key::R => self.reset(),
                    Key::Space => self.paused = !self.paused,
                    Key::Equal | Key::NumPadPlus => self.zoom_at(mouse, 1.18),
                    Key::Minus | Key::NumPadMinus => self.zoom_at(mouse, 1.0 / 1.18),
                    Key::Slash | Key::Backquote => {
                        self.search_focus = true;
                        self.query.clear();
                        self.results.clear();
                        self.res_sel = 0;
                    }
                    _ => {}
                }
            }
        }
        if scroll.abs() > 0.001 && !self.pointer_over_panel(mouse) {
            self.zoom_at(mouse, (scroll * 0.16).exp());
        }

        // clique / arraste
        let mut click_pos: Option<(f32, f32)> = None;
        if let Some(m) = mouse {
            if down && !self.mouse_down_prev {
                self.press_pos = m;
                self.press_moved = 0.0;
            }
            if down && self.mouse_down_prev {
                self.press_moved += (m.0 - self.last_mouse.0).abs() + (m.1 - self.last_mouse.1).abs();
                if self.press_moved >= 6.0 {
                    self.drag_active_check();
                }
            }
            if down && self.dragging {
                let dx = m.0 - self.last_mouse.0;
                let dy = m.1 - self.last_mouse.1;
                let s = self.view().scale;
                self.cam.lon -= dx / (s * K);
                self.cam.lat += dy / s;
                self.cam.tlon = self.cam.lon;
                self.cam.tlat = self.cam.lat;
            }
            if !down && self.mouse_down_prev && self.press_moved < 6.0 {
                click_pos = Some(m);
            }
            self.last_mouse = m;
        } else if !down {
            self.last_mouse = (0.0, 0.0);
        }
        self.mouse_down_prev = down;
        if !down {
            self.dragging = false;
        }
        if self.dragging {
            self.cam.tlon = self.cam.lon;
            self.cam.tlat = self.cam.lat;
            self.clamp_cam();
            self.cam.lon = self.cam.tlon;
            self.cam.lat = self.cam.tlat;
        }
        if let Some((cx, cy)) = click_pos {
            self.click(cx, cy);
        }

        if !self.search_focus && !self.dragging {
            let step = 380.0 * dt / self.view().scale;
            if held.contains(&Key::Left) {
                self.cam.tlon -= step;
            }
            if held.contains(&Key::Right) {
                self.cam.tlon += step;
            }
            if held.contains(&Key::Up) {
                self.cam.tlat += step;
            }
            if held.contains(&Key::Down) {
                self.cam.tlat -= step;
            }
            self.clamp_cam();
        }
        false
    }

    fn drag_active_check(&mut self) {
        // so comeca a arrastar se o botao estiver pressionado
        self.dragging = self.mouse_down_prev;
    }

    fn pointer_over_panel(&self, mouse: Option<(f32, f32)>) -> bool {
        if let Some((mx, my)) = mouse {
            if self.cloud_sel.is_some() || self.city_sel.is_some() {
                let (x0, y0, x1, y1) = panel_rect(self.w, self.h, self);
                return mx >= x0 as f32 && mx <= x1 as f32 && my >= y0 as f32 && my <= y1 as f32;
            }
        }
        false
    }

    fn update(&mut self, dt: f32) {
        self.poll();
        if !self.paused {
            self.t += dt;
        }
        let k = 1.0 - (-dt * 14.0).exp();
        self.cam.lon += (self.cam.tlon - self.cam.lon) * k;
        self.cam.lat += (self.cam.tlat - self.cam.lat) * k;
        self.cam.zoom += (self.cam.tzoom - self.cam.zoom) * k;
        if (self.cam.tlon - self.cam.lon).abs() < 0.0006 {
            self.cam.lon = self.cam.tlon;
        }
        if (self.cam.tlat - self.cam.lat).abs() < 0.0006 {
            self.cam.lat = self.cam.tlat;
        }
        if (self.cam.tzoom - self.cam.zoom).abs() < 0.0012 {
            self.cam.zoom = self.cam.tzoom;
        }
    }

    fn build_map(&mut self) {
        let v = self.view();
        let w = self.w;
        let h = self.h;
        let zoom = self.cam.zoom;
        let map = &mut self.map;
        map.fill(0);

        // grade de pontos (fundo tecnico)
        let mut y = 20i32;
        while y < h as i32 {
            let mut x = 20i32;
            while x < w as i32 {
                let i = y as usize * w + x as usize;
                map[i] = blend(map[i], (0.10, 0.45, 0.40), 0.09);
                x += 40;
            }
            y += 40;
        }

        // graticula
        for lon in (-90..=-20).step_by(5) {
            let x = v.proj(lon as f32, 0.0).0;
            if x < -1.0 || x > w as f32 + 1.0 {
                continue;
            }
            let a = if lon % 10 == 0 { 0.22 } else { 0.09 };
            line_1px(map, w, h, (x, 0.0), (x, h as f32), (0.10, 0.42, 0.38), a);
        }
        for lat in (-45..=15).step_by(5) {
            let y = v.proj(0.0, lat as f32).1;
            if y < -1.0 || y > h as f32 + 1.0 {
                continue;
            }
            let a = if lat % 10 == 0 { 0.22 } else { 0.09 };
            line_1px(map, w, h, (0.0, y), (w as f32, y), (0.10, 0.42, 0.38), a);
        }

        let country: Vec<Vec<(f32, f32)>> = geo::COUNTRY
            .iter()
            .map(|r| r.iter().map(|&(lo, la)| v.proj(lo, la)).collect())
            .collect();

        fill_rings(map, w, h, &country, LAND, 0.94);

        // divisas estaduais (bem discretas)
        for ring in geo::STATES {
            let n = ring.len();
            for i in 0..n {
                let a = v.proj(ring[i].0, ring[i].1);
                let b = v.proj(ring[(i + 1) % n].0, ring[(i + 1) % n].1);
                if (a.0 < -20.0 && b.0 < -20.0)
                    || (a.0 > w as f32 + 20.0 && b.0 > w as f32 + 20.0)
                    || (a.1 < -20.0 && b.1 < -20.0)
                    || (a.1 > h as f32 + 20.0 && b.1 > h as f32 + 20.0)
                {
                    continue;
                }
                line_soft(map, w, h, a, b, STATE, 0.45, 0.5, 0.55);
            }
        }

        // cidades principais
        for (idx, &(name, lon, lat)) in geo::CITIES.iter().enumerate() {
            let p = v.proj(lon, lat);
            if p.0 < -10.0 || p.1 < -10.0 || p.0 > w as f32 + 10.0 || p.1 > h as f32 + 10.0 {
                continue;
            }
            if zoom < 0.9 {
                continue;
            }
            let x = p.0 as i32;
            let y = p.1 as i32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if x + dx >= 0 && y + dy >= 0 && (x + dx) < w as i32 && (y + dy) < h as i32 {
                        let i = (y + dy) as usize * w + (x + dx) as usize;
                        let a = if dx == 0 && dy == 0 { 0.95 } else { 0.35 };
                        map[i] = blend(map[i], CITY, a);
                    }
                }
            }
            let show_label = ((idx < 8 && zoom >= 1.35) || zoom >= 3.0) && idx != 2;
            if show_label {
                font::draw_text_shadow(map, w, h, x + 7, y - 6, name, 1, 0x9defe0, 0.98);
            }
        }

        // municipios menores (IBGE): pontos a partir de 1.7x, rotulos no zoom aproximado
        if zoom >= 1.7 {
            let mut near: Vec<(f32, usize)> = Vec::new();
            for (i, &(_, lat, lon, cap)) in geo_munis::MUNIS.iter().enumerate() {
                let p = v.proj(lon, lat);
                if p.0 < -4.0 || p.1 < -4.0 || p.0 > w as f32 + 4.0 || p.1 > h as f32 + 4.0 {
                    continue;
                }
                let x = p.0 as i32;
                let y = p.1 as i32;
                for dy in 0..=1 {
                    for dx in 0..=1 {
                        let xx = x + dx;
                        let yy = y + dy;
                        if xx >= 0 && yy >= 0 && xx < w as i32 && yy < h as i32 {
                            let k = yy as usize * w + xx as usize;
                            map[k] = blend(map[k], (0.26, 0.72, 0.64), if dx == 0 && dy == 0 { 0.62 } else { 0.30 });
                        }
                    }
                }
                if cap || zoom >= 4.4 {
                    let d2 = (p.0 - w as f32 * 0.5).powi(2) + (p.1 - h as f32 * 0.5).powi(2);
                    near.push((d2, i));
                }
            }
            near.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let limit = if zoom >= 9.0 { 22 } else if zoom >= 6.0 { 14 } else if zoom >= 4.4 { 9 } else { 5 };
            let mut placed: Vec<(f32, f32, f32)> = Vec::new();
            // capitais visiveis primeiro
            for pass in 0..2 {
                let mut count = 0;
                for &(_, i) in near.iter() {
                    let (name, lat, lon, cap) = geo_munis::MUNIS[i];
                    if (pass == 0) != cap {
                        continue;
                    }
                    if pass == 1 && count >= limit {
                        break;
                    }
                    let p = v.proj(lon, lat);
                    let lx = p.0 + 5.0;
                    let ly = p.1 - 6.0;
                    let bw = font::text_width(name, 1) as f32;
                    // evita rotulos sobrepostos
                    if placed.iter().any(|&(px, py, pr)| (ly - py).abs() < 15.0 && lx < pr && lx + bw > px) {
                        continue;
                    }
                    placed.push((lx, ly, lx + bw));
                    let (col, alpha) = if cap { (AMBER_U, 0.98) } else { (0x86dccd, 0.92) };
                    font::draw_text_shadow(map, w, h, lx as i32, ly as i32, name, 1, col, alpha);
                    if pass == 1 {
                        count += 1;
                    }
                    if pass == 0 && zoom < 4.4 && placed.len() >= 6 {
                        break;
                    }
                }
            }
        }

        // estacao terrestre em Brasilia
        let gs = v.proj(-47.882, -15.794);
        if gs.0 > -10.0 && gs.1 > -10.0 && gs.0 < w as f32 + 10.0 && gs.1 < h as f32 + 10.0 {
            let gx = gs.0;
            let gy = gs.1;
            line_1px(map, w, h, (gx - 4.0, gy - 4.0), (gx + 4.0, gy - 4.0), (0.2, 0.9, 0.7), 0.55);
            line_1px(map, w, h, (gx + 4.0, gy - 4.0), (gx + 4.0, gy + 4.0), (0.2, 0.9, 0.7), 0.55);
            line_1px(map, w, h, (gx + 4.0, gy + 4.0), (gx - 4.0, gy + 4.0), (0.2, 0.9, 0.7), 0.55);
            line_1px(map, w, h, (gx - 4.0, gy + 4.0), (gx - 4.0, gy - 4.0), (0.2, 0.9, 0.7), 0.55);
            if zoom >= 1.3 {
                font::draw_text_shadow(map, w, h, (gx + 9.0) as i32, (gy - 6.0) as i32, "Brasília · GS", 1, TEXT_DIM, 0.98);
            }
        }

        // litoral: nucleo nitido + brilho
        let gw = self.gw;
        let gh = self.gh;
        let glow = &mut self.glow;
        glow.fill(0.0);
        for ring in &country {
            let n = ring.len();
            for i in 0..n {
                let a = ring[i];
                let b = ring[(i + 1) % n];
                if (a.0 < -30.0 && b.0 < -30.0)
                    || (a.0 > w as f32 + 30.0 && b.0 > w as f32 + 30.0)
                    || (a.1 < -30.0 && b.1 < -30.0)
                    || (a.1 > h as f32 + 30.0 && b.1 > h as f32 + 30.0)
                {
                    continue;
                }
                line_soft(map, w, h, a, b, COAST_CORE, 0.5, 1.35, 0.72);
                line_glow(glow, gw, gh, (a.0 * 0.5, a.1 * 0.5), (b.0 * 0.5, b.1 * 0.5), 2.6, 0.85);
            }
        }
        blur(glow, gw, gh, 2);
        composite_glow(map, w, h, glow, gw, gh, GLOW_TINT, 0.8);

        // nuvens reais (GOES-16) por cima do mapa base
        if let Some(field) = &self.field {
            composite_clouds(map, w, h, &v, field);
        }
    }

    fn render(&mut self, buf: &mut [u32]) {
        let key = (self.cam.lon.to_bits(), self.cam.lat.to_bits(), self.cam.zoom.to_bits());
        if key != self.map_key {
            self.build_map();
            self.map_key = key;
        }
        buf.copy_from_slice(&self.map);
        let v = self.view();
        draw_sats(buf, self.w, self.h, &v, &self.sats);
        draw_selection(buf, self.w, self.h, &v, self.t, self);
        draw_scan(buf, self.w, self.h, self.t);
        draw_hud(buf, self.w, self.h, &v, self.t, self.fps, self.paused, self.mouse, self);
        draw_search_ui(buf, self.w, self.h, self);
        draw_panel(buf, self.w, self.h, self);
        if self.field.is_none() || !self.sats_loaded {
            draw_loading(buf, self.w, self.h, self.t, self.field.is_some(), self.sats_loaded);
        }
    }
}

fn key_char(k: Key, shift: bool) -> Option<char> {
    let c = match k {
        Key::A => 'A', Key::B => 'B', Key::C => 'C', Key::D => 'D', Key::E => 'E', Key::F => 'F',
        Key::G => 'G', Key::H => 'H', Key::I => 'I', Key::J => 'J', Key::K => 'K', Key::L => 'L',
        Key::M => 'M', Key::N => 'N', Key::O => 'O', Key::P => 'P', Key::Q => 'Q', Key::R => 'R',
        Key::S => 'S', Key::T => 'T', Key::U => 'U', Key::V => 'V', Key::W => 'W', Key::X => 'X',
        Key::Y => 'Y', Key::Z => 'Z',
        Key::Key0 => '0', Key::Key1 => '1', Key::Key2 => '2', Key::Key3 => '3', Key::Key4 => '4',
        Key::Key5 => '5', Key::Key6 => '6', Key::Key7 => '7', Key::Key8 => '8', Key::Key9 => '9',
        Key::Space => ' ',
        Key::Minus => if shift { '_' } else { '-' },
        Key::Apostrophe => if shift { '"' } else { '\'' },
        Key::Comma => ',',
        Key::Period => '.',
        Key::Slash | Key::NumPadSlash => '/',
        _ => return None,
    };
    Some(c)
}

// ---------------- nuvens, satelites e selecao ----------------

fn composite_clouds(map: &mut [u32], w: usize, h: usize, v: &View, field: &CloudField) {
    // amostragem em blocos 2x2 (nuvens sao suaves): ~4x mais rapido
    let mut yb = 0usize;
    while yb < h {
        let py = (yb as f32 + 1.0).min(h as f32 - 0.5);
        let yend = (yb + 2).min(h);
        let mut xb = 0usize;
        while xb < w {
            let px = (xb as f32 + 1.0).min(w as f32 - 0.5);
            let xend = (xb + 2).min(w);
            let (lon, lat) = v.unproj(px, py);
            let (d, s) = field.sample(lon, lat);
            if d >= 0.025 {
                let base = (0.24 + 0.24 * d, 0.38 + 0.24 * d, 0.96 + 0.04 * d);
                let k = (s * 1.7).clamp(0.0, 1.0);
                let sc = clouds::storm_color(s);
                let col = (
                    base.0 * (1.0 - k) + sc.0 * k,
                    base.1 * (1.0 - k) + sc.1 * k,
                    base.2 * (1.0 - k) + sc.2 * k,
                );
                let a = (d * (0.26 + 0.64 * k)).clamp(0.0, 0.92);
                for y in yb..yend {
                    let row = y * w;
                    for x in xb..xend {
                        map[row + x] = blend(map[row + x], col, a);
                    }
                }
            }
            xb += 2;
        }
        yb += 2;
    }
}

fn draw_sats(buf: &mut [u32], w: usize, h: usize, v: &View, sats: &[tle::Sat]) {
    let now = tle::now_unix();
    let wf = w as f32;
    let hf = h as f32;
    for s in sats.iter() {
        let (slon, slat, alt) = s.subpoint(now);
        let p = v.proj(slon, slat);
        if p.0 < -40.0 || p.1 < -40.0 || p.0 > wf + 40.0 || p.1 > hf + 40.0 {
            continue;
        }
        // rastro orbital: posicoes reais nos minutos anteriores
        let mut prev = p;
        let steps = 44;
        let step_s = if alt > 8000.0 { 180.0 } else { 12.0 };
        for k in 1..=steps {
            let (lo, la, _) = s.subpoint(now - k as f64 * step_s);
            let q = v.proj(lo, la);
            if (q.0 - prev.0).abs() < 240.0 && (q.1 - prev.1).abs() < 240.0 {
                let f = 1.0 - k as f32 / (steps + 1) as f32;
                if k % 3 < 2 {
                    line_soft(buf, w, h, prev, q, s.col, 0.25, 0.8, 0.52 * f * f);
                }
            }
            prev = q;
        }
        // pegada no solo (satelites LEO)
        if alt > 100.0 && alt < 3000.0 {
            let ang = (6371.0 / (6371.0 + alt)).acos().to_degrees().min(31.0);
            let rx = ang * v.scale * K;
            let ry = ang * v.scale;
            if rx > 8.0 && rx < 3600.0 {
                let n = 80;
                for i in 0..n {
                    if (i / 6) % 2 == 1 {
                        continue;
                    }
                    let a0 = i as f32 / n as f32 * TAU;
                    let a1 = (i + 1) as f32 / n as f32 * TAU;
                    let p0 = (p.0 + rx * a0.cos(), p.1 + ry * a0.sin());
                    let p1 = (p.0 + rx * a1.cos(), p.1 + ry * a1.sin());
                    line_soft(buf, w, h, p0, p1, s.col, 0.3, 0.7, 0.20);
                }
            }
        }
        // pulso
        let ph = ((now as f32) * 0.0007 + s.n as f32).rem_euclid(1.0);
        let pr = 4.0 + 12.0 * ph;
        ring_soft(buf, w, h, p.0, p.1, pr, pr, s.col, (1.0 - ph) * 0.45);

        // marcador (losango)
        let d = 3.6;
        let pts = [(p.0, p.1 - d), (p.0 + d, p.1), (p.0, p.1 + d), (p.0 - d, p.1), (p.0, p.1 - d)];
        for i in 0..4 {
            line_soft(buf, w, h, pts[i], pts[i + 1], s.col, 0.75, 1.2, 1.0);
        }

        // rotulo
        let name = format!("{} · {}", s.name, s.tag);
        let sub = format!("{} km · {:.1}°, {:.1}°", alt as i32, slat, slon);
        let tw = font::text_width(&name, 1).max(font::text_width(&sub, 1)) + 2;
        let lx = (p.0 + 12.0).clamp(16.0, (wf - 24.0 - tw as f32).max(16.0)) as i32;
        let ly = (p.1 - 28.0).clamp(86.0, (hf - 96.0).max(86.0)) as i32;
        fill_rect(buf, w, h, lx - 6, ly - 6, lx + tw + 6, ly + 34, (0.0, 0.0, 0.0), 0.74);
        font::draw_text(buf, w, h, lx, ly, &name, 1, pack(s.col), 0.98);
        font::draw_text(buf, w, h, lx, ly + 16, &sub, 1, TEXT_DIM, 0.92);
    }
}

fn draw_selection(buf: &mut [u32], w: usize, h: usize, v: &View, t: f32, scene: &Scene) {
    if let Some(cs) = &scene.cloud_sel {
        let c = &cs.cluster;
        let cp = v.proj(c.lon, c.lat);
        let r = (c.radius * v.scale).max(14.0);
        let rx = r * K * 0.92;
        let ry = r;
        let sc = clouds::storm_color((0.35 + c.peak * 0.8).clamp(0.0, 1.0));
        // anel pontilhado
        let n = 72;
        for i in 0..n {
            if i % 4 == 3 {
                continue;
            }
            let a0 = i as f32 / n as f32 * TAU;
            let a1 = (i + 1) as f32 / n as f32 * TAU;
            let p0 = (cp.0 + rx * a0.cos(), cp.1 + ry * a0.sin());
            let p1 = (cp.0 + rx * a1.cos(), cp.1 + ry * a1.sin());
            line_soft(buf, w, h, p0, p1, sc, 0.45, 1.0, 0.85);
        }
        // pulso externo
        let ph = (t * 0.55).rem_euclid(1.0);
        ring_soft(buf, w, h, cp.0, cp.1, rx * (1.0 + 0.12 * ph), ry * (1.0 + 0.12 * ph), sc, (1.0 - ph) * 0.35);
        // marcador central
        for a in 0..4 {
            let ang = a as f32 * TAU / 4.0 + TAU / 8.0;
            let p0 = (cp.0 + rx * ang.cos() * 1.04, cp.1 + ry * ang.sin() * 1.04);
            let p1 = (cp.0 + rx * ang.cos() * 1.16, cp.1 + ry * ang.sin() * 1.16);
            line_soft(buf, w, h, p0, p1, sc, 0.7, 1.2, 0.95);
        }
        // cidades atingidas (anel quente) e fora da rota (anel ciano)
        for hc in &cs.hits {
            if let Some(&(_, lat, lon, _)) = geo_munis::MUNIS.get(hc.idx) {
                let hp = v.proj(lon, lat);
                ring_soft(buf, w, h, hp.0, hp.1, 8.0, 8.0, clouds::storm_color(0.9), 0.85);
                line_soft(buf, w, h, (cp.0, cp.1), hp, clouds::storm_color(0.8), 0.2, 0.6, 0.22);
            }
        }
        for hc in &cs.safe {
            if let Some(&(_, lat, lon, _)) = geo_munis::MUNIS.get(hc.idx) {
                let hp = v.proj(lon, lat);
                ring_soft(buf, w, h, hp.0, hp.1, 7.0, 7.0, (0.35, 0.9, 1.0), 0.6);
            }
        }
        // etiqueta
        let label = format!("Nuvem N{:02} selecionada", c.id + 1);
        let tw = font::text_width(&label, 1) + 14;
        let lx = (cp.0 as i32 - tw / 2).clamp(16, (w as i32 - tw - 16).max(16));
        let ly = (cp.1 - ry - 32.0).max(88.0) as i32;
        fill_rect(buf, w, h, lx, ly - 5, lx + tw, ly + 19, (0.0, 0.0, 0.0), 0.82);
        font::draw_text(buf, w, h, lx + 7, ly, &label, 1, pack(sc), 1.0);
    }
    if let Some(cs) = &scene.city_sel {
        let (name, lat, lon, _) = geo_munis::MUNIS[cs.idx];
        let p = v.proj(lon, lat);
        let ph = (t * 0.8).rem_euclid(1.0);
        ring_soft(buf, w, h, p.0, p.1, 6.0 + 12.0 * ph, 6.0 + 12.0 * ph, (0.45, 0.92, 1.0), (1.0 - ph) * 0.6);
        ring_soft(buf, w, h, p.0, p.1, 8.0, 8.0, (0.7, 0.97, 1.0), 0.9);
        for i in 0..4 {
            let ang = i as f32 * TAU / 4.0 + TAU / 8.0;
            line_soft(buf, w, h, (p.0 + 10.0 * ang.cos(), p.1 + 10.0 * ang.sin()), (p.0 + 14.0 * ang.cos(), p.1 + 14.0 * ang.sin()), (0.7, 0.97, 1.0), 0.6, 1.1, 0.9);
        }
        let label = format!("Cidade · {}", name);
        let tw = font::text_width(&label, 1) + 14;
        let lx = (p.0 as i32 + 18).clamp(16, (w as i32 - tw - 16).max(16));
        let ly = (p.1 as i32 - 26).clamp(88, (h as i32 - 100).max(88));
        fill_rect(buf, w, h, lx, ly - 5, lx + tw, ly + 19, (0.0, 0.0, 0.0), 0.82);
        font::draw_text(buf, w, h, lx + 7, ly, &label, 1, CYAN_U, 1.0);
    }
}

fn draw_scan(buf: &mut [u32], w: usize, h: usize, t: f32) {
    let band = 50.0;
    let y0 = (t * 26.0).rem_euclid(h as f32 + 160.0) - 80.0;
    let ya = (y0 - band).max(0.0) as usize;
    let yb = (y0 + band).min(h as f32 - 1.0) as usize;
    if yb <= ya {
        return;
    }
    for y in ya..=yb {
        let d = (y as f32 - y0).abs();
        let k = 0.020 * (1.0 - d / band).max(0.0);
        let base = y * w;
        for x in 0..w {
            let i = base + x;
            buf[i] = add(buf[i], (0.25, 1.0, 0.85), k);
        }
    }
}

// ---------------- HUD ----------------

fn utc_string() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 86400;
    format!("UTC {:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}


#[allow(clippy::too_many_arguments)]
fn draw_hud(
    buf: &mut [u32],
    w: usize,
    h: usize,
    v: &View,
    t: f32,
    fps: f32,
    paused: bool,
    mouse: Option<(f32, f32)>,
    scene: &Scene,
) {
    let wi = w as i32;
    let hi = h as i32;
    let plate = (0.0, 0.0, 0.0);

    // placas escuras para manter o HUD legivel sobre o mapa
    fill_rect(buf, w, h, 20, 10, 448, 82, plate, 0.88);
    fill_rect(buf, w, h, wi - 330, 8, wi - 20, 74, plate, 0.86);
    fill_rect(buf, w, h, 20, hi - 58, 540, hi - 14, plate, 0.82);
    let hint = "Scroll zoom · arrastar · / buscar · clique em nuvem/cidade · R reset · espaço pausa · ESC sair";
    let hint_w = font::text_width(hint, 1);
    fill_rect(buf, w, h, wi - 36 - hint_w, hi - 40, wi - 22, hi - 14, plate, 0.80);

    // cantoneiras
    let c = (0.16, 0.55, 0.48);
    let i = 12.0;
    let l = 20.0;
    let wf = w as f32;
    let hf = h as f32;
    line_1px(buf, w, h, (i, i), (i + l, i), c, 0.8);
    line_1px(buf, w, h, (i, i), (i, i + l), c, 0.8);
    line_1px(buf, w, h, (wf - i, i), (wf - i - l, i), c, 0.8);
    line_1px(buf, w, h, (wf - i, i), (wf - i, i + l), c, 0.8);
    line_1px(buf, w, h, (i, hf - i), (i + l, hf - i), c, 0.8);
    line_1px(buf, w, h, (i, hf - i), (i, hf - i - l), c, 0.8);
    line_1px(buf, w, h, (wf - i, hf - i), (wf - i - l, hf - i), c, 0.8);
    line_1px(buf, w, h, (wf - i, hf - i), (wf - i, hf - i - l), c, 0.8);

    // titulo
    font::draw_text(buf, w, h, 28, 17, "ORBITA // BRASIL", 3, 0xd8fff4, 1.0);
    font::draw_text(buf, w, h, 29, 45, "Satélites reais · nuvens GOES-16 · clima ao vivo", 1, TEXT_DIM, 0.98);

    let on = 0.55 + 0.45 * (t * 3.0).sin();
    for dy in 0..5 {
        for dx in 0..5 {
            let x = 28 + dx;
            let y = 65 + dy;
            if x < wi && y < hi {
                let idx = y as usize * w + x as usize;
                buf[idx] = add(buf[idx], (0.35, 1.0, 0.80), on * 0.9);
            }
        }
    }
    font::draw_text(buf, w, h, 40, 61, "AO VIVO", 1, TEXT_DIM, 0.98);

    // topo direito
    font::draw_text_right(buf, w, h, wi - 28, 14, &utc_string(), 2, TEXT, 0.98);
    font::draw_text_right(
        buf,
        w,
        h,
        wi - 28,
        38,
        &format!("{:.0} FPS · {} satélites (TLE real)", fps, scene.sats.len()),
        1,
        TEXT_DIM,
        0.98,
    );
    let cloud_line = match &scene.field {
        Some(f) => format!("Nuvens {} · {}", f.source, f.stamp),
        None => "Nuvens: baixando GOES-16…".to_string(),
    };
    font::draw_text_right(buf, w, h, wi - 28, 56, &cloud_line, 1, TEXT_FAINT, 1.0);

    if paused {
        let a = 0.55 + 0.45 * (t * 6.0).sin().abs();
        font::draw_text_center(buf, w, h, wi / 2, 18, "PAUSA", 2, 0xffc46a, a);
    }

    // leitura de coordenadas
    let (glon, glat) = match mouse {
        Some((mx, my)) => v.unproj(mx, my),
        None => (v.lon, v.lat),
    };
    let zoom = v.scale / (w.min(h) as f32 / BASE_DEG);
    let l1 = format!("LAT {:+.4}  ·  LON {:+.4}  ·  ZOOM {:.2}x", glat, glon, zoom);
    font::draw_text(buf, w, h, 28, hi - 50, &l1, 1, TEXT, 0.95);
    font::draw_text(buf, w, h, 28, hi - 30, "GOES-16 NASA GIBS · TLE Celestrak · clima Open-Meteo", 1, TEXT_FAINT, 1.0);
    font::draw_text_right(buf, w, h, wi - 28, hi - 30, hint, 1, TEXT_FAINT, 0.98);

    // barra de escala
    let ppd = v.scale;
    let km_per_px = 111.32 / ppd;
    let candidates = [50.0f32, 100.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0];
    let mut chosen = candidates[0];
    for &km in candidates.iter() {
        if km / km_per_px <= 170.0 {
            chosen = km;
        }
    }
    let px = chosen / km_per_px;
    let cx = wf * 0.5;
    let y = hf - 68.0;
    fill_rect(buf, w, h, (cx - px * 0.5 - 14.0) as i32, (y - 28.0) as i32, (cx + px * 0.5 + 14.0) as i32, (y + 9.0) as i32, plate, 0.70);
    line_1px(buf, w, h, (cx - px * 0.5, y), (cx + px * 0.5, y), (0.25, 0.9, 0.8), 0.85);
    line_1px(buf, w, h, (cx - px * 0.5, y - 4.0), (cx - px * 0.5, y + 4.0), (0.25, 0.9, 0.8), 0.85);
    line_1px(buf, w, h, (cx + px * 0.5, y - 4.0), (cx + px * 0.5, y + 4.0), (0.25, 0.9, 0.8), 0.85);
    font::draw_text_center(buf, w, h, cx as i32, (y - 22.0) as i32, &format!("{:.0} km", chosen), 1, TEXT_DIM, 0.95);

    // cursor
    if let Some((mx, my)) = mouse {
        let a = 0.45;
        line_1px(buf, w, h, (mx - 5.0, my), (mx + 5.0, my), (0.3, 0.9, 0.8), a);
        line_1px(buf, w, h, (mx, my - 5.0), (mx, my + 5.0), (0.3, 0.9, 0.8), a);
    }
}

// ---------------- busca ----------------

fn draw_search_ui(buf: &mut [u32], w: usize, h: usize, scene: &Scene) {
    fill_rect(buf, w, h, SB_X0, SB_Y0, SB_X1, SB_Y1, (0.0, 0.0, 0.0), 0.88);
    let (bc, ba) = if scene.search_focus { ((0.45, 0.92, 1.0), 0.98) } else { ((0.18, 0.52, 0.47), 0.85) };
    line_1px(buf, w, h, (SB_X0 as f32, SB_Y0 as f32), (SB_X1 as f32, SB_Y0 as f32), bc, ba);
    line_1px(buf, w, h, (SB_X1 as f32, SB_Y0 as f32), (SB_X1 as f32, SB_Y1 as f32), bc, ba);
    line_1px(buf, w, h, (SB_X1 as f32, SB_Y1 as f32), (SB_X0 as f32, SB_Y1 as f32), bc, ba);
    line_1px(buf, w, h, (SB_X0 as f32, SB_Y1 as f32), (SB_X0 as f32, SB_Y0 as f32), bc, ba);

    let ty = SB_Y0 + 8;
    let label = "Buscar cidade";
    font::draw_text(buf, w, h, SB_X0 + 12, ty, label, 1, if scene.search_focus { CYAN_U } else { TEXT_DIM }, 0.98);
    let vx = SB_X0 + 12 + font::text_width(label, 1) + 10;
    if scene.query.is_empty() {
        font::draw_text(
            buf,
            w,
            h,
            vx,
            ty,
            if scene.search_focus { "Digite o nome…" } else { "Pressione / ou clique aqui" },
            1,
            TEXT_FAINT,
            1.0,
        );
    } else {
        font::draw_text(buf, w, h, vx, ty, &scene.query, 1, TEXT_BRIGHT, 1.0);
    }
    if scene.search_focus {
        if (scene.t * 2.6).sin() > -0.2 {
            let cx = vx + font::text_width(&scene.query, 1) + 3;
            fill_rect(buf, w, h, cx, ty - 1, cx + 2, ty + 13, (0.55, 0.95, 1.0), 0.95);
        }
        font::draw_text_right(buf, w, h, SB_X1 - 10, ty, "Enter ir · Esc sair", 1, TEXT_FAINT, 1.0);
    }

    if scene.search_focus {
        let n = scene.results.len().min(6);
        if n == 0 && !scene.query.is_empty() {
            let y = SB_Y1 + 3;
            fill_rect(buf, w, h, SB_X0, y, SB_X0 + 320, y + 20, (0.0, 0.0, 0.0), 0.92);
            font::draw_text(buf, w, h, SB_X0 + 12, y + 4, "Nenhuma cidade encontrada", 1, TEXT_DIM, 0.95);
        }
        for i in 0..n {
            let idx = scene.results[i];
            let (name, _lat, _lon, cap) = geo_munis::MUNIS[idx];
            let y = SB_Y1 + 3 + i as i32 * 20;
            fill_rect(buf, w, h, SB_X0, y, SB_X0 + 340, y + 20, (0.0, 0.0, 0.0), 0.92);
            if i == scene.res_sel {
                fill_rect(buf, w, h, SB_X0 + 1, y + 1, SB_X0 + 339, y + 19, (0.09, 0.28, 0.26), 0.88);
                fill_rect(buf, w, h, SB_X0, y, SB_X0 + 2, y + 20, (0.45, 0.92, 1.0), 0.95);
            }
            let label = if cap { format!("{}  ·  capital", name) } else { name.to_string() };
            let col = if i == scene.res_sel { TEXT_BRIGHT } else { TEXT };
            font::draw_text(buf, w, h, SB_X0 + 12, y + 4, &label, 1, col, 0.98);
        }
    }
}

// ---------------- painel inferior direito ----------------

fn panel_height(scene: &Scene) -> i32 {
    let mut h = 0;
    if let Some(cs) = &scene.cloud_sel {
        h += 10 + 24; // titulo
        h += 17 * 2; // velocidade + cobertura
        h += 12; // separador
        h += 19 + 17 * cs.hits.len().max(1) as i32; // deve atingir
        h += 7;
        h += 19 + 17 * cs.safe.len().max(1) as i32; // nao deve atingir
        h += 12; // separador
        h += 17 + 24 + 17; // clima
        h += 12; // respiro inferior
    }
    if scene.city_sel.is_some() {
        if scene.cloud_sel.is_some() {
            h += 12 + 19 + 24 + 17 + 12;
        } else {
            h += 10 + 24 + 24 + 17 + 12;
        }
    }
    h
}

fn panel_rect(w: usize, h: usize, scene: &Scene) -> (i32, i32, i32, i32) {
    let ph = panel_height(scene);
    if ph <= 0 {
        return (0, 0, 0, 0);
    }
    let x1 = w as i32 - 20;
    let y1 = h as i32 - 62;
    let x0 = x1 - PANEL_W;
    let y0 = (y1 - ph).max(8);
    (x0, y0, x1, y1)
}

fn draw_weather_block(buf: &mut [u32], w: usize, h: usize, tx: i32, ry: &mut i32, x1: i32, wx: &Option<Weather>, done: bool) {
    match wx {
        Some(wx) => {
            let temp = format!("{:.0}°C", wx.temp);
            font::draw_text(buf, w, h, tx, *ry, &temp, 2, TEXT_BRIGHT, 1.0);
            let off = font::text_width(&temp, 2) + 10;
            let desc = font::fit_text(net::wmo_desc(wx.code), 1, x1 - 16 - (tx + off));
            font::draw_text(buf, w, h, tx + off, *ry + 5, &desc, 1, AMBER_U, 0.98);
            *ry += 24;
            let s = format!(
                "Umidade {:.0}% · vento {:.0} km/h {} · chuva {:.1} mm",
                wx.rh, wx.wind, net::cardinal(wx.wdir), wx.precip
            );
            font::draw_text(buf, w, h, tx, *ry, &font::fit_text(&s, 1, x1 - 16 - tx), 1, TEXT, 0.9);
            *ry += 17;
        }
        None if done => {
            font::draw_text(buf, w, h, tx, *ry + 4, "Sem dados de clima (offline)", 1, TEXT_DIM, 0.95);
            *ry += 24 + 17;
        }
        None => {
            font::draw_text(buf, w, h, tx, *ry + 4, "Carregando clima…", 1, TEXT_DIM, 0.95);
            *ry += 24 + 17;
        }
    }
}

fn draw_panel(buf: &mut [u32], w: usize, h: usize, scene: &Scene) {
    let (x0, y0, x1, y1) = panel_rect(w, h, scene);
    if x1 <= x0 {
        return;
    }
    fill_rect(buf, w, h, x0, y0, x1, y1, (0.0, 0.0, 0.0), 0.93);
    let bc = (0.16, 0.50, 0.45);
    line_1px(buf, w, h, (x0 as f32, y0 as f32), (x1 as f32, y0 as f32), bc, 0.95);
    line_1px(buf, w, h, (x1 as f32, y0 as f32), (x1 as f32, y1 as f32), bc, 0.95);
    line_1px(buf, w, h, (x1 as f32, y1 as f32), (x0 as f32, y1 as f32), bc, 0.95);
    line_1px(buf, w, h, (x0 as f32, y1 as f32), (x0 as f32, y0 as f32), bc, 0.95);
    // cantoneiras internas
    let c = (0.45, 0.95, 0.85);
    for (cx, cy, sx, sy) in [(x0 + 4, y0 + 4, 1.0, 1.0), (x1 - 4, y0 + 4, -1.0, 1.0), (x0 + 4, y1 - 4, 1.0, -1.0), (x1 - 4, y1 - 4, -1.0, -1.0)] {
        let (fx, fy) = (cx as f32, cy as f32);
        line_1px(buf, w, h, (fx, fy), (fx + 10.0 * sx, fy), c, 0.75);
        line_1px(buf, w, h, (fx, fy), (fx, fy + 10.0 * sy), c, 0.75);
    }

    // faixa de destaque lateral
    let accent = if let Some(cs) = &scene.cloud_sel {
        if scene.city_sel.is_some() { CYAN } else { clouds::storm_color((0.30 + cs.cluster.peak * 0.9).clamp(0.0, 1.0)) }
    } else {
        CYAN
    };
    fill_rect(buf, w, h, x0, y0 + 1, x0 + 3, y1 - 1, accent, 0.9);

    // botao fechar [X]
    let bx0 = x1 - 30;
    let by0 = y0 + 8;
    let hover = scene.mouse.map(|(mx, my)| mx >= bx0 as f32 && mx <= (x1 - 6) as f32 && my >= by0 as f32 && my <= (by0 + 20) as f32).unwrap_or(false);
    fill_rect(buf, w, h, bx0, by0, x1 - 8, by0 + 20, if hover { (0.35, 0.20, 0.12) } else { (0.05, 0.14, 0.13) }, 0.95);
    font::draw_text_center(buf, w, h, (bx0 + x1 - 8) / 2, by0 + 5, "X", 1, if hover { STORM_UI } else { TEXT_DIM }, 1.0);

    let tx = x0 + 16;
    let tr = x1 - 16;
    let mut ry = y0 + 10;

    if let Some(cs) = &scene.cloud_sel {
        let c = &cs.cluster;
        let c_acc = pack(clouds::storm_color((0.28 + c.peak * 0.9).clamp(0.0, 1.0)));
        font::draw_text(buf, w, h, tx, ry, &format!("Nuvem N{:02}", c.id + 1), 2, c_acc, 1.0);
        font::draw_text_right(buf, w, h, x1 - 38, ry + 4, clouds::classify(c), 1, c_acc, 0.95);
        ry += 24;

        // estatisticas principais
        let val_x = tx + 98;
        font::draw_text(buf, w, h, tx, ry, "Velocidade", 1, TEXT_DIM, 0.95);
        match &cs.wx {
            Some(wx) => {
                let to = (wx.wdir + 180.0).rem_euclid(360.0);
                let s = format!("{:.0} km/h → {} ({:.0}°)", wx.wind, net::cardinal(to), to);
                font::draw_text(buf, w, h, val_x, ry, &s, 1, TEXT_BRIGHT, 1.0);
            }
            None if cs.wx_done => font::draw_text(buf, w, h, val_x, ry, "—", 1, TEXT_DIM, 0.95),
            None => font::draw_text(buf, w, h, val_x, ry, "carregando…", 1, TEXT_DIM, 0.95),
        }
        ry += 17;
        font::draw_text(buf, w, h, tx, ry, "Cobertura", 1, TEXT_DIM, 0.95);
        let s = format!("{:.0}% · convecção {:.0}%", c.cover * 100.0, c.peak * 100.0);
        font::draw_text(buf, w, h, val_x, ry, &s, 1, TEXT, 0.95);
        ry += 17;

        // separador
        line_1px(buf, w, h, (tx as f32, ry as f32 + 4.0), (tr as f32, ry as f32 + 4.0), (0.14, 0.42, 0.38), 0.85);
        ry += 12;

        // cidades que deve atingir
        font::draw_text(buf, w, h, tx, ry, "DEVE ATINGIR", 1, AMBER_U, 1.0);
        ry += 19;
        if cs.hits.is_empty() {
            font::draw_text(buf, w, h, tx, ry, "Nenhuma cidade na rota direta", 1, TEXT_DIM, 0.95);
            ry += 17;
        } else {
            for hc in cs.hits.iter() {
                font::draw_text(buf, w, h, tx, ry, "▲", 1, STORM_UI, 0.95);
                let nm = font::fit_text(hc.name, 1, PANEL_W - 32 - 22 - 62);
                font::draw_text(buf, w, h, tx + 18, ry, &nm, 1, TEXT_BRIGHT, 0.97);
                font::draw_text_right(buf, w, h, tr, ry, &format!("{:.0}%", hc.prob), 1, STORM_UI, 1.0);
                ry += 17;
            }
        }
        ry += 7;

        // cidades que nao deve atingir
        font::draw_text(buf, w, h, tx, ry, "NÃO DEVE ATINGIR", 1, CYAN_U, 1.0);
        ry += 19;
        if cs.safe.is_empty() {
            font::draw_text(buf, w, h, tx, ry, "Nenhuma cidade próxima fora da rota", 1, TEXT_DIM, 0.95);
            ry += 17;
        } else {
            for hc in cs.safe.iter() {
                font::draw_text(buf, w, h, tx, ry, "•", 1, CYAN_U, 0.85);
                let nm = font::fit_text(hc.name, 1, PANEL_W - 32 - 22 - 62);
                font::draw_text(buf, w, h, tx + 18, ry, &nm, 1, TEXT, 0.93);
                font::draw_text_right(buf, w, h, tr, ry, &format!("{:.0}%", hc.prob), 1, CYAN_U, 0.9);
                ry += 17;
            }
        }

        // separador
        line_1px(buf, w, h, (tx as f32, ry as f32 + 4.0), (tr as f32, ry as f32 + 4.0), (0.14, 0.42, 0.38), 0.85);
        ry += 12;

        font::draw_text(buf, w, h, tx, ry, "CLIMA NO NÚCLEO", 1, TEXT_DIM, 0.95);
        ry += 17;
        draw_weather_block(buf, w, h, tx, &mut ry, x1, &cs.wx, cs.wx_done);
        ry += 12;
    }

    if let Some(city) = &scene.city_sel {
        let (name, _lat, _lon, cap) = geo_munis::MUNIS[city.idx];
        if scene.cloud_sel.is_some() {
            line_1px(buf, w, h, (tx as f32, ry as f32 + 4.0), (tr as f32, ry as f32 + 4.0), (0.14, 0.42, 0.38), 0.85);
            ry += 12;
            let head = format!("CIDADE · {}{}", name, if cap { " · CAPITAL" } else { "" });
            font::draw_text(buf, w, h, tx, ry, &font::fit_text(&head, 1, PANEL_W - 32), 1, CYAN_U, 1.0);
            ry += 19;
        } else {
            let nm = font::fit_text(name, 2, PANEL_W - 32 - 74);
            font::draw_text(buf, w, h, tx, ry, &nm, 2, CYAN_U, 1.0);
            if cap {
                font::draw_text_right(buf, w, h, tr, ry + 5, "CAPITAL", 1, TEXT_DIM, 0.95);
            }
            ry += 24;
        }
        draw_weather_block(buf, w, h, tx, &mut ry, x1, &city.wx, city.wx_done);
        let _ = &mut ry;
    }
}

fn draw_loading(buf: &mut [u32], w: usize, h: usize, t: f32, clouds_ok: bool, sats_ok: bool) {
    let bw = 470i32;
    let bh = 68i32;
    let x0 = w as i32 / 2 - bw / 2;
    let y0 = h as i32 / 2 - bh / 2;
    fill_rect(buf, w, h, x0, y0, x0 + bw, y0 + bh, (0.0, 0.0, 0.0), 0.93);
    let c = (0.16, 0.50, 0.45);
    line_1px(buf, w, h, (x0 as f32, y0 as f32), ((x0 + bw) as f32, y0 as f32), c, 0.95);
    line_1px(buf, w, h, ((x0 + bw) as f32, y0 as f32), ((x0 + bw) as f32, (y0 + bh) as f32), c, 0.95);
    line_1px(buf, w, h, ((x0 + bw) as f32, (y0 + bh) as f32), (x0 as f32, (y0 + bh) as f32), c, 0.95);
    line_1px(buf, w, h, (x0 as f32, (y0 + bh) as f32), (x0 as f32, y0 as f32), c, 0.95);
    let dots = ".".repeat((t * 2.5) as usize % 4);
    let msg = format!("Carregando dados reais de satélite{}", dots);
    font::draw_text(buf, w, h, x0 + 18, y0 + 14, &msg, 2, TEXT_BRIGHT, 1.0);
    let sub = format!(
        "GOES-16 {} · TLE Celestrak {} · clima Open-Meteo",
        if clouds_ok { "ok" } else { "…" },
        if sats_ok { "ok" } else { "…" }
    );
    font::draw_text(buf, w, h, x0 + 18, y0 + 42, &sub, 1, TEXT_DIM, 0.98);
}

// ---------------- execucao ----------------// ---------------- execucao ----------------

fn run() {
    let (mut cw, mut ch) = (1200usize, 760usize);
    let mut window = Window::new(
        "ORBITA // BRASIL",
        cw,
        ch,
        WindowOptions { resize: true, ..Default::default() },
    )
    .expect("nao foi possivel abrir a janela (X11/Wayland disponivel?)");
    window.set_target_fps(60);
    let mut scene = Scene::new(cw, ch);
    let mut buf = vec![0u32; cw * ch];
    let mut last = Instant::now();

    while window.is_open() {
        let (w, h) = window.get_size();
        if w == 0 || h == 0 {
            window.update();
            continue;
        }
        if w != cw || h != ch {
            cw = w;
            ch = h;
            scene.resize(w, h);
            buf = vec![0u32; w * h];
        }
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().clamp(0.0005, 0.1);
        last = now;

        let mouse = window.get_mouse_pos(MouseMode::Clamp);
        let down = window.get_mouse_down(MouseButton::Left);
        let scroll = window.get_scroll_wheel().map(|(_, y)| y as f32).unwrap_or(0.0);
        let pressed = window.get_keys_pressed(minifb::KeyRepeat::No);
        let repeat = window.get_keys_pressed(minifb::KeyRepeat::Yes);
        let held = window.get_keys();

        if scene.input(mouse, scroll, down, &pressed, &repeat, &held, dt) {
            break;
        }
        scene.update(dt);
        let inst = 1.0 / dt;
        scene.fps = scene.fps * 0.9 + inst * 0.1;
        scene.render(&mut buf);

        window.update_with_buffer(&buf, w, h).expect("falha ao desenhar buffer");
    }
}

fn write_ppm(path: &str, buf: &[u32], w: usize, h: usize) {
    let mut out = Vec::with_capacity(w * h * 3 + 32);
    out.extend_from_slice(format!("P6\n{} {}\n255\n", w, h).as_bytes());
    for &c in buf {
        out.push((c >> 16) as u8);
        out.push((c >> 8) as u8);
        out.push(c as u8);
    }
    std::fs::write(path, out).expect("falha ao gravar snapshot");
}

fn snapshot(path: &str, time: f32, zoom: f32, cloud: Option<usize>, city: Option<&str>, fly: bool) {
    let (w, h) = (1280usize, 800usize);
    let mut scene = Scene::new(w, h);
    scene.t = time;
    scene.cam.zoom = zoom;
    scene.cam.tzoom = zoom;
    scene.fps = 60.0;
    // aguarda carregamento real (nuvens GOES-16 + TLEs)
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline && (scene.field.is_none() || !scene.sats_loaded) {
        std::thread::sleep(Duration::from_millis(30));
        scene.poll();
    }
    if let Some(id) = cloud {
        let list = scene.clusters.clone();
        if let Some(c) = list.get(id).cloned() {
            println!("nuvem N{:02}: {} · lat {:.2} lon {:.2} · area {:.0} km2 · storm {:.2}", c.id + 1, clouds::classify(&c), c.lat, c.lon, c.area_km2, c.peak);
            scene.select_cloud(c);
            let dl = Instant::now() + Duration::from_secs(16);
            while Instant::now() < dl {
                std::thread::sleep(Duration::from_millis(30));
                scene.poll();
                if scene.cloud_sel.as_ref().map(|s| s.wx_done).unwrap_or(true) {
                    break;
                }
            }
        } else {
            println!("nuvem {} nao encontrada (total {})", id, list.len());
        }
    }
    if let Some(q) = city {
        let mut r = Vec::new();
        search::search(q, &mut r);
        if let Some(&idx) = r.first() {
            println!("cidade: {}", geo_munis::MUNIS[idx].0);
            scene.select_city(idx, fly);
            if fly {
                // aplica camera imediatamente para o snapshot
                scene.cam.lon = scene.cam.tlon;
                scene.cam.lat = scene.cam.tlat;
                scene.cam.zoom = scene.cam.tzoom;
            }
            let dl = Instant::now() + Duration::from_secs(16);
            while Instant::now() < dl {
                std::thread::sleep(Duration::from_millis(30));
                scene.poll();
                if scene.city_sel.as_ref().map(|s| s.wx_done).unwrap_or(true) {
                    break;
                }
            }
        } else {
            println!("cidade '{}' nao encontrada (base {}, resultados {})", q, geo_munis::MUNIS.len(), r.len());
        }
    }
    if let Ok(q) = std::env::var("ORBITA_QUERY") {
        scene.query = q;
        scene.search_focus = true;
        scene.refresh_results();
    }
    scene.mouse = Some((w as f32 * 0.62, h as f32 * 0.52));
    let mut buf = vec![0u32; w * h];
    scene.render(&mut buf);
    write_ppm(path, &buf, w, h);
    let src = scene.field.as_ref().map(|f| f.source).unwrap_or("sem nuvens");
    println!("snapshot: {} ({}x{}, t={}, zoom={}, nuvens={}, sats={}, clusters={})", path, w, h, time, zoom, src, scene.sats.len(), scene.clusters.len());
}

fn bench() {
    let (w, h) = (1280usize, 800usize);
    let mut scene = Scene::new(w, h);
    // dados sinteticos para nao depender de rede no benchmark
    let f = CloudField::synthetic();
    scene.clusters = clouds::clusters(&f);
    scene.field = Some(f);
    scene.sats = tle::fallback();
    scene.sats_loaded = true;
    scene.map_key = (1, 1, 1);
    let mut buf = vec![0u32; w * h];
    let t0 = Instant::now();
    scene.render(&mut buf);
    println!("primeiro frame (com nuvens): {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0);
    let n = 120;
    let t0 = Instant::now();
    for _ in 0..n {
        scene.t += 0.016;
        scene.render(&mut buf);
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!("estatico: {:.2} ms/frame ({:.0} fps)", ms, 1000.0 / ms);

    let t0 = Instant::now();
    for i in 0..n {
        scene.cam.lon = -53.0 + (i as f32 * 0.01).sin() * 6.0;
        scene.cam.zoom = 1.0 + (i as f32 * 0.05).sin().abs() * 3.0;
        scene.t += 0.016;
        scene.render(&mut buf);
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
    println!("movimento: {:.2} ms/frame ({:.0} fps)", ms, 1000.0 / ms);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--bench") {
        bench();
        return;
    }
    if let Some(i) = args.iter().position(|a| a == "--snapshot") {
        let path = args.get(i + 1).cloned().unwrap_or_else(|| "frame.ppm".to_string());
        let mut time = 3.0f32;
        let mut zoom = 1.0f32;
        if let Some(j) = args.iter().position(|a| a == "--time") {
            if let Some(v) = args.get(j + 1).and_then(|s| s.parse::<f32>().ok()) {
                time = v;
            }
        }
        if let Some(j) = args.iter().position(|a| a == "--zoom") {
            if let Some(v) = args.get(j + 1).and_then(|s| s.parse::<f32>().ok()) {
                zoom = v;
            }
        }
        let cloud = args
            .iter()
            .position(|a| a == "--cloud")
            .and_then(|j| args.get(j + 1))
            .and_then(|s| s.parse::<usize>().ok());
        let city = args.iter().position(|a| a == "--city").and_then(|j| args.get(j + 1)).map(|s| s.as_str());
        let fly = args.iter().any(|a| a == "--fly");
        snapshot(&path, time, zoom, cloud, city, fly);
        return;
    }
    run();
}
