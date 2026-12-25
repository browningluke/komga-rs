# komga-rs

A Rust port of the [Komga](https://github.com/gotson/komga) media server, with the goal of using less memory and CPU. The API, the web interfaces, the settings, and the databases are the same.

It is not affiliated with Komga. Both are under the MIT license.

- [UPSTREAM.md](UPSTREAM.md): the version of Komga this is based on, and how to update it
- [PARITY.md](PARITY.md): what is verified against the original server, and known differences
- [DECISIONS.md](DECISIONS.md): choices made along the way

## Running it

```
./dev release-image          # or ./dev release-image amd64, on any machine
docker run -d --name komga -p 25600:25600 -v ./config:/config -v ./data:/data komga-rs-release:arm64
```

The image is used like the one of Komga: the same `/config` volume, port, settings, and environment variables, and any `user`. There are examples for [SQLite](docker/docker-compose.yml) and [PostgreSQL](docker/docker-compose.postgresql.yml). `scripts/smoke-test` checks an image.

Never run it at the same time as Komga on the same databases.

## Switching from Komga, and back

Both servers use the same databases, as long as they are based on the same version of Komga (see [UPSTREAM.md](UPSTREAM.md)). Try it on a copy of the config directory first, or back it up.

1. Stop one server before starting the other.
2. **Delete the search index of the server you are about to start**, if it was used before: `lucene` in the config directory for Komga, `lucene-rs` for komga-rs. It is built again at the start. Without this, nothing is lost, but the search doesn't find what changed in the meantime.
3. Users have to log in again. API keys keep working.

## Copying SQLite databases to PostgreSQL

Everything is copied, except the search index, which is built again. The SQLite files are never modified. PostgreSQL is changed in a single transaction, after checking that every value was copied: if anything fails, nothing is changed.

1. Both sides must have the same version of the database. The command stops if they are different.
2. Start the server with an empty PostgreSQL database, so it creates the tables. Don't create a user. Then **stop it**.
3. **Stop the server that uses SQLite.** If there are `-wal` files next to the databases, they have the latest changes, and must stay there.
4. Try it. This does everything, then undoes it:

   ```
   export PGPASSWORD=...
   docker run --rm -e PGPASSWORD -v ./config:/sqlite:ro komga-rs-release:arm64 copy-to-postgresql \
     --sqlite-dir /sqlite --postgres-url postgresql://komga@host:5432/komga --dry-run
   ```

   Without `--postgres-url`, the `komga.postgresql` settings are used, for example from the environment variables of the server.
5. Run it again without `--dry-run`, then start the server with PostgreSQL.

Libraries must be available at the same path as before. `application.yml` and custom fonts are not in the database.

- PostgreSQL doesn't accept rows that refer to something that doesn't exist anymore, which some older versions of Komga left behind. They are listed by table. `--skip-orphans` leaves them out, along with everything that depends on them.
- Only a database that was never used can be the target. To start again, stop the server, and **delete everything it stored in PostgreSQL**: `drop schema if exists komga, komga_tasks, komga_sessions, komga_sessions_rs cascade;`. Then go back to step 2.
- Logins are copied for the server which created the tables. Users of the other one have to log in again.

## Development

Only Docker is needed. Run `./dev` to list commands.
