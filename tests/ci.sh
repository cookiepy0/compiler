#!/usr/bin/env bash
set -euo pipefail

patcher="${1:-target/release/rt-patcher}"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

gcc -O2 -msse4.2 -msse4.1 -mno-avx tests/sse41_sse42.c -o "$scratch/sse"
objdump -d --no-show-raw-insn "$scratch/sse" > "$scratch/disassembly"
grep -qE '[[:space:]]pblendw[[:space:]]' "$scratch/disassembly"
grep -qE '[[:space:]]crc32[[:space:]]' "$scratch/disassembly"
grep -qE '[[:space:]]pcmpestri[[:space:]]' "$scratch/disassembly"

set +e
RT_PATCHER_LEVEL=1 "$patcher" --dry-run "$scratch/sse" > "$scratch/scan" 2>&1
scan_status=$?
set -e
if [[ "$scan_status" -ne 2 ]]; then
    cat "$scratch/scan"
    echo "Expected the SSE4.1/SSE4.2 scan to report unsupported instructions (exit 2)" >&2
    exit 1
fi
grep -q 'pblendw' "$scratch/scan"
grep -q 'crc32' "$scratch/scan"

qemu-x86_64 -cpu max "$scratch/sse" > "$scratch/qemu-output"
qemu_output="$(cat "$scratch/qemu-output")"
if grep -q 'sse4_2' /proc/cpuinfo; then
    native_before="$("$scratch/sse")"
    native_after="$("$scratch/sse")"
    [[ "$native_before" == "$qemu_output" ]]
    [[ "$native_before" == "$native_after" ]]
fi
printf 'SSE4.1/SSE4.2 QEMU output: %s\n' "$qemu_output"

gcc -O2 -msse4.1 -mno-avx -fno-tree-vectorize tests/sse41_extend.c \
    -o "$scratch/sse41-extend"
objdump -d --no-show-raw-insn "$scratch/sse41-extend" > "$scratch/extend-disassembly"
for mnemonic in pmovsxbw pmovsxbd pmovsxbq pmovsxwd pmovsxwq pmovsxdq \
    pmovzxbw pmovzxbd pmovzxbq pmovzxwd pmovzxwq pmovzxdq; do
    grep -qE "[[:space:]]${mnemonic}[[:space:]]" "$scratch/extend-disassembly"
done
qemu-x86_64 -cpu max "$scratch/sse41-extend" > "$scratch/extend-reference"
"$patcher" --level 1 -o "$scratch/sse41-extend-cpu" "$scratch/sse41-extend"
qemu-x86_64 -cpu qemu64 "$scratch/sse41-extend-cpu" > "$scratch/extend-baseline"
[[ "$(cat "$scratch/extend-reference")" == "$(cat "$scratch/extend-baseline")" ]]
printf 'SSE4.1 signed/unsigned widening translations: %s\n' "$(cat "$scratch/extend-baseline")"

gcc -O2 -msse4.1 -mno-avx -fno-tree-vectorize tests/sse41_simple.c \
    -o "$scratch/sse41-simple"
objdump -d --no-show-raw-insn "$scratch/sse41-simple" > "$scratch/simple-disassembly"
for mnemonic in extractps pextrd pextrq insertps blendps blendpd pblendw; do
    grep -qE "[[:space:]]${mnemonic}[[:space:]]" "$scratch/simple-disassembly"
done
qemu-x86_64 -cpu max "$scratch/sse41-simple" > "$scratch/simple-reference"
"$patcher" --level 1 -o "$scratch/sse41-simple-cpu" "$scratch/sse41-simple"
qemu-x86_64 -cpu qemu64 "$scratch/sse41-simple-cpu" > "$scratch/simple-baseline"
[[ "$(cat "$scratch/simple-reference")" == "$(cat "$scratch/simple-baseline")" ]]
printf 'SSE4.1 lane-zero and full/empty blend translations: %s\n' \
    "$(cat "$scratch/simple-baseline")"

gcc -O2 -msse4.1 -mno-avx -fno-tree-vectorize tests/sse41_register.c \
    -o "$scratch/sse41-register"
objdump -d --no-show-raw-insn "$scratch/sse41-register" > "$scratch/register-disassembly"
grep -qE '[[:space:]]pmulld[[:space:]]' "$scratch/register-disassembly"
grep -qE '[[:space:]]pblendvb[[:space:]]' "$scratch/register-disassembly"
qemu-x86_64 -cpu max "$scratch/sse41-register" > "$scratch/register-reference"
"$patcher" --level 1 -o "$scratch/sse41-register-cpu" "$scratch/sse41-register"
qemu-x86_64 -cpu qemu64 "$scratch/sse41-register-cpu" > "$scratch/register-baseline"
cmp "$scratch/register-reference" "$scratch/register-baseline"
echo 'SSE4.1 PMULLD/PBLENDVB SSE2 translations passed.'

gcc -O2 -msse4.2 -mno-avx -fno-tree-vectorize tests/sse42_crc.c \
    -o "$scratch/sse42-crc"
