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
const PANEL_W: i32 = 460;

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
const SB_Y0: i32 = 94;
const SB_X1: i32 = 424;
const SB_Y1: i32 = 124;
const SB_ROW_H: i32 = 26;
const SB_DROP_GAP: i32 = 6;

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
    nearest: &'static str,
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
    hover_cloud: Option<usize>,
    panel_anim: f32,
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
            hover_cloud: None,
            panel_anim: 0.0,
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
        let mut nearest = "—";
        let mut nd = f32::MAX;
        let cosl = cluster.lat.to_radians().cos().max(0.3) * 0.94;
        for &(nm, la, lo, _) in geo_munis::MUNIS.iter() {
            let dx = (lo - cluster.lon) * cosl;
            let dy = la - cluster.lat;
            let d = dx * dx + dy * dy;
            if d < nd {
                nd = d;
                nearest = nm;
            }
        }
        self.cloud_sel = Some(CloudSel { cluster, hits, safe, nearest, wx: None, wx_done: false, wx_lat: wlat, wx_lon: wlon });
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
            let dy0 = SB_Y1 + SB_DROP_GAP;
            let height = 8 + n as i32 * SB_ROW_H + 4;
            if mx >= SB_X0 as f32 && mx <= SB_X1 as f32 && my >= dy0 as f32 && my <= (dy0 + height) as f32 {
                for i in 0..n {
                    let ry = dy0 + 4 + i as i32 * SB_ROW_H;
                    if my >= ry as f32 && my < (ry + SB_ROW_H) as f32 {
                        let idx = self.results[i];
                        self.select_city(idx, true);
                        self.search_focus = false;
                        return;
                    }
                }
                return;
            }
        }
        // painel aberto: fecha no [X] e consome cliques
        if self.cloud_sel.is_some() || self.city_sel.is_some() {
            let (x0, y0, x1, y1) = panel_rect(self.w, self.h, self);
            if mx >= x0 as f32 && mx <= x1 as f32 && my >= y0 as f32 && my <= y1 as f32 {
                if mx >= (x1 - 58) as f32 && my <= (y0 + 56) as f32 {
                    self.clear_selection();
                }
                return;
            }
        }
        self.search_focus = false;
        let v = self.view();
        let (lon, lat) = v.unproj(mx, my);
        // 1) nuvem? (somente dentro do contorno demarcado)
        if let Some(i) = cluster_at(&self.clusters, lon, lat) {
            let c = self.clusters[i].clone();
            self.select_cloud(c);
            return;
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

    fn update_hover(&mut self) {
        self.hover_cloud = None;
        if self.dragging || self.search_focus {
            return;
        }
        let Some((mx, my)) = self.mouse else { return };
        if self.pointer_over_panel(Some((mx, my))) {
            return;
        }
        // HUDs superiores, busca e rodape
        if my < 90.0
            || (mx >= SB_X0 as f32 && mx <= SB_X1 as f32 && my >= SB_Y0 as f32 && my <= SB_Y1 as f32)
            || my > self.h as f32 - 72.0
        {
            return;
        }
        let v = self.view();
        let (lon, lat) = v.unproj(mx, my);
        self.hover_cloud = cluster_at(&self.clusters, lon, lat);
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
        if self.cloud_sel.is_some() || self.city_sel.is_some() {
            self.panel_anim = (self.panel_anim + dt * 5.5).min(1.0);
        } else {
            self.panel_anim = 0.0;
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
            // em zoom alto os rotulos do IBGE (com anticolisao) assumem; evita duplicidade
            let show_label = (idx < 8 && zoom >= 1.35 && zoom < 3.0) && idx != 2;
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
            // reserva a area do marcador/rotulo da cidade selecionada
            if let Some(cs) = &self.city_sel {
                let (sname, slat, slon, _) = geo_munis::MUNIS[cs.idx];
                let sp = v.proj(slon, slat);
                let slabel = format!("Cidade · {}", sname);
                let stw = font::text_width(&slabel, 1) as f32 + 30.0;
                let slx = (sp.0 + 18.0).clamp(16.0, (w as f32 - stw - 16.0).max(16.0));
                let sly = (sp.1 - 26.0).clamp(88.0, (h as f32 - 100.0).max(88.0));
                placed.push((slx - 8.0, sly - 17.0, slx + stw + 8.0));
                placed.push((slx - 8.0, sly, slx + stw + 8.0));
                placed.push((slx - 8.0, sly + 17.0, slx + stw + 8.0));
                placed.push((slx - 8.0, sly + 34.0, slx + stw + 8.0));
                placed.push((sp.0 - 18.0, sp.1 + 12.0, sp.0 + 18.0));
                // esconde rotulos vizinhos muito proximos do marcador
                near.retain(|&(_, i)| {
                    let (_, la, lo, _) = geo_munis::MUNIS[i];
                    let q = v.proj(lo, la);
                    !((q.0 - sp.0).abs() < 95.0 && (q.1 - sp.1).abs() < 55.0) || i == cs.idx
                });
                // mantem o proprio item selecionado fora para nao duplicar o rotulo
                near.retain(|&(_, i)| i != cs.idx);
            }
            near.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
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
                    if placed.iter().any(|&(px, py, pr)| (ly - py).abs() < 17.0 && lx < pr + 6.0 && lx + bw > px - 6.0) {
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
        self.update_hover();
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

/// Indice do agrupamento de nuvem que contem a celula (ou vizinha imediata) do ponto.
fn cluster_at(clusters: &[Cluster], lon: f32, lat: f32) -> Option<usize> {
    let cx = clouds::lon_to_cell(lon) as i32;
    let cy = clouds::lat_to_cell(lat) as i32;
    let mut best: Option<(i32, usize)> = None;
    for (i, c) in clusters.iter().enumerate() {
        for &(ex, ey) in &c.cells {
            let dx = (ex as i32 - cx).abs();
            let dy = (ey as i32 - cy).abs();
            if dx <= 1 && dy <= 1 {
                let d = dx + dy;
                if best.map(|b| d < b.0).unwrap_or(true) {
                    best = Some((d, i));
                }
            }
        }
    }
    best.map(|b| b.1)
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

fn cloud_screen_bbox(v: &View, c: &Cluster) -> Option<(f32, f32, f32, f32)> {
    let mut x0 = f32::MAX;
    let mut y0 = f32::MAX;
    let mut x1 = f32::MIN;
    let mut y1 = f32::MIN;
    for &(cx, cy) in &c.cells {
        let (a, b) = clouds::cell_bounds(cx, cy);
        let p0 = v.proj(a.0, a.1);
        let p1 = v.proj(b.0, b.1);
        x0 = x0.min(p0.0);
        y0 = y0.min(p0.1);
        x1 = x1.max(p1.0);
        y1 = y1.max(p1.1);
    }
    if x0 > x1 {
        None
    } else {
        Some((x0, y0, x1, y1))
    }
}

/// Contorno real da nuvem (arestas das celulas), com preenchimento suave,
/// pulso de opacidade e brilho correndo pelas bordas.
#[allow(clippy::too_many_arguments)]
fn draw_cloud_contour(buf: &mut [u32], w: usize, h: usize, v: &View, c: &Cluster, col: (f32, f32, f32), alpha: f32, fill_alpha: f32, t: f32, selected: bool) {
    let breathe = 0.75 + 0.25 * (t * 2.1).sin();
    let fa = fill_alpha * breathe;
    if fa > 0.0 {
        for &(cx, cy) in &c.cells {
            let (a, b) = clouds::cell_bounds(cx, cy);
            let p0 = v.proj(a.0, a.1);
            let p1 = v.proj(b.0, b.1);
            let x0 = p0.0.round() as i32;
            let y0 = p0.1.round() as i32;
            let x1 = (p1.0.round() as i32 - 1).max(x0);
            let y1 = (p1.1.round() as i32 - 1).max(y0);
            if x1 < 0 || y1 < 0 || x0 >= w as i32 || y0 >= h as i32 {
                continue;
            }
            fill_rect(buf, w, h, x0, y0, x1, y1, col, fa);
        }
    }
    let pulse = 0.84 + 0.16 * (t * 3.0).sin();
    let phase = (t * 2.2) as i32;
    let halo = if selected { 1.2 } else { 0.9 };
    for &(ex, ey, dir) in &c.edges {
        let (ga, gb) = clouds::edge_segment(ex, ey, dir);
        let pa = v.proj(ga.0, ga.1);
        let pb = v.proj(gb.0, gb.1);
        if (pa.0 < -10.0 && pb.0 < -10.0)
            || (pa.0 > w as f32 + 10.0 && pb.0 > w as f32 + 10.0)
            || (pa.1 < -10.0 && pb.1 < -10.0)
            || (pa.1 > h as f32 + 10.0 && pb.1 > h as f32 + 10.0)
        {
            continue;
        }
        let k = (ex as i32 + ey as i32 * 3 + dir as i32 + phase).rem_euclid(5);
        let boost = if k == 0 { 1.0 } else { 0.62 };
        line_soft(buf, w, h, pa, pb, col, 0.5 * halo, 0.9 * halo, (alpha * pulse * boost).min(1.0));
    }
    if selected {
        if let Some((x0, y0, x1, y1)) = cloud_screen_bbox(v, c) {
            let m = 9.0f32;
            let l = 12.0f32;
            let (cx0, cy0, cx1, cy1) = (x0 - m, y0 - m, x1 + m, y1 + m);
            let a = 0.62 + 0.32 * (t * 3.0).sin().abs();
            for (px, py, sx, sy) in [(cx0, cy0, 1.0, 1.0), (cx1, cy0, -1.0, 1.0), (cx0, cy1, 1.0, -1.0), (cx1, cy1, -1.0, -1.0)] {
                line_soft(buf, w, h, (px, py), (px + sx * l, py), col, 0.55, 0.9, a);
                line_soft(buf, w, h, (px, py), (px, py + sy * l), col, 0.55, 0.9, a);
            }
        }
    }
}

/// Etiqueta flutuante (pill) com marcador colorido.
#[allow(clippy::too_many_arguments)]
fn draw_chip_at(buf: &mut [u32], w: usize, h: usize, x0: i32, y0: i32, text: &str, col_u: u32, alpha: f32) -> (i32, i32, i32, i32) {
    let tw = font::text_width(text, 1);
    let bw = tw + 30;
    let bh = 26;
    let x0 = x0.clamp(12, (w as i32 - bw - 12).max(12));
    let y0 = y0.clamp(92, (h as i32 - bh - 72).max(92));
    let x1 = x0 + bw;
    let y1 = y0 + bh;
    round_rect_fill(buf, w, h, x0 + 2, y0 + 3, x1 + 2, y1 + 3, 12, (0.0, 0.0, 0.0), 0.35 * alpha);
    round_rect_fill(buf, w, h, x0, y0, x1, y1, 12, (0.012, 0.024, 0.028), 0.92 * alpha);
    round_rect_stroke(buf, w, h, x0, y0, x1, y1, 12, col_rgb(col_u), 0.65 * alpha);
    disc(buf, w, h, (x0 + 13) as f32, (y0 + 13) as f32, 3.0, col_rgb(col_u), 0.95 * alpha);
    font::draw_text(buf, w, h, x0 + 22, y0 + 6, text, 1, P_WHITE, alpha);
    (x0, y0, x1, y1)
}

#[allow(clippy::too_many_arguments)]
fn draw_chip_centered(buf: &mut [u32], w: usize, h: usize, cx: f32, top: f32, text: &str, col_u: u32, alpha: f32) {
    let bw = font::text_width(text, 1) + 30;
    let x0 = (cx - bw as f32 * 0.5) as i32;
    draw_chip_at(buf, w, h, x0, top as i32, text, col_u, alpha);
}

fn draw_selection(buf: &mut [u32], w: usize, h: usize, v: &View, t: f32, scene: &Scene) {
    // hover: contorno da nuvem sob o mouse + dica compacta
    if let Some(hi) = scene.hover_cloud {
        if let Some(c) = scene.clusters.get(hi) {
            let same = scene.cloud_sel.as_ref().map(|cs| cs.cluster.id == c.id).unwrap_or(false);
            if !same {
                let base = clouds::storm_color((0.35 + c.peak * 0.8).clamp(0.0, 1.0));
                let col = ((base.0 + 0.35).min(1.0), (base.1 + 0.35).min(1.0), (base.2 + 0.35).min(1.0));
                draw_cloud_contour(buf, w, h, v, c, col, 0.95, 0.055, t, false);
                if let Some((x0, y0, x1, _y1)) = cloud_screen_bbox(v, c) {
                    let (kind, _) = clouds::classify_parts(c);
                    let label = format!("{}  ·  analisar", kind);
                    draw_chip_centered(buf, w, h, (x0 + x1) * 0.5, y0 - 42.0, &label, pack(col), 0.94);
                }
            }
        }
    }
    if let Some(cs) = &scene.cloud_sel {
        let c = &cs.cluster;
        let sc = clouds::storm_color((0.35 + c.peak * 0.8).clamp(0.0, 1.0));
        draw_cloud_contour(buf, w, h, v, c, sc, 1.0, 0.075, t, true);
        let cp = v.proj(c.lon, c.lat);
        // cidades atingidas (anel quente pulsante) e fora da rota (anel ciano)
        for (i, hc) in cs.hits.iter().enumerate() {
            if let Some(&(_, lat, lon, _)) = geo_munis::MUNIS.get(hc.idx) {
                let hp = v.proj(lon, lat);
                let pr = 8.0 + 1.6 * (t * 3.4 + i as f32 * 1.1).sin();
                let hot = clouds::storm_color(0.9);
                ring_soft(buf, w, h, hp.0, hp.1, pr, pr, hot, 0.85);
                disc(buf, w, h, hp.0, hp.1, 2.2, hot, 0.95);
                line_soft(buf, w, h, (cp.0, cp.1), hp, clouds::storm_color(0.8), 0.18, 0.55, 0.24 + 0.10 * (t * 2.2 + i as f32).sin().abs());
            }
        }
        for (i, hc) in cs.safe.iter().enumerate() {
            if let Some(&(_, lat, lon, _)) = geo_munis::MUNIS.get(hc.idx) {
                let hp = v.proj(lon, lat);
                let pr = 7.0 + 1.2 * (t * 2.6 + i as f32 * 1.3).sin();
                ring_soft(buf, w, h, hp.0, hp.1, pr, pr, (0.35, 0.9, 1.0), 0.6);
            }
        }
        // etiqueta: tipo da nuvem (sem "Nuvem N01")
        let (kind, detail) = clouds::classify_parts(c);
        let label = if detail.is_empty() { kind.to_string() } else { format!("{} · {}", kind, detail) };
        if let Some((x0, y0, x1, _y1)) = cloud_screen_bbox(v, c) {
            draw_chip_centered(buf, w, h, (x0 + x1) * 0.5, y0 - 50.0, &label, pack(sc), 0.96);
        }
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
        draw_chip_at(buf, w, h, p.0 as i32 + 18, p.1 as i32 - 38, &label, CYAN_U, 0.95);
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

fn utc_clock() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 86400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

fn live_dot(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, col: (f32, f32, f32), t: f32, speed: f32, alpha: f32) {
    disc(buf, w, h, cx, cy, 3.2, col, 0.95 * alpha);
    let ph = (t * speed).rem_euclid(1.0);
    let pr = 4.0 + 7.0 * ph;
    ring_soft(buf, w, h, cx, cy, pr, pr, col, (1.0 - ph) * 0.55 * alpha);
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
    let wf = w as f32;
    let hf = h as f32;

    // cantoneiras
    let c = (0.16, 0.55, 0.48);
    let i = 12.0;
    let l = 20.0;
    line_1px(buf, w, h, (i, i), (i + l, i), c, 0.8);
    line_1px(buf, w, h, (i, i), (i, i + l), c, 0.8);
    line_1px(buf, w, h, (wf - i, i), (wf - i - l, i), c, 0.8);
    line_1px(buf, w, h, (wf - i, i), (wf - i, i + l), c, 0.8);
    line_1px(buf, w, h, (i, hf - i), (i + l, hf - i), c, 0.8);
    line_1px(buf, w, h, (i, hf - i), (i, hf - i - l), c, 0.8);
    line_1px(buf, w, h, (wf - i, hf - i), (wf - i - l, hf - i), c, 0.8);
    line_1px(buf, w, h, (wf - i, hf - i), (wf - i, hf - i - l), c, 0.8);

    // ---- cartao de titulo (canto superior esquerdo) ----
    let title = "ORBITA // BRASIL";
    let sub = "Satélites reais · nuvens GOES-16 · clima ao vivo";
    let tw = font::text_width(title, 3);
    let sw = font::text_width(sub, 1);
    let lx0 = 20;
    let ly0 = 10;
    let lw = tw.max(sw) + 27 + 18;
    let lx1 = (lx0 + lw).min(wi - 320);
    let ly1 = ly0 + 78;
    round_rect_fill(buf, w, h, lx0 + 2, ly0 + 5, lx1 + 2, ly1 + 5, 16, (0.0, 0.0, 0.0), 0.35);
    round_rect_fill(buf, w, h, lx0, ly0, lx1, ly1, 16, (0.012, 0.024, 0.028), 0.90);
    round_rect_top_glow(buf, w, h, lx0, ly0, lx1, 16, 18, (0.25, 0.95, 0.80), 0.075);
    round_rect_stroke(buf, w, h, lx0, ly0, lx1, ly1, 16, (0.12, 0.22, 0.22), 0.95);
    fill_rect(buf, w, h, lx0 + 14, ly0 + 11, lx0 + 17, ly0 + 33, (0.30, 0.95, 0.82), 0.95);
    line_1px(buf, w, h, (lx0 as f32 + 18.0, ly0 as f32 + 0.5), (lx1 as f32 - 18.0, ly0 as f32 + 0.5), (0.30, 0.95, 0.82), 0.45);
    font::draw_text(buf, w, h, lx0 + 27, ly0 + 10, title, 3, 0xdcfff5, 1.0);
    font::draw_text(buf, w, h, lx0 + 27, ly0 + 37, &font::fit_text(sub, 1, lx1 - (lx0 + 27) - 16), 1, TEXT_DIM, 0.98);
    live_dot(buf, w, h, (lx0 + 33) as f32, (ly0 + 65) as f32, (0.35, 1.0, 0.80), t, 0.9, 1.0);
    font::draw_text(buf, w, h, lx0 + 45, ly0 + 59, "AO VIVO", 1, 0x9defe0, 0.98);
    font::draw_text(buf, w, h, lx0 + 45 + font::text_width("AO VIVO", 1) + 10, ly0 + 59, "· tempo real", 1, TEXT_FAINT, 0.95);

    // ---- cartao de telemetria (canto superior direito) ----
    let clock = utc_clock();
    let l2 = format!("{:.0} FPS · {} satélites · TLE real", fps, scene.sats.len());
    let l3 = match &scene.field {
        Some(f) => format!("{} · {}", f.source, f.stamp),
        None => "GOES-16: baixando…".to_string(),
    };
    let utc_w = font::text_width("UTC", 1);
    let clk_row = utc_w + 12 + font::text_width(&clock, 2);
    let content_w = clk_row.max(font::text_width(&l2, 1)).max(font::text_width(&l3, 1));
    let rw = content_w + 34;
    let rx1 = wi - 20;
    let rx0 = rx1 - rw;
    let ry0 = 10;
    let ry1 = ry0 + 78;
    round_rect_fill(buf, w, h, rx0 + 2, ry0 + 5, rx1 + 2, ry1 + 5, 16, (0.0, 0.0, 0.0), 0.35);
    round_rect_fill(buf, w, h, rx0, ry0, rx1, ry1, 16, (0.012, 0.024, 0.028), 0.90);
    round_rect_top_glow(buf, w, h, rx0, ry0, rx1, 16, 18, (0.35, 0.90, 1.0), 0.06);
    round_rect_stroke(buf, w, h, rx0, ry0, rx1, ry1, 16, (0.12, 0.22, 0.22), 0.95);
    live_dot(buf, w, h, (rx0 + 18) as f32, (ry0 + 23) as f32, (0.35, 0.92, 1.0), t, 1.3, 1.0);
    font::draw_text(buf, w, h, rx0 + 29, ry0 + 15, "UTC", 1, TEXT_DIM, 0.98);
    font::draw_text_right(buf, w, h, rx1 - 16, ry0 + 10, &clock, 2, P_WHITE, 1.0);
    line_1px(buf, w, h, ((rx0 + 16) as f32, (ry0 + 41) as f32), ((rx1 - 16) as f32, (ry0 + 41) as f32), (0.13, 0.16, 0.17), 0.95);
    font::draw_text_right(buf, w, h, rx1 - 16, ry0 + 45, &l2, 1, TEXT, 0.95);
    font::draw_text_right(buf, w, h, rx1 - 16, ry0 + 59, &l3, 1, TEXT_DIM, 0.92);

    if paused {
        let a = 0.55 + 0.45 * (t * 6.0).sin().abs();
        let label = "PAUSA";
        let pw = font::text_width(label, 2) + 36;
        let px0 = wi / 2 - pw / 2;
        round_rect_fill(buf, w, h, px0, 16, px0 + pw, 52, 12, (0.10, 0.07, 0.03), 0.9);
        round_rect_stroke(buf, w, h, px0, 16, px0 + pw, 52, 12, (0.9, 0.65, 0.3), 0.8 * a);
        font::draw_text_center(buf, w, h, wi / 2, 24, label, 2, 0xffc46a, a);
    }

    // ---- leitura de coordenadas (canto inferior esquerdo) ----
    let (glon, glat) = match mouse {
        Some((mx, my)) => v.unproj(mx, my),
        None => (v.lon, v.lat),
    };
    let zoom = v.scale / (w.min(h) as f32 / BASE_DEG);
    let l1 = format!("LAT {:+.4}  ·  LON {:+.4}  ·  ZOOM {:.2}x", glat, glon, zoom);
    let src = "GOES-16 NASA GIBS · TLE Celestrak · clima Open-Meteo";
    let bw = font::text_width(&l1, 1).max(font::text_width(src, 1)) + 30 + 14;
    let bx0 = 20;
    let by1 = hi - 12;
    let by0 = by1 - 48;
    let bx1 = bx0 + bw;
    round_rect_fill(buf, w, h, bx0 + 2, by0 + 4, bx1 + 2, by1 + 4, 14, (0.0, 0.0, 0.0), 0.30);
    round_rect_fill(buf, w, h, bx0, by0, bx1, by1, 14, (0.012, 0.024, 0.028), 0.84);
    round_rect_stroke(buf, w, h, bx0, by0, bx1, by1, 14, (0.10, 0.18, 0.18), 0.9);
    let dot_a = 0.65 + 0.35 * (t * 2.0).sin().abs();
    disc(buf, w, h, (bx0 + 17) as f32, (by0 + 17) as f32, 2.6, (0.35, 0.95, 0.82), 0.9 * dot_a);
    ring_soft(buf, w, h, (bx0 + 17) as f32, (by0 + 17) as f32, 5.0, 5.0, (0.35, 0.95, 0.82), 0.35 * dot_a);
    font::draw_text(buf, w, h, bx0 + 30, by0 + 10, &l1, 1, TEXT_BRIGHT, 0.95);
    font::draw_text(buf, w, h, bx0 + 30, by0 + 27, &font::fit_text(src, 1, bw - 44), 1, TEXT_DIM, 0.88);

    // ---- dicas (canto inferior direito) ----
    let hint = "Scroll zoom · arrastar · / buscar · clique em nuvem/cidade · R reset · espaço pausa · ESC sair";
    let hw = font::text_width(hint, 1) + 28;
    let hx1 = wi - 20;
    let hx0 = hx1 - hw;
    let hy1 = hi - 12;
    let hy0 = hy1 - 30;
    round_rect_fill(buf, w, h, hx0, hy0, hx1, hy1, 11, (0.012, 0.024, 0.028), 0.74);
    round_rect_stroke(buf, w, h, hx0, hy0, hx1, hy1, 11, (0.10, 0.18, 0.18), 0.85);
    font::draw_text(buf, w, h, hx0 + 14, hy0 + 9, hint, 1, TEXT_DIM, 0.85);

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
    let (sx0, sy0, sx1, sy1) = ((cx - px * 0.5 - 18.0) as i32, (y - 32.0) as i32, (cx + px * 0.5 + 18.0) as i32, (y + 11.0) as i32);
    round_rect_fill(buf, w, h, sx0, sy0, sx1, sy1, 10, (0.012, 0.024, 0.028), 0.74);
    round_rect_stroke(buf, w, h, sx0, sy0, sx1, sy1, 10, (0.10, 0.18, 0.18), 0.85);
    line_1px(buf, w, h, (cx - px * 0.5, y), (cx + px * 0.5, y), (0.25, 0.9, 0.8), 0.9);
    line_1px(buf, w, h, (cx - px * 0.5, y - 4.0), (cx - px * 0.5, y + 4.0), (0.25, 0.9, 0.8), 0.9);
    line_1px(buf, w, h, (cx + px * 0.5, y - 4.0), (cx + px * 0.5, y + 4.0), (0.25, 0.9, 0.8), 0.9);
    font::draw_text_center(buf, w, h, cx as i32, (y - 26.0) as i32, &format!("{:.0} km", chosen), 1, TEXT, 0.95);

    // cursor
    if let Some((mx, my)) = mouse {
        let a = 0.45;
        line_1px(buf, w, h, (mx - 5.0, my), (mx + 5.0, my), (0.3, 0.9, 0.8), a);
        line_1px(buf, w, h, (mx, my - 5.0), (mx, my + 5.0), (0.3, 0.9, 0.8), a);
    }
}

// ---------------- busca ----------------

fn draw_search_ui(buf: &mut [u32], w: usize, h: usize, scene: &Scene) {
    let focus = scene.search_focus;
    let bc = if focus { (0.45, 0.94, 1.0) } else { (0.14, 0.30, 0.30) };
    let ba = if focus { 1.0 } else { 0.92 };
    let bf = if focus { (0.020, 0.038, 0.046) } else { (0.012, 0.024, 0.028) };

    // cartao da busca
    round_rect_fill(buf, w, h, SB_X0 + 2, SB_Y0 + 4, SB_X1 + 2, SB_Y1 + 4, 15, (0.0, 0.0, 0.0), 0.35);
    round_rect_fill(buf, w, h, SB_X0, SB_Y0, SB_X1, SB_Y1, 15, bf, 0.95);
    round_rect_stroke(buf, w, h, SB_X0, SB_Y0, SB_X1, SB_Y1, 15, bc, ba);
    if focus {
        let pulse = 0.45 + 0.30 * (scene.t * 3.0).sin().abs();
        line_soft(buf, w, h, ((SB_X0 + 18) as f32, SB_Y0 as f32 + 0.5), ((SB_X1 - 18) as f32, SB_Y0 as f32 + 0.5), (0.35, 0.90, 1.0), 0.3, 1.0, pulse);
    }
    let iy = SB_Y0 + 15;
    icon_search(buf, w, h, (SB_X0 + 22) as f32, iy as f32, col_rgb(if focus { CYAN_U } else { TEXT_DIM }), 0.95);
    let vx = SB_X0 + 40;
    let ty = SB_Y0 + 9;
    if scene.query.is_empty() {
        font::draw_text(buf, w, h, vx, ty, if focus { "Digite o nome da cidade…" } else { "Buscar cidade…" }, 1, if focus { TEXT_DIM } else { TEXT_FAINT }, 0.95);
    } else {
        font::draw_text(buf, w, h, vx, ty, &scene.query, 1, P_WHITE, 1.0);
    }
    if focus && (scene.t * 2.6).sin() > -0.25 {
        let cx = vx + font::text_width(&scene.query, 1) + 3;
        fill_rect(buf, w, h, cx, SB_Y0 + 8, cx + 2, SB_Y0 + 23, (0.55, 0.95, 1.0), 0.95);
    }
    // tecla de atalho
    let chip = if focus { "ENTER" } else { "/" };
    let cw = font::text_width(chip, 1) + 16;
    let cx1 = SB_X1 - 8;
    let cx0 = cx1 - cw;
    let cy0 = SB_Y0 + 6;
    let cy1 = SB_Y1 - 6;
    round_rect_fill(buf, w, h, cx0, cy0, cx1, cy1, 8, (0.055, 0.075, 0.085), 0.95);
    round_rect_stroke(buf, w, h, cx0, cy0, cx1, cy1, 8, if focus { (0.25, 0.50, 0.55) } else { (0.16, 0.26, 0.26) }, 0.9);
    font::draw_text_center(buf, w, h, (cx0 + cx1) / 2, cy0 + 4, chip, 1, if focus { CYAN_U } else { TEXT_DIM }, 0.95);

    if focus {
        let n = scene.results.len().min(6);
        let dy0 = SB_Y1 + SB_DROP_GAP;
        if n == 0 && !scene.query.is_empty() {
            let y1 = dy0 + 30;
            round_rect_fill(buf, w, h, SB_X0, dy0, SB_X1, y1, 12, (0.012, 0.024, 0.028), 0.95);
            round_rect_stroke(buf, w, h, SB_X0, dy0, SB_X1, y1, 12, (0.14, 0.30, 0.30), 0.95);
            font::draw_text(buf, w, h, SB_X0 + 34, dy0 + 8, "Nenhuma cidade encontrada", 1, TEXT_DIM, 0.95);
            icon_search(buf, w, h, (SB_X0 + 18) as f32, (dy0 + 14) as f32, col_rgb(TEXT_FAINT), 0.9);
        } else if n > 0 {
            let dh = 8 + n as i32 * SB_ROW_H + 4;
            round_rect_fill(buf, w, h, SB_X0 + 2, dy0 + 4, SB_X1 + 2, dy0 + dh + 4, 13, (0.0, 0.0, 0.0), 0.35);
            round_rect_fill(buf, w, h, SB_X0, dy0, SB_X1, dy0 + dh, 13, (0.012, 0.024, 0.028), 0.96);
            round_rect_stroke(buf, w, h, SB_X0, dy0, SB_X1, dy0 + dh, 13, (0.14, 0.30, 0.30), 0.95);
            for i in 0..n {
                let idx = scene.results[i];
                let (name, _lat, _lon, cap) = geo_munis::MUNIS[idx];
                let ry = dy0 + 4 + i as i32 * SB_ROW_H;
                let sel = i == scene.res_sel;
                if sel {
                    round_rect_fill(buf, w, h, SB_X0 + 5, ry, SB_X1 - 5, ry + SB_ROW_H - 2, 8, (0.05, 0.16, 0.17), 0.95);
                    fill_rect(buf, w, h, SB_X0 + 5, ry + 4, SB_X0 + 8, ry + SB_ROW_H - 6, (0.38, 0.92, 1.0), 0.95);
                }
                icon_pin(buf, w, h, (SB_X0 + 24) as f32, (ry + SB_ROW_H / 2 - 1) as f32, col_rgb(if sel { CYAN_U } else { TEXT_DIM }), if sel { 0.95 } else { 0.7 });
                let max_name = SB_X1 - SB_X0 - 130;
                let label = font::fit_text(name, 1, max_name);
                font::draw_text(buf, w, h, SB_X0 + 38, ry + 6, &label, 1, if sel { P_WHITE } else { TEXT }, if sel { 1.0 } else { 0.92 });
                if cap {
                    font::draw_text_right(buf, w, h, SB_X1 - 16, ry + 6, "CAPITAL", 1, AMBER_U, 0.95);
                }
            }
        }
    }
}

// ---------------- painel inferior direito ----------------
// Cartao preto fosco com cantos arredondados, tipografia branca em negrito,
// barras finas animadas, icones vetoriais e brilho neon na cor do destaque.

const PAD: i32 = 20;
const P_HDR: i32 = 58;
const P_STRIP: i32 = 70;
const P_ROW_H: i32 = 26;
const P_SEC_H: i32 = 26;

const P_WHITE: u32 = 0xf2f6f6;
const P_GRAY: u32 = 0x93a0a2;
const P_FAINT: u32 = 0x5f6b6d;
const P_ORANGE: u32 = 0xff8f66;
const P_CYAN: u32 = 0x86e4f4;

fn col_rgb(col: u32) -> (f32, f32, f32) {
    (
        ((col >> 16) & 0xff) as f32 / 255.0,
        ((col >> 8) & 0xff) as f32 / 255.0,
        (col & 0xff) as f32 / 255.0,
    )
}

fn ease_out(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    1.0 - (1.0 - x) * (1.0 - x)
}

#[allow(clippy::too_many_arguments)]
fn round_rect_fill(buf: &mut [u32], w: usize, h: usize, x0: i32, y0: i32, x1: i32, y1: i32, r: i32, col: (f32, f32, f32), alpha: f32) {
    if x1 < x0 || y1 < y0 || alpha <= 0.0 {
        return;
    }
    let r = r.min((y1 - y0) / 2).min((x1 - x0) / 2).max(0) as f32;
    for y in y0..=y1 {
        let d = (y - y0).min(y1 - y) as f32;
        let ins = if d < r { r - (r * r - (r - d) * (r - d)).max(0.0).sqrt() } else { 0.0 };
        fill_rect(buf, w, h, (x0 as f32 + ins).round() as i32, y, (x1 as f32 - ins).round() as i32, y, col, alpha);
    }
}

#[allow(clippy::too_many_arguments)]
fn round_rect_stroke(buf: &mut [u32], w: usize, h: usize, x0: i32, y0: i32, x1: i32, y1: i32, r: i32, col: (f32, f32, f32), alpha: f32) {
    if x1 < x0 || y1 < y0 || alpha <= 0.0 {
        return;
    }
    let r = r.min((y1 - y0) / 2).min((x1 - x0) / 2).max(0) as f32;
    let (a, b, c, d) = (x0 as f32, y0 as f32, x1 as f32, y1 as f32);
    line_1px(buf, w, h, (a + r, b), (c - r, b), col, alpha);
    line_1px(buf, w, h, (a + r, d), (c - r, d), col, alpha);
    line_1px(buf, w, h, (a, b + r), (a, d - r), col, alpha);
    line_1px(buf, w, h, (c, b + r), (c, d - r), col, alpha);
    for (cx, cy, a0) in [(a + r, b + r, 180.0f32), (c - r, b + r, 270.0), (c - r, d - r, 0.0), (a + r, d - r, 90.0)] {
        let n = 6;
        let mut prev = (cx + r * a0.to_radians().cos(), cy + r * a0.to_radians().sin());
        for i in 1..=n {
            let ang = (a0 + 90.0 * i as f32 / n as f32).to_radians();
            let p = (cx + r * ang.cos(), cy + r * ang.sin());
            line_1px(buf, w, h, prev, p, col, alpha);
            prev = p;
        }
    }
}

/// Faixa de brilho suave no topo interno de um cartao arredondado.
#[allow(clippy::too_many_arguments)]
fn round_rect_top_glow(buf: &mut [u32], w: usize, h: usize, x0: i32, y0: i32, x1: i32, r: i32, rows: i32, col: (f32, f32, f32), alpha: f32) {
    let rf = r as f32;
    for i in 0..rows {
        let d = i as f32;
        let ins = if d < rf { rf - (rf * rf - (rf - d) * (rf - d)).max(0.0).sqrt() } else { 0.0 };
        let a = alpha * (1.0 - d / rows as f32).powf(1.6);
        fill_rect(buf, w, h, (x0 as f32 + ins).round() as i32, y0 + i, (x1 as f32 - ins).round() as i32, y0 + i, col, a);
    }
}

fn disc(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, r: f32, col: (f32, f32, f32), alpha: f32) {
    let ri = r.ceil() as i32;
    for dy in -ri..=ri {
        let d = (r * r - (dy * dy) as f32).max(0.0).sqrt();
        for dx in -(d as i32)..=(d as i32) {
            let px = cx as i32 + dx;
            let py = cy as i32 + dy;
            if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                let i = py as usize * w + px as usize;
                buf[i] = blend(buf[i], col, alpha);
            }
        }
    }
}

fn arc_seg(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, c: (f32, f32, f32), alpha: f32) {
    let n = (((a1 - a0).abs() / 12.0).ceil() as usize).max(4);
    let mut prev = (cx + r * a0.to_radians().cos(), cy + r * a0.to_radians().sin());
    for i in 1..=n {
        let a = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
        let p = (cx + r * a.cos(), cy + r * a.sin());
        line_soft(buf, w, h, prev, p, c, 0.95, 0.55, alpha);
        prev = p;
    }
}

fn icon_cloud(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, s: f32, c: (f32, f32, f32), alpha: f32) {
    arc_seg(buf, w, h, cx - 5.2 * s, cy + 2.0 * s, 3.1 * s, 90.0, 270.0, c, alpha);
    arc_seg(buf, w, h, cx, cy + 0.1 * s, 5.1 * s, 205.0, 340.0, c, alpha);
    arc_seg(buf, w, h, cx + 6.0 * s, cy + 2.0 * s, 3.1 * s, 270.0, 450.0, c, alpha);
    line_soft(buf, w, h, (cx - 5.2 * s, cy + 5.1 * s), (cx + 6.0 * s, cy + 5.1 * s), c, 0.95, 0.55, alpha);
}

fn icon_wind(buf: &mut [u32], w: usize, h: usize, x: f32, y: f32, c: (f32, f32, f32), alpha: f32) {
    line_soft(buf, w, h, (x + 1.0, y + 4.0), (x + 13.0, y + 4.0), c, 0.95, 0.5, alpha);
    line_soft(buf, w, h, (x + 1.0, y + 8.0), (x + 10.0, y + 8.0), c, 0.95, 0.5, alpha);
    line_soft(buf, w, h, (x + 1.0, y + 12.0), (x + 12.0, y + 12.0), c, 0.95, 0.5, alpha);
    line_1px(buf, w, h, (x + 13.0, y + 4.0), (x + 14.5, y + 1.8), c, alpha);
    line_1px(buf, w, h, (x + 10.0, y + 8.0), (x + 11.5, y + 5.8), c, alpha);
}

fn icon_target(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, c: (f32, f32, f32), alpha: f32) {
    ring_soft(buf, w, h, cx, cy, 5.0, 5.0, c, alpha);
    disc(buf, w, h, cx, cy, 1.6, c, alpha);
    line_1px(buf, w, h, (cx - 8.0, cy), (cx - 5.8, cy), c, alpha);
    line_1px(buf, w, h, (cx + 5.8, cy), (cx + 8.0, cy), c, alpha);
    line_1px(buf, w, h, (cx, cy - 8.0), (cx, cy - 5.8), c, alpha);
    line_1px(buf, w, h, (cx, cy + 5.8), (cx, cy + 8.0), c, alpha);
}

fn icon_bolt(buf: &mut [u32], w: usize, h: usize, x: f32, y: f32, c: (f32, f32, f32), alpha: f32) {
    let p = [
        (x + 10.0, y + 1.0),
        (x + 4.0, y + 8.5),
        (x + 8.0, y + 8.5),
        (x + 5.0, y + 15.0),
    ];
    for s in p.windows(2) {
        line_soft(buf, w, h, s[0], s[1], c, 1.0, 0.8, alpha);
    }
}

fn icon_pin(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, c: (f32, f32, f32), alpha: f32) {
    ring_soft(buf, w, h, cx, cy - 2.5, 4.2, 4.2, c, alpha);
    line_soft(buf, w, h, (cx - 3.4, cy + 0.3), (cx, cy + 6.6), c, 0.95, 0.5, alpha);
    line_soft(buf, w, h, (cx + 3.4, cy + 0.3), (cx, cy + 6.6), c, 0.95, 0.5, alpha);
    disc(buf, w, h, cx, cy - 2.5, 1.4, c, alpha);
}

fn icon_tri(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, c: (f32, f32, f32), alpha: f32) {
    line_soft(buf, w, h, (cx, cy - 4.5), (cx - 5.0, cy + 3.5), c, 0.95, 0.5, alpha);
    line_soft(buf, w, h, (cx - 5.0, cy + 3.5), (cx + 5.0, cy + 3.5), c, 0.95, 0.5, alpha);
    line_soft(buf, w, h, (cx + 5.0, cy + 3.5), (cx, cy - 4.5), c, 0.95, 0.5, alpha);
}

fn icon_check(buf: &mut [u32], w: usize, h: usize, x: f32, y: f32, c: (f32, f32, f32), alpha: f32) {
    line_soft(buf, w, h, (x + 1.0, y + 6.5), (x + 4.5, y + 10.0), c, 1.0, 0.5, alpha);
    line_soft(buf, w, h, (x + 4.5, y + 10.0), (x + 11.0, y + 2.0), c, 1.0, 0.5, alpha);
}

fn icon_thermo(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, c: (f32, f32, f32), alpha: f32) {
    line_1px(buf, w, h, (cx - 2.5, cy - 6.0), (cx - 2.5, cy + 2.0), c, alpha);
    line_1px(buf, w, h, (cx + 2.5, cy - 6.0), (cx + 2.5, cy + 2.0), c, alpha);
    line_1px(buf, w, h, (cx - 2.5, cy - 6.0), (cx + 2.5, cy - 6.0), c, alpha);
    ring_soft(buf, w, h, cx, cy + 4.5, 3.2, 3.2, c, alpha);
    disc(buf, w, h, cx, cy + 4.5, 1.3, c, alpha);
    line_1px(buf, w, h, (cx, cy - 2.5), (cx, cy + 2.5), c, alpha);
}

fn icon_drop(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, c: (f32, f32, f32), alpha: f32) {
    line_soft(buf, w, h, (cx, cy - 6.5), (cx - 3.8, cy + 1.0), c, 0.95, 0.5, alpha);
    line_soft(buf, w, h, (cx, cy - 6.5), (cx + 3.8, cy + 1.0), c, 0.95, 0.5, alpha);
    ring_soft(buf, w, h, cx, cy + 2.4, 3.8, 3.8, c, alpha);
    disc(buf, w, h, cx, cy + 2.4, 1.4, c, alpha);
}

fn icon_search(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, c: (f32, f32, f32), alpha: f32) {
    ring_soft(buf, w, h, cx - 1.0, cy - 1.0, 4.4, 4.4, c, alpha);
    line_soft(buf, w, h, (cx + 2.4, cy + 2.4), (cx + 6.6, cy + 6.6), c, 1.0, 0.5, alpha);
}

fn wmo_color(code: i32) -> u32 {
    match code {
        0 | 1 => AMBER_U,
        2 => P_WHITE,
        3 | 45 | 48 => 0xa9d9e6,
        51..=67 | 80..=82 => CYAN_U,
        71..=77 | 85 | 86 => 0xd8f4ff,
        95..=99 => STORM_UI,
        _ => TEXT,
    }
}

fn draw_wx_icon(buf: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, code: i32, col: u32, alpha: f32) {
    let c = col_rgb(col);
    let storm = matches!(code, 95..=99);
    let rain = matches!(code, 51..=67 | 80..=82);
    let snow = matches!(code, 71..=77 | 85 | 86);
    let clear = matches!(code, 0 | 1);
    if clear {
        ring_soft(buf, w, h, cx, cy, 4.8, 4.8, c, alpha);
        for i in 0..8 {
            let a = i as f32 * TAU / 8.0;
            line_1px(
                buf, w, h,
                (cx + 7.2 * a.cos(), cy + 7.2 * a.sin()),
                (cx + 10.2 * a.cos(), cy + 10.2 * a.sin()),
                c, alpha,
            );
        }
        return;
    }
    if code == 2 {
        ring_soft(buf, w, h, cx + 7.0, cy - 7.0, 3.0, 3.0, (0.86, 0.62, 0.30), alpha);
    }
    let cyc = if rain || storm || snow { cy - 3.5 } else { cy };
    icon_cloud(buf, w, h, cx, cyc, 1.15, c, alpha);
    if storm {
        let p = [(cx + 1.0, cyc + 6.5), (cx - 2.0, cyc + 10.5), (cx + 1.2, cyc + 11.0), (cx - 1.0, cyc + 15.5)];
        for s in p.windows(2) {
            line_soft(buf, w, h, s[0], s[1], (1.0, 0.55, 0.30), 1.0, 0.7, alpha);
        }
    } else if rain {
        for dx in [-5.0f32, 0.0, 5.0] {
            line_soft(buf, w, h, (cx + dx, cyc + 7.0), (cx + dx - 1.8, cyc + 12.0), c, 0.95, 0.5, alpha);
        }
    } else if snow {
        for dx in [-5.0f32, 0.0, 5.0] {
            disc(buf, w, h, cx + dx, cyc + 9.5, 1.2, c, alpha);
        }
    }
}

/// Barra fina arredondada com preenchimento animado e ponto de brilho na ponta.
#[allow(clippy::too_many_arguments)]
fn round_bar(buf: &mut [u32], w: usize, h: usize, x0: i32, y: i32, x1: i32, frac: f32, col: (f32, f32, f32), alpha: f32, progress: f32) {
    round_rect_fill(buf, w, h, x0, y, x1, y + 3, 1, (0.13, 0.15, 0.16), 0.95 * alpha.min(1.0));
    let f = (frac * progress).clamp(0.0, 1.0);
    let fw = ((x1 - x0) as f32 * f) as i32;
    if fw > 1 {
        round_rect_fill(buf, w, h, x0, y, x0 + fw, y + 3, 1, col, alpha);
        if fw > 3 {
            disc(buf, w, h, (x0 + fw) as f32, (y + 1) as f32, 1.7, (1.0, 1.0, 1.0), 0.55 * alpha);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn kv_line(buf: &mut [u32], w: usize, h: usize, x: i32, y: i32, parts: &[(&str, &str)], val_col: u32, lab_col: u32, max_x: i32, alpha: f32) {
    let mut cx = x;
    for (i, (lab, val)) in parts.iter().enumerate() {
        if i > 0 {
            let sep = "  ·  ";
            let sw = font::text_width(sep, 1);
            if cx + sw > max_x {
                break;
            }
            font::draw_text(buf, w, h, cx, y, sep, 1, 0x4c585a, 0.9 * alpha);
            cx += sw;
        }
        let lw = font::text_width(lab, 1);
        let vw = font::text_width(val, 1);
        if cx + lw + 4 + vw > max_x {
            break;
        }
        font::draw_text(buf, w, h, cx, y, lab, 1, lab_col, 0.95 * alpha);
        cx += lw + 4;
        font::draw_text(buf, w, h, cx, y, val, 1, val_col, alpha);
        cx += vw;
    }
}

fn arrow_for(deg: f32) -> &'static str {
    let d = deg.rem_euclid(360.0);
    if d >= 315.0 || d < 45.0 {
        "↑"
    } else if d < 135.0 {
        "→"
    } else if d < 225.0 {
        "↓"
    } else {
        "←"
    }
}

fn fmt_area(km2: f32) -> String {
    if km2 >= 1_000_000.0 {
        format!("{:.1} mi km²", km2 / 1_000_000.0).replace('.', ",")
    } else if km2 >= 1000.0 {
        format!("{:.0} mil km²", km2 / 1000.0).replace('.', ",")
    } else {
        format!("{:.0} km²", km2)
    }
}

fn cap_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn big_value(buf: &mut [u32], w: usize, h: usize, x: i32, y: i32, num: &str, unit: &str, col: u32, unit_col: u32, alpha: f32) {
    font::draw_text(buf, w, h, x, y, num, 3, col, alpha);
    let nx = x + font::text_width(num, 3) + 6;
    font::draw_text(buf, w, h, nx, y + 11, unit, 1, unit_col, 0.95 * alpha);
}

#[allow(clippy::too_many_arguments)]
fn section_header(buf: &mut [u32], w: usize, h: usize, tx: i32, tr: i32, ry: i32, label: &str, count: &str, col_u: u32, accent: (f32, f32, f32), pa: f32) {
    fill_rect(buf, w, h, tx, ry + 2, tx + 3, ry + 14, accent, 0.95 * pa);
    font::draw_text(buf, w, h, tx + 11, ry, label, 1, col_u, pa);
    font::draw_text_right(buf, w, h, tr, ry, count, 1, P_FAINT, 0.95 * pa);
}

fn panel_height(scene: &Scene) -> i32 {
    let cloud = scene.cloud_sel.is_some();
    let city = scene.city_sel.is_some();
    if !cloud && !city {
        return 0;
    }
    let mut h = P_HDR;
    if let Some(cs) = &scene.cloud_sel {
        h += P_STRIP + 22; // metricas + legenda
        h += 6;
        h += P_SEC_H + P_ROW_H * cs.hits.len().max(1) as i32;
        h += 6;
        h += P_SEC_H + P_ROW_H * cs.safe.len().max(1) as i32;
        h += 13; // divisor
        h += 22; // rotulo clima
        h += 36 + 22;
        h += 16; // respiro
    }
    if scene.city_sel.is_some() {
        if cloud {
            h += 13 + 26 + 26 + 20 + 14;
        } else {
            h += 42 + 4 + P_STRIP + 22 + 16;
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
    let y1 = h as i32 - 58;
    let x0 = x1 - PANEL_W;
    let y0 = (y1 - ph).max(8);
    (x0, y0, x1, y1)
}

#[allow(clippy::too_many_arguments)]
fn draw_panel(buf: &mut [u32], w: usize, h: usize, scene: &Scene) {
    let (x0, y0f, x1, y1f) = panel_rect(w, h, scene);
    if x1 <= x0 {
        return;
    }
    let p = scene.panel_anim.clamp(0.0, 1.0);
    if p <= 0.0 {
        return;
    }
    let e = 1.0 - (1.0 - p).powi(3);
    let pa = (0.25 + 0.75 * e).min(1.0);
    let dy = ((1.0 - e) * 16.0).round() as i32;
    let y0 = y0f + dy;
    let y1 = y1f + dy;
    let anim = (p * 1.15).min(1.0);
    let tx = x0 + PAD;
    let tr = x1 - PAD;

    let storm = scene
        .cloud_sel
        .as_ref()
        .map(|cs| clouds::storm_color((0.30 + cs.cluster.peak * 0.9).clamp(0.0, 1.0)));
    let accent_u: u32 = if scene.city_sel.is_some() && scene.cloud_sel.is_none() {
        P_CYAN
    } else if let Some(s) = storm {
        pack(s)
    } else {
        P_CYAN
    };
    let accent = col_rgb(accent_u);
    let white = P_WHITE;
    let gray = P_GRAY;
    let faint = P_FAINT;

    // cartao preto fosco com borda fina, brilho superior e shimmer leve
    round_rect_fill(buf, w, h, x0 + 2, y0 + 5, x1 + 2, y1 + 5, 20, (0.0, 0.0, 0.0), 0.35 * pa);
    round_rect_fill(buf, w, h, x0, y0, x1, y1, 18, (0.022, 0.026, 0.030), 0.95 * pa);
    round_rect_top_glow(buf, w, h, x0, y0, x1, 18, 22, accent, 0.10 * pa);
    round_rect_stroke(buf, w, h, x0, y0, x1, y1, 18, (0.14, 0.20, 0.20), 0.95 * pa);
    line_1px(buf, w, h, (x0 as f32 + 22.0, y0 as f32 + 1.0), (x1 as f32 - 22.0, y0 as f32 + 1.0), accent, 0.55 * pa);
    let span = (x1 - x0 - 44) as f32;
    if span > 160.0 {
        let sw = 72.0;
        let sx = x0 as f32 + 22.0 + ((scene.t * 46.0).rem_euclid(span + sw)) - sw;
        let a0 = sx.max(x0 as f32 + 24.0);
        let a1 = (sx + sw).min(x1 as f32 - 24.0);
        if a1 > a0 {
            line_soft(buf, w, h, (a0, y0 as f32 + 1.0), (a1, y0 as f32 + 1.0), accent, 0.5, 0.8, 0.50 * pa);
        }
    }

    // botao fechar
    let bx1 = tr;
    let bx0 = bx1 - 28;
    let by0 = y0 + 18;
    let by1 = by0 + 28;
    let hover = scene
        .mouse
        .map(|(mx, my)| mx >= bx0 as f32 && mx <= bx1 as f32 && my >= by0 as f32 && my <= by1 as f32)
        .unwrap_or(false);
    round_rect_fill(buf, w, h, bx0, by0, bx1, by1, 14, if hover { (0.24, 0.12, 0.10) } else { (0.055, 0.068, 0.078) }, pa);
    round_rect_stroke(buf, w, h, bx0, by0, bx1, by1, 14, if hover { (0.80, 0.40, 0.28) } else { (0.22, 0.26, 0.27) }, pa);
    let xc = if hover { (1.0, 0.62, 0.50) } else { col_rgb(white) };
    line_soft(buf, w, h, ((bx0 + 9) as f32, (by0 + 9) as f32), ((bx1 - 9) as f32, (by1 - 9) as f32), xc, 0.9, 0.45, 0.95 * pa);
    line_soft(buf, w, h, ((bx1 - 9) as f32, (by0 + 9) as f32), ((bx0 + 9) as f32, (by1 - 9) as f32), xc, 0.9, 0.45, 0.95 * pa);

    // ---- cabecalho ----
    let ix = tx;
    let iy = y0 + 13;
    let hdr_r = tr - 38; // deixa espaco para o botao fechar
    round_rect_fill(buf, w, h, ix, iy, ix + 36, iy + 36, 11, accent, 0.14 * pa);
    round_rect_stroke(buf, w, h, ix, iy, ix + 36, iy + 36, 11, accent, 0.55 * pa);
    if let Some(cs) = &scene.cloud_sel {
        icon_cloud(buf, w, h, (ix + 18) as f32, (iy + 18) as f32, 1.35, accent, pa);
        let (kind, detail) = clouds::classify_parts(&cs.cluster);
        let obs = scene.field.as_ref().map(|f| f.stamp.as_str()).unwrap_or("");
        let sub = if obs.is_empty() {
            if detail.is_empty() {
                format!("Próxima a {}", cs.nearest)
            } else {
                format!("{} · próxima a {}", cap_first(detail), cs.nearest)
            }
        } else if detail.is_empty() {
            format!("Próxima a {} · GOES {}", cs.nearest, obs)
        } else {
            format!("{} · próxima a {} · GOES {}", cap_first(detail), cs.nearest, obs)
        };
        font::draw_text(buf, w, h, ix + 48, y0 + 13, &font::fit_text(kind, 2, hdr_r - (ix + 48)), 2, white, pa);
        font::draw_text(buf, w, h, ix + 48, y0 + 36, &font::fit_text(&sub, 1, hdr_r - (ix + 48)), 1, gray, 0.95 * pa);
    } else if let Some(city) = &scene.city_sel {
        let (name, _lat, _lon, cap) = geo_munis::MUNIS[city.idx];
        icon_pin(buf, w, h, (ix + 18) as f32, (iy + 18) as f32, accent, pa);
        let nm = font::fit_text(name, 2, hdr_r - (ix + 48));
        font::draw_text(buf, w, h, ix + 48, y0 + 13, &nm, 2, white, pa);
        font::draw_text(buf, w, h, ix + 48, y0 + 36, if cap { "Capital · IBGE" } else { "Município · IBGE" }, 1, accent_u, 0.95 * pa);
    }

    let mut ry = y0 + P_HDR;

    // ================= NUVEM =================
    if let Some(cs) = &scene.cloud_sel {
        let c = &cs.cluster;
        let cols = [tx, tx + PANEL_W / 3, tx + 2 * (PANEL_W / 3)];
        for sx in [cols[1] - 10, cols[2] - 10] {
            line_1px(buf, w, h, (sx as f32, (ry + 4) as f32), (sx as f32, (ry + P_STRIP - 18) as f32), (0.13, 0.15, 0.16), 0.95 * pa);
        }
        // coluna 1: velocidade
        let c0 = cols[0];
        font::draw_text(buf, w, h, c0, ry, "VELOCIDADE", 1, gray, 0.92 * pa);
        match &cs.wx {
            Some(wx) => {
                let to = (wx.wdir + 180.0).rem_euclid(360.0);
                big_value(buf, w, h, c0, ry + 15, &format!("{:.0}", wx.wind), "km/h", white, gray, pa);
                let sub = format!("{} {} · {:.0}°", arrow_for(to), net::cardinal(to), to);
                font::draw_text(buf, w, h, c0, ry + 46, &sub, 1, P_CYAN, 0.95 * pa);
            }
            None => {
                font::draw_text(buf, w, h, c0, ry + 15, "—", 3, gray, 0.9 * pa);
                if !cs.wx_done {
                    let dots = ".".repeat(((scene.t * 2.5) as usize) % 4);
                    font::draw_text(buf, w, h, c0, ry + 46, &format!("carregando{}", dots), 1, faint, 0.95 * pa);
                }
            }
        }
        // coluna 2: cobertura
        let c1 = cols[1];
        font::draw_text(buf, w, h, c1, ry, "COBERTURA", 1, gray, 0.92 * pa);
        big_value(buf, w, h, c1, ry + 15, &format!("{:.0}", c.cover * 100.0), "%", white, gray, pa);
        round_bar(buf, w, h, c1, ry + 49, c1 + 118, c.cover, (0.62, 0.86, 0.88), 0.95 * pa, anim);
        // coluna 3: conveccao
        let c2 = cols[2];
        font::draw_text(buf, w, h, c2, ry, "CONVECÇÃO", 1, gray, 0.92 * pa);
        big_value(buf, w, h, c2, ry + 15, &format!("{:.0}", c.peak * 100.0), "%", white, gray, pa);
        round_bar(buf, w, h, c2, ry + 49, c2 + 118, c.peak, storm.unwrap_or_else(|| col_rgb(P_ORANGE)), 1.0 * pa, anim);
        ry += P_STRIP;

        // legenda
        let cap = format!(
            "Área {}  ·  Raio {:.0} km  ·  Lat {:.2}°  ·  Lon {:.2}°",
            fmt_area(c.area_km2),
            c.radius * 111.0,
            c.lat,
            c.lon
        );
        font::draw_text(buf, w, h, tx, ry, &font::fit_text(&cap, 1, tr - tx), 1, faint, 0.95 * pa);
        ry += 22 + 6;

        // ---- deve atingir ----
        section_header(buf, w, h, tx, tr, ry, "DEVE ATINGIR", &if cs.hits.len() == 1 { "1 cidade".to_string() } else { format!("{} cidades", cs.hits.len()) }, P_ORANGE, col_rgb(P_ORANGE), pa);
        ry += P_SEC_H;
        if cs.hits.is_empty() {
            font::draw_text(buf, w, h, tx + 18, ry + 5, "Nenhuma cidade na rota direta", 1, gray, 0.9 * pa);
            ry += P_ROW_H;
        } else {
            for (i, hc) in cs.hits.iter().enumerate() {
                icon_tri(buf, w, h, (tx + 6) as f32, (ry + 8) as f32, col_rgb(P_ORANGE), 0.95 * pa);
                let nm = font::fit_text(hc.name, 1, tr - tx - 84);
                font::draw_text(buf, w, h, tx + 18, ry + 1, &nm, 1, white, pa);
                font::draw_text_right(buf, w, h, tr, ry + 1, &format!("{:.0}%", hc.prob), 1, P_ORANGE, pa);
                let pr = ease_out((anim * 1.35 - 0.06 * i as f32).clamp(0.0, 1.0));
                round_bar(buf, w, h, tx + 18, ry + 18, tr, hc.prob / 100.0, (1.0, 0.56, 0.38), 0.95 * pa, pr);
                ry += P_ROW_H;
            }
        }
        ry += 6;

        // ---- nao deve atingir ----
        section_header(buf, w, h, tx, tr, ry, "NÃO DEVE ATINGIR", &if cs.safe.len() == 1 { "1 cidade".to_string() } else { format!("{} cidades", cs.safe.len()) }, P_CYAN, col_rgb(P_CYAN), pa);
        ry += P_SEC_H;
        if cs.safe.is_empty() {
            font::draw_text(buf, w, h, tx + 18, ry + 5, "Nenhuma cidade próxima fora da rota", 1, gray, 0.9 * pa);
            ry += P_ROW_H;
        } else {
            for (i, hc) in cs.safe.iter().enumerate() {
                icon_check(buf, w, h, (tx + 1) as f32, (ry - 1) as f32, col_rgb(P_CYAN), 0.9 * pa);
                let nm = font::fit_text(hc.name, 1, tr - tx - 84);
                font::draw_text(buf, w, h, tx + 18, ry + 1, &nm, 1, white, 0.9 * pa);
                font::draw_text_right(buf, w, h, tr, ry + 1, &format!("{:.0}%", hc.prob), 1, P_CYAN, 0.95 * pa);
                let pr = ease_out((anim * 1.35 - 0.06 * i as f32).clamp(0.0, 1.0));
                round_bar(buf, w, h, tx + 18, ry + 18, tr, hc.prob / 100.0, (0.50, 0.86, 0.94), 0.85 * pa, pr);
                ry += P_ROW_H;
            }
        }
        ry += 6;
        line_1px(buf, w, h, (tx as f32, ry as f32), (tr as f32, ry as f32), (0.13, 0.15, 0.16), 0.95 * pa);
        ry += 7;

        // ---- clima no nucleo ----
        icon_thermo(buf, w, h, (tx + 6) as f32, (ry + 5) as f32, col_rgb(gray), 0.95 * pa);
        font::draw_text(buf, w, h, tx + 18, ry, "CLIMA NO NÚCLEO", 1, gray, 0.95 * pa);
        font::draw_text_right(buf, w, h, tr, ry, "Open-Meteo", 1, faint, 0.9 * pa);
        ry += 22;
        match &cs.wx {
            Some(wx) => {
                let temp = format!("{:.0}°C", wx.temp);
                font::draw_text(buf, w, h, tx, ry, &temp, 3, white, pa);
                let ox = tx + font::text_width(&temp, 3) + 12;
                let dcol = wmo_color(wx.code);
                let desc = font::fit_text(net::wmo_desc(wx.code), 1, (tr - 34) - ox);
                font::draw_text(buf, w, h, ox, ry + 12, &desc, 1, dcol, pa);
                draw_wx_icon(buf, w, h, (tr - 14) as f32, (ry + 12) as f32, wx.code, dcol, 0.95 * pa);
                ry += 36;
                let to = (wx.wdir + 180.0).rem_euclid(360.0);
                let rh = format!("{:.0}%", wx.rh);
                let wind = format!("{:.0} km/h {}", wx.wind, net::cardinal(to));
                let rain = format!("{:.1} mm", wx.precip);
                kv_line(buf, w, h, tx, ry, &[("Umidade", rh.as_str()), ("Vento", wind.as_str()), ("Chuva", rain.as_str())], white, gray, tr + 2, pa);
                ry += 22;
            }
            None if cs.wx_done => {
                font::draw_text(buf, w, h, tx, ry + 6, "Sem dados de clima (offline)", 1, gray, 0.9 * pa);
                ry += 36 + 22;
            }
            None => {
                let dots = ".".repeat(((scene.t * 2.5) as usize) % 4);
                font::draw_text(buf, w, h, tx, ry + 6, &format!("Carregando clima{}", dots), 1, gray, 0.9 * pa);
                ry += 36 + 22;
            }
        }
        ry += 16;
    }

    // ================= CIDADE =================
    if let Some(city) = &scene.city_sel {
        let (name, lat, lon, cap) = geo_munis::MUNIS[city.idx];
        if scene.cloud_sel.is_some() {
            // divisor + versao compacta
            line_1px(buf, w, h, (tx as f32, (ry + 6) as f32), (tr as f32, (ry + 6) as f32), (0.13, 0.15, 0.16), 0.95 * pa);
            ry += 13;
            icon_pin(buf, w, h, (tx + 7) as f32, (ry + 8) as f32, col_rgb(P_CYAN), pa);
            let nm = font::fit_text(name, 2, tr - tx - 22 - 10 - 78);
            font::draw_text(buf, w, h, tx + 22, ry, &nm, 2, white, pa);
            font::draw_text_right(buf, w, h, tr, ry + 4, if cap { "CAPITAL" } else { "MUNICÍPIO" }, 1, P_CYAN, 0.9 * pa);
            ry += 26;
            match &city.wx {
                Some(wx) => {
                    let temp = format!("{:.0}°C", wx.temp);
                    font::draw_text(buf, w, h, tx, ry, &temp, 2, white, pa);
                    let ox = tx + font::text_width(&temp, 2) + 10;
                    let dcol = wmo_color(wx.code);
                    let desc = font::fit_text(net::wmo_desc(wx.code), 1, (tr - 34) - ox);
                    font::draw_text(buf, w, h, ox, ry + 4, &desc, 1, dcol, 0.95 * pa);
                    draw_wx_icon(buf, w, h, (tr - 12) as f32, (ry + 8) as f32, wx.code, dcol, 0.92 * pa);
                    ry += 26;
                    let rh = format!("{:.0}%", wx.rh);
                    let wind = format!("{:.0} km/h {}", wx.wind, net::cardinal(wx.wdir));
                    let rain = format!("{:.1} mm", wx.precip);
                    let cl = format!("{:.0}%", wx.cloud);
                    kv_line(buf, w, h, tx, ry, &[("Umidade", rh.as_str()), ("Vento", wind.as_str()), ("Chuva", rain.as_str()), ("Nuvens", cl.as_str())], white, gray, tr + 2, pa);
                    ry += 20;
                }
                None => {
                    let msg = if city.wx_done { "Sem dados de clima (offline)".to_string() } else { let dots = ".".repeat(((scene.t * 2.5) as usize) % 4); format!("Carregando clima{}", dots) };
                    font::draw_text(buf, w, h, tx, ry + 4, &msg, 1, gray, 0.9 * pa);
                    ry += 26 + 20;
                }
            }
            ry += 14;
        } else {
            // painel completo da cidade
            let temp_str = city.wx.as_ref().map(|wx| format!("{:.0}°C", wx.temp)).unwrap_or_else(|| "—".to_string());
            let tw = font::text_width(&temp_str, 3);
            font::draw_text(buf, w, h, tx, ry, &temp_str, 3, white, pa);
            match &city.wx {
                Some(wx) => {
                    let dcol = wmo_color(wx.code);
                    let ox = tx + tw + 14;
                    let desc = font::fit_text(net::wmo_desc(wx.code), 2, (tr - 58) - ox);
                    font::draw_text(buf, w, h, ox, ry + 8, &desc, 2, dcol, pa);
                    draw_wx_icon(buf, w, h, (tr - 20) as f32, (ry + 14) as f32, wx.code, dcol, pa);
                }
                None => {
                    let msg = if city.wx_done { "Sem dados de clima (offline)".to_string() } else { let dots = ".".repeat(((scene.t * 2.5) as usize) % 4); format!("Carregando clima{}", dots) };
                    font::draw_text(buf, w, h, tx + tw + 14, ry + 10, &msg, 1, gray, 0.9 * pa);
                }
            }
            ry += 42 + 4;

            // faixa de metricas
            let cols = [tx, tx + PANEL_W / 3, tx + 2 * (PANEL_W / 3)];
            for sx in [cols[1] - 10, cols[2] - 10] {
                line_1px(buf, w, h, (sx as f32, (ry + 4) as f32), (sx as f32, (ry + P_STRIP - 18) as f32), (0.13, 0.15, 0.16), 0.95 * pa);
            }
            let labels = ["UMIDADE", "VENTO", "CHUVA"];
            for (ti, lab) in labels.iter().enumerate() {
                font::draw_text(buf, w, h, cols[ti], ry, lab, 1, gray, 0.92 * pa);
            }
            match &city.wx {
                Some(wx) => {
                    let c0 = cols[0];
                    big_value(buf, w, h, c0, ry + 15, &format!("{:.0}", wx.rh), "%", white, gray, pa);
                    round_bar(buf, w, h, c0, ry + 49, c0 + 118, wx.rh / 100.0, (0.52, 0.86, 0.95), 0.95 * pa, anim);
                    let c1 = cols[1];
                    big_value(buf, w, h, c1, ry + 15, &format!("{:.0}", wx.wind), "km/h", white, gray, pa);
                    font::draw_text(buf, w, h, c1, ry + 46, &format!("{} · {:.0}°", net::cardinal(wx.wdir), wx.wdir), 1, P_CYAN, 0.95 * pa);
                    let c2 = cols[2];
                    big_value(buf, w, h, c2, ry + 15, &format!("{:.1}", wx.precip), "mm", white, gray, pa);
                    font::draw_text(buf, w, h, c2, ry + 46, "agora", 1, faint, 0.95 * pa);
                }
                None => {
                    for c in cols.iter() {
                        font::draw_text(buf, w, h, *c, ry + 15, "—", 3, gray, 0.9 * pa);
                    }
                }
            }
            ry += P_STRIP;
            let cap_line = match &city.wx {
                Some(wx) => format!("Nebulosidade {:.0}%  ·  Lat {:.2}°  ·  Lon {:.2}°  ·  Open-Meteo", wx.cloud, lat, lon),
                None => format!("Lat {:.2}°  ·  Lon {:.2}°  ·  Open-Meteo", lat, lon),
            };
            font::draw_text(buf, w, h, tx, ry, &font::fit_text(&cap_line, 1, tr - tx), 1, faint, 0.95 * pa);
            ry += 22;
            ry += 16;
        }
    }
    let _ = (ry, y1);
}

fn draw_loading(buf: &mut [u32], w: usize, h: usize, t: f32, clouds_ok: bool, sats_ok: bool) {
    let bw = 500i32;
    let bh = 88i32;
    let x0 = w as i32 / 2 - bw / 2;
    let y0 = h as i32 / 2 - bh / 2;
    let x1 = x0 + bw;
    let y1 = y0 + bh;
    round_rect_fill(buf, w, h, x0 + 2, y0 + 5, x1 + 2, y1 + 5, 18, (0.0, 0.0, 0.0), 0.40);
    round_rect_fill(buf, w, h, x0, y0, x1, y1, 18, (0.020, 0.026, 0.030), 0.95);
    round_rect_stroke(buf, w, h, x0, y0, x1, y1, 18, (0.14, 0.30, 0.29), 0.95);
    line_1px(buf, w, h, (x0 as f32 + 20.0, y0 as f32 + 0.5), (x1 as f32 - 20.0, y0 as f32 + 0.5), (0.30, 0.90, 0.80), 0.55);
    let dots = ".".repeat((t * 2.5) as usize % 4);
    let msg = format!("Carregando dados reais de satélite{}", dots);
    font::draw_text(buf, w, h, x0 + 20, y0 + 14, &msg, 2, P_WHITE, 1.0);
    let sub = format!(
        "GOES-16 {} · TLE Celestrak {} · clima Open-Meteo",
        if clouds_ok { "ok" } else { "…" },
        if sats_ok { "ok" } else { "…" }
    );
    font::draw_text(buf, w, h, x0 + 20, y0 + 42, &sub, 1, P_GRAY, 0.95);
    // barra de progresso indeterminada
    let bx0 = x0 + 20;
    let bx1 = x1 - 20;
    let by = y0 + 68;
    round_rect_fill(buf, w, h, bx0, by, bx1, by + 3, 1, (0.10, 0.13, 0.14), 0.95);
    let span = (bx1 - bx0) as f32;
    let seg = 96.0f32;
    let sx = bx0 as f32 + ((t * 0.55).rem_euclid(1.0)) * (span + seg) - seg;
    let a = sx.max(bx0 as f32);
    let b = (sx + seg).min(bx1 as f32);
    if b > a {
        round_rect_fill(buf, w, h, a as i32, by, b as i32, by + 3, 1, (0.35, 0.92, 0.82), 0.95);
    }
}

// ---------------- execucao ----------------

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

fn snapshot(path: &str, time: f32, zoom: f32, cloud: Option<usize>, city: Option<&str>, fly: bool, hover: Option<usize>) {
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
    scene.panel_anim = 1.0;
    if let Some(hi) = hover {
        if let Some(c) = scene.clusters.get(hi) {
            let v = scene.view();
            let (hx, hy) = v.proj(c.lon, c.lat);
            scene.mouse = Some((hx, hy));
        }
    } else {
        scene.mouse = None;
    }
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

    // painel aberto + hover (anims leves) sobre mapa parado
    if let Some(c) = scene.clusters.first().cloned() {
        let (hits, safe) = cluster_hits(&c);
        scene.cloud_sel = Some(CloudSel { cluster: c, hits, safe, nearest: "Brasília", wx: None, wx_done: false, wx_lat: -15.0, wx_lon: -47.0 });
        scene.panel_anim = 1.0;
        scene.cam.lon = -53.0;
        scene.cam.lat = -14.5;
        scene.cam.zoom = 1.0;
        let m = 100;
        let t0 = Instant::now();
        for i in 0..m {
            scene.t += 0.016;
            scene.mouse = Some((300.0 + (i % 37) as f32 * 14.0, 240.0 + (i % 23) as f32 * 11.0));
            scene.render(&mut buf);
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / m as f64;
        println!("painel + hover: {:.2} ms/frame ({:.0} fps)", ms, 1000.0 / ms);
    }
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
        let hover = args
            .iter()
            .position(|a| a == "--hover")
            .and_then(|j| args.get(j + 1))
            .and_then(|s| s.parse::<usize>().ok());
        snapshot(&path, time, zoom, cloud, city, fly, hover);
        return;
    }
    run();
}
