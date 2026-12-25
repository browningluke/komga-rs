"""Scenarios of the legacy interface, with the data of parity/tool/setup.py. Each one changes other series and books."""

import re

from runner import USERS, expect, scenario


def icon(place, name):
    """Most buttons of this interface only have an icon."""
    return place.locator(f"button:has(.mdi-{name}), a.v-btn:has(.mdi-{name})")


def series_titles(page):
    return page.locator(".v-main .item-browser .v-card a[href*='/series/'], .v-main .v-card__subtitle a[href*='/series/'], .v-main .v-card a[href*='/series/'].link-underline")


def dialog(page):
    return page.locator(".v-dialog--active").last


async def confirm_delete(page):
    await dialog(page).locator(".v-input--checkbox label").click()
    await dialog(page).get_by_role("button", name="Delete").click()


async def fill_login(t, email, password):
    await t.fill({"Email": email, "Password": password})
    await t.page.get_by_role("button", name="Sign in").click()


@scenario("classic", user=None, expected=[r"401 GET /api/v2/users/me.*"])
async def login_with_a_wrong_password_then_logout(t):
    page = t.page
    await t.open("/")
    await expect(page).to_have_url(re.compile("/login"))
    t.step = "wrong password"
    await fill_login(t, USERS["user"][0], "wrong")
    await expect(page.locator(".v-snack__wrapper")).to_be_visible()
    t.step = "right password"
    await fill_login(t, *USERS["user"][:2])
    await expect(page.get_by_text("On Deck")).to_be_visible()
    t.step = "logout"
    await page.get_by_text("Log Out").click()
    await expect(page).to_have_url(re.compile("/login"))
    await t.open("/dashboard")
    await expect(page.get_by_role("button", name="Sign in")).to_be_visible()


@scenario("classic")
async def dashboard(t):
    await t.open("/")
    page = t.page
    for title in ("Keep Reading", "On Deck", "Recently Added Books", "Recently Added Series"):
        await expect(page.get_by_text(title)).to_be_visible()
    await expect(page.get_by_role("link", name="Lone Kite").first).to_be_visible()
    await expect(page.locator("[style*='/thumbnail']").first).to_be_visible()


@scenario("classic")
async def browse_sort_and_filter(t):
    page = t.page
    manga = next(x["id"] for x in t.api.get("/api/v1/libraries") if x["name"] == "Manga")
    await t.open(f"/libraries/{manga}/series")
    cards = series_titles(page)
    await expect(cards).to_have_text(["Kettle Club", "Tin Garden", "Twins"])
    drawer = page.locator(".v-navigation-drawer--right, .v-navigation-drawer:has(.v-expansion-panels)")
    t.step = "sort"
    await icon(page, "filter-variant").click()
    await drawer.get_by_text("Name", exact=True).click()
    await expect(cards).to_have_text(["Twins", "Tin Garden", "Kettle Club"])
    t.step = "filter"
    await drawer.get_by_role("button", name="genre").click()
    await drawer.get_by_text("Slice of Life", exact=False).click()
    await expect(cards).to_have_text(["Kettle Club"])
    t.step = "the filter is in the URL"
    await page.reload()
    await expect(cards).to_have_text(["Kettle Club"])


@scenario("classic")
async def search(t):
    page = t.page
    await t.open("/")
    box = page.get_by_role("textbox", name="Search")
    await box.fill("lone kite")
    await page.locator(".menuable__content__active").get_by_text("Lone Kite").first.click()
    await expect(page).to_have_url(re.compile("/oneshot/"))
    t.step = "all results"
    await box.fill("harbor")
    await page.locator(".menuable__content__active").get_by_text(re.compile("Search all|all results", re.I)).click()
    await expect(page).to_have_url(re.compile("/search"))
    await expect(page.locator(".v-main").get_by_role("link", name="Harbor Lights").first).to_be_visible()


async def page_image_shown(t, number, page=None):
    """The image of this page is loaded, and in the visible part of the window."""
    await (page or t.page).wait_for_function(
        """number => [...document.querySelectorAll('img')].some(i => {
             const r = i.getBoundingClientRect()
             return new RegExp(`/pages/${number}([?]|$)`).test(i.src) && i.naturalWidth > 100 && r.left >= 0 && r.left < innerWidth && r.width > 100
           })""",
        arg=number,
    )


