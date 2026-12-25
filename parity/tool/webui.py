"""Compares the web interfaces built by docker/webui.Dockerfile with the ones of the original server."""

import re
import sys
import zipfile
from pathlib import Path

from .client import Client

ATTRIBUTE = re.compile(r'((?:src|content|href)=")([\w]*/.*?)(")')


def render(html, base):
    """What a server has to do with the index pages, see docker/webui.Dockerfile."""
    html = ATTRIBUTE.sub(lambda m: m[1] + base + "/" + m[2].removeprefix("/") + m[3], html)
    html = html.replace(' th:inline="javascript"', "")
    return re.sub(r"/\*\[\(\$\{\"'\" \+ baseUrl \+ \"'\"\}\)\]\*/ '/'", f"'{base}/'", html)


def main():
    jar = zipfile.ZipFile("/work/application.jar")
    prefix = next(n for n in jar.namelist() if n.endswith("public/index.html")).removesuffix("index.html")
    original = {n.removeprefix(prefix): jar.read(n) for n in jar.namelist() if n.startswith(prefix) and not n.endswith("/")}
    root = Path("/work/public")
    built = {str(f.relative_to(root)): f.read_bytes() for f in root.rglob("*") if f.is_file()}
    problems = 0
    for name in sorted(set(original) | set(built)):
        if name in ("index.html", "index-next.html"):
            continue
        if original.get(name) != built.get(name):
            state = "missing from the build" if name not in built else "not in the original" if name not in original else "different content"
            problems += 1
            if problems <= 30:
                print(f"{state}: {name}")
    print(f"{len(original)} files in the original, {len(built)} built, {problems} differ")
    server = Client(sys.argv[1])
    server.wait_ready(sys.argv[2])
    for page, file in (("/classic", "index.html"), ("/next", "index-next.html")):
        served, ours = server.send("GET", sys.argv[2] + page).body, render(built[file].decode(), sys.argv[2]).encode()
        same = served == ours
        problems += not same
        print(f"{sys.argv[2]}{page}: {'same as' if same else 'differs from'} the page made from {file}")
        if not same:
            at = next((i for i, (a, b) in enumerate(zip(served, ours)) if a != b), min(len(served), len(ours)))
            print(f"  served {served[max(0, at - 80):at + 120]!r}\n  ours   {ours[max(0, at - 80):at + 120]!r}")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
