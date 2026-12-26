# media-browser

A private media library: browse films and series kept as plain files on your own server, from a phone, a tablet, a
computer or a TV with its remote, and stream them to VLC or Just Player on that device.

Meant for a private network only: there are no logins, and anyone who can reach the server can play its files and delete
them. Where the server may only read a folder, nothing in it can be deleted.

- [Setting it up](docs/setup.md) with Docker and Traefik, from nothing to a playing film.
- [How a video gets to the player](docs/streaming.md): links, pauses, speed.

Two programs make it up. The server knows the disks: it streams files by their permanent links, takes descriptions and
artwork from TMDB if it has a key, and tells all of it as JSON (`crates/api`). The web program draws the pages from that,
for a remote, a keyboard, a mouse or a finger. The players fetch the videos from the server directly, or
through a web program that passes them on where a device reaches only that. The server and every web program that uses it
have to be of the same version; where they aren't, the pages say so. A small Android app (`android`) shows the pages on
Google TV.

## Without Docker

    cargo run --release -p media-browser-server -- --settings <file>
    cargo run --release -p media-browser-web -- --settings <file>

`settings/server.example.ron` and `settings/web.example.ron` explain every setting. Both speak plain HTTP, for a reverse
proxy that adds HTTPS, or HTTPS themselves with a certificate the devices trust. The server needs `ffmpeg` and `ffprobe`
on its PATH.

Deleting a film, an episode, a season or a series asks first, and takes the files from the disk at once, not to a trash.
[The guide](docs/setup.md#deleting) says what goes along and what stays.

This product uses the [TMDB](https://www.themoviedb.org) API but is not endorsed or certified by TMDB.

## Working on it

    cargo test --workspace
    node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

The second line tests the pages in a headless Chrome. It needs the font Roboto and one with Japanese; on Debian and Ubuntu
these are `fonts-roboto` and `fonts-droid-fallback`. `cargo run -p media-browser-web --example stand-in` stands in for
the server with an invented library, for work on the pages. `cargo bench -p media-browser-server` measures how fast one
stream is on your machine.

A tag such as `v1.2.3`, equal to the version in `Cargo.toml`, publishes the images, the app and the licence notices. The
release signs the app with two secrets of the repository on GitHub. `SIGNING_KEYSTORE` is the key store, in base64:

    base64 < <key store> | gh secret set SIGNING_KEYSTORE

`SIGNING_PROPERTIES` holds four lines: `storeFile=key.jks`, `storePassword=…`, `keyAlias=…` and `keyPassword=…`. Keep a
copy of the key elsewhere: an app signed with another one doesn't install over the old one.