async def read_pages(t, book):
    page = t.page
    await t.open(f"/book/{book}")
    await page.get_by_role("link", name="Read").first.click()
    await expect(page).to_have_url(re.compile(f"/book/{book}/read"))
    await page_image_shown(t, 1)
    await t.settled()  # progress is saved in the order of the pages
    t.step = "next page"
    await page.keyboard.press("ArrowRight")
    await page_image_shown(t, 2)
    await t.settled()  # progress is saved in the order of the pages
    await page.keyboard.press("ArrowRight")
    await page_image_shown(t, 3)
    await t.settled()  # progress is saved in the order of the pages
    t.step = "previous page"
    await page.keyboard.press("ArrowLeft")
    await page_image_shown(t, 2)
    await t.saved(f"/api/v1/books/{book}", lambda b: b["readProgress"] and b["readProgress"]["page"] == 2)
    t.step = "progress is shown"
    await t.open(f"/book/{book}")
    await expect(page.get_by_text(re.compile(r"\d+ pages? left"))).to_be_visible()
    t.step = "continues at the same page"
    await page.get_by_role("link", name="Read").first.click()
    await page_image_shown(t, 2)


@scenario("classic")
async def read_a_cbz(t):
    await read_pages(t, t.api.find("books", "Tide 2"))


@scenario("classic")
async def read_a_pdf(t):
    await read_pages(t, t.api.find("books", "Report"))


@scenario("classic")
async def read_an_epub(t):
    page = t.page
    book = t.api.find("books", "Louder Engines")
    await t.open(f"/book/{book}")
    await page.get_by_role("link", name="Read").first.click()
    await expect(page).to_have_url(re.compile(f"/book/{book}/read-epub"))
    frame = page.frame_locator("#iframe-wrapper iframe").first
    await expect(frame.get_by_text("Chapter 1")).to_be_visible()
    t.step = "next page"
    await page.locator("body").press("ArrowRight")
    await t.saved(f"/api/v1/books/{book}/progression", lambda p: p and p["locator"]["locations"]["totalProgression"] > 0)
    before = t.api.get(f"/api/v1/books/{book}/progression")["locator"]["locations"]["totalProgression"]
    t.step = "table of contents"
    await page.mouse.click(640, 450)
    await icon(page, "table-of-contents").first.click()
    await page.get_by_text("Chapter 4").click()
    await expect(page.frame_locator("#iframe-wrapper iframe").first.get_by_role("heading", name="Chapter 4")).to_be_visible()
    await t.saved(f"/api/v1/books/{book}/progression", lambda p: p["locator"]["locations"]["totalProgression"] > before + 0.2)
    t.step = "continues in the same chapter"
    await t.open(f"/book/{book}")
    await page.get_by_role("link", name="Read").first.click()
    await expect(page.frame_locator("#iframe-wrapper iframe").first.get_by_role("heading", name="Chapter 4")).to_be_visible()


@scenario("classic")
async def mark_as_read_and_unread(t):
    page = t.page
    book = t.api.find("books", "Tide 3")
    await t.open(f"/book/{book}")
    await icon(page.locator(".v-main"), "dots-vertical").first.click()
    await page.get_by_text("Mark as read", exact=True).click()
    await t.saved(f"/api/v1/books/{book}", lambda b: b["readProgress"] and b["readProgress"]["completed"])
    t.step = "shown without loading the page again"
    await expect(page.get_by_text(re.compile("Read on"))).to_be_visible()
    t.step = "unread"
    await icon(page.locator(".v-main"), "dots-vertical").first.click()
    await page.get_by_text("Mark as unread", exact=True).click()
    await t.saved(f"/api/v1/books/{book}", lambda b: not b["readProgress"])
    await expect(page.get_by_text(re.compile("Read on"))).to_be_hidden()


