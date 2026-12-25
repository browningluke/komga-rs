# Parity with Komga

## Left out on purpose

- Desktop tray application (`komga-tray`)
- Actuator endpoints which only make sense for a JVM, like heap dumps, thread dumps, and beans
- JPEG 2000 and JBIG2 images, including inside of PDF files when the PDF library doesn't support them

## Known differences

- Sessions are not shared with Komga: users have to log in again when switching between servers.
- The search index is not shared with Komga. It is built again at the first start, in a directory next to the one of Lucene.
- Search uses a newer version of Unicode than Lucene, so characters added to Unicode since then are found, and some rare sequences of emoji are split differently.
- Results with the same relevance are sorted by id. Lucene uses the order in which they were last indexed.
- Searches with more than 100 nested parentheses have no results.
- `server.ssl` only supports PEM files (`server.ssl.certificate` and `server.ssl.certificate-private-key`). The server doesn't start with a Java key store.
- `komga.postgresql.url` only supports a single host. Parameters which are specific to the Java driver are ignored.
- These ways to configure Spring Boot are not supported: `spring.config.location`, `spring.config.import`, `spring.config.name`, `${random.*}` placeholders, Java system properties, and profiles which are activated in a file.
- Pool sizes and other sizes of 0 for SQLite databases are refused at startup.

## Verification

In progress.
