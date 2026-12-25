"""Runs the scenarios in a headless browser, several at a time, and reports every problem the browser sees."""

import argparse
import asyncio
import importlib
import json
import re
import sys
import time
import tomllib
import traceback
from pathlib import Path

from playwright.async_api import async_playwright, expect

from tool.client import USERS, Client

PARALLEL = 4
TIMEOUT = 20_000  # for each action
SCENARIO_TIMEOUT = 150
OUT = Path("/out")
KNOWN = [(re.compile(k["match"], re.S), k) for k in tomllib.loads(Path("/e2e/known.toml").read_text())["known"]]
SCENARIOS = []

# These need the internet on the server, so the answers would not always be the same.
INTERNET = {
    "**/api/v1/releases": [{"version": "0.0.1", "releaseDate": "2020-01-01T00:00:00Z", "url": "https://example.org/", "latest": True, "preRelease": False, "description": "First version"}],
    "**/api/v1/announcements": {"version": "https://jsonfeed.org/version/1", "title": "Announcements", "home_page_url": "https://example.org/", "description": None, "items": [
        {"id": "https://example.org/1", "url": "https://example.org/1", "title": "First announcement", "summary": "A summary", "content_html": "<p>Some text</p>", "date_modified": "2020-01-01T00:00:00Z", "author": None, "tags": [], "_komga": {"read": True}}]},
}


def scenario(ui, server="data", user="admin", expected=()):
    """Registers a scenario. `ui` is classic or next. `server` is data, with the library and the users of parity/tool/setup.py,
    or the name of an empty one. `user` is logged in with a cookie, None for nobody. `expected`: problems which are part of the scenario."""

    def register(function):
        name = f"{ui}: {function.__name__.replace('_', ' ')}"
        SCENARIOS.append((name, ui, server, user, [re.compile(e) for e in expected], function))
        return function

    return register


class Api(Client):
    """The client of the parity tool, on a context path."""

    def __init__(self, host, base):
        super().__init__(host)
        self.base = base

    def send(self, method, path, *args, **kwargs):
        return super().send(method, self.base + path, *args, **kwargs)

    def get(self, path, user="admin"):
        return self.call(user, "GET", path)

    def find(self, kind, title, user="admin"):
        """The id of a series or a book with this title."""
        key = {"series": "title", "books": "title"}[kind]
        rows = self.call(user, "POST", f"/api/v1/{kind}/list?unpaged=true", {"condition": {key: {"operator": "is", "value": title}}})["content"]
        assert len(rows) == 1, f"{len(rows)} {kind} have the title {title}"
        return rows[0]["id"]


