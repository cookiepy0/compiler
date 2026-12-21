// Primitivas de rasterizacao (software) — paleta AMOLED.
#![allow(dead_code)]
use crate::TAU;
#[inline]
pub fn blend(dst: u32, col: (f32, f32, f32), a: f32) -> u32 {
    let a = a.clamp(0.0, 1.0);
    let dr = ((dst >> 16) & 0xff) as f32;
    let dg = ((dst >> 8) & 0xff) as f32;
    let db = (dst & 0xff) as f32;
    let r = (dr + (col.0 * 255.0 - dr) * a) as u32;
    let g = (dg + (col.1 * 255.0 - dg) * a) as u32;
    let b = (db + (col.2 * 255.0 - db) * a) as u32;
    (r << 16) | (g << 8) | b
}

#[inline]
pub fn add(dst: u32, col: (f32, f32, f32), k: f32) -> u32 {
    let r = (((dst >> 16) & 0xff) as f32 + col.0 * 255.0 * k).min(255.0) as u32;
    let g = (((dst >> 8) & 0xff) as f32 + col.1 * 255.0 * k).min(255.0) as u32;
    let b = ((dst & 0xff) as f32 + col.2 * 255.0 * k).min(255.0) as u32;
    (r << 16) | (g << 8) | b
}

#[inline]
pub fn pack(col: (f32, f32, f32)) -> u32 {
    let r = (col.0.clamp(0.0, 1.0) * 255.0) as u32;
    let g = (col.1.clamp(0.0, 1.0) * 255.0) as u32;
    let b = (col.2.clamp(0.0, 1.0) * 255.0) as u32;
    (r << 16) | (g << 8) | b
}

#[allow(clippy::too_many_arguments)]
pub fn fill_rect(
    buf: &mut [u32],
    w: usize,
    h: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    col: (f32, f32, f32),
    alpha: f32,
) {
    let xa = x0.max(0) as usize;
    let ya = y0.max(0) as usize;
    let xb = (x1.min(w as i32 - 1)).max(-1) as i32;
    let yb = (y1.min(h as i32 - 1)).max(-1) as i32;
    if xb < xa as i32 || yb < ya as i32 {
        return;
    }
    for y in ya..=yb as usize {
        let base = y * w;
        for x in xa..=xb as usize {
            buf[base + x] = blend(buf[base + x], col, alpha);
        }
    }
}

pub fn line_1px(
    buf: &mut [u32],
    w: usize,
    h: usize,
    a: (f32, f32),
    b: (f32, f32),
    col: (f32, f32, f32),
    alpha: f32,
) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let steps = dx.abs().max(dy.abs()).ceil() as i32;
    if steps <= 0 {
        return;
    }
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (a.0 + dx * t) as i32;
        let y = (a.1 + dy * t) as i32;
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            let idx = y as usize * w + x as usize;
            buf[idx] = blend(buf[idx], col, alpha);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn line_soft(
    buf: &mut [u32],
    w: usize,
    h: usize,
    a: (f32, f32),
    b: (f32, f32),
    col: (f32, f32, f32),
    core: f32,
    halo: f32,
    gain: f32,
) {
    if gain <= 0.0 {
        return;
    }
    let r = core + halo;
    let x0 = (a.0.min(b.0) - r).max(0.0) as i32;
    let y0 = (a.1.min(b.1) - r).max(0.0) as i32;
    let x1 = (a.0.max(b.0) + r).min(w as f32 - 1.0) as i32;
    let y1 = (a.1.max(b.1) + r).min(h as f32 - 1.0) as i32;
    if x1 < x0 || y1 < y0 {
        return;
    }
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len2 = dx * dx + dy * dy;
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let t = if len2 > 0.0 {
                (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let qx = a.0 + t * dx;
            let qy = a.1 + t * dy;
            let d = ((px - qx) * (px - qx) + (py - qy) * (py - qy)).sqrt();
            if d >= r {
                continue;
            }
            let k = if d <= core {
                1.0 - 0.12 * (d / core.max(0.001))
            } else {
                let u = 1.0 - (d - core) / halo;
                0.88 * u * u
            };
            let idx = y as usize * w + x as usize;
            buf[idx] = add(buf[idx], col, k * gain);
        }
    }
}

pub fn line_glow(
    glow: &mut [f32],
    gw: usize,
    gh: usize,
    a: (f32, f32),
    b: (f32, f32),
    r: f32,
    gain: f32,
) {
    let x0 = (a.0.min(b.0) - r).max(0.0) as i32;
    let y0 = (a.1.min(b.1) - r).max(0.0) as i32;
    let x1 = (a.0.max(b.0) + r).min(gw as f32 - 1.0) as i32;
    let y1 = (a.1.max(b.1) + r).min(gh as f32 - 1.0) as i32;
    if x1 < x0 || y1 < y0 {
        return;
    }
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len2 = dx * dx + dy * dy;
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let t = if len2 > 0.0 {
                (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let qx = a.0 + t * dx;
            let qy = a.1 + t * dy;
            let d = ((px - qx) * (px - qx) + (py - qy) * (py - qy)).sqrt();
            if d >= r {
                continue;
            }
            let u = 1.0 - d / r;
            glow[y as usize * gw + x as usize] += u * u * gain;
        }
    }
}

