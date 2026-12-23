#!/usr/bin/env python3
"""Build the bilingual site page (docs/site/aegis-site.html).

Sources:
- reference-page.html (EN) and reference-page-fr.html (FR): the content, one <div class="view">
  per page, same ids in both languages, plus the chart scripts (inline <script>);
- src/site.css: the design system (tokens, layout, components, chart styles);
- src/app.js: the React shell (header, router, contents rail, pager, React Bits effects);
- src/guide-en.html, src/guide-fr.html: the Guide view (one <div class="view">), inserted before the footer;
- src/favicon-64.png, src/favicon-192.png: the Aegis medallion (tab icon, touch icon);
- media/: images (animated WebP) embedded once as data URIs, shown in <figure class="meme" data-media=NAME>.

The output keeps each language's body in a <template>. AegisApp.boot() renders the chosen language
(English by default, the choice remembered in localStorage and window.name), runs that language's
chart scripts once, in order, then starts the shell. The FR/EN button stores the choice and
reloads, so the page scripts never run twice in one document and the current view (#hash) is kept.

    python3 docs/site/build-bilingual.py                      # public build (no local media)
    python3 docs/site/build-bilingual.py --with-local-media   # local copy with media/gate.* and media/music.*
"""
import base64
import pathlib
import re

D = pathlib.Path(__file__).resolve().parent
SRC = {"en": D / "reference-page.html", "fr": D / "reference-page-fr.html"}
OUT = D / "aegis-site.html"
SCRIPT = re.compile(r"<script>(.*?)</script>", re.S)
LIBS = [
    "https://cdnjs.cloudflare.com/ajax/libs/react/18.3.1/umd/react.production.min.js",
    "https://cdnjs.cloudflare.com/ajax/libs/react-dom/18.3.1/umd/react-dom.production.min.js",
    "https://cdn.jsdelivr.net/npm/htm@3.1.1/dist/htm.umd.js",
]
FONTS = ("https://fonts.googleapis.com/css2?family=Geist:wght@400;500;550;600;650;700&"
         "family=Geist+Mono:wght@400;500;600&display=swap")


def split(path, lang):
    s = path.read_text()
    # the Guide view lives in src/guide-<lang>.html, inserted before the footer
    guide = (D / "src" / f"guide-{lang}.html").read_text()
    if s.count("<footer>") != 1:
        raise SystemExit(f"{path.name}: expected one <footer>")
    # the About view (src/about-<lang>.html) follows it, when present
    ab = D / "src" / f"about-{lang}.html"
    if ab.exists():
        guide += "\n" + ab.read_text()
    s = s.replace("<footer>", guide + "\n<footer>")
    # "Aegis in diagrams" (src/schemas-<lang>.html, written by tools/gen-schemas.py) follows Home
    sc = D / "src" / f"schemas-{lang}.html"
    if sc.exists():
        mk = '<div class="view" id="v-classement"'
        if s.count(mk) != 1:
            raise SystemExit(f"{path.name}: expected one Results view")
        s = s.replace(mk, sc.read_text() + "\n" + mk)
    # the Kyber case study (src/kyber-<lang>.html, written by tools/gen-kyber.py) follows Server & AI
    ky = D / "src" / f"kyber-{lang}.html"
    mark = '<div class="view" id="v-robustesse"'
    if ky.exists():
        if s.count(mark) != 1:
            raise SystemExit(f"{path.name}: expected one Reliability view")
        s = s.replace(mark, ky.read_text() + "\n" + mark)
    s = re.sub(r"<title>.*?</title>\s*", "", s, count=1)
    if "<style" in s:
        raise SystemExit(f"{path.name}: styles belong in src/site.css")
    scripts = SCRIPT.findall(s)
    body = SCRIPT.sub("", s)
    if "</template>" in body or "<\\/script" in body:
        raise SystemExit(f"{path.name}: body cannot be embedded in a template")
    return body, scripts


def js_str(s):
    return "`" + s.replace("\\", "\\\\").replace("`", "\\`").replace("${", "\\${").replace("</script", "<\\/script") + "`"


parts = {k: split(p, k) for k, p in SRC.items()}
css = (D / "src" / "site.css").read_text()
app = (D / "src" / "app.js").read_text()
if "</script" in app:
    raise SystemExit("src/app.js must not contain </script")
MIME = {".webp": "image/webp", ".gif": "image/gif", ".png": "image/png", ".jpg": "image/jpeg",
        ".mp3": "audio/mpeg", ".ogg": "audio/ogg", ".m4a": "audio/mp4"}  # media/music.* = background track
# Only media files tracked by git are embedded. Local, untracked files (media/gate.* for the entry
# gate, media/music.* for the soundtrack, anything else dropped there) are embedded only with
# --with-local-media, so a routine build never publishes them by accident.
import subprocess
import sys
WITH_LOCAL = "--with-local-media" in sys.argv[1:]
TRACKED = set(subprocess.run(["git", "-C", str(D), "ls-files", "media"], capture_output=True, text=True).stdout.split())
def keep(p):
    return p.suffix in MIME and p.stat().st_size and (WITH_LOCAL or f"media/{p.name}" in TRACKED)
media = {p.stem: f"data:{MIME[p.suffix]};base64," + base64.b64encode(p.read_bytes()).decode()
         for p in sorted((D / "media").glob("*")) if keep(p)}
skipped = [p.name for p in sorted((D / "media").glob("*")) if p.suffix in MIME and not keep(p)]
if skipped:
    print(f"note: untracked media left out: {', '.join(skipped)} (use --with-local-media for a local copy)")
logo_js = "window.AEGIS_LOGO=\"data:image/png;base64," + base64.b64encode((D / "src" / "favicon-64.png").read_bytes()).decode() + "\";"
media_js = logo_js + "window.AEGIS_MEDIA={" + ",".join(f'"{k}":"{v}"' for k, v in media.items()) + "};"
data = "{" + ",".join(f"{k}:[" + ",".join(js_str(x) for x in sc) + "]" for k, (_, sc) in parts.items()) + "}"
head = ('<title>Aegis Scheduler</title>\n<meta name="claude:viewport-fit-sides" content="cover">\n'
        f'<link rel="icon" type="image/png" sizes="64x64" href="data:image/png;base64,{base64.b64encode((D / "src" / "favicon-64.png").read_bytes()).decode()}">\n'
        f'<link rel="apple-touch-icon" href="data:image/png;base64,{base64.b64encode((D / "src" / "favicon-192.png").read_bytes()).decode()}">\n'
        '<meta name="description" content="Aegis, an experimental Linux CPU scheduler (sched_ext, eBPF, Rust), and all its measurements.">\n'
        f'<link rel="preconnect" href="https://fonts.googleapis.com"><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>\n'
        f'<link rel="stylesheet" href="{FONTS}">\n<style>\n{css}</style>\n')
out = (head + '<div id="shell"></div>\n<div id="app"></div>\n'
       + "".join(f'<template id="t-{k}">{body}</template>\n' for k, (body, _) in parts.items())
       + "".join(f'<script src="{u}"></script>\n' for u in LIBS)
       + f"<script>{media_js}</script>\n<script>\n{app}</script>\n<script>AegisApp.boot({data});</script>\n")
OUT.write_text(out)
print(f"{OUT.relative_to(D.parent.parent)}: {len(out)} bytes")
