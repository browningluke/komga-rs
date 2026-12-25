"""Prepares the data which all comparisons start from, on the original server."""

import json
import shutil
import sys
import time
from pathlib import Path

from .client import USERS, Client, multipart
from .corpus import Names, fill
from .db import Database

LIBRARIES = {
    "comics": {"oneshotsDirectory": "_oneshots", "scanDirectoryExclusions": ["#recycle", "@eaDir"], "hashKoreader": True, "hashPages": False},
    "manga": {"hashPages": True, "scanInterval": "DISABLED", "seriesCover": "LAST", "importComicInfoSeriesAppendVolume": False},
    "ebooks": {"hashKoreader": True, "scanInterval": "WEEKLY", "seriesCover": "FIRST_UNREAD_OR_FIRST"},
    "private": {"analyzeDimensions": False, "hashFiles": False, "importComicInfoCollection": False, "scanForceModifiedTime": True, "seriesCover": "FIRST_UNREAD_OR_LAST"},
}


def library_request(name):
    return {"name": name.capitalize(), "root": f"/books/{name}", **LIBRARIES[name]}


def main():
    if sys.argv[1] == "fonts":
        shutil.copytree("/library/books/client/fonts", Path(sys.argv[2]) / "fonts", dirs_exist_ok=True)
        return
    server, db = Client(sys.argv[2]), Database_later()
    server.wait_ready()
    server.send("POST", "/api/v1/claim", {"X-Komga-Email": USERS["admin"][0], "X-Komga-Password": USERS["admin"][1]})
    for name in LIBRARIES:
        server.call("admin", "POST", "/api/v1/libraries", library_request(name))
    time.sleep(1)
    db().wait_idle(settle=3)
    names = Names(db().rows)

    def call(user, method, path, body=None):
        text = None if body is None else json.loads(fill(json.dumps(body), names))
        return server.call(user, method, fill(path, names), text)

    for name, (email, password, request) in USERS.items():
        if request:
            call("admin", "POST", "/api/v2/users", {"email": email, "password": password, **request})
    for name in ("admin", "user", "norole", "kobo", "koreader"):
        server.keys[name] = call(name, "POST", "/api/v2/users/me/api-keys", {"comment": f"{name} key"})["key"]
    call("admin", "POST", "/api/v2/users/me/api-keys", {"comment": "second"})

    # metadata which can't come from files
    call("admin", "PATCH", "/api/v1/series/{series.harbor}/metadata", {
        "sharingLabels": ["family", "Café"], "links": [{"label": "Home", "url": "https://example.org/harbor?a=1&b=2"}], "summaryLock": True, "status": "HIATUS", "statusLock": True,
        "alternateTitles": [{"label": "French", "title": "Lumières du port"}, {"label": "Kana", "title": "みなと"}], "tags": ["sea", "Été"], "tagsLock": True})  # fmt: skip
    call("admin", "PATCH", "/api/v1/series/{series.kettle}/metadata", {"sharingLabels": ["kids"], "ageRating": 6, "ageRatingLock": True})
    call("admin", "PATCH", "/api/v1/series/{series.pebble}/metadata", {"sharingLabels": ["family", "grim"], "genres": ["Drama", "Été"], "language": "fr-CA", "status": "ABANDONED"})
    call("admin", "PATCH", "/api/v1/series/{series.vault}/metadata", {"sharingLabels": ["grim"], "titleSort": "Annals of the Vault", "titleSortLock": True})
    call("admin", "PATCH", "/api/v1/books/{book.pebble2}/metadata", {
        "title": "Second pebble", "titleLock": True, "summary": "Line one\nLine \"two\" <three> \\ é 月", "numberSort": 2.25, "releaseDate": "1999-12-31", "isbn": "978-3-16-148410-0", "tags": ["été", "stone"],
        "authors": [{"name": "Zoé Müller", "role": "writer"}, {"name": "zoe muller", "role": "colorist"}], "links": [{"label": "Shop", "url": "https://example.org/shop"}],
        "notableEntities": [{"kind": "character", "name": "Pip"}, {"kind": "object", "name": "Pebble"}]})  # fmt: skip

    # collections and read lists
    call("admin", "POST", "/api/v1/collections", {"name": "Ordered shelf", "ordered": True, "seriesIds": ["{series.zebra}", "{series.harbor}", "{series.eclair}", "{series.kettle}", "{series.vault}"]})
    call("admin", "POST", "/api/v1/collections", {"name": "élan", "ordered": False, "seriesIds": ["{series.zebra}", "{series.harbor}", "{series.quiet}"]})
    call("admin", "POST", "/api/v1/collections", {"name": "Only private", "ordered": False, "seriesIds": ["{series.vault}"]})
    call("admin", "POST", "/api/v1/readlists", {"name": "Evening list", "summary": "Things to read", "ordered": True, "bookIds": ["{book.vault1}", "{book.harbor3}", "{book.epub1}", "{book.pdf}", "{book.kettle1}", "{book.harbor1}"]})
    call("admin", "POST", "/api/v1/readlists", {"name": "Unordered", "ordered": False, "bookIds": ["{book.pebble2}", "{book.harbor1}", "{book.oneshot}"]})
    call("admin", "POST", "/api/v1/readlists", {"name": "Empty errors", "bookIds": ["{book.truncated}"]})

    # posters
    def poster(path, file):
        type, body = multipart({"file": (file, "image/" + file.rsplit(".")[1].replace("jpg", "jpeg"), Path("/library/books/client", file).read_bytes())})
        response = server.send("POST", fill(path, names), {**server.auth("admin"), "Content-Type": type}, body)
        assert response.status == 200, (path, response)

    poster("/api/v1/books/{book.harbor1}/thumbnails?selected=true", "poster.jpg")
    poster("/api/v1/books/{book.harbor1}/thumbnails?selected=false", "poster.png")
    poster("/api/v1/series/{series.pebble}/thumbnails", "poster.jpg")
    names = Names(db().rows)
    poster("/api/v1/collections/{collection.ordered}/thumbnails", "poster.png")
    poster("/api/v1/readlists/{readlist.evening}/thumbnails", "poster.webp")

    # reading progress
    def progression(user, book, date, href, **locations):
        media = "application/xhtml+xml" if "epub" in book else "image/jpeg"
        call(user, "PUT", f"/api/v1/books/{{{book}}}/progression", {
            "device": {"id": "device-1", "name": "Reader"}, "modified": date, "locator": {"href": href, "type": media, "locations": locations}})  # fmt: skip

    call("user", "PATCH", "/api/v1/books/{book.harbor1}/read-progress", {"completed": True})
    call("user", "PATCH", "/api/v1/books/{book.harbor2}/read-progress", {"page": 2})
    call("user", "PATCH", "/api/v1/books/{book.pdf}/read-progress", {"page": 3, "completed": False})
    call("user", "POST", "/api/v1/series/{series.eclair}/read-progress")
    call("user", "PATCH", "/api/v1/books/{book.pebble2}/read-progress", {"completed": True})
    call("admin", "PATCH", "/api/v1/books/{book.kettle1}/read-progress", {"completed": True})
    call("admin", "PATCH", "/api/v1/books/{book.oneshot}/read-progress", {"page": 1})
    call("age", "PATCH", "/api/v1/books/{book.harbor1}/read-progress", {"page": 4})
    for user in ("user", "kobo", "koreader"):
        progression(user, "book.epub1", "2024-03-01T10:20:30.5Z", "OEBPS/text/chapter-3.xhtml", progression=0.5)
    progression("user", "book.epubdivina", "2024-03-02T10:00:00+02:00", "OEBPS/text/chapter-3.xhtml", progression=0.0, position=3)
    progression("library", "book.harbor1", "2024-03-03T10:00:00Z", "", position=2)
    call("doomed", "PATCH", "/api/v1/books/{book.harbor2}/read-progress", {"page": 1})
    call("doomed", "PATCH", "/api/v1/client-settings/user", {"some.key": {"value": "x"}})
    call("koreader", "PATCH", "/api/v1/books/{book.harbor1}/read-progress", {"page": 3})
    call("koreader", "PATCH", "/api/v1/books/{book.pdf}/read-progress", {"page": 2})

    # settings, duplicate pages, announcements
    call("admin", "PATCH", "/api/v1/client-settings/global", {"webui.theme": {"value": "dark", "allowUnauthorized": True}, "webui.secret": {"value": "{\"a\": [1, 2]}", "allowUnauthorized": False}})
    call("user", "PATCH", "/api/v1/client-settings/user", {"reader.mode": {"value": "paged"}, "reader.mode-2": {"value": "ok"}})
    call("admin", "PUT", "/api/v1/announcements", ["https://example.org/read", "https://example.org/other"])
    unknown = call("admin", "GET", "/api/v1/page-hashes/unknown?sort=matchCount,desc")["content"]
    call("admin", "PUT", "/api/v1/page-hashes", {"hash": unknown[0]["hash"], "size": unknown[0]["size"], "action": "IGNORE"})
    db().wait_idle(settle=4)  # and the search index is written
    Path("/snap/state.json").write_text(json.dumps({"keys": server.keys}))
    rows = db().rows("media")
    print("books:", len(rows), {s: sum(r["status"] == s for r in rows) for s in sorted({r["status"] for r in rows})})


def Database_later():
    """The database exists only once the server started."""
    opened = []

    def get():
        if not opened:
            opened.append(Database("left"))
        return opened[0]

    return get


if __name__ == "__main__":
    main()