class Test:
    """What a scenario works with: the page, and the API to prepare data and to check what was saved."""

    def __init__(self, name, ui, api, context, expected):
        self.name, self.ui, self.api, self.context, self.expected = name, ui, api, context, expected
        self.base = api.base
        self.url = f"http://{api.host}:{api.port}{api.base}"
        self.log, self.problems, self.pending = [], [], set()
        self.step = "start"
        self.page = None

    async def start(self):
        for pattern, answer in INTERNET.items():
            await self.context.route(pattern, stub(answer))
        self.context.on("page", self.watch)
        self.page = await self.context.new_page()

    def watch(self, page):
        page.on("console", self.on_console)
        page.on("pageerror", lambda e: self.problem(f"page error: {e}"))
        page.on("request", self.on_request)
        page.on("requestfinished", lambda r: self.pending.discard(r))
        page.on("requestfailed", self.on_failed)
        page.on("response", self.on_response)
        page.on("close", lambda _: self.pending.clear())

    def problem(self, text):
        self.problems.append(text)
        self.log.append(f"!! {text}")

    def on_console(self, message):
        self.log.append(f"{message.type}: {message.text}")
        # the status is reported by on_response, with the method and the path
        if message.type == "error" and not message.text.startswith("Failed to load resource"):
            self.problem(f"console: {message.text}")

    def on_request(self, request):
        if not request.url.startswith((self.url, "data:", "blob:")):
            self.problem(f"other server: {request.url}")
        if request.resource_type != "eventsource":  # these never end
            self.pending.add(request)

    def on_failed(self, request):
        self.pending.discard(request)
        self.problem(f"failed: {request.method} {self.path(request)} {request.failure}")

    def on_response(self, response):
        self.log.append(f"{response.status} {response.request.method} {self.path(response)}")
        if response.status >= 400:
            self.problem(f"{response.status} {response.request.method} {self.path(response)}")

    def path(self, item):
        return item.url.removeprefix(self.url)

    async def settled(self):
        """Waits until all requests are answered, and none started for a moment."""
        end, quiet = time.time() + TIMEOUT / 1000, 0
        while quiet < 5:
            quiet = 0 if self.pending else quiet + 1
            if time.time() > end:
                raise AssertionError(f"no answer to {[r.method + ' ' + self.path(r) for r in self.pending]}")
            await asyncio.sleep(0.05)

    async def open(self, path):
        """Opens a page by its URL, in the interface of the scenario."""
        await self.page.goto(self.url + path)

    async def fill(self, fields):
        """Fills fields (label: text) until all have their text: the first one takes the focus when it appears, also while typing in another."""
        boxes = [(self.page.get_by_role("textbox", name=label, exact=True), text) for label, text in fields.items()]
        end = time.time() + TIMEOUT / 1000
        while [await box.input_value() for box, _ in boxes] != [text for _, text in boxes]:
            if time.time() > end:
                raise AssertionError(f"the fields don't keep their text: {list(fields)}")
            for box, text in boxes:
                await box.fill(text)

    async def until(self, check, what):
        """Waits until `check` is true. For what is saved on the server, use `saved`."""
        end = time.time() + TIMEOUT / 1000
        while not (value := check()):
            if time.time() > end:
                raise AssertionError(f"never happened: {what}")
            await asyncio.sleep(0.1)
        return value

    async def saved(self, path, check, user="admin"):
        """Waits until the response of the API to `path` passes `check`."""
        last = None

        def test():
            nonlocal last
            last = self.api.get(path, user)
            return check(last)

        try:
            return await self.until(test, f"change of {path}")
        except AssertionError as e:
            raise AssertionError(f"{e}, last response: {json.dumps(last)[:1500]}") from None

    async def saved_item(self, path, name):
        """Waits for the item with this name in a list of the API."""
        rows = await self.saved(path, lambda x: [r for r in x["content"] if r["name"] == name])
        return rows[0]

    def unexpected(self):
        """Problems which are not known, and expected ones which did not happen."""
        found = []
        for p in self.problems:
            if any(e.fullmatch(p) for e in self.expected):
                continue
            entry = next((k for r, k in KNOWN if r.fullmatch(p) and k.get("ui", self.ui) == self.ui), None)
            if entry:
                entry["seen"] = entry.get("seen", 0) + 1
            else:
                found.append(p)
        found += [f"did not happen: {e.pattern}" for e in self.expected if not any(e.fullmatch(p) for p in self.problems)]
        return found


def stub(answer):
    async def handle(route):
        await (route.fulfill(json=answer) if route.request.method == "GET" else route.continue_())

    return handle


async def login(t, user):
    t.api.auth(user)
    await t.context.add_cookies([{"name": "KOMGA-SESSION", "value": t.api.sessions[user], "url": t.url + "/"}])


