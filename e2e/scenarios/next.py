"""Scenarios of the new interface, with the data of parity/tool/setup.py. Each one changes other series and books.
There is no reader in this interface: it opens the one of the legacy interface in another tab."""

import re

from runner import USERS, expect, scenario
from scenarios.classic import page_image_shown


def icon(place, name):
    return place.locator(f'button:has([class~="i-mdi:{name}"])')


def dialog(page):
    return page.locator(".v-overlay--active .v-card, .v-overlay--active .v-sheet").last


def series_titles(page):
    return page.locator("main .v-card a[href*='/series/']")


async def confirm(page, button):
    """Confirms with the text to type, or the checkbox."""
    box = page.locator(".v-dialog.v-overlay--active").last
    await expect(box.get_by_text(re.compile("to confirm"))).to_be_visible()
    if text := re.search("Please type (.*) to confirm", await box.inner_text()):
        await box.get_by_role("textbox").fill(text[1])
    else:
        await box.get_by_role("checkbox").check()
    await box.get_by_role("button", name=button).last.click()


@scenario("next", user=None, expected=[r"401 GET /api/v2/users/me.*"])
async def login_with_a_wrong_password_then_logout(t):
    page = t.page
    await t.open("/next")
    await expect(page).to_have_url(re.compile("/login"))
    t.step = "wrong password"
    await t.fill({"Email": USERS["library"][0], "Password": "wrong"})
    await page.get_by_role("button", name="Sign in").click()
    await expect(page.get_by_text("Invalid login or password")).to_be_visible()
    t.step = "right password"
    # not the user with an accent in the password: this interface doesn't encode it as UTF-8
    await t.fill({"Password": USERS["library"][1]})
    await page.get_by_role("button", name="Sign in").click()
    await expect(page.get_by_role("link", name="Recently Added Books")).to_be_visible()
    t.step = "logout"
    await page.locator("header .v-avatar").last.click()
    await page.locator(".v-overlay--active").get_by_text(re.compile("log ?out|sign out", re.I)).click()
    await expect(page).to_have_url(re.compile("/login"))
    await t.open("/")
    await expect(page.get_by_role("button", name="Sign in")).to_be_visible()


@scenario("next")
async def overview(t):
    page = t.page
    await t.open("/")
    for title in ("Keep Reading", "On Deck", "Recently Added Books", "Recently Added Series"):
        await expect(page.get_by_role("link", name=title)).to_be_visible()
    await expect(page.get_by_role("link", name="Lone Kite").first).to_be_visible()
    await expect(page.locator("main img[src*='/thumbnail']").first).to_be_visible()


@scenario("next")
async def browse_sort_and_filter(t):
    page = t.page
    manga = next(x["id"] for x in t.api.get("/api/v1/libraries") if x["name"] == "Manga")
    await t.open(f"/libraries/{manga}/series")
    cards = series_titles(page)
    await expect(cards).to_have_text(["Kettle Club", "Tin Garden", "Twins"])
    t.step = "sort"
    await icon(page.locator("main"), "filter-variant").click()
    drawer = page.locator(".v-navigation-drawer--active").last
    await drawer.get_by_text("Title", exact=True).click()
    await expect(cards).to_have_text(["Twins", "Tin Garden", "Kettle Club"])
    t.step = "filter"
    await drawer.get_by_role("button", name="Genre").click()
    await drawer.get_by_text("Slice of Life", exact=False).click()
    await expect(cards).to_have_text(["Kettle Club"])


async def menu(page, *names):
    """Opens the menu of the page, then each entry."""
    await icon(page.locator("main"), "dots-horizontal").first.click()
    for name in names:
        await page.locator(".v-overlay--active").get_by_text(name, exact=True).last.click()


@scenario("next")
async def read_a_book_in_the_legacy_reader(t):
    page = t.page
    book = t.api.find("books", "Kettle Club v03")
    await t.open(f"/book/{book}")
    async with t.context.expect_page() as opened:
        await page.locator("main").get_by_role("button", name="Read", exact=True).click()
    reader = await opened.value
    await page_image_shown(t, 1, reader)
    await t.settled()
    t.step = "next page"
    await reader.keyboard.press("ArrowLeft")  # right to left
    await page_image_shown(t, 2, reader)
    await t.saved(f"/api/v1/books/{book}", lambda b: b["readProgress"] and b["readProgress"]["page"] == 2)
    await reader.close()
    t.step = "progress is shown"
    await expect(page.locator("main").get_by_role("progressbar").first).to_be_visible()


