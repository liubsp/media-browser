# media-browser

A private media library: browse films and series kept as plain files on your own server, from a phone, a tablet, a
computer or a TV with its remote, and stream them to VLC or Just Player on that device.

Meant for a private network only: there are no logins, and anyone who can reach the server can play its files and delete
them. Where the server may only read a folder, nothing in it can be deleted.

Two programs make it up. The server knows the disks: it streams files by their permanent links, takes descriptions and
artwork from TMDB if it has a key, and tells all of it as JSON (`crates/api`). The web program draws the pages from that,
for a remote, a keyboard, a mouse or a finger. The players fetch the videos from the server directly. The server and every
web program that uses it have to be of the same version; where they aren't, the pages say so.

    cargo run --release -p media-browser-server -- --settings <file>
    cargo run --release -p media-browser-web -- --settings <file>

`settings/server.example.ron` and `settings/web.example.ron` explain every setting. Both speak plain HTTP, for a reverse
proxy that adds HTTPS, or HTTPS themselves with a certificate the devices trust. The server needs `ffmpeg` and `ffprobe` on
its PATH.

Videos open in Just Player or VLC on Android and Google TV, and in VLC on iPhones, iPads and computers, where Play downloads
a small playlist for it. What was played lately is remembered in each browser alone.

Deleting a film, an episode, a season or a series asks first, and takes the files from the disk at once, not to a trash. Its
subtitles go with it, and so do pictures and texts that are named after it. The rest of its folder, such as `poster.jpg`,
samples and extras, goes completely or not at all: only if no other video is left there and every file surely came with the
video. The question names the first of these files, and says if others stay.

    cargo test --workspace
    node --test --test-concurrency=1 crates/web/assets/test/*.test.mjs

The second line tests the pages in a headless Chrome. `cargo run -p media-browser-web --example stand-in` stands in for the
server with an invented library, for work on the pages. `cargo bench -p media-browser-server` measures how fast one stream
is on your machine.
