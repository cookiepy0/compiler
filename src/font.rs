// Texto com fonte sans-serif negrito (Noto Sans Bold, licenca OFL).
// Glifos rasterizados em atlas de cobertura (alpha) e embutidos em font_data.rs.
// Tamanhos: 1 = 13px (corpo), 2 = 20px (subtitulo/numeros), 3 = 30px (titulo).
// O par (x, y) e o canto superior esquerdo das letras maiusculas (topo das caps).

#[path = "font_data.rs"]
mod font_data;
use font_data::{Face, ALPHA, FACES};

pub fn face(size: usize) -> &'static Face {
    let i = size.clamp(1, FACES.len()) - 1;
    &FACES[i]
}

pub fn line_height(size: usize) -> i32 {
    face(size).line_h
}

fn find(f: &Face, ch: char) -> Option<&'static font_data::G> {
    let code = ch as u32;
    f.glyphs.binary_search_by_key(&code, |g| g.code).ok().map(|i| &f.glyphs[i])
}

pub fn text_width(text: &str, size: usize) -> i32 {
    let f = face(size);
    let mut w = 0i32;
    for ch in text.chars() {
        w += match find(f, ch) {
            Some(g) => g.adv as i32,
            None => f.size / 2,
        };
    }
    w
}

/// Retorna o texto limitado a largura maxima (com reticencias se cortado).
pub fn fit_text(text: &str, size: usize, max_w: i32) -> String {
    if text_width(text, size) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 1 {
        n -= 1;
        let mut s: String = chars[..n].iter().collect();
        s.push('…');
        if text_width(&s, size) <= max_w {
            return s;
        }
    }
    "…".to_string()
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text(
    buf: &mut [u32],
    w: usize,
    h: usize,
    x: i32,
    y: i32,
    text: &str,
    size: usize,
    color: u32,
    alpha: f32,
) {
    let f = face(size);
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.0 {
        return;
    }
    let cr = ((color >> 16) & 0xff) as f32 / 255.0;
    let cg = ((color >> 8) & 0xff) as f32 / 255.0;
    let cb = (color & 0xff) as f32 / 255.0;
    let mut pen = x;
    for ch in text.chars() {
        let g = match find(f, ch) {
            Some(g) => g,
            None => {
                pen += f.size / 2;
                continue;
            }
        };
        if g.w > 0 && g.h > 0 {
            let gx = pen + g.left as i32;
            let gy = y + f.ascent + g.top as i32;
            let gw = g.w as usize;
            let gh = g.h as usize;
            let base = g.off as usize;
            for row in 0..gh {
                let py = gy + row as i32;
                if py < 0 || py >= h as i32 {
                    continue;
                }
                let dst_row = py as usize * w;
                for col in 0..gw {
                    let px = gx + col as i32;
                    if px < 0 || px >= w as i32 {
                        continue;
                    }
                    let cov = ALPHA[base + row * gw + col];
                    if cov == 0 {
                        continue;
                    }
                    let a = cov as f32 / 255.0 * alpha;
                    let i = dst_row + px as usize;
                    let dst = buf[i];
                    let dr = ((dst >> 16) & 0xff) as f32 / 255.0;
                    let dg = ((dst >> 8) & 0xff) as f32 / 255.0;
                    let db = (dst & 0xff) as f32 / 255.0;
                    let r = ((dr + (cr - dr) * a) * 255.0 + 0.5) as u32;
                    let gg = ((dg + (cg - dg) * a) * 255.0 + 0.5) as u32;
                    let b = ((db + (cb - db) * a) * 255.0 + 0.5) as u32;
                    buf[i] = (r.min(255) << 16) | (gg.min(255) << 8) | b.min(255);
                }
            }
        }
        pen += g.adv as i32;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text_right(
    buf: &mut [u32],
    w: usize,
    h: usize,
    x: i32,
    y: i32,
    text: &str,
    size: usize,
    color: u32,
    alpha: f32,
) {
    let tw = text_width(text, size);
    draw_text(buf, w, h, x - tw, y, text, size, color, alpha);
}

#[allow(clippy::too_many_arguments)]
pub fn draw_text_center(
    buf: &mut [u32],
    w: usize,
    h: usize,
    x: i32,
    y: i32,
    text: &str,
    size: usize,
    color: u32,
    alpha: f32,
) {
    let tw = text_width(text, size);
    draw_text(buf, w, h, x - tw / 2, y, text, size, color, alpha);
}

/// Texto com sombra escura (legibilidade sobre mapa/nuvens).
#[allow(clippy::too_many_arguments)]
pub fn draw_text_shadow(
    buf: &mut [u32],
    w: usize,
    h: usize,
    x: i32,
    y: i32,
    text: &str,
    size: usize,
    color: u32,
    alpha: f32,
) {
    draw_text(buf, w, h, x + 1, y + 1, text, size, 0x000000, 0.85 * alpha);
    draw_text(buf, w, h, x, y, text, size, color, alpha);
}