objdump -d --no-show-raw-insn "$scratch/sse42-crc" > "$scratch/crc-disassembly"
[[ "$(grep -cE '[[:space:]]crc32[[:space:]]' "$scratch/crc-disassembly")" -ge 4 ]]
qemu-x86_64 -cpu max "$scratch/sse42-crc" > "$scratch/crc-reference"
"$patcher" --level 1 -o "$scratch/sse42-crc-cpu" "$scratch/sse42-crc"
qemu-x86_64 -cpu qemu64 "$scratch/sse42-crc-cpu" > "$scratch/crc-baseline"
[[ "$(cat "$scratch/crc-reference")" == "$(cat "$scratch/crc-baseline")" ]]
printf 'SSE4.2 CRC32C byte/word/dword/qword translations: %s\n' \
    "$(cat "$scratch/crc-baseline")"

gcc -O2 -mavx -mno-avx2 -fno-tree-vectorize -c tests/avx128.c -o "$scratch/avx-kernel.o"
gcc -O2 -mno-avx -c tests/avx128_main.c -o "$scratch/avx-main.o"
gcc "$scratch/avx-kernel.o" "$scratch/avx-main.o" -o "$scratch/avx128"
objdump -d --no-show-raw-insn "$scratch/avx128" > "$scratch/avx-disassembly"
grep -qE '[[:space:]]vaddps[[:space:]]' "$scratch/avx-disassembly"
grep -qE '[[:space:]]vmulps[[:space:]]' "$scratch/avx-disassembly"
qemu-x86_64 -cpu max "$scratch/avx128" > "$scratch/avx-reference"
"$patcher" --level 1 -o "$scratch/avx128-cpu" "$scratch/avx128"
qemu-x86_64 -cpu qemu64 "$scratch/avx128-cpu" > "$scratch/avx-baseline"
[[ "$(cat "$scratch/avx-reference")" == "$(cat "$scratch/avx-baseline")" ]]
if grep -qw avx /proc/cpuinfo; then
    [[ "$("$scratch/avx128")" == "$(cat "$scratch/avx-reference")" ]]
fi
[[ "$("$scratch/avx128-cpu")" == "$(cat "$scratch/avx-reference")" ]]
printf 'AVX.128 native/QEMU-baseline output: %s\n' "$(cat "$scratch/avx-baseline")"
"$patcher" --level 2 -o "$scratch/avx128-v2" "$scratch/avx128" > "$scratch/avx-v2-report"
qemu-x86_64 -cpu Nehalem "$scratch/avx128-v2" > "$scratch/avx-v2-output"
[[ "$(cat "$scratch/avx-reference")" == "$(cat "$scratch/avx-v2-output")" ]]

gcc -O2 -mavx2 tests/avx2_ymm.c -o "$scratch/avx2-ymm"
objdump -d --no-show-raw-insn "$scratch/avx2-ymm" > "$scratch/avx2-disassembly"
grep -qE '[[:space:]]vpaddd[[:space:]]' "$scratch/avx2-disassembly"
qemu-x86_64 -cpu max "$scratch/avx2-ymm" > "$scratch/avx2-reference"
"$patcher" --level 1 -o "$scratch/avx2-cpu" "$scratch/avx2-ymm"
qemu-x86_64 -cpu qemu64 "$scratch/avx2-cpu" > "$scratch/avx2-baseline"
[[ "$(cat "$scratch/avx2-reference")" == "$(cat "$scratch/avx2-baseline")" ]]
printf 'AVX2/YMM fixture QEMU-baseline output: %s\n' "$(cat "$scratch/avx2-baseline")"

gcc -O2 -march=x86-64 -mno-sse4.1 -mno-sse4.2 -mno-avx \
    tests/metadata_baseline.c tests/isa_v2_note.S -o "$scratch/noted-v2"
readelf -n "$scratch/noted-v2" | grep -q 'x86-64-baseline'
"$patcher" --level 1 -o "$scratch/patched" "$scratch/noted-v2"
"$patcher" --level 1 --dry-run "$scratch/patched" > "$scratch/verified"
grep -q 'x86-64 baseline (v1)' "$scratch/verified"
qemu-x86_64 -cpu max "$scratch/patched" > "$scratch/qemu-output"
if grep -q 'sse4_2' /proc/cpuinfo; then
    native_before="$("$scratch/patched")"
    [[ "$native_before" == "$(cat "$scratch/qemu-output")" ]]
    native_after="$("$scratch/patched")"
    [[ "$native_before" == "$native_after" ]]
fi
printf 'Lowered ISA-note QEMU output: %s\n' "$(cat "$scratch/qemu-output")"

cp "$scratch/patched" "$scratch/large-elf"
truncate -s 100M "$scratch/large-elf"
"$patcher" --level 1 --dry-run "$scratch/large-elf" > "$scratch/large-scan"
grep -q 'Instruções escaneadas' "$scratch/large-scan"
printf '100 MiB ELF streaming scan completed.\n'