async def run_one(browser, entry, args):
    name, ui, server, user, expected, function = entry
    api = args.servers[server]
    context = await browser.new_context(viewport={"width": 1280, "height": 900}, locale="en-US", timezone_id="America/New_York")
    context.set_default_timeout(TIMEOUT)
    t = Test(name, ui, api, context, expected)
    start, error = time.time(), None
    try:
        async with asyncio.timeout(SCENARIO_TIMEOUT):
            await t.start()
            if user:
                await login(t, user)
            await function(t)
            t.step = "end"
            await t.settled()
    except Exception as e:
        where = [f for f in traceback.extract_tb(e.__traceback__) if "/scenarios/" in f.filename]
        line = f" ({Path(where[0].filename).name}:{where[0].lineno})" if where else ""
        error = f"{t.step}{line}: {str(e).strip() or type(e).__name__}"
    problems = t.unexpected()
    if error or problems:
        folder = OUT / "failures" / (re.sub(r"\W+", "-", name) + (args.base.replace("/", "-")))
        folder.mkdir(parents=True, exist_ok=True)
        for i, page in enumerate(context.pages):
            try:
                await page.screenshot(path=folder / f"page{i or ''}.png", timeout=5000)
                (folder / f"page{i or ''}.txt").write_text(f"{page.url}\n\n{await page.locator('body').aria_snapshot(timeout=5000)}")
            except Exception as e:
                t.log.append(f"no screenshot: {e}")
        (folder / "console.log").write_text("\n".join([*([error] if error else []), *problems, "", *t.log]))
    await context.close()
    ok = not (error or problems)
    print(f"{'✓' if ok else '✗'} {name} ({time.time() - start:.1f} s)", *([error] if error else []), *problems, sep="\n    ")
    return ok


async def run(entries, args):
    expect.set_options(timeout=TIMEOUT)
    servers = sorted({e[2] for e in entries})
    args.servers = {s: Api(f"{args.run}-{s}", args.base) for s in servers}
    await asyncio.gather(*(asyncio.to_thread(api.wait_ready) for api in args.servers.values()))
    if "data" in servers:
        args.servers["data"].auth("admin")
        # which interface is served at /, and for direct links
        args.servers["data"].call("admin", "PATCH", "/api/v1/settings", {"nextUiAsDefault": entries[0][1] == "next"})
    async with async_playwright() as p:
        browser = await p.chromium.launch(executable_path="/usr/bin/chromium-headless-shell", args=["--no-sandbox", "--disable-gpu", "--renderer-process-limit=6"])
        free = asyncio.Semaphore(PARALLEL)

        async def one(entry):
            async with free:
                return await run_one(browser, entry, args)

        results = await asyncio.gather(*map(one, entries))
        await browser.close()
    return results


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--servers", action="store_true", help="print the interfaces and servers which are needed")
    parser.add_argument("--run", help="start of the names of the servers")
    parser.add_argument("--base", default="")
    parser.add_argument("--ui", choices=["classic", "next"])
    parser.add_argument("--filter", action="append", default=[])
    args = parser.parse_args()
    for file in sorted(Path("/e2e/scenarios").glob("*.py")):
        importlib.import_module(f"scenarios.{file.stem}")
    entries = [e for e in SCENARIOS if args.ui in (None, e[1]) and (not args.filter or any(f.lower() in e[0] for f in args.filter))]
    if not entries:
        raise SystemExit("no scenario with this name")
    if args.list:
        print(*(e[0] for e in entries), sep="\n")
        return
    if args.servers:
        print(*sorted({e[1] for e in entries} | {e[2] for e in entries}))
        return
    # the long ones first
    entries.sort(key=lambda e: e[2] == "data")
    start = time.time()
    results = asyncio.run(run(entries, args))
    for _, k in KNOWN:
        if "seen" in k:
            print(f"known, {k['seen']} times: {k['match']}: {k['reason']}")
    peak = int(Path("/sys/fs/cgroup/memory.peak").read_text()) // 2**20
    print(f"{args.base or '/'}: {sum(results)} of {len(results)} scenarios passed in {time.time() - start:.0f} s, memory of the browser: {peak} MB at most")
    if not all(results):
        print("details: e2e/out/failures")
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    # scenarios import this module by its name
    from runner import main as start

    start()