@scenario("next")
async def mark_as_read_and_unread(t):
    page = t.page
    book = t.api.find("books", "Twin C")
    await t.open(f"/book/{book}")
    await page.get_by_role("button", name="Mark as read").click()
    await t.saved(f"/api/v1/books/{book}", lambda b: b["readProgress"] and b["readProgress"]["completed"])
    t.step = "shown without loading the page again"
    await page.get_by_role("button", name="Mark as unread").click()
    await t.saved(f"/api/v1/books/{book}", lambda b: not b["readProgress"])
    await expect(page.get_by_role("button", name="Mark as read")).to_be_visible()


@scenario("next")
async def edit_a_book_and_upload_a_poster(t):
    page = t.page
    book = t.api.find("books", "Tide 5")
    await t.open(f"/book/{book}")
    await page.get_by_role("button", name="Edit").first.click()
    form = page.get_by_role("dialog", name="Edit book metadata")
    await form.get_by_role("textbox", name="Title").fill("Another tide")
    await form.get_by_role("textbox", name="Summary").fill("Two lines\nwith é and 月")
    t.step = "poster"
    await form.get_by_role("tab", name="Poster").click()
    posters = form.locator(".v-window-item--active img[src]")
    await expect(posters).to_have_count(1)  # the list is loaded
    await form.locator("input[type=file]").first.set_input_files("/library/books/client/poster.png")
    await expect(posters).to_have_count(2)
    await form.get_by_role("button", name="Save").click()
    t.step = "shown without loading the page again"
    await expect(page.locator("main").get_by_text("Another tide")).to_be_visible()
    await expect(page.get_by_text("with é and 月")).to_be_visible()
    await t.saved(f"/api/v1/books/{book}/thumbnails", lambda x: [p["selected"] for p in x if p["type"] == "USER_UPLOADED"] == [True])
    metadata = t.api.get(f"/api/v1/books/{book}")["metadata"]
    assert metadata["titleLock"] and metadata["summary"] == "Two lines\nwith é and 月", metadata


@scenario("next")
async def edit_a_series(t):
    page = t.page
    series = t.api.find("series", "ábaco")
    await t.open(f"/series/{series}")
    await page.get_by_role("button", name="Edit").first.click()
    form = page.get_by_role("dialog", name="Edit series metadata")
    await form.get_by_role("textbox", name="Title", exact=True).fill("Abacus é")
    await form.get_by_role("textbox", name="Publisher").fill("Counting House")
    await form.get_by_role("textbox", name="Age rating").fill("7")
    await form.get_by_role("button", name="Save").click()
    t.step = "shown without loading the page again"
    await expect(page.locator("main").get_by_text("Abacus é").first).to_be_visible()
    metadata = (await t.saved(f"/api/v1/series/{series}", lambda s: s["metadata"]["publisher"] == "Counting House" and s))["metadata"]
    assert metadata["ageRating"] == 7 and metadata["titleLock"], metadata


@scenario("next")
async def collections_and_read_lists(t):
    page = t.page
    series = t.api.find("series", "Fresh")
    for kind, entry, path in (("collections", "Add to collection", "collection"), ("readlists", "Add to read list", "readlist")):
        name = f"New {kind}"
        t.step = kind
        await t.open(f"/series/{series}")
        await menu(page, entry)
        box = page.locator(".v-overlay--active").last
        await box.get_by_role("textbox", name="Search or create").fill(name)
        await box.get_by_role("button", name="Create", exact=True).click()
        created = await t.saved_item(f"/api/v1/{kind}?unpaged=true", name)
        await t.open(f"/libraries/all/{kind}")
        await page.locator("main").get_by_role("link", name=name).first.click()
        await expect(page).to_have_url(re.compile(f"/{path}/{created['id']}"))
        await expect(page.locator("main").get_by_role("link", name="Fresh").first).to_be_visible()


