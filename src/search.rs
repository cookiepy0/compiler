// Busca de cidades na base local de municipios (IBGE), sem acentos e sem caixa.

use crate::geo_munis::MUNIS;
use std::sync::OnceLock;

pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let c = match c {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' => 'A',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'E',
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'I',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => 'O',
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'U',
            'ç' | 'Ç' => 'C',
            other => other.to_ascii_uppercase(),
        };
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn search(query: &str, out: &mut Vec<usize>) {
    out.clear();
    let q = normalize(query);
    if q.is_empty() {
        return;
    }
    static NORM: OnceLock<Vec<String>> = OnceLock::new();
    let names = NORM.get_or_init(|| MUNIS.iter().map(|m| normalize(m.0)).collect());
    let mut scored: Vec<(u8, u8, usize, usize)> = Vec::new();
    for (i, &(_, _, _, cap)) in MUNIS.iter().enumerate() {
        let name = &names[i];
        if let Some(pos) = name.find(q.as_str()) {
            let boundary = pos == 0 || name.as_bytes()[pos - 1] == b' ';
            let rank = if pos == 0 {
                0u8
            } else if boundary {
                1u8
            } else {
                2u8
            };
            scored.push((rank, if cap { 0 } else { 1 }, name.len(), i));
        }
    }
    scored.sort();
    scored.truncate(8);
    out.extend(scored.into_iter().map(|s| s.3));
}
