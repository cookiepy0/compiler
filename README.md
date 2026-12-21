# ORBITA // BRASIL

Monitor minimalista em tempo real do Brasil — interface em Rust puro, fundo AMOLED (`#000000`), linha costeira com brilho neon, divisas estaduais, 5.571 municípios, nuvens reais do satélite GOES-16, 10 satélites reais em órbita (TLE) e clima atual. Zoom suave, busca de cidades e painel de leitura rápida no canto inferior direito.

## Executar

```bash
./compiler-output/orbita-brasil
```

(ou compile com `~/.local/bin/compiler build . --release` e rode o binário em `compiler-output/`)

## Controles

| Ação | Controle |
|---|---|
| Zoom (ancorado no cursor) | Scroll do mouse / `+` / `-` |
| Mover mapa | Arrastar com botão esquerdo / setas |
| Buscar cidade | Digitar no campo (canto superior esquerdo) · `Enter`/`↓` seleciona · `Esc` fecha |
| Ver nuvem | Clique sobre uma nuvem (agrupamento) |
| Ver cidade | Clique em um ponto de cidade |
| Limpar seleção | Clique fora / `Esc` |
| Resetar câmera | `R` |
| Atualizar dados | `F5` |
| Pausar animação | `Espaço` |
| Sair | `Esc` (sem seleção aberta) / fechar janela |

## O que aparece

- **Nuvens**: imagem real do GOES-16 (banda 13, infravermelho limpo) via NASA GIBS WMS, recolorida para a estética AMOLED. Nuvens de tempestade são tingidas de amarelo → laranja → vermelho.
- **Satélites**: 10 satélites reais (ISS + grupo de clima/recursos do Celestrak), propagados por Kepler a partir dos TLEs.
- **Cidades**: todos os 5.571 municípios do IBGE (nomes com acentuação correta); pontos a partir de zoom 1,7 e nomes a partir de 4,4.
- **Painel (canto inferior direito)**:
  - Ao clicar em uma **nuvem**: tipo provável, velocidade estimada, cidades que **devem atingir** (laranja) e que **não devem atingir** (ciano) com probabilidade %, e o clima na região mais convectiva.
  - Ao buscar/clicar em uma **cidade**: temperatura em destaque, condição e detalhes (umidade, vento), e previsão do tempo real via Open-Meteo.

## Fontes de dados (tempo real, via `curl`, com fallback offline)

- GOES-16 banda 13 — NASA GIBS WMS (`gibs.earthdata.nasa.gov`), EPSG:4326
- TLEs orbitais — Celestrak (`celestrak.org`)
- Clima atual — Open-Meteo (`api.open-meteo.com`)
- Municípios — IBGE (base `kelvins/Municipios-Brasileiros`)

## Modos de linha de comando

```bash
# Renderiza um frame em PPM sem abrir janela (útil em servidor/headless)
./orbita-brasil --snapshot frame.ppm [--time 3.0] [--zoom 1.0] [--cloud N] [--city "nome"] [--fly]

# Mede desempenho do renderizador
./orbita-brasil --bench
```

Variável `ORBITA_QUERY=texto` abre o campo de busca preenchido no snapshot.

## Arquitetura

- `src/main.rs` — janela (minifb), loop, câmera com zoom/pan suave, composição de nuvens/satélites, HUD, busca e painel.
- `src/gfx.rs` — primitivas de rasterização (linhas, polígonos, glow).
- `src/font.rs` + `src/font_data.rs` — fonte sans-serif em negrito (Noto Sans Bold, OFL) rasterizada em atlas de cobertura com anti-aliasing, 3 tamanhos (13/20/30 px): ASCII, acentos do português e símbolos. Zero dependências em runtime.
- `src/clouds.rs` — download/decodificação da imagem GOES-16, recolorização, agrupamento de nuvens (clusters), classificação e probabilidade de atingir cidades.
- `src/tle.rs` — download/parse dos TLEs e propagação Kepler.
- `src/net.rs` — clima atual (Open-Meteo) e descrições WMO em português.
- `src/search.rs` — busca de cidades sem acento/caixa.
- `src/geo.rs` / `src/geo_munis.rs` — contorno do Brasil, divisas estaduais e municípios (gerados offline).
- Dependências: `minifb` (janela + input) e `png`. Sem GPU, sem framework pesado.
- Mapa em cache: só é re-rasterizado quando a câmera muda; em repouso o frame custa ~3–4 ms (1280×800).

## Build leve

Compilado remotamente via `~/.local/bin/compiler build . --release` (GitHub Actions) — não usa CPU/RAM local.