@scenario("classic")
async def edit_a_book(t):
    page = t.page
    book = t.api.find("books", "Tide 4")
    await t.open(f"/book/{book}")
    await icon(page.locator(".v-main"), "pencil").first.click()
    form = dialog(page)
    await form.get_by_label("Title").fill("Changed tide")
    await form.get_by_label("Summary").fill("Two lines\nwith é and 月")
    await form.get_by_label("Release Date").fill("2001-02-03")
    t.step = "tags"
    await form.get_by_role("tab", name="Tags").click()
    await form.locator(".v-window-item--active .v-select__slot").click()
    await page.keyboard.type("classic tag")
    await page.keyboard.press("Enter")
    await page.keyboard.press("Tab")  # closes the list
    await form.get_by_role("button", name="Save changes").last.click()
    t.step = "shown without loading the page again"
    await expect(page.get_by_text("Changed tide")).to_be_visible()
    await expect(page.get_by_text("February 3, 2001")).to_be_visible()
    await expect(page.get_by_text("classic tag")).to_be_visible()
    metadata = t.api.get(f"/api/v1/books/{book}")["metadata"]
    assert metadata["summary"] == "Two lines\nwith é and 月" and metadata["titleLock"] and metadata["summaryLock"], metadata


@scenario("classic")
async def edit_a_series_and_upload_a_poster(t):
    page = t.page
    series = t.api.find("series", "Zebra")
    await t.open(f"/series/{series}")
    await icon(page.locator(".v-main"), "pencil").first.click()
    form = dialog(page)
    await form.get_by_label("Title", exact=True).fill("Zebra crossing")
    await form.get_by_label("Publisher").fill("Striped Books")
    await form.get_by_label("Age Rating").fill("12")
    t.step = "poster"
    await form.get_by_role("tab", name="Poster").click()
    await t.settled()  # the list is loaded
    posters = form.locator(".v-window-item--active .v-image")
    before = await posters.count()
    await form.locator("input[type=file]").set_input_files("/library/books/client/poster.jpg")
    await expect(posters).to_have_count(before + 1)
    await form.get_by_role("button", name="Save changes").last.click()
    t.step = "shown without loading the page again"
    await expect(page.locator(".v-main").get_by_text("Zebra crossing").first).to_be_visible()
    await expect(page.get_by_text("Striped Books")).to_be_visible()
    await t.saved(f"/api/v1/series/{series}/thumbnails", lambda x: [p["selected"] for p in x if p["type"] == "USER_UPLOADED"] == [True])
    metadata = t.api.get(f"/api/v1/series/{series}")["metadata"]
    assert metadata["ageRating"] == 12 and metadata["publisherLock"], metadata


@scenario("classic")
async def collections(t):
    page = t.page
    series = t.api.find("series", "alphabet")
    await t.open(f"/series/{series}")
    await icon(page.locator(".v-main"), "dots-vertical").first.click()
    await page.get_by_text("Add to collection", exact=True).click()
    await dialog(page).get_by_label("Search or create collection").fill("Classic shelf")
    await dialog(page).get_by_role("button", name="Create").click()
    created = await t.saved_item("/api/v1/collections?unpaged=true", "Classic shelf")
    assert created["seriesIds"] == [series], created
    t.step = "list"
    await t.open("/libraries/all/collections")
    await page.locator(".v-main").get_by_text("Classic shelf").click()
    await expect(page).to_have_url(re.compile(f"/collections/{created['id']}"))
    await expect(page.locator(".v-main").get_by_role("link", name="alphabet")).to_be_visible()
    t.step = "delete"
    await icon(page.locator(".v-main"), "dots-vertical").first.click()
    await page.get_by_text("Delete", exact=True).click()
    await confirm_delete(page)
    await t.saved("/api/v1/collections?unpaged=true", lambda x: all(c["name"] != "Classic shelf" for c in x["content"]))


@scenario("classic")
async def read_lists(t):
    page = t.page
    book = t.api.find("books", "Twin A")
    await t.open(f"/book/{book}")
    await icon(page.locator(".v-main"), "dots-vertical").first.click()
    await page.get_by_text("Add to read list", exact=True).click()
    await dialog(page).get_by_label("Search or create read list").fill("Classic list")
    await dialog(page).get_by_role("button", name="Create").click()
    created = await t.saved_item("/api/v1/readlists?unpaged=true", "Classic list")
    assert created["bookIds"] == [book], created
    t.step = "list"
    await t.open("/libraries/all/readlists")
    await page.locator(".v-main").get_by_text("Classic list").click()
    await expect(page).to_have_url(re.compile(f"/readlists/{created['id']}"))
    await expect(page.locator(".v-main").get_by_role("link", name="Twin A")).to_be_visible()