@scenario("next")
async def users_and_restrictions(t):
    page = t.page
    await t.open("/server/users")
    await page.locator("main").get_by_role("button", name="Add").click()
    form = page.get_by_role("dialog", name="Add User")
    await form.get_by_role("textbox", name="Email").fill("next@example.org")
    await form.get_by_role("textbox", name="Password").fill("next password")
    t.step = "restrictions"
    await form.get_by_role("combobox", name="Age restriction").locator("xpath=ancestor::*[contains(@class,'v-field')][1]").click()
    await page.get_by_role("option", name=re.compile("Allow", re.I)).first.click()
    await form.get_by_role("textbox", name="Age", exact=True).fill("13")
    await form.get_by_role("button", name="Save").click()
    await page.get_by_role("button", name="Last page").click()
    row = page.get_by_role("row", name=re.compile("next@example.org"))
    await expect(row).to_be_visible()
    await t.saved("/api/v2/users", lambda x: any(u["email"] == "next@example.org" and u["ageRestriction"] == {"age": 13, "restriction": "ALLOW_ONLY"} for u in x))
    t.step = "delete"
    await row.get_by_role("button", name="Delete user").click()
    await confirm(page, "Delete")
    await expect(row).to_have_count(0)
    await t.saved("/api/v2/users", lambda x: all(u["email"] != "next@example.org" for u in x))


@scenario("next")
async def api_keys(t):
    page = t.page
    await t.open("/account/api-keys")
    await page.locator("main").get_by_role("button", name="Generate").click()
    form = page.get_by_role("dialog", name="Generate new API key")
    await form.get_by_role("textbox", name="Comment").fill("next key")
    await form.get_by_role("button", name="Generate").click()
    await expect(form.get_by_label("next key")).to_be_visible()
    key = await form.get_by_label("next key").input_value()
    assert t.api.send("GET", "/api/v2/users/me", {"X-API-Key": key}).status == 200
    await form.get_by_role("button", name="Close").click()
    t.step = "delete"
    row = page.get_by_role("row", name=re.compile("next key"))
    await row.get_by_role("button", name=re.compile("delete", re.I)).click()
    await confirm(page, "Delete")
    await expect(row).to_have_count(0)
    assert t.api.send("GET", "/api/v2/users/me", {"X-API-Key": key}).status == 401


@scenario("next")
async def server_settings(t):
    page = t.page
    await t.open("/server/settings")
    threads = page.get_by_role("textbox", name="Task threads")
    await expect(threads).to_have_value("1")
    await threads.fill("2")
    await page.get_by_role("button", name="Save changes").click()
    await t.saved("/api/v1/settings", lambda s: s["taskPoolSize"] == 2)
    await page.reload()
    await expect(threads).to_have_value("2")


@scenario("next", user="library")
async def restricted_user_sees_less(t):
    page = t.page
    await t.open("/libraries/all/series")
    drawer = page.locator("nav").first
    await expect(drawer.get_by_role("link", name="Ebooks")).to_be_visible()
    await expect(series_titles(page).first).to_be_visible()
    for hidden in ("Manga", "Private", "Server", "History", "Media"):
        await expect(drawer.get_by_text(hidden, exact=True)).to_have_count(0)
    t.step = "a page only for administrators"
    await t.open("/server/users")
    await t.settled()
    await expect(page.get_by_text("age@example.org")).to_have_count(0)


@scenario("next")
async def pages_opened_by_url(t):
    page = t.page
    series = t.api.find("series", "Harbor Lights")
    for path, text in {
        f"/series/{series}": "Harbor Lights",
        "/history": "Date",
        "/media/analysis": "has moved",
        "/media/duplicate-pages/unknown": "match",
        "/account/details": "admin@example.org",
        "/account/activity": "Password",
        "/server/announcements": "First announcement",
        "/import/books": "Browse|Scan",
        "/nowhere/at/all": "found|exist",
    }.items():
        t.step = path
        await t.open(path)
        await expect(page.locator("main").get_by_text(re.compile(text, re.I)).last).to_be_visible()
        await t.settled()
