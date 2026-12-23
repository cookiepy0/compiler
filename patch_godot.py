#!/usr/bin/env python3
"""Patch Godot 4.8 source so it builds for Core 2 (SSE2/SSSE3, no SSE4.2/POPCNT) and runs on it."""
import pathlib
import sys

root = pathlib.Path(sys.argv[1])

s = root / "SConstruct"
t = s.read_text()
old = '        env.Append(CCFLAGS=["-msse4.2", "-mpopcnt"])'
new = '        env.Append(CCFLAGS=["-mssse3", "-mtune=core2"])'
if old not in t:
    raise SystemExit("SConstruct SSE4.2 flag block not found")
s.write_text(t.replace(old, new, 1))

c = root / "platform/linuxbsd/godot_linuxbsd.cpp"
t = c.read_text()
start = t.index("int main(int argc, char *argv[]) {")
guard = "#if defined(__x86_64) || defined(__x86_64__)"
a = t.index(guard, start)
b = t.index("#endif", a) + len("#endif")
t = t[:a] + "// SSE4.2 startup requirement removed for Core 2 CPUs." + t[b:]
c.write_text(t)
print("Patched SConstruct and godot_linuxbsd.cpp for Core 2 / SSSE3")
