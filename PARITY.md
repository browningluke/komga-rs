# Parity with Komga

## Left out on purpose

- Desktop tray application (`komga-tray`)
- Actuator endpoints which only make sense for a JVM, like heap dumps, thread dumps, and beans
- JPEG 2000 and JBIG2 images, including inside of PDF files when the PDF library doesn't support them

## Known differences

- Sessions are not shared with Komga: users have to log in again when switching between servers.

## Verification

In progress.
