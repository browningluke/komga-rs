# komga-rs

> [!IMPORTANT]
> I had some spare Claude tokens to burn around Christmas, so I attempted a rewrite of Komga in Rust. This project is entirely vibe-coded, so **use it at your own risk**. Although I daily-drive it with my 8000+ (300GB) book library and haven't faced any issues.
>
> No new features will be added here, only ported from upstream. Please be sure to support [@gotson](https://github.com/gotson) and their amazing work in the [original repo](https://github.com/gotson/komga).

## About

A Rust port of the [Komga](https://github.com/gotson/komga) media server, with the goal of using less memory and CPU. The API, the web interfaces, the settings, and the databases are the same.

It is not affiliated with Komga. Both are under the MIT license.

- [UPSTREAM.md](UPSTREAM.md): the version of Komga this is based on, and how to update it
- [PARITY.md](PARITY.md): what is verified against the original server, and known differences

## Running it

```
docker run -d --name komga -p 25600:25600 -v ./config:/config -v ./data:/data ghcr.io/browningluke/komga-rs:latest
```

The image is for amd64 and arm64. `latest` is the last state of `main`, `1.30.3` the last one for this version of Komga, and `sha-` with a commit never changes. `./dev release-image` builds `komga-rs-release:arm64` or `:amd64` locally.

The image is used like the one of Komga: the same `/config` volume, port, settings, and environment variables, and any `user`. There are examples for [SQLite](docker/docker-compose.yml) and [PostgreSQL](docker/docker-compose.postgresql.yml). `scripts/smoke-test` checks a local image.

The image only has the server and what it needs, without a Linux distribution. There is no shell, and no `curl` or `wget`: `docker exec` can't open a shell, and a `healthcheck` in compose which runs one of these programs has to be removed, otherwise the container is reported as unhealthy. `/actuator/health` can be checked from outside.

Never run it at the same time as Komga on the same databases.

## Memory and speed

2600 CBZ, 200 PDF, and 200 EPUB files, in SQLite, in Docker on an Apple silicon Mac, limited to 2 CPUs and 2 GB of memory. The original image is of the same version. Measured once, with `./dev bench --library bench --rounds 1 --starts 1`. The comics are generated and have only 5 to 8 pages, so real libraries take longer to scan, and the ratio can differ.

| | Komga | komga-rs |
|---|---:|---:|
| Size of the image, MB | 595 | 101 |
| Start, s | 10.2 | 1.0 |
| First scan, minutes | 32.8 | 2.9 |
| First scan, CPU seconds | 2392 | 166 |
| Memory after the start, MB | 502 | 17 |
| Memory during the first scan, peak, MB | 947 | 158 |
| Memory 30 s after the scan, MB | 656 | 39 |

| Requests by 4 clients at once | Median, ms | | CPU time for each, ms | |
|---|---:|---:|---:|---:|
| | Komga | komga-rs | Komga | komga-rs |
| Home page lists | 9.8 | 5.4 | 3.9 | 2.4 |
| Series list | 6.2 | 5.1 | 2.8 | 2.3 |
| Full text search | 4.1 | 3.2 | 1.8 | 1.5 |
| Book details | 2.0 | 1.3 | 0.95 | 0.59 |
| Page of a CBZ | 2.7 | 1.3 | 1.3 | 0.60 |
| Page as a thumbnail | 75 | 8.1 | 37 | 4.0 |
| Page of a PDF | 1054 | 105 | 509 | 53 |
| OPDS feed | 20.5 | 5.1 | 8.0 | 2.4 |

## Differences from Komga

Apps, readers, and scripts which work with Komga should work without any change. Where this server does something else on purpose, it is because Komga's way is a security problem or loses data. Some things are also missing, see [Limitations](#limitations). These are the differences you can notice. [PARITY.md](PARITY.md) has all of them, also the small ones.

### Security

- **Guessing passwords is limited.** After 10 different wrong passwords for one user from the same address, other passwords are refused with status 429 for 5 minutes, also the right one. Trying the same wrong password again doesn't count, so a device with an old password doesn't lock you out. Sessions and API keys keep working, and with them Kobo and KOReader. Komga has no limit.
- **Changing your password logs out your other devices.** Only the one you used stays logged in. In Komga, all of them stay logged in, also the one of someone who knew the old password. API keys stay valid in both.
- **Hidden content is also hidden in lists.** Users with restrictions don't see genres, tags, authors, and publishers which only belong to series hidden from them. Komga shows these names in some lists.
- **"Remember me" doesn't work inside of other sites.** When Komga is shown in a page of another domain, users may have to log in more often. In exchange, other sites can't use this login to send requests, for example to empty the trash.
- **Books have size limits**, far above those of real ones: 256 MB for a page, 64 MB for an HTML file of an EPUB, 10 MB for `ComicInfo.xml` and `series.json`. A small file made on purpose can otherwise fill the memory. Pages above the limit are refused like damaged ones, the rest of the book works.
- **Unexpected errors don't show their cause.** The message of a status 500 is always "Internal Server Error", the cause is in the log. In Komga, it can have paths or SQL. Other errors, and codes like `ERR_1015`, are the same.

### HTTPS with a Java key store

`server.ssl.key-store` is not supported: the server stops with a message. This only matters if Komga does HTTPS itself, without a reverse proxy. Convert the key store once, `openssl` asks for its password:

```
openssl pkcs12 -in keystore.p12 -nokeys -out certificate.pem
openssl pkcs12 -in keystore.p12 -nocerts -nodes -out key.pem
```

Then replace the settings of the key store with `server.ssl.certificate` and `server.ssl.certificate-private-key`, which are the paths of these files (`SERVER_SSL_CERTIFICATE` and `SERVER_SSL_CERTIFICATE_PRIVATE_KEY` as environment variables). `key.pem` has no password: only the user of the server should be able to read it. A key store in the older JKS format has to be converted to PKCS12 first, with `keytool -importkeystore -srckeystore keystore.jks -destkeystore keystore.p12 -deststoretype PKCS12`.

### Protection of your files and data

Komga can lose books, read progress, metadata, or lists in these cases:

- **Missing or failing drives.** With "empty trash after scan", the trash is not emptied when a scan finds no books at all, or can't read a directory with known books. Komga deletes their data for good in the same scan. If you really deleted all books of a library, empty its trash by hand.
- **This doesn't protect a drive which is mounted inside of a library.** When it's missing, its directory is empty, like after deleting the books, and their data is lost like in Komga. Use one library for each drive, or turn off "empty trash after scan".
- **Imports, conversions, and removed pages.** The new file is written and checked before the old one is deleted, so a full disk or a crash doesn't lose both. This needs space for both files for a moment. Books which can't be converted without a loss are refused.
- **One-shots** keep their read progress, metadata, and lists when they are converted.
- **Databases of a newer version** of Komga are refused at the start. Komga opens them with a warning in the log.
- **Kobo sync** goes on when a response is exactly full. Komga can end the sync there, and the device never gets removed books and reading positions which come after. In both servers, a device can miss items when the connection drops while it receives them, until they change again.
- **Kobo syncs which are interrupted.** Books are only marked as sent once the response is ready. Komga marks them before it waits for the Kobo store, and a device which gives up in the meantime can miss them.
- Many smaller cases are in [PARITY.md](PARITY.md), for example `Book-1.jpg`, which is not deleted together with `Book` anymore when it belongs to `Book-1`.

### Settings which are refused

Settings are read from the same `application.yml`, environment variables, and arguments. Some ways to set them only exist in Java and Spring. The server doesn't start with them, and the message says what to use instead. If they were ignored, it could start with an empty database, as if everything was lost.

| Not supported | Use instead |
|---|---|
| `spring.config.location`, `spring.config.import` | `spring.config.additional-location` |
| `spring.config.name` | A file with the name `application.yml` |
| `spring.profiles.active` and `spring.profiles.include` in a file | The environment variable `SPRING_PROFILES_ACTIVE` |
| `${random.uuid}` and other random values | A fixed value |
| Settings of Komga as Java options, like `-Dkomga.database.file=...` in `JAVA_TOOL_OPTIONS` | Environment variables, or `application.yml` |

Other Java options, like `-Xmx`, have no effect and can be removed.

### Monitoring

`/actuator/health` and `/actuator/info` work like in Komga. `/actuator/metrics` only has the metrics named `komga.*`, which the web interface shows.

- Most of the others describe the inside of Java and of the Spring framework, like the memory of the JVM, its threads, or the "beans" of the application. They don't exist here. This is also why these pages are missing: `beans`, `caches`, `conditions`, `configprops`, `env`, `flyway`, `httpexchanges`, `loggers`, `mappings`, `sbom`, `scheduledtasks`, `sessions`, and `threaddump`.
- Statistics of web requests and of database connections would make sense here too, but Spring makes them by itself, and nothing in Komga uses them. They were left out.

### Regular expressions in searches

The parameter `search_regex` of the API is deprecated in Komga. With SQLite, expressions with lookaheads, lookbehinds, or backreferences (`(?=...)`, `(?<=...)`, `\1`) are errors. The library for regular expressions which is used here leaves them out on purpose: without them, no expression can keep the server busy for a very long time. The web interface doesn't use them. PostgreSQL runs expressions itself, in both servers.

### Limitations

These work in Komga, and not here. The first two are planned to be fixed.

- **Image formats** (planned): pages in JPEG 2000, JBIG2, PCX, and WBMP are not shown. They are rare in comics. PDF files can have JPEG 2000 and JBIG2 images, as far as the PDF library supports them.
- **Translated validation errors** (planned): messages about invalid values in requests to the API are always in English. Komga translates them to the language of the client.
- **Damaged PDF files**: some files whose end is missing can't be opened. Komga can repair a part of them.
- **Duplicate pages**: pages which were marked in Komga are not recognized when they are JPEG images in CMYK, or with an unusual colour profile. They have to be marked again.

## Switching from Komga, and back

Both servers use the same databases, as long as they are based on the same version of Komga (see [UPSTREAM.md](UPSTREAM.md)). Try it on a copy of the config directory first, or back it up.

1. Stop one server before starting the other.
2. **Delete the search index of the server you are about to start**, if it was used before: `lucene` in the config directory for Komga, `lucene-rs` for komga-rs. It is built again at the start. Without this, nothing is lost, but the search doesn't find what changed in the meantime.
3. Users have to log in again. API keys keep working.

## On the internet

Some protections are not part of the server, like in Komga. Before others can reach it:

- **Create the first user** before the server can be reached. Until then, anyone can become its administrator.
- **Use HTTPS**, with a reverse proxy. Passwords and keys are sent with many requests. Cookies are only marked `Secure` when the proxy says that the request used HTTPS.
- **Only let the proxy reach the port of the server**, for example with `127.0.0.1:25600:25600` in `ports`. The server believes the forwarded headers of anyone: the address in the login history, and the links and redirects in its answers.
- **Overwrite all forwarded headers in the proxy**, don't add to them. `Forwarded` replaces the `X-Forwarded-*` headers, and the first address of a list is used. Without a proxy, turn them off with `SERVER_FORWARDHEADERSSTRATEGY=none`.
- **Limit logins in the proxy too.** The server only limits wrong passwords for each user and address, which doesn't stop someone with many addresses. The proxy has to send the address of the client in `X-Forwarded-For`, otherwise all users share one limit. A password is accepted on every path, in the header `Authorization`, so a limit for a login page is not enough. Failed logins are listed in the authentication activity of the web interface.
- **Turn off the shutdown endpoint** with `MANAGEMENT_ENDPOINT_SHUTDOWN_ACCESS=none`. Otherwise administrators can stop the server with `POST /actuator/shutdown`.
- **Don't run it as root**: set `user:` in compose, as in the [example](docker/docker-compose.yml). Mount the books with `:ro` if the server doesn't have to import, convert, or delete them.
- **Protect `/config`**, for example with `chmod 700`. The files in it can be read by all users of the machine, and have hashes of the passwords and the key of the remember-me cookies.
- **After a password leaked**, change it, which ends all other sessions. API keys stay valid, and have to be deleted one by one.
- API keys can do everything that their user can, also change the password. Give devices a user without the administrator role.
- Other sites can show the web interface in a frame. If you don't need that, add `Content-Security-Policy: frame-ancestors 'self'` in the proxy, only for paths outside of `/api`, `/opds`, `/kobo`, and `/koreader`, which have their own headers.
- With PostgreSQL, the old parameter `search_regex` runs expressions of users in the database. A `statement_timeout` for its role stops slow ones, but it also applies to everything else the server does.

An example for nginx:

```nginx
# only requests with a password are counted, by address
map $http_authorization $login_address {
    ""      "";
    default $binary_remote_addr;
}
limit_req_zone $login_address zone=komga_login:10m rate=5r/s;

server {
    listen 443 ssl;
    server_name komga.example.org;
    ssl_certificate     /etc/nginx/tls/certificate.pem;
    ssl_certificate_key /etc/nginx/tls/key.pem;
    client_max_body_size 10m;

    # readers which don't keep cookies send the password with each page
    limit_req zone=komga_login burst=50 nodelay;
    limit_req_status 429;

    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_set_header X-Forwarded-Host "";
    proxy_set_header X-Forwarded-Port "";
    proxy_set_header X-Forwarded-Prefix "";
    proxy_set_header X-Forwarded-Ssl "";
    proxy_set_header Forwarded "";

    location / {
        proxy_pass http://127.0.0.1:25600;
    }
    location /sse/ {
        proxy_pass http://127.0.0.1:25600;
        proxy_buffering off;
    }
}
```

## Copying SQLite databases to PostgreSQL

Everything is copied, except the search index, which is built again. The SQLite files are never modified. PostgreSQL is changed in a single transaction, after checking that every value was copied: if anything fails, nothing is changed.

1. Both sides must have the same version of the database. The command stops if they are different.
2. Start the server with an empty PostgreSQL database, so it creates the tables. Don't create a user. Then **stop it**.
3. **Stop the server that uses SQLite.** If there are `-wal` files next to the databases, they have the latest changes, and must stay there.
4. Try it. This does everything, then undoes it:

   ```
   export PGPASSWORD=...
   docker run --rm -e PGPASSWORD -v ./config:/sqlite:ro ghcr.io/browningluke/komga-rs copy-to-postgresql \
     --sqlite-dir /sqlite --postgres-url postgresql://komga@host:5432/komga --dry-run
   ```

   Without `--postgres-url`, the `komga.postgresql` settings are used, for example from the environment variables of the server.
5. Run it again without `--dry-run`, then start the server with PostgreSQL.

Libraries must be available at the same path as before. `application.yml` and custom fonts are not in the database.

- PostgreSQL doesn't accept rows that refer to something that doesn't exist anymore, which some older versions of Komga left behind. They are listed by table. `--skip-orphans` leaves them out, along with everything that depends on them.
- Only a database that was never used can be the target. To start again, stop the server, and **delete everything it stored in PostgreSQL**: `drop schema if exists komga, komga_tasks, komga_sessions, komga_sessions_rs cascade;`. Then go back to step 2.
- Logins are copied for the server which created the tables. Users of the other one have to log in again.

## Development

Only Docker is needed. Run `./dev` to list commands. [UPSTREAM.md](UPSTREAM.md) says how to update to a new version of Komga.

### Tests in a browser

`./dev e2e` tests both web interfaces in a headless browser, without and with a context path. It takes about 3 minutes, and needs 2 GB of memory. `./dev e2e --list` prints the scenarios, `--filter TEXT` and `--ui classic|next` select some of them, and `--repeat 3` shows if they are stable.

A scenario also fails when the browser reports an error, or a request fails. Problems which the original server has too are listed with their reason in [e2e/known.toml](e2e/known.toml). Screenshots, the content of the pages, and logs of failures are in `e2e/out`.

### Benchmark

`./dev bench` compares the memory, the CPU time, and the speed of two servers with the same limits, one after the other. By default, the left one is the original, and the right one the image of `./dev release-image`. `--left IMAGE` and `--right IMAGE` choose others. `--library bench` uses 3000 books instead of 139, and needs 2.2 GB of disk, `--db postgres` uses PostgreSQL. It prints a table, all values are in `bench/out`. Nothing else should run on the machine.

"Memory" is the anonymous memory of the container (`anon` in `memory.stat` of its cgroup): what the processes really use. The page cache is not included, because the system takes it back when it needs it. One line shows the peak with the page cache and the memory of the kernel (`memory.current`).
