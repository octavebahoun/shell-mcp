#!/usr/bin/env python3
# Fixture écran ANSI reproductible : écran alternatif + contenu, puis attente.
import sys, time
sys.stdout.write("\x1b[?1049h\x1b[2J\x1b[1;1HFIXTURE_ALT_120x40")
for r in range(2, 12):
    sys.stdout.write(f"\x1b[{r};1Hligne-{r}")
sys.stdout.write("\x1b[12;1HPRET")
sys.stdout.flush()
try:
    time.sleep(30)
except KeyboardInterrupt:
    pass
sys.stdout.write("\x1b[?1049l")
sys.stdout.flush()