@scenario("classic")
async def users_and_restrictions(t):
    page = t.page
    await t.open("/settings/users")
    await expect(page.get_by_role("list").get_by_text(USERS["age"][0])).to_be_visible()
    await icon(page.locator(".v-main"), "plus").click()
    form = dialog(page)
    await form.get_by_label("Email").fill("classic@example.org")
    await form.get_by_label("Password").fill("classic password")
    await form.get_by_role("button", name="Add").last.click()
    await expect(page.locator(".v-main").get_by_text("classic@example.org")).to_be_visible()
    t.step = "restrictions"
    row = page.locator(".v-main .v-list-item", has_text="classic@example.org")
    await icon(row, "book-lock").click()
    await form.get_by_text("All libraries", exact=False).click()
    await form.get_by_text("Ebooks", exact=True).click()
    await form.get_by_role("button", name="Save changes").last.click()
    ebooks = next(x["id"] for x in t.api.get("/api/v1/libraries") if x["name"] == "Ebooks")
    # all were selected, so this removes one
    await t.saved("/api/v2/users", lambda x: any(u["email"] == "classic@example.org" and not u["sharedAllLibraries"] and len(u["sharedLibrariesIds"]) == 3 and ebooks not in u["sharedLibrariesIds"] for u in x))
    t.step = "delete"
    await icon(row, "delete").click()
    await confirm_delete(page)
    await expect(row).to_have_count(0)
    await t.saved("/api/v2/users", lambda x: all(u["email"] != "classic@example.org" for u in x))


@scenario("classic")
async def api_keys(t):
    page = t.page
    await t.open("/account/api-keys")
    await icon(page.locator(".v-main"), "plus").click()
    form = dialog(page)
    await form.get_by_label("Comment").fill("classic key")
    await form.get_by_role("button", name="Generate").click()
    await expect(form.get_by_text("Make sure to copy your API key now")).to_be_visible()
    key = re.search(r"\b[0-9a-f]{32}\b", await form.inner_text())[0]
    response = t.api.send("GET", "/api/v2/users/me", {"X-API-Key": key})
    assert response.status == 200, response
    await form.get_by_role("button", name="Close").click()
    t.step = "delete"
    row = page.locator(".v-main .v-list-item", has_text="classic key")
    await icon(row, "delete").click()
    await confirm_delete(page)
    await expect(row).to_have_count(0)
    assert t.api.send("GET", "/api/v2/users/me", {"X-API-Key": key}).status == 401


@scenario("classic")
async def server_settings(t):
    page = t.page
    await t.open("/settings/server")
    days = page.get_by_label("Remember me duration")
    await expect(days).not_to_have_value("")
    await days.fill("123")
    await page.get_by_role("button", name="Save changes").click()
    await t.saved("/api/v1/settings", lambda s: s["rememberMeDurationDays"] == 123)
    await page.reload()
    await expect(days).to_have_value("123")


@scenario("classic", user="library")
async def restricted_user_sees_less(t):
    page = t.page
    await t.open("/libraries/all/series")
    await expect(page.locator(".v-navigation-drawer").get_by_role("link", name="Ebooks")).to_be_visible()
    await expect(series_titles(page).first).to_be_visible()
    for hidden in ("Manga", "Private", "Server", "History", "Media"):
        await expect(page.locator(".v-navigation-drawer").first.get_by_text(hidden, exact=True)).to_have_count(0)
    t.step = "a page only for administrators"
    await t.open("/settings/users")
    await expect(page).to_have_url(re.compile("/dashboard"))
    t.step = "search"
    await page.get_by_role("textbox", name="Search").fill("vault")
    await expect(page.locator(".menuable__content__active").get_by_text("Vault", exact=True)).to_have_count(0)


@scenario("classic")
async def pages_opened_by_url(t):
    page = t.page
    series = t.api.find("series", "Harbor Lights")
    for path, text in {
        f"/series/{series}": "Harbor Lights",
        "/history": "Date",
        "/media-management/analysis": "Broken.pdf",
        "/media-management/duplicate-files": "Twin",
        "/media-management/duplicate-pages/unknown": "matches",
        "/settings/metrics": "Disk space",
        "/account/authentication-activity": "Password",
        "/import/books": "Import",
        "/nowhere/at/all": "Page not found",
    }.items():
        t.step = path
        await t.open(path)
        await expect(page.get_by_text(re.compile(text, re.I)).last).to_be_visible()
        await t.settled()
