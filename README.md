# media-browser

A private media library: browse films and series kept as plain files on your own server, from a phone, a tablet, a
computer or a TV with its remote, and stream them to VLC or Just Player on that device.

Meant for a private network only: there are no logins, and anyone who can reach the server can play its files.

Status: early. The server streams files by their permanent links, takes descriptions and artwork from TMDB if it has a
key, and tells all of it as JSON (`crates/api`); there are no pages to show it yet.

    cargo run --release -p media-browser-server -- --settings <file>

The server needs `ffmpeg` and `ffprobe` on its PATH. It speaks plain HTTP, for a reverse proxy that adds HTTPS, or HTTPS
itself with a certificate the players trust. `settings/server.example.ron` explains every setting. `cargo bench -p
media-browser-server` measures how fast one stream is on your machine.
