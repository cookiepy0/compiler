# ORBITA // BRASIL

Demonstração minimalista de satélite sobre o Brasil — interface em Rust puro, fundo AMOLED (`#000000`), linha costeira com brilho neon, divisas estaduais, cidades, 2 satélites em órbita com rastro e pegada no solo, HUD técnica e zoom suave.

## Executar

```bash
./compiler-output/orbita-brasil
```

(ou compile com `compiler build . --release` e rode o binário em `compiler-output/`)

## Controles

| Ação | Controle |
|---|---|
| Zoom (ancorado no cursor) | Scroll do mouse / `+` / `-` |
| Mover mapa | Arrastar com botão esquerdo / setas |
| Resetar câmera | `R` |
| Pausar animação | `Espaço` |
| Sair | `Esc` |

## Modos de linha de comando

```bash
# Renderiza um frame em PPM sem abrir janela (útil em servidor/headless)
./orbita-brasil --snapshot frame.ppm [--time 3.0] [--zoom 1.0]

# Mede desempenho do renderizador
./orbita-brasil --bench
```

## Arquitetura

- `src/main.rs` — janela (minifb), loop, câmera com zoom/pan suave, rasterizador software (scanline com anti-aliasing, glow por blur em meia resolução) e HUD.
- `src/font.rs` — fonte bitmap 5x7 embutida (zero dependências).
- `src/geo.rs` — contorno do Brasil (Natural Earth 1:50m, 1.325 pontos), divisas estaduais simplificadas (4.239 pontos) e 24 cidades, gerados offline.
- Dependência única: `minifb` (janela + input). Sem GPU, sem framework pesado.
- Mapa em cache: só é re-rasterizado quando a câmera muda; em repouso o frame custa ~3 ms (1280×800) nesta máquina.

## Build leve

Compilado remotamente via `compiler build . --release` (GitHub Actions) — não usa CPU/RAM local.
