"""Generates test libraries. All content is made up here, except for the archives of tests/fixtures.

The same seed gives the same files. Modification dates are set in the future: the original server uses the most recent
of the creation and modification dates, and the creation date can't be set. A few entries keep natural dates on purpose.
"""

import io
import os
import random
import shutil
import sys
import zipfile
import zlib
from pathlib import Path
from xml.sax.saxutils import escape

import pillow_heif
import pillow_jxl  # noqa: F401  registers the format
from PIL import Image, ImageDraw, ImageFont

VERSION = "8"  # change it to force a new generation
SEED = 20261225
MTIME = 1924992000  # 2031-01-01T00:00:00Z
FIXTURES = Path("/fixtures")

pillow_heif.register_heif_opener()
rng = random.Random(SEED)

WORDS = (
    "amber basin cedar drift ember fallow garnet harbor inlet juniper kettle lantern meadow nickel orchard pebble quarry "
    "ripple saddle timber umber valley willow yonder zephyr anchor bramble copper dapple"
).split()
FIRST = "Ada Bruno Celia Dario Elke Farid Greta Hugo Ines Jonas Kaori Lars Mina Nadir Orla Pavel".split()
LAST = "Ashdown Bellweather Corrigan Dunmore Eastlake Farrow Gladwin Hollis Ivers Jessop".split()


def words(n):
    return " ".join(rng.choice(WORDS) for _ in range(n))


def sentence(n=12):
    return words(n).capitalize() + "."


def person(i):
    return f"{FIRST[i % len(FIRST)]} {LAST[i // 3 % len(LAST)]}"


# --- images