pub fn blur(glow: &mut [f32], gw: usize, gh: usize, r: i32) {
    if r <= 0 {
        return;
    }
    let mut tmp = vec![0f32; gw * gh];
    let norm = 1.0 / (2 * r + 1) as f32;
    for y in 0..gh {
        let row = y * gw;
        for x in 0..gw {
            let mut s = 0.0;
            for k in -r..=r {
                let xx = (x as i32 + k).clamp(0, gw as i32 - 1) as usize;
                s += glow[row + xx];
            }
            tmp[row + x] = s * norm;
        }
    }
    for y in 0..gh {
        for x in 0..gw {
            let mut s = 0.0;
            for k in -r..=r {
                let yy = (y as i32 + k).clamp(0, gh as i32 - 1) as usize;
                s += tmp[yy * gw + x];
            }
            glow[y * gw + x] = s * norm;
        }
    }
}

pub fn composite_glow(
    buf: &mut [u32],
    w: usize,
    h: usize,
    glow: &[f32],
    gw: usize,
    gh: usize,
    tint: (f32, f32, f32),
    gain: f32,
) {
    for y in 0..h {
        let gy = (y / 2).min(gh - 1);
        for x in 0..w {
            let gx = (x / 2).min(gw - 1);
            let g = glow[gy * gw + gx];
            if g > 0.003 {
                let i = y * w + x;
                buf[i] = add(buf[i], tint, g * gain);
            }
        }
    }
}

pub fn fill_rings(
    buf: &mut [u32],
    w: usize,
    h: usize,
    rings: &[Vec<(f32, f32)>],
    col: (f32, f32, f32),
    alpha: f32,
) {
    let mut edges: Vec<[f32; 4]> = Vec::with_capacity(4096);
    let mut ymin = f32::MAX;
    let mut ymax = f32::MIN;
    let wf = w as f32;
    let hf = h as f32;
    for ring in rings {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        let (mut rx0, mut ry0, mut rx1, mut ry1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in ring {
            rx0 = rx0.min(x);
            ry0 = ry0.min(y);
            rx1 = rx1.max(x);
            ry1 = ry1.max(y);
        }
        if rx1 < -2.0 || ry1 < -2.0 || rx0 > wf + 2.0 || ry0 > hf + 2.0 {
            continue;
        }
        for i in 0..n {
            let (x1, y1) = ring[i];
            let (x2, y2) = ring[(i + 1) % n];
            if y1 == y2 {
                continue;
            }
            edges.push([x1, y1, x2, y2]);
            ymin = ymin.min(y1.min(y2));
            ymax = ymax.max(y1.max(y2));
        }
    }
    if edges.is_empty() {
        return;
    }
    let y0 = ymin.floor().max(0.0) as i32;
    let y1 = ymax.ceil().min(hf - 1.0) as i32;
    let mut xs: Vec<f32> = Vec::with_capacity(64);
    for y in y0..=y1 {
        let yc = y as f32 + 0.5;
        xs.clear();
        for e in &edges {
            if (e[1] <= yc) != (e[3] <= yc) {
                let t = (yc - e[1]) / (e[3] - e[1]);
                xs.push(e[0] + t * (e[2] - e[0]));
            }
        }
        if xs.len() < 2 {
            continue;
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let base = y as usize * w;
        for pair in xs.chunks(2) {
            if pair.len() < 2 {
                continue;
            }
            let xa = pair[0].max(0.0);
            let xb = pair[1].min(wf - 1.0);
            if xb <= xa {
                continue;
            }
            let ia = xa.floor() as usize;
            let ib = xb.floor() as usize;
            if ia == ib {
                let i = base + ia;
                buf[i] = blend(buf[i], col, alpha * (xb - xa));
            } else {
                let i = base + ia;
                buf[i] = blend(buf[i], col, alpha * (1.0 - (xa - ia as f32)));
                for x in (ia + 1)..ib {
                    let i = base + x;
                    buf[i] = blend(buf[i], col, alpha);
                }
                let i = base + ib;
                buf[i] = blend(buf[i], col, alpha * (xb - ib as f32));
            }
        }
    }
}

pub fn ring_soft(
    buf: &mut [u32],
    w: usize,
    h: usize,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    col: (f32, f32, f32),
    alpha: f32,
) {
    let n = 48;
    let mut prev = (cx + rx, cy);
    for i in 1..=n {
        let a = i as f32 / n as f32 * TAU;
        let p = (cx + rx * a.cos(), cy + ry * a.sin());
        line_soft(buf, w, h, prev, p, col, 0.4, 0.8, alpha);
        prev = p;
    }
}
