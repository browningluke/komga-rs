# Parity with Komga

## Left out on purpose

- Desktop tray application (`komga-tray`)
- These endpoints of the actuator, which answer with status 404: `beans`, `caches`, `conditions`, `configprops`, `env`, `flyway`, `httpexchanges`, `loggers`, `mappings`, `sbom`, `scheduledtasks`, `sessions`, and `threaddump`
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
- The deprecated parameter `search_regex` uses the syntax of the `regex` crate with SQLite. Expressions with features that only Java has, like lookaheads, are errors.
- Numbers with decimals from 10 million are written in another notation in JSON, like `20240116.0` instead of `2.0240116E7`. The value is the same.
- Page hashes of JPEG images are the same, except for CMYK images with a colour profile, and images with a colour profile that Java does not recognize as sRGB. Duplicates marked by the other server are not found for these pages.
- Converted images and thumbnails can differ slightly in colour: JPEG XL, images with a colour profile, CMYK TIFF, and gray images with transparency. Thumbnails use another filter of similar quality.
- 16 bit images are converted with 8 bits per channel. Komga returns an empty file when they are converted to JPEG.
- HEIC images can be decoded. Komga's Docker image only reads their size.
- PCX and WBMP images are not decoded.
- Images above 200 million pixels, and PDF pages which would be rendered above that, are errors.
- Files inside of books have limits: 256 MB for a page, 64 MB for an HTML file of an EPUB, 10 MB for `ComicInfo.xml` and `series.json`, 512 MB for others. Archives with more than 100 000 files, and solid RAR archives which need more than 512 MB of memory, are errors.
- Barcodes on PDF pages are searched in the rendered page, without compressing it to JPEG before.
- `/actuator/health` is up when a database is only busy. Komga waits for up to 30 seconds, and is down after that.
- PDF files which are cut before their trailer can't be opened. PDFBox can recover some of them.
- ZIP archives with a file compressed with XZ can be read, without that file. Their analysis fails in Komga.
- RAR 5 volumes: when the next volumes are in the same folder, their files can be listed in the first one.
- Metadata files which are not valid can be read differently in rare cases: hexadecimal floats, years above 262142, `series.json` with more than 128 nested levels or half of a surrogate pair, and damaged XML declarations.
- `.cbl` read lists with stray text between their elements can be refused with ERR_1015 instead of ERR_1031.
- Sync tokens of Kobo devices which were edited, with values of the wrong type, are treated as new ones.
- Descriptions of EPUB lose the text of `<title>`, `<textarea>`, and `<plaintext>` tags. Komga only removes the tags.
- Messages of errors in JSON bodies don't have the names of Java classes and methods. The status and the format are the same.
- Validation messages and the `Content-Language` header are always in English. Komga translates them with the `Accept-Language` header. Violations are in a fixed order.
- Null elements in the lists of JSON bodies, like `"tags": [null]`, are refused with status 400 instead of 500.
- Request bodies in YAML or XML are refused with status 415, only JSON is read. Error bodies in YAML are empty.
- JSON bodies above 32 MB are refused.
- Unexpected errors have the message "Internal Server Error". Komga sends the message of the exception.
- Requests with an invalid path or method have the error format of the API, or no body. Komga sends the HTML page of Tomcat for some of them.
- Requests for several ranges of a static file get the whole file.
- `/index.html` and `/index-next.html` don't have the attributes of Thymeleaf. The pages used by browsers are the same.
- Secrets are masked in the log of requests, also the keys in the paths of Kobo devices and what OAuth2 providers send. Bodies are not logged.
- Some headers of errors differ: `Connection: close` is not sent with 400 and 500, `Last-Modified` is not repeated, and errors on paths of the web interface don't have `Content-Language`.
- Requests without a user get a session cookie when they are refused, like with Komga, but the session is not stored. The cookie is sent again with each refusal.
- After a password by HTTP Basic, `remember-me` is only read from the URL, not from a form in the body.
- A new key or duration for remember-me cookies is used at once. Komga needs a restart.
- After 10 different wrong passwords for one user from the same address, others are refused with status 429 for 5 minutes. Komga has no limit.
- When users change their own password, their other sessions end. In Komga they go on.
- Passwords longer than 72 bytes are refused with status 400 instead of 500.
- Sessions of a user which were ended by a change of their rights are also refused for Kobo and KOReader. Komga accepts them until they are used on another path.
- `/api/v1/login/set-cookie` with an API key returns the cookie once instead of twice.
- OAuth2 providers are listed in the order of the configuration. In Komga, the order comes from a hash table.
- The metadata of an OAuth2 provider with `issuer-uri` are read at the first login. Komga doesn't start when the provider is not available.
- When the answer of an OAuth2 provider is not valid, users go back to the login page with an error code. Komga returns an error 500 in some cases.
- OAuth2 clients with another grant type than `authorization_code`, or which authenticate with a JWT, are refused at startup.
- Labels of users can be in another order. In Komga, the order comes from a hash table.
- Emoji in JSON are written as they are, not as `\uD83D\uDC1B`. The value is the same, but the `ETag` is not.
- When a scan finds nothing at all in a library, its trash is not emptied automatically. Komga deletes everything for good, also when a drive is only not mounted.
- When several deleted books have the same content as a new one, the one with the same name is restored first. Komga takes any of them. A deleted series is kept in the trash if some of its books were not restored, Komga deletes them.
- Scanning a library and emptying its trash never happen at the same time.
- The position saved by a reader without an address, like in comics, is kept when a book is moved. Komga only keeps the page.
- Periodic scans of a new library start immediately. Komga starts them after a restart, or when the interval is changed.
- If the kepubify program of the settings is not valid, the one of the configuration is used. Komga says that conversion is available, but it always fails.
- The posters of empty collections and read lists are black images. Komga never answers these requests.
- Search documents are updated in batches, a few moments after the change.
- The event stream starts as soon as a client connects. Komga only sends the headers with the first event, up to 10 seconds later.
- A client of the event stream which is thousands of events late is disconnected. Komga waits for it, and delays everyone else.
- The types of tasks in the event `TaskQueueStatus` are sorted by name.
- `|` and `^` are accepted in URLs without being encoded. Tomcat refuses them.
- The previous and the next book of a book which doesn't exist are not found. Komga returns an error 500 to users who can see everything.
- Downloads of books with OPDS v2 have a `Content-Length`.
- Control characters which are not allowed in XML are left out of the OPDS v1.2 feeds. In Komga, a single one in a title or a summary makes the whole feed fail with an error 500.
- Books which were created at the same moment are sorted by id. In Komga with PostgreSQL, their order is not defined.
- OPDS feeds are always in UTF-8. Komga returns an error 500 when the `Accept` header asks for another character set.
- Images converted to PNG have 24 or 32 bits per pixel, and keep the transparency of WebP. Komga keeps palettes, and shows what is behind transparent areas. Gray images stay gray in JPEG.
- Updates of the metadata of several books are refused with a short message when one is not valid, and nothing is changed if one of them fails.
- Conditions on `numberSort` without a value are refused with status 400. Komga returns an error 500, or ignores them.
- Files are written, checked, and renamed before anything is deleted. When an import, a conversion, or a removal of pages fails, the books are the same as before.
- Archives with a damaged page, several files of the same name, or files which are missing from the analysis are not converted, and their pages are not removed. Komga writes the damaged page with a valid checksum, or loses a file.
- One-shots keep their read progress and metadata when they are converted. Komga replaces them by new ones.
- Books can't be imported from a library, or scanned there as transient books, through links or `..` either. Komga only compares the text of the paths.
- The name given to an imported book is never a path, also for its images. Komga writes the images in another directory if there is one.
- When the upgraded book is in the trash, a file at its former address is not replaced.
- Moving a book from a directory which is read-only is refused before anything is copied.
- If the server is killed in the last step of a conversion or an upgrade to another name, both the old and the new file can be there. The next scan adds the second one as another book.
- Books and series in the trash can't delete, convert, or rename a file. In Komga, deleting one removes the file at its former address, also when it belongs to another book now.
- Images which also belong to another book are kept when a book is upgraded or deleted: `Book-1.jpg` is an image of `Book` and of `Book-1`. Komga deletes them.
- When a scan can't read some files or directories, what is there stays as it was, and the trash is not emptied automatically. Komga moves these books to the trash, and can delete them for good in the same scan. A mount point inside of a library which is empty gives no error, and can't be told apart from deleted books.
- Deleted books without a hash are restored when a file with the same address, size, and date is found again. In Komga they are lost.
- The read progress of a book is not changed when its new file can't be analyzed, for example because it's not complete yet. When it can be analyzed later, the page is kept if it still exists. Komga goes back to the first page.
- The result of an analysis is ignored when the file has changed meanwhile. Komga keeps the pages of the former file.
- Images next to books are only forgotten when their directory still has other files. Komga forgets them when someone looks at a poster while a drive is not mounted, and doesn't import them again.
- A read list or collection keeps the content which an administrator can't see when only its other values are changed. Komga removes it.
- A scan, an analysis, or a refresh which is requested while the same one is running runs again after it. Komga ignores the request. Periodic scans are still skipped when the last one is not finished.
- Requests to refresh different metadata of the same book are combined. In Komga, the last one replaces the others.
- A task which can't be read is skipped with an error in the log, until the next start. In Komga it blocks all the others.
- When two devices save their position in a book at the same time, the most recent one is kept. In Komga it can be the older one.
- KOReader ignores books in the trash when there is another one with the same hash. In Komga this is the error 409.
- As in Komga, a Kobo device misses the items of a response which it doesn't receive, when the connection is lost at the end of a sync with several responses. They are sent again when they change.
- Without `pool-size` and `max-pool-size`, SQLite databases have four connections for reads, not one.
- `/actuator/metrics` only has the metrics named `komga.*`. Those of the JVM, of Spring, of connection pools, and of HTTP requests don't exist. The maximum time of tasks is the one since the start, not of the last days.
- `/actuator/info` has the commit of Komga which this version is based on, the branch `komga-rs`, and no `java`.
- Unknown paths below `/actuator` need an administrator. Komga shows the web interface to anyone.
- The actuator is not available with `management.endpoints.web.base-path=/`. Roles in `management.endpoint.health.roles` are ignored: details are for administrators.
- The generic HTML error page shows its date in GMT, not in the timezone of the server.
- When a response to a Kobo sync is exactly full, the device is told to continue if there is anything left. Komga ends the sync, and the rest is never sent.
- Books which are deleted during a Kobo sync are left out, and removed by the next one. Komga returns an error 500.
- A `komga.kobo.sync-item-limit` of 0 is the same as 1. Komga returns an error 500 for all syncs.
- Answers of the Kobo store are sent to the device as they are. Komga writes the JSON again, with another notation for some numbers.
- When the Kobo store redirects a request with a body with status 301 or 302, it is followed with GET, without the body. Komga sends the same request again.
- When the answer of the Kobo store to `initialization` has no valid resources, the default ones are used. Komga returns an error 500 for some of them.
- JSON bodies from Kobo devices which are not valid are refused with status 400 instead of 500.
- Books converted for Kobo devices are kept for 5 minutes after they were last used, like in Komga, but at most 10 of them. Two books are converted at the same time, the others wait.
- Requests with more than 16 KB of headers are refused with status 431. Komga refuses them above 8 KB, with status 400.
- The address, the user agent, and the email in the authentication activity are cut after 512 characters.
- KOReader only finds books which the user can see. Others are like unknown ones, with status 404, and don't count when several books have the same hash. Komga doesn't check libraries and restrictions there.
- The lists of values of API v1 (genres, tags, authors, publishers, and so on), and the publishers of `/opds/v2/libraries/browse`, only have the values of series which the user can see. Komga only checks the libraries, and also shows the values of series which are hidden by age or label.
- The cookie `komga-remember-me` has `SameSite=Lax`. Komga doesn't set it, and browsers have different defaults.
- The event stream ends after `SessionExpired`, when the rights of a user change, or when the user is deleted. In Komga, it goes on with the former rights for up to an hour.
- Fonts and SVG files inside of EPUB, which don't need a user, are sent to requests without one with the type of their extension, and a stricter `Content-Security-Policy`. Komga uses the type declared by the book, which can be a web page. Nothing changes for users who are logged in.

## Verification

With `./dev parity`, on generated libraries, against the image of the original server. All differences have a known cause, listed above or below.

| Comparison | SQLite | PostgreSQL |
|---|---|---|
| Requests which read | 717 of 9127 differ | 705 of 9127 differ |
| Requests which change something, then the databases | 80 of 16973 differ | 73 of 16973 differ |
| Databases after a first scan | 53 of 1510 differ | 53 of 1510 differ |
| The original server on databases changed by this one | 543 of 8490 differ | 846 of 8490 differ |

Most of them are `Last-Modified` on errors (351 of the requests which read), lists of values without what is hidden from the user (207 of them), and the size of generated thumbnails, which are encoded by another library. In the last comparison, most are the times of files which were created a second later, the hashes of converted books, which contain this time, and the search index of the original, which was not deleted.

Only seen here:

- `resize=0` for a duplicate page which does not exist returns status 500 instead of 404.
- Settings which were never changed are not written to the database when others are saved.
