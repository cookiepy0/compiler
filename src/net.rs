// Clima atual via Open-Meteo (sem chave). Requisicoes por curl para manter o binario leve.

use std::process::Command;

#[derive(Clone)]
pub struct Weather {
    pub temp: f32,
    pub rh: f32,
    pub precip: f32,
    pub cloud: f32,
    pub code: i32,
    pub wind: f32,
    pub wdir: f32,
}

pub fn fetch_weather(lat: f32, lon: f32) -> Option<Weather> {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.4}&longitude={:.4}&current=temperature_2m,relative_humidity_2m,precipitation,cloud_cover,weather_code,wind_speed_10m,wind_direction_10m&wind_speed_unit=kmh&timezone=auto",
        lat, lon
    );
    let out = Command::new("curl")
        .args([
            "-sS",
            "--connect-timeout",
            "6",
            "--max-time",
            "12",
            "-A",
            "OrbitaBrasil/1.0",
            &url,
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    let pos = txt.find("\"current\":")?;
    let cur = &txt[pos..];
    Some(Weather {
        temp: num(cur, "\"temperature_2m\":")?,
        rh: num(cur, "\"relative_humidity_2m\":")?,
        precip: num(cur, "\"precipitation\":")?,
        cloud: num(cur, "\"cloud_cover\":")?,
        code: num(cur, "\"weather_code\":")? as i32,
        wind: num(cur, "\"wind_speed_10m\":")?,
        wdir: num(cur, "\"wind_direction_10m\":")?,
    })
}

fn num(s: &str, key: &str) -> Option<f32> {
    let i = s.find(key)? + key.len();
    let rest = s[i..].trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '-' || c == '.' || c == '+' || c == 'e' || c == 'E'))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

pub fn wmo_desc(code: i32) -> &'static str {
    match code {
        0 => "Céu limpo",
        1 => "Principalmente limpo",
        2 => "Parcialmente nublado",
        3 => "Nublado",
        45 | 48 => "Névoa",
        51 | 53 | 55 => "Garoa",
        56 | 57 => "Garoa congelante",
        61 => "Chuva fraca",
        63 => "Chuva moderada",
        65 => "Chuva forte",
        66 | 67 => "Chuva congelante",
        71 | 73 | 75 => "Neve",
        77 => "Grãos de neve",
        80 | 81 | 82 => "Pancadas de chuva",
        85 | 86 => "Pancadas de neve",
        95 => "Trovoada",
        96 | 99 => "Trovoada com granizo",
        _ => "Condição indefinida",
    }
}

pub fn cardinal(deg: f32) -> &'static str {
    let dirs = ["N", "NE", "L", "SE", "S", "SO", "O", "NO"];
    let d = deg.rem_euclid(360.0);
    let i = ((d + 22.5) / 45.0) as usize % 8;
    dirs[i]
}