def picture(label, size=(300, 450), mode="RGB"):
    """A gradient with some shapes: compresses like a drawing, and every label looks different."""
    r = random.Random(f"{SEED}:{label}:{size}")
    a, b = [tuple(r.randrange(256) for _ in range(3)) for _ in range(2)]
    img = Image.linear_gradient("L").resize(size)
    img = Image.composite(Image.new("RGB", size, a), Image.new("RGB", size, b), img)
    draw = ImageDraw.Draw(img)
    w, h = size
    for _ in range(6):
        x, y = r.randrange(w), r.randrange(h)
        box = [x, y, x + r.randrange(w // 8, w // 2), y + r.randrange(h // 8, h // 3)]
        color = tuple(r.randrange(256) for _ in range(3))
        (draw.ellipse if r.random() < 0.5 else draw.rectangle)(box, fill=color, outline="black", width=2)
    draw.text((w // 20, h // 20), str(label), fill="white", font=ImageFont.load_default(max(12, w // 15)), stroke_width=1, stroke_fill="black")
    return img.convert(mode)


FORMATS = {
    "jpg": ("JPEG", {"quality": 80}),
    "png": ("PNG", {}),
    "gif": ("GIF", {}),
    "webp": ("WEBP", {"quality": 75}),
    "tiff": ("TIFF", {"compression": "tiff_lzw"}),
    "bmp": ("BMP", {}),
    "jxl": ("JXL", {"quality": 80}),
    "avif": ("AVIF", {"quality": 60}),
    "heic": ("HEIF", {"quality": 60}),
}


def encode(img, ext, **options):
    out = io.BytesIO()
    name, defaults = FORMATS[ext]
    img.save(out, name, **{**defaults, **options})
    return out.getvalue()


def page(label, ext="jpg", size=(300, 450), mode="RGB", **options):
    return encode(picture(label, size, mode), ext, **options)


def animation(label, ext):
    frames = [picture(f"{label} frame {i}", (120, 180)) for i in range(3)]
    return encode(frames[0], ext, save_all=True, append_images=frames[1:], duration=200, loop=0)


def barcode(digits, size=(600, 900)):
    """An EAN-13 barcode on an otherwise simple page."""
    left = ["0001101", "0011001", "0010011", "0111101", "0100011", "0110001", "0101111", "0111011", "0110111", "0001011"]
    parity = ["LLLLLL", "LLGLGG", "LLGGLG", "LLGGGL", "LGLLGG", "LGGLLG", "LGGGLL", "LGLGLG", "LGLGGL", "LGGLGL"]
    flip = str.maketrans("01", "10")
    bits = "101"
    for d, p in zip(digits[1:7], parity[int(digits[0])]):
        code = left[int(d)]
        bits += code if p == "L" else code.translate(flip)[::-1]
    bits += "01010" + "".join(left[int(d)].translate(flip) for d in digits[7:]) + "101"
    img = Image.new("RGB", size, "white")
    draw = ImageDraw.Draw(img)
    x0, y0, unit = 100, 500, 4
    for i, bit in enumerate(bits):
        if bit == "1":
            draw.rectangle([x0 + i * unit, y0, x0 + (i + 1) * unit - 1, y0 + 220], fill="black")
    draw.text((x0, y0 + 230), digits, fill="black", font=ImageFont.load_default(28))
    return img


def isbn13(prefix12):
    total = sum(int(d) * (3 if i % 2 else 1) for i, d in enumerate(prefix12))
    return prefix12 + str(-total % 10)


# --- containers


def archive(entries, compression=zipfile.ZIP_DEFLATED):
    """entries: list of (name, bytes). Names ending with a slash are directories."""
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        for i, (name, data) in enumerate(entries):
            info = zipfile.ZipInfo(name, (2024, 1, 1 + i % 28, 12, 0, 0))
            info.compress_type = zipfile.ZIP_STORED if name == "mimetype" else compression
            info.external_attr = 0o644 << 16
            z.writestr(info, data)
    return out.getvalue()


def comic_info(**fields):
    body = "".join(f"  <{k}>{escape(str(v))}</{k}>\n" for k, v in fields.items())
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n'
        '<ComicInfo xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:xsd="http://www.w3.org/2001/XMLSchema">\n'
        f"{body}</ComicInfo>\n"
    ).encode()


def comic(label, pages=4, info=None, ext="jpg", extra=(), size=(300, 450)):
    entries = [(f"page {n}.{ext}", page(f"{label} p{n}", ext, size)) for n in range(1, pages + 1)]
    if info:
        entries.append(("ComicInfo.xml", comic_info(**info)))
    return archive(entries + list(extra))


def pdf(pages, title="Untitled", outline=False):
    """pages: list of (kind, value, (width, height), rotation) with kind 'image' (JPEG bytes) or 'text'."""
    objects = [None, None, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]

    def add(data):
        objects.append(data)
        return len(objects)

    def stream(head, data):
        return b"<< " + head + b" /Length %d >>\nstream\n" % len(data) + data + b"\nendstream"

    kids = []
    for kind, value, (w, h), rotation in pages:
        resources = b"/Font << /F1 3 0 R >>"
        if kind == "image":
            img = Image.open(io.BytesIO(value))
            ref = add(stream(b"/Type /XObject /Subtype /Image /Width %d /Height %d /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode" % img.size, value))
            resources += b" /XObject << /I1 %d 0 R >>" % ref
            content = b"q %g 0 0 %g 0 0 cm /I1 Do Q" % (w, h)
        else:
            lines = b" ".join(b"(%s) Tj 0 -18 Td" % line.encode("latin-1") for line in value)
            content = b"BT /F1 14 Tf 50 %g Td " % (h - 60) + lines + b" ET"
        c = add(stream(b"/Filter /FlateDecode", zlib.compress(content)))
        rotate = b" /Rotate %d" % rotation if rotation else b""
        kids.append(add(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 %g %g]%s /Resources << %s >> /Contents %d 0 R >>" % (w, h, rotate, resources, c)))
    extra = b""
    if outline:
        first = len(objects) + 1
        for i, kid in enumerate(kids):
            nav = (b" /Prev %d 0 R" % (first + i - 1) if i else b"") + (b" /Next %d 0 R" % (first + i + 1) if i + 1 < len(kids) else b"")
            add(b"<< /Title (Chapter %d) /Parent %d 0 R /Dest [%d 0 R /Fit]%s >>" % (i + 1, first + len(kids), kid, nav))
        root = add(b"<< /Type /Outlines /First %d 0 R /Last %d 0 R /Count %d >>" % (first, first + len(kids) - 1, len(kids)))
        extra = b" /Outlines %d 0 R" % root
    info = add(b"<< /Title (%s) /Producer (parity) >>" % title.encode("latin-1"))
    objects[0] = b"<< /Type /Catalog /Pages 2 0 R%s >>" % extra
    objects[1] = b"<< /Type /Pages /Kids [%s] /Count %d >>" % (b" ".join(b"%d 0 R" % k for k in kids), len(kids))
    out = bytearray(b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for i, data in enumerate(objects, 1):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % i + data + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1) + b"".join(b"%010d 00000 n \n" % o for o in offsets)
    out += b"trailer\n<< /Size %d /Root 1 0 R /Info %d 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, info, xref)
    return bytes(out)


CONTAINER = b"""<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="%s" media-type="application/oebps-package+xml"/></rootfiles>
</container>"""


def xhtml(title, body, head=""):
    return (
        '<?xml version="1.0" encoding="utf-8"?>\n<!DOCTYPE html>\n'
        '<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops" xmlns:xlink="http://www.w3.org/1999/xlink">\n'
        f"<head><title>{escape(title)}</title>{head}</head>\n<body>{body}</body>\n</html>\n"
    ).encode()


def epub(
    title, chapters=4, version=3, fixed=False, divina=False, author="Ada Ashdown", series=None, index=None, language="en", publisher="Fernhill Press",
    subjects=("Adventure",), description=None, date="2021-03-04", isbn=None, rtl=False, cover=True, kobo=False, nav=True, ncx=True,
    root="OEBPS/", missing=False, creators=None, paragraphs=12, broken_nav=False,
):  # fmt: skip
    items, spine, files = [], [], []

    def item(id, href, type, data, properties="", in_spine=False):
        p = f' properties="{properties}"' if properties else ""
        items.append(f'<item id="{id}" href="{escape(href)}" media-type="{type}"{p}/>')
        if data is not None:
            files.append((root + href.replace("%20", " "), data))
        if in_spine:
            spine.append(f'<itemref idref="{id}"/>')

    if cover:
        item("cover-img", "images/cover.jpg", "image/jpeg", page(f"{title} cover"), "cover-image" if version == 3 else "")
    item("css", "styles/main.css", "text/css", b"body { margin: 5%; font-family: serif }\nh1 { font-size: 1.4em }\n")
    for n in range(1, chapters + 1):
        href = f"text/chapter {n}.xhtml".replace(" ", "%20" if n == 2 and not divina else "-")
        link = '<link rel="stylesheet" type="text/css" href="../styles/main.css"/>'
        if fixed or divina:
            image = f"images/page{n}.jpg"
            item(f"img{n}", image, "image/jpeg", page(f"{title} p{n}", size=(600, 800)))
            tag = f'<img src="../{image}" alt=""/>'
            if n % 2 == 0:
                tag = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 600 800"><image width="600" height="800" xlink:href="../{image}"/></svg>'
            text = "" if divina else f"<p>{sentence(20)}</p>"
            body = f"<div>{tag}{text}</div>"
            link += '<meta name="viewport" content="width=600, height=800"/>'
        else:
            texts = [sentence(40) for _ in range(paragraphs)]
            if kobo:
                texts = [f'<span class="koboSpan" id="kobo.{i}.1">{t}</span>' for i, t in enumerate(texts, 1)]
            body = f'<h1 id="top">Chapter {n}</h1>' + "".join(f'<p id="p{i}">{t}</p>' for i, t in enumerate(texts, 1))
            if n == 1:
                item("figure", "images/figure one.png".replace(" ", "%20"), "image/png", page(f"{title} figure", "png", (200, 120)))
                body += '<img src="../images/figure%20one.png" alt="figure"/>'
        item(f"c{n}", href, "application/xhtml+xml", xhtml(f"Chapter {n}", body, link), in_spine=True)
    if missing:
        item("gone", "text/gone.xhtml", "application/xhtml+xml", None, in_spine=True)
    hrefs = [f"text/chapter {n}.xhtml".replace(" ", "%20" if n == 2 and not divina else "-") for n in range(1, chapters + 1)]
    if version == 3 and nav:
        toc = "".join(f'<li><a href="{h}">Chapter {n}</a>' + (f'<ol><li><a href="{h}#p2">Section {n}.1</a></li></ol>' if n == 1 else "") + "</li>" for n, h in enumerate(hrefs, 1))
        toc += f'<li><span>Appendix</span><ol><li><a href="{hrefs[-1]}#p3">Notes</a></li></ol></li>'
        landmarks = f'<nav epub:type="landmarks"><ol><li><a epub:type="bodymatter" href="{hrefs[0]}">Start</a></li></ol></nav>'
        pages = '<nav epub:type="page-list"><ol>' + "".join(f'<li><a href="{h}">{n}</a></li>' for n, h in enumerate(hrefs, 1)) + "</ol></nav>"
        data = xhtml("Contents", f'<nav epub:type="toc"><h1>Contents</h1><ol>{toc}</ol></nav>{landmarks}{pages}')
        item("nav", "nav.xhtml", "application/xhtml+xml", None if broken_nav else data, "nav")
    if ncx:
        points = "".join(
            f'<navPoint id="n{n}" playOrder="{n}"><navLabel><text>Part {n}</text></navLabel><content src="{h}"/>'
            + (f'<navPoint id="n{n}a" playOrder="{n}"><navLabel><text>Part {n}a</text></navLabel><content src="{h}#p2"/></navPoint>' if n == 1 else "")
            + "</navPoint>"
            for n, h in enumerate(hrefs, 1)
        )
        targets = "".join(f'<pageTarget id="t{n}" type="normal" value="{n}"><navLabel><text>{n}</text></navLabel><content src="{h}"/></pageTarget>' for n, h in enumerate(hrefs, 1))
        item("ncx", "toc.ncx", "application/x-dtbncx+xml", (
            '<?xml version="1.0" encoding="utf-8"?>\n<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1"><head/>'
            f"<docTitle><text>{escape(title)}</text></docTitle><navMap>{points}</navMap><pageList>{targets}</pageList></ncx>"
        ).encode())  # fmt: skip
    meta = [f"<dc:title>{escape(title)}</dc:title>", f"<dc:language>{language}</dc:language>"]
    for i, (name, role) in enumerate(creators or [(author, "aut")]):
        if version == 3:
            meta.append(f'<dc:creator id="cr{i}">{escape(name)}</dc:creator><meta refines="#cr{i}" property="role" scheme="marc:relators">{role}</meta>')
        else:
            meta.append(f'<dc:creator opf:role="{role}">{escape(name)}</dc:creator>')
    meta.append(f'<dc:identifier id="uid">{"isbn:" + isbn if isbn else "urn:uuid:" + title.lower().replace(" ", "-")}</dc:identifier>')
    if publisher:
        meta.append(f"<dc:publisher>{escape(publisher)}</dc:publisher>")
    if description:
        meta.append(f"<dc:description>{escape(description)}</dc:description>")
    if date:
        meta.append(f"<dc:date>{date}</dc:date>")
    meta += [f"<dc:subject>{escape(s)}</dc:subject>" for s in subjects]
    if version == 3:
        meta.append('<meta property="dcterms:modified">2024-01-01T00:00:00Z</meta>')
        if series:
            meta.append(f'<meta property="belongs-to-collection" id="col">{escape(series)}</meta><meta refines="#col" property="collection-type">series</meta>')
            if index is not None:
                meta.append(f'<meta refines="#col" property="group-position">{index}</meta>')
        if fixed or divina:
            meta.append('<meta property="rendition:layout">pre-paginated</meta>')
    elif cover:
        meta.append('<meta name="cover" content="cover-img"/>')
    guide = f'<guide><reference type="text" title="Start" href="{hrefs[0]}"/></guide>' if version == 2 else ""
    opf = (
        f'<?xml version="1.0" encoding="utf-8"?>\n<package xmlns="http://www.idpf.org/2007/opf" version="{version}.0" unique-identifier="uid">\n'
        f'<metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">\n{chr(10).join(meta)}\n</metadata>\n'
        f'<manifest>\n{chr(10).join(items)}\n</manifest>\n<spine{" toc=" + chr(34) + "ncx" + chr(34) if ncx else ""}{" page-progression-direction=" + chr(34) + "rtl" + chr(34) if rtl else ""}>\n'
        f"{chr(10).join(spine)}\n</spine>\n{guide}</package>\n"
    ).encode()
    head = [("mimetype", b"application/epub+zip"), ("META-INF/container.xml", CONTAINER % f"{root}content.opf".encode()), (root + "content.opf", opf)]
    return archive(head + files)


# --- small library


class Tree:
    def __init__(self, root):
        self.root = Path(root)
        self.natural = []

    def write(self, path, data, natural=False):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(data if isinstance(data, bytes) else data.encode())
        if natural:
            self.natural += [file, file.parent]

    def finish(self):
        """Different dates for every entry, in a stable order."""
        entries = sorted(self.root.rglob("*"), key=lambda p: str(p), reverse=True)
        for i, entry in enumerate(entries):
            if entry not in self.natural:
                os.utime(entry, (MTIME, MTIME + i * 61 + 0.123456))


def small(t):
    everything = dict(
        Title="The Long Tide", Series="Harbor Lights", Number="1", Count=6, Volume=2020, AlternateSeries="Coastal Reading Order", AlternateNumber="2",
        AlternateCount=4, Summary="A keeper finds a door below the waterline.\n\nIt was not there <yesterday> & it hums.", Notes="Generated for tests", Year=2020, Month=2, Day=29,
        Writer="Ada Ashdown, Bruno Corrigan", Penciller="Celia Dunmore", Inker="Dario Ivers", Colorist="Elke Farrow", Letterer="Farid Hollis",
        CoverArtist="Greta Jessop, Celia Dunmore", Editor="Hugo Gladwin", Translator="Inès Eastlake", Publisher="Fernhill Press", Imprint="Low Water",
        Genre="Adventure, Mystery", Tags="Sea, lighthouse, SEA", Web="https://example.org/harbor/1 https://example.com/second not%%a%%uri", PageCount=4, LanguageISO="en-GB",
        Format="Series", BlackAndWhite="No", Manga="No", Characters="Orla, The Keeper", Teams="Night Watch", Locations="Saltmarsh, North Pier", ScanInformation="none",
        StoryArc="Waterline, Deep Current", StoryArcNumber="1, 3", SeriesGroup="Coastal Stories, Fernhill Classics", AgeRating="Teen", GTIN=isbn13("978316148410"),
    )  # fmt: skip
    # every ComicInfo field
    t.write("comics/Harbor Lights/Harbor Lights 001.cbz", comic("Harbor 1", 4, everything))
    for n in range(2, 6):
        t.write(f"comics/Harbor Lights/Harbor Lights {n:03}.cbz", comic(f"Harbor {n}", 4, dict(
            Title=f"Tide {n}", Series="Harbor Lights", Number=n, Count=6, Volume=2020, Year=2020, Month=n + 1, Writer="Ada Ashdown", Penciller=person(n), Publisher="Fernhill Press",
            Genre="Adventure", Tags=f"sea,issue {n}", LanguageISO="en", AgeRating="Teen", StoryArc="Waterline", StoryArcNumber=n, SeriesGroup="Coastal Stories", Summary=sentence(),
            Characters="Orla" if n % 2 else "The Keeper", Locations="Saltmarsh")))  # fmt: skip
    t.write("comics/Harbor Lights/series.json", """{"version": "1.0.2", "metadata": {"type": "comicSeries", "publisher": "Fernhill Press", "imprint": "Low Water", "name": "Harbor Lights",
      "comicid": 424242, "year": 2020, "description_text": "Text description of the series.", "description_formatted": "Formatted description\\nof the series.", "volume": null, "booktype": "Print",
      "collects": null, "age_rating": "12+", "comic_image": "https://example.org/harbor.jpg", "total_issues": 6, "publication_run": "February 2020 - Present", "status": "Continuing"}}""")
    t.write("comics/Harbor Lights/cover.jpg", page("Harbor series cover", size=(400, 600)))
    t.write("comics/Harbor Lights/poster.png", page("Harbor series poster", "png", (200, 300)))
    t.write("comics/Harbor Lights/Harbor Lights 002.jpg", page("Harbor 2 sidecar", size=(400, 600)))
    t.write("comics/Harbor Lights/Harbor Lights 002-1.png", page("Harbor 2 sidecar b", "png", (200, 300)))
    t.write("comics/Harbor Lights/notes.txt", "ignored")

    # finished series, no ComicInfo, natural sort of pages and books
    order = ["1", "2", "10", "11", "9.5", "20", "100", "1a", "003"]
    pages = [f"p{n}.jpg" for n in (1, 2, 10, 11, 3)] + ["P4.JPG", "extra/z01.jpg", "extra/z1.jpg", "a (2).jpg", "a (10).jpg", "é1.jpg", "e2.jpg"]
    for n in order:
        t.write(f"comics/Pebble Road/Pebble Road #{n}.cbz", archive([(p, page(f"Pebble {n} {p}", size=(200, 300))) for p in (pages if n == "1" else pages[:3])]))
    t.write("comics/Pebble Road/series.json", """{"metadata": {"type": "comicSeries", "publisher": "Kettle & Co", "name": "Pebble Road", "cid": "77", "year": 1999, "description_text": "Only text.",
      "volume": 2, "booktype": "TPB", "age_rating": "Adult", "ComicImage": "", "total_issues": 9, "publication_run": "1999 - 2001", "status": "Ended"}}""")

    # image formats
    for ext in FORMATS:
        t.write(f"comics/Formats/Format {ext}.cbz", comic(f"Format {ext}", 2, ext=ext))
    mixed = [(f"{i:02} {ext}.{ext}", page(f"Mixed {ext}", ext)) for i, ext in enumerate(FORMATS)]
    t.write("comics/Formats/Mixed.cbz", archive(mixed))
    t.write("comics/Formats/Variants.cbz", archive([
        ("01 grey.jpg", page("grey", mode="L")), ("02 cmyk.jpg", page("cmyk", mode="CMYK")), ("03 progressive.jpg", page("progressive", progressive=True)),
        ("04 palette.png", page("palette", "png", mode="P")), ("05 grey16.png", encode(picture("grey16", mode="L").convert("I;16"), "png")), ("06 bilevel.png", page("bilevel", "png", mode="1")),
        ("07 alpha.png", encode(alpha("alpha"), "png")), ("08 alpha.webp", encode(alpha("alpha w"), "webp")), ("09 lossless.webp", page("lossless", "webp", lossless=True)),
        ("10 animated.gif", animation("anim", "gif")), ("11 animated.webp", animation("anim w", "webp")), ("12 wide.jpg", page("wide", size=(900, 450))), ("13 tiny.png", page("tiny", "png", (16, 16))),
        ("14 rotated.jpg", rotated("rotated")), ("15 wrong extension.jpg", page("really png", "png")), ("16 noext", page("no extension")), ("17 huge.jpg", page("huge", size=(2400, 3600)))]))  # fmt: skip

    # zip details
    for name, method in (("stored", zipfile.ZIP_STORED), ("bzip2", zipfile.ZIP_BZIP2), ("lzma", zipfile.ZIP_LZMA)):
        t.write(f"comics/Archives/Zip {name}.cbz", archive([(f"{n}.png", page(f"{name} {n}", "png", (100, 150))) for n in range(3)], method))
    fixtures = FIXTURES / "archives"
    for name in ("rar4", "rar5", "rar4-solid", "rar5-solid", "rar4-encrypted", "rar5-encrypted"):
        t.write(f"comics/Archives/Rar {name}.cbr", (fixtures / f"{name}.rar").read_bytes())
    t.write("comics/Archives/rar4.rar", (fixtures / "rar4.rar").read_bytes())
    for name in ("zip-deflate64", "zip-encrypted", "zip-ppmd", "zip"):
        t.write(f"comics/Archives/{name}.zip", (fixtures / f"{name}.zip").read_bytes())
    t.write("comics/Archives/7zip.7z", (fixtures / "7zip.7z").read_bytes())
    t.write("comics/Archives/Rar named cbz.cbz", (fixtures / "rar5.rar").read_bytes())
    t.write("comics/Archives/Zip named cbr.cbr", comic("zip as cbr", 2))
    t.write("comics/Archives/Zip named epub.epub", (fixtures / "zip-as-epub.epub").read_bytes())
    t.write("comics/Archives/UPPER CASE.CBZ", comic("upper", 2))

    # broken files
    good = comic("broken", 3)
    t.write("comics/Broken/Empty archive.cbz", archive([]))
    t.write("comics/Broken/Empty file.cbz", b"")
    t.write("comics/Broken/No images.cbz", archive([("readme.txt", b"nothing"), ("data.bin", bytes(range(256)))]))
    t.write("comics/Broken/Truncated.cbz", good[: len(good) // 2])
    t.write("comics/Broken/Not an archive.cbz", b"plain text, not an archive\n" * 20)
    t.write("comics/Broken/Broken page.cbz", archive([("1.jpg", page("ok 1")), ("2.jpg", page("cut")[:900]), ("3.jpg", b"not an image"), ("4.jpg", b""), ("5.jpg", page("ok 5"))]))
    t.write("comics/Broken/Broken first page.cbz", archive([("1.jpg", page("cut")[:900]), ("2.jpg", page("ok 2"))]))
    t.write("comics/Broken/Broken ComicInfo.cbz", archive([("1.jpg", page("info 1")), ("ComicInfo.xml", b"<ComicInfo><Title>Unclosed")]))
    t.write("comics/Broken/Odd ComicInfo.cbz", comic("odd info", 2, dict(
        Title=" ", Series="Broken", Number="1½", Count="many", Year=2021)))  # fmt: skip
    t.write("comics/Broken/Invalid date.cbz", comic("bad date", 2, dict(Title="Invalid date", Series="Broken", Number="x", Year=2021, Month=2, Day=31)))
    t.write("comics/Broken/Broken.pdf", b"%PDF-1.4\nnot really\n%%EOF")
    t.write("comics/Broken/Broken.epub", archive([("mimetype", b"application/epub+zip"), ("content.opf", b"<package/>")]))
    t.write("comics/Broken/Not an epub.epub", b"PK nothing here")

    # names, metadata variants, restrictions
    for name in ("Éclair", "ábaco", "Zebra", "alphabet", "Øresund", "「月の港」", "10 Lanterns", "9 Lanterns", "#Hash & Sons; 50%", "Straße + Söhne", "emoji 🌙 night", "The Quarry"):
        for n in (1, 2):
            t.write(f"comics/Names/{name}/{name} {n:02}.cbz", comic(f"{n}", 1, size=(100, 150)))
    ratings = ["Unknown", "Adults Only 18+", "Early Childhood", "Everyone", "Everyone 10+", "G", "Kids to Adults", "M", "MA 15+", "Mature 17+", "PG", "R18+", "Rating Pending", "Teen", "X18+", "adultsonly18+", "Nonsense"]
    for i, rating in enumerate(ratings):
        t.write(f"comics/Ratings/Rated {i:02}/Rated {i:02} v1.cbz", comic(f"Rated {i}", 1, dict(
            Series=f"Rated {i:02}", Number=1, Volume=1 + i % 3, Year=1990 + i, AgeRating=rating, Publisher=["Fernhill Press", "Kettle & Co", "ÉDITIONS du Quai"][i % 3], Genre=["Drama", "drama", "Comedy"][i % 3],
            Tags=f"rated,group {i % 4}", LanguageISO=["en", "fr", "pt-BR", "xx-invalid-lang-tag", ""][i % 5], Writer=person(i), Manga=["Yes", "YesAndRightToLeft", "No", "Unknown"][i % 4], Web="https://example.org/" + str(i),
            SeriesGroup="Rated Group" if i % 2 else "", AlternateSeries="Mixed Bag" if i % 3 == 0 else "", AlternateNumber=100 - i), size=(100, 150)))  # fmt: skip
    # nested directories are different series
    t.write("comics/Nested/Nested 1.cbz", comic("Nested 1", 1, size=(100, 150)))
    t.write("comics/Nested/Deeper/Deeper 1.cbz", comic("Deeper 1", 1, size=(100, 150)))
    t.write("comics/Nested/Deeper/Still/Still 1.cbz", comic("Still 1", 1, size=(100, 150)))
    t.write("comics/In root.cbz", comic("In root", 1, size=(100, 150)))
    # not scanned
    t.write("comics/Nested/.hidden/Hidden.cbz", comic("Hidden", 1, size=(100, 150)))
    t.write("comics/Nested/.hidden file.cbz", comic("Hidden", 1, size=(100, 150)))
    t.write("comics/Nested/#recycle/Deleted.cbz", comic("Deleted", 1, size=(100, 150)))
    t.write("comics/Nested/@eaDir/Thumb.cbz", comic("Thumb", 1, size=(100, 150)))
    t.write("comics/Empty directory/readme.txt", "no books")
    # natural dates
    t.write("comics/Fresh/Fresh 1.cbz", comic("Fresh 1", 2, size=(100, 150)), natural=True)

    # one-shots
    t.write("comics/_oneshots/Lone Kite.cbz", comic("Lone Kite", 3, dict(Title="Lone Kite", Series="Ignored", Number=1, Writer="Kaori Ashdown", Publisher="Kettle & Co", Genre="Drama", AgeRating="Everyone", Year=2018, SeriesGroup="Coastal Stories", StoryArc="Waterline", StoryArcNumber=9)))
    t.write("comics/_oneshots/Lone Kite.jpg", page("Lone Kite sidecar", size=(400, 600)))
    t.write("comics/_oneshots/Plain oneshot.cbz", comic("Plain oneshot", 2))
    t.write("comics/_oneshots/sub/Deep oneshot.pdf", pdf([("text", ["One page"], (300, 400), 0)]))

    # manga: right to left, same pages in several books, ISBN barcodes
    credit, blank = page("Credits page"), page("Blank", "png", (300, 450))
    code = isbn13("979109999999")
    for n in range(1, 9):
        entries = [(f"{i:03}.jpg", page(f"Kettle {n} p{i}")) for i in range(1, 8)] + [("998.png", blank), ("999.jpg", credit)]
        if n == 1:
            entries.append(("997.png", encode(barcode(code), "png")))
        if n == 2:
            entries.append(("997.png", encode(barcode(isbn13("400638133393")), "png")))  # valid barcode, not an ISBN
        t.write(f"manga/Kettle Club/Kettle Club v{n:02}.cbz", archive(entries + [("ComicInfo.xml", comic_info(Series="Kettle Club", Number=n, Volume=1, Manga="YesAndRightToLeft", Writer="Kaori Ivers", Penciller="Mina Hollis", LanguageISO="ja", Genre="Slice of Life", Tags="tea", Year=2015 + n, AgeRating="Everyone"))]))
    for n in range(1, 4):
        t.write(f"manga/Tin Garden/Tin Garden {n}.cbz", archive([(f"{i}.jpg", page(f"Tin {n} p{i}")) for i in range(5)] + [("9.jpg", credit)]))
    # same content twice
    twin = comic("Twin", 3)
    for name in ("Twin A", "Twin B"):
        t.write(f"manga/Twins/{name}.cbz", twin)
    t.write("manga/Twins/Twin C.cbz", comic("Twin C", 3))

    # books
    t.write("ebooks/Quiet Engines/Quiet Engines 1.epub", epub("Quiet Engines", series="Quiet Engines Cycle", index=1, isbn=isbn13("978316148411"), description="<p>First <b>volume</b> &amp; more</p>", subjects=("Science Fiction", "Machines"), creators=[("Orla Bellweather", "aut"), ("Pavel Ivers", "ill"), ("Mina Farrow", "trl"), ("Nadir Hollis", "edt")]))
    t.write("ebooks/Quiet Engines/Quiet Engines 2.epub", epub("Louder Engines", series="Quiet Engines Cycle", index=2.5, date="2022-05-06T10:00:00Z", chapters=6, paragraphs=40, language="fr"))
    t.write("ebooks/Quiet Engines/Quiet Engines 3.epub", epub("Engines at Rest", version=2, creators=[("Orla Bellweather", "aut"), ("Hugo Jessop", "art")], date="2023", nav=False))
    t.write("ebooks/Quiet Engines/Quiet Engines 1.png", page("Quiet Engines sidecar", "png", (400, 600)))
    t.write("ebooks/Layouts/Fixed.epub", epub("Fixed layout", fixed=True, series="Layouts", index=1, language="de"))
    t.write("ebooks/Layouts/Divina.epub", epub("Image pages", divina=True, rtl=True, series="Layouts", index=2, language="ja", chapters=5))
    t.write("ebooks/Layouts/Kobo.kepub.epub", epub("Kobo book", kobo=True, series="Layouts", index=3))
    t.write("ebooks/Layouts/No cover.epub", epub("No cover", cover=False, ncx=False, series="Layouts", index=4, publisher=None, date=None, subjects=()))
    t.write("ebooks/Layouts/Root.epub", epub("Files in root", root="", series="Layouts", index=5, language="not a language"))
    t.write("ebooks/Layouts/Missing resource.epub", epub("Missing resource", missing=True, series="Layouts", index=6))
    t.write("ebooks/Layouts/Missing nav.epub", epub("Missing nav", broken_nav=True, ncx=False, series="Layouts", index=7))
    t.write("ebooks/Layouts/Unicode título 月.epub", epub("Título 月", author="Inés Müller", series="Layouts", index=8, language="es-MX"))
    t.write("ebooks/Fixtures/epub3.epub", (fixtures / "epub3.epub").read_bytes())
    letter, a5 = (612, 792), (420, 595)
    t.write("ebooks/Documents/Report.pdf", pdf([("text", [f"Page {n}", *[sentence(8) for _ in range(10)]], letter, 0) for n in range(1, 6)], "Annual report", outline=True))
    t.write("ebooks/Documents/Scans.pdf", pdf([("image", page(f"Scan {n}", size=(800, 1100)), a5, 0) for n in range(1, 4)], "Scans"))
    t.write("ebooks/Documents/Mixed sizes.pdf", pdf([("text", ["Portrait"], a5, 0), ("text", ["Landscape"], (842, 595), 0), ("text", ["Rotated"], a5, 90), ("image", page("Small", size=(50, 50)), (50, 50), 0)]))
    t.write("ebooks/Documents/Fixture.pdf", (FIXTURES / "pdf/komga.pdf").read_bytes())

    # a library which users don't all see
    for n in range(1, 4):
        t.write(f"private/Vault/Vault {n}.cbz", comic(f"Vault {n}", 2, dict(Series="Vault", Number=n, Writer="Lars Gladwin", Genre="Secret", Tags="private", Publisher="Hidden House", LanguageISO="nl", AgeRating="M"), size=(100, 150)))
    t.write("private/Vault Annex/Annex 1.cbz", comic("Annex 1", 2, size=(100, 150)))

    # outside of all libraries: imports, transient books
    t.write("incoming/Harbor Lights 006.cbz", comic("Harbor 6", 4, dict(Title="Tide 6", Series="Harbor Lights", Number=6)))
    t.write("incoming/Harbor Lights 006.jpg", page("Harbor 6 sidecar"))
    t.write("incoming/Harbor Lights 003 v2.cbz", comic("Harbor 3 v2", 5, dict(Title="Tide 3, again", Series="Harbor Lights", Number=3)))
    t.write("incoming/Unknown 1.cbz", comic("Unknown 1", 2))
    t.write("incoming/Paper.pdf", pdf([("text", ["Paper"], a5, 0)]))
    t.write("incoming/Story.epub", epub("Story"))
    t.write("incoming/Bad.cbz", b"bad")

    # files sent by clients
    t.write("client/poster.jpg", page("Uploaded poster", size=(500, 700)))
    t.write("client/poster.png", page("Uploaded poster 2", "png", (300, 500)))
    t.write("client/poster.webp", page("Uploaded poster 3", "webp", (300, 500)))
    t.write("client/not-an-image.jpg", "not an image")
    t.write("client/Reading order.cbl", cbl("Reading order", [("Harbor Lights", 1, 2020, 2020), ("Harbor Lights", 2, 2020, 2020), ("Pebble Road", 10, None, None), ("Nowhere", 1, None, None), ("Rated 01", 1, 2, None), ("Kettle Club", 99, 1, None), ("KETTLE CLUB", 1, 1, None)]))
    t.write("client/empty.cbl", cbl("Empty", []))
    t.write("client/no name.cbl", cbl("", [("Harbor Lights", 1, 2020, 2020)]))
    t.write("client/taken.cbl", cbl("Waterline", [("Harbor Lights", 1, 2020, 2020)]))
    t.write("client/broken.cbl", "<ReadingList><Name>Broken")
    for name in ("Bricolage-Regular.woff2", "Bricolage-BoldItalic.ttf", "Bricolage-Bold.otf", "readme.txt"):
        t.write(f"client/fonts/Bricolage/{name}", b"made up font " + name.encode())
    t.write("client/fonts/Empty Family/.keep", b"")


def alpha(label):
    img = picture(label, mode="RGBA")
    img.putalpha(Image.linear_gradient("L").resize(img.size))
    return img


def rotated(label):
    exif = Image.Exif()
    exif[0x0112] = 6
    return page(label, exif=exif)


def cbl(name, books):
    rows = ""
    for series, number, volume, year in books:
        attributes = f'Series="{escape(series)}" Number="{number}"' + (f' Volume="{volume}"' if volume else "") + (f' Year="{year}"' if year else "")
        rows += f"    <Book {attributes}><Id>{zlib.crc32(attributes.encode())}</Id></Book>\n"
    return f'<?xml version="1.0"?>\n<ReadingList xmlns:xsd="http://www.w3.org/2001/XMLSchema">\n  <Name>{escape(name)}</Name>\n  <Books>\n{rows}  </Books>\n  <Matchers/>\n</ReadingList>\n'


# --- bench library: real page sizes, about 2 GB


def bench(t):
    from concurrent.futures import ProcessPoolExecutor

    with ProcessPoolExecutor() as pool:
        images = list(pool.map(bench_page, range(240)))
    total, book = 0, 0
    for s in range(150):
        name = f"{words(2).title()} {s:03}"
        for n in range(1, 21):
            count = 5 + book % 4
            entries = [(f"{i:03}.jpg", images[(book * 7 + i) % len(images)]) for i in range(count)]
            entries.append(("ComicInfo.xml", comic_info(Title=words(3), Series=name, Number=n, Volume=1, Year=1980 + s % 45, Month=1 + n % 12, Writer=person(s), Penciller=person(s + 7), Publisher=f"Publisher {s % 12}", Genre=f"Genre {s % 9}", Tags=f"tag {n % 5},tag {s % 11}", LanguageISO="en", Summary=sentence(40), AgeRating="Teen")))
            if s % 15 == 14:
                data, ext = epub(f"{name} {n}", series=name, index=n, chapters=12, paragraphs=30, author=person(s)), "epub"
            elif s % 15 == 13:
                data, ext = pdf([("image", images[(book * 7 + i) % len(images)], (612, 918), 0) for i in range(count)], f"{name} {n}"), "pdf"
            else:
                data, ext = archive(entries, zipfile.ZIP_STORED), "cbz"
            t.write(f"comics/{name}/{name} {n:03}.{ext}", data)
            total += len(data)
            book += 1
    print(f"{book} books, {total / 1e9:.2f} GB")


def bench_page(i):
    img = picture(f"bench {i}", (1200, 1800))
    noise = Image.effect_noise(img.size, 24).convert("RGB")
    return encode(Image.blend(img, noise, 0.10), "jpg", quality=70)


def main():
    kind, root = sys.argv[1], Path(sys.argv[2])
    stamp = root / ".parity-version"
    if stamp.exists() and stamp.read_text() == VERSION:
        return
    for child in root.iterdir():
        shutil.rmtree(child) if child.is_dir() else child.unlink()
    tree = Tree(root / "books")
    {"small": small, "bench": bench}[kind](tree)
    tree.finish()
    stamp.write_text(VERSION)
    files = [f for f in tree.root.rglob("*") if f.is_file()]
    print(f"generated {kind}: {len(files)} files, {sum(f.stat().st_size for f in files) / 1e6:.0f} MB")


if __name__ == "__main__":
    main()
