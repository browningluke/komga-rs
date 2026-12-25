# Parity tool

Compares two servers which should behave the same: by default the original Komga on the left (`KOMGA_IMAGE` in `upstream.env`), and the image of `./dev release-image` on the right. Only Docker is needed.

```
./dev parity read                       # same data, same requests, compares the responses
./dev parity write                      # same changes on both, compares responses, events, and databases
./dev parity scan                       # both scan the same files from nothing, compares the databases
./dev parity rollback                   # the left server runs on data changed by the right server
./dev parity all                        # everything, on SQLite and PostgreSQL
./dev parity read --filter getBooks --filter /opds/v2 --db postgres
./dev parity coverage                   # operations of openapi.json without a case
./dev parity selftest                   # makes deliberate differences, all must be found
./dev parity webui                      # compares the web interfaces with the original files
```

`--left IMAGE` and `--right IMAGE` choose the servers, and `--left-command`, `--right-command` replace the arguments of the image. To check the tool, compare the original server with itself. An image must:

- listen on port 25600, keep its data in `/config`, and find libraries in `/books`
- use the same environment variables as Komga: `KOMGA_POSTGRESQL_URL` (a JDBC URL), `KOMGA_POSTGRESQL_USERNAME`, `KOMGA_POSTGRESQL_PASSWORD`, and `TZ`
- use the `task` table for its queue: the tool waits until it is empty

The summary is grouped by endpoint. A `✗` is a difference, a `~` is a minor one (order of keys, white space). `parity/out/<mode>-<database>.json` has everything, with both responses. The exit code is 1 when there are differences. `--keep` leaves the servers running.

## How it works

| Part | Content |
|---|---|
| `run` | the modes |
| `lib.sh` | starts containers, copies data. Also used by `e2e/run` and `bench/run` |
| `tool/library.py` | makes the libraries `small` (139 books, every feature) and `bench` (3000 books, 2 GB) |
| `tool/setup.py` | users, API keys, collections, progress and so on, on the original server: the snapshot everything starts from |
| `corpus/*.toml` | requests to compare. `{book.harbor1}` is an id, `{book.*}` all of them, `<<a\|b>>` choices |
| `corpus/names.toml` | the names used between braces |
| `sequences/*.toml` | changes, in order. The databases are compared at the end of each file |
| `tool/compare.py` | how responses are compared. `NORMALIZED` lists every tolerance with its reason |
| `tool/tables.py` | how databases are compared: rows are matched by paths and names |

Almost all files and directories of the library have dates in the future, because the servers use the latest of the creation and modification dates. The servers run in the timezone `America/New_York`, because dates of files are stored in the timezone of the server.

The snapshot is made again when the library or the setup changes. `./dev parity clean` removes all volumes.

`GET /api/v1/announcements` and `/api/v1/releases` use the internet, like the original.
