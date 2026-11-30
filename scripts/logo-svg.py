"""Draws the big logo of crates/cloudeck/src/logo.rs as SVG for the README, once for dark and once for light pages.

    python3 scripts/logo-svg.py crates/cloudeck/src/logo.rs docs
"""
import re, sys
src = open(sys.argv[1]).read()
big = re.search(r'pub const BIG: \[&str; 6\] = \[(.*?)\];', src, re.S).group(1)
lines = re.findall(r'"(.*?)"', big)
deck = int(re.search(r'const BIG_DECK: usize = (\d+);', src).group(1))
W, H = 12, 24
T = 4  # shadow stroke
def svg(cloud, deckc, shadow):
    out = []
    for r, line in enumerate(lines):
        for c, ch in enumerate(line):
            x, y = c * W, r * H
            mx, my = x + W / 2, y + H / 2
            if ch == '█':
                col = deckc if c >= deck else cloud
                out.append(f'<rect x="{x}" y="{y}" width="{W}" height="{H}" fill="{col}"/>')
                continue
            segs = {
                '═': [(x, my, x + W, my)],
                '║': [(mx, y, mx, y + H)],
                '╗': [(x, my, mx, my), (mx, my, mx, y + H)],
                '╔': [(x + W, my, mx, my), (mx, my, mx, y + H)],
                '╝': [(x, my, mx, my), (mx, my, mx, y)],
                '╚': [(x + W, my, mx, my), (mx, my, mx, y)],
            }.get(ch, [])
            for (x1, y1, x2, y2) in segs:
                # squares at the corners so joins stay closed
                out.append(f'<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{shadow}" stroke-width="{T}" stroke-linecap="square"/>')
    w, h = len(lines[0]) * W, len(lines) * H
    pad = 8
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{-pad} {-pad} {w + 2*pad} {h + 2*pad}" '
            f'width="{w + 2*pad}" height="{h + 2*pad}" role="img" aria-label="cloudeck">\n'
            f'<g shape-rendering="crispEdges">\n' + '\n'.join(out) + '\n</g>\n</svg>\n')
open(sys.argv[2] + '/logo-dark.svg', 'w').write(svg('#e6edf3', '#39c5cf', '#6e7681'))
open(sys.argv[2] + '/logo-light.svg', 'w').write(svg('#1f2328', '#0a7ea4', '#8c959f'))
