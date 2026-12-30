# RT Patcher

## Status da versão Rust

O executável Rust atualmente faz inspeção ELF x86-64, detecta instruções acima
do nível indicado, traduz um subconjunto de instruções AVX VEX.128 para SSE e
as 12 conversões de extensão SSE4.1 (`pmovsx*`/`pmovzx*`) para sequências SSE2
quando os operandos são registradores XMM. Também reduz formas SSE4.1 de lane
zero (`pextrd/q`, `extractps`, `insertps`) e blends com máscara vazia/completa,
além de `pblendvb` e `pmulld` com operandos XMM registradores, e as quatro
formas CRC32C SSE4.2 com operandos GPR (`u8/u16/u32/u64`) para código inteiro
baseline. As expansões, blends, multiplicações e CRC32C usam uma cave RX e
preservam registradores temporários, flags e pilha. Só reduz
`GNU_PROPERTY_X86_ISA_1_NEEDED` depois de reescanear o resultado. Se uma
tradução exige uma instrução adicional, usa um `PT_NOTE` de build-id
reaproveitável. Outras instruções SSE4.1/4.2, formas SSE4.1 com operando de
memória (inclusive `pblendvb`/`pmulld`), CRC32C com operando de memória,
VEX.256/YMM, EVEX/AVX-512, FMA e BMI continuam sendo recusadas quando
incompatíveis com a CPU alvo. O
`rt-patcher.py` ainda contém o tradutor legado mais amplo; ele não é empacotado
com o binário Rust.

A implementação Python legada foi criada para ajudar binários x86-64
compilados para `x86-64-v2/v3/v4` a rodarem numa CPU mais simples **sem QEMU**.
O executável Rust ainda não substitui toda essa funcionalidade; seu escopo
atual está descrito acima.

## Por quê

Esses binários trazem na nota ELF `.note.gnu.property` a exigência
`x86 ISA needed: x86-64-v3`. O glibc então recusa o programa com
`CPU ISA level is lower than required`, mesmo quando o código gerado
não usa nenhuma instrução v2/v3 de verdade.

## O que a implementação Python legada faz

1. Lê a nota do ELF e o nível de ISA exigido.
2. Detecta o nível da sua CPU (`/proc/cpuinfo`).
3. Escaneia o código atrás de instruções que a sua CPU não tem. O CLI Rust usa
   o decoder formal iced-x86 e seus metadados CPUID; o Python legado usa
   `objdump`.
4. **Traduz** as instruções VEX (AVX) de 128 bits que têm equivalente
   legado SSE no mesmo espaço — `vmovsd→movsd`, `vaddps→addps`,
   `vmulps→mulps`, `vpxor→pxor`, `vcvtss2sd→cvtss2sd`,
   `vmovq→movq`, `vzeroupper→nop`, etc. — preenchendo o restante com
   NOPs. Algumas traduções escalares são *aproximadas*: zeram os bits
   altos do registrador em vez de mesclar o operando-fonte (exatas
   para uso escalar, que é o caso dos cálculos do programa).
5. Baixa a exigência na nota para o nível da sua CPU, verifica o
   candidato (re-escanear o resultado) e só então grava a cópia
   `<nome>-cpu` (o original fica intacto).
6. Se restarem instruções sem tradução segura, **recusa** patchear
   (daria `Illegal instruction`) e sugere recompilar com
   `-march=x86-64`. Use `--no-translate` para desligar a tradução e
   `--force` para aplicar mesmo assim, por sua conta e risco.

## Uso

### Janela (app)

A GUI existe apenas na versão Python legada.

```bash
python3 rt-patcher.py --gui                 # versão Python legada
python3 rt-patcher.py --gui ~/Downloads/rt-v14
```

Também dá para abrir pelo gerenciador de arquivos: botão direito no
binário → *Abrir com* → **RT Patcher**.

### Terminal (CLI Rust)

```bash
rt-patcher ~/Downloads/rt-v14            # cria rt-v14-cpu
rt-patcher --dry-run ~/Downloads/rt-v14  # só analisa, não escreve nada
rt-patcher -o ~/Downloads/rt-v14-cpu ~/Downloads/rt-v14
rt-patcher --inplace ~/Downloads/rt-v14  # no lugar, com backup .bak
rt-patcher --force ~/Downloads/rt-v14    # ignora o scan (por sua conta e risco)
```

Vários arquivos de uma vez também funcionam. Códigos de saída:
`0` ok/compatível/patcheado, `2` bloqueado por instruções
incompatíveis, `1` outro erro.

O CLI Rust aceita `--level 0..4` (também `RT_PATCHER_LEVEL`) para simular
uma CPU em testes. `--no-scan` não é seguro para binários que declaram um nível
acima do alvo; o programa recusa reduzir a nota nesse caso, a menos que seja
passado `--force`.

## Requisitos

### Executável Rust

- Rust estável para compilar.
- Nenhuma dependência externa para o scan: o decoder iced-x86 é embutido.

### Implementação legada Python

Requer Python 3 e `objdump`; GTK4/PyGObject são opcionais para a GUI. Pode ser
executada diretamente com `python rt-patcher.py`.

## Limitações

- Apenas ELF 64 bits little-endian x86-64 (a nota citada é desse formato).
- O scan Rust decodifica instruções com iced-x86 e consulta metadados CPUID,
  mas faz varredura linear das seções executáveis e da cave adicionada pelo
  patcher; não é uma análise completa de fluxo de controle. Um binário com
  instruções incompatíveis sem tradução segura é recusado.
- O ELF inteiro permanece em memória durante o patch/verificação; o scan não
  cria saída textual intermediária nem invoca processos externos.
## Python legado v2.0: AVX/AVX2 com trampolins e sombras YMM

Quando alguma instrução VEX/AVX não cabe no mesmo espaço do original, o
patcher entra em **modo trampolim**: cria uma cave executável (RX) no fim
do arquivo, reaproveitando o `PT_NOTE` de build-id (`NT_GNU_BUILD_ID`,
20 bytes) como novo `PT_LOAD`, e estende o BSS do segmento RW para
guardar as metades altas (128 bits) de cada `ymm` ("sombras"). Cada
instrução original vira `jmp rel32` para o trampolim; quando ela tem
menos de 5 bytes, a instrução seguinte é "roubada" e executada no fim do
trampolim.

Cobre AVX/AVX2 de 128 e 256 bits: moves, operações binárias/unárias,
escalares com merge exato, shuffles/permutas (inclusive variáveis),
broadcasts, insert/extract de 128 bits, maskload/maskstore, FMA e
equivalências SSE2 para SSE4.1 sem forma legada (`vpinsr*`, `vpmuldq`,
`vpmulld`, `vpmulhrsw`). Instruções fora do escopo (ex.: AVX-512) são
recusadas com mensagem honesta, sem gerar binário com SIGILL.

Validado contra oráculo QEMU (`-cpu max`) nos 35 exemplos de
Triple-Z/AVX-AVX2-Example-Code: 35/35 com saída idêntica em Pentium
E5300 (SSE2/SSSE3). Limitações conhecidas: requer ELF com `PT_NOTE` de
build-id reaproveitável; `vpmulhrsw` emulado via SSE2 pode divergir no
caso extremo `-32768 * -32768`.
