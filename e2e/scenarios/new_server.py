"""An empty server, from the first visit until the books are there. One server for each interface: it can only be claimed once."""

import re

from runner import USERS, expect, scenario
from scenarios.classic import dialog, icon, series_titles

EMAIL, PASSWORD, _ = USERS["admin"]


async def series_appear(t, cards, first):
    """The page was opened before the scan, and must not be loaded again."""
    await t.page.evaluate("window.notReloaded = true")
    await expect(cards.filter(has_text=re.compile(first)).first).to_be_visible(timeout=60_000)
    assert await t.page.evaluate("window.notReloaded"), "the page was loaded again"


@scenario("classic", server="new-classic", user=None, expected=[r"401 GET /api/v2/users/me.*"])
async def claim_add_a_library_and_scan(t):
    page = t.page
    await t.open("/")
    await expect(page.get_by_text("not yet active")).to_be_visible()
    await t.fill({"Email": EMAIL, "Password": PASSWORD})
    await page.get_by_role("button", name="Create user account").click()
    t.step = "add a library"
    await page.locator(".v-main").get_by_role("button", name="Add library").click()
    form = dialog(page)
    await form.get_by_label("Name").fill("My manga")
    await form.get_by_role("button", name="Browse").click()
    browser = page.locator(".v-dialog--active", has_text="Library's root folder")
    await browser.get_by_text("/", exact=True).click()
    await browser.get_by_text("books", exact=True).click()
    await browser.get_by_text("manga", exact=True).click()
    await browser.get_by_role("button", name="Choose").click()
    await expect(form.get_by_label("Root folder")).to_have_value("/books/manga")
    for _ in range(3):
        await form.get_by_role("button", name="Next").last.click()
    await form.get_by_role("button", name="Add", exact=True).last.click()
    t.step = "series appear"
    await page.locator(".v-navigation-drawer").get_by_role("link", name="My manga").click()
    await page.locator(".v-main").get_by_role("link", name="Series", exact=True).click()
    await series_appear(t, series_titles(page), "Kettle Club")
    await expect(series_titles(page)).to_have_count(3)
    t.step = "posters appear"
    await expect(page.locator(".v-main .v-image__image[style*='/thumbnail']")).to_have_count(3, timeout=60_000)
    t.step = "scan again"
    await icon(page.locator(".v-main"), "dots-vertical").first.click()
    await page.get_by_text("Scan library files", exact=True).click()
    await t.settled()


@scenario("next", server="new-next", user=None, expected=[r"401 GET /api/v2/users/me.*"])
async def claim_add_a_library_and_scan(t):  # noqa: F811
    page = t.page
    await t.open("/next")
    await expect(page.get_by_text("not yet active")).to_be_visible()
    await t.fill({"Email": EMAIL, "Password": PASSWORD, "Confirm password": PASSWORD})
    await page.get_by_role("button", name="Create User Account").click()
    t.step = "add a library"
    await page.get_by_role("button", name="Create library").last.click()
    form = page.get_by_role("dialog").last
    await form.get_by_label("Library name").fill("My manga")
    await form.get_by_role("button", name="Browse").click()
    browser = page.get_by_role("dialog", name="Library root directory").or_(page.locator(".v-dialog", has_text="Library root directory")).last
    await browser.get_by_text("/", exact=True).click()
    await browser.get_by_text("books", exact=True).click()
    await browser.get_by_text("manga", exact=True).click()
    await browser.get_by_role("button", name="Ok").click()
    await expect(form.get_by_label("Root directory")).to_have_value("/books/manga")
    await form.get_by_role("button", name="Create").click()
    t.step = "series appear"
    await page.locator("nav").first.get_by_role("link", name="My manga").click()
    await page.get_by_role("tab", name="Series").click()
    cards = page.locator("main .v-card a[href*='/series/']")
    await series_appear(t, cards, "Kettle Club")
    await expect(cards).to_have_count(3)
