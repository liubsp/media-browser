# How a video gets to the player

For whoever wants to know why something stops or how fast it could be. [setup.md](setup.md) has all that is needed to
set it up.

## The link

A page hands the player one link:

    https://media.example/media/<id>/<file name>

It is `public_url`, a number made from the root's name and the path inside it, and the file's name. It has no password
and no end date, and it is the same on every device. Only the number chooses the file; the name is there for the
player's title. Subtitle files that lie beside the video are served beside its link, where Just Player looks for them.

Where a second web program passes the videos on (`relay` in its settings), the link begins with that program's address
instead, and the rest is the same.

| Answer | Means |
|---|---|
| `200`, `206` | the file, or the part of it that was asked for |
| `404` | there is no video with this link, or not any more, as after it was deleted |
| `416` | the part that was asked for lies behind the end of the file |
| `503` | the video's disk doesn't answer, or the file is being written; it will be back. With `relay` also: the web program doesn't reach the server |

## A pause, a cut, a jump

The file is sent as it is. Nothing is converted, so nothing gets worse and the server has little to do. The player asks
for parts of the file (`Range`) and may ask for any part at any time. That is why nothing is lost when a connection
ends: the player asks for the rest. With `If-Range` and `ETag` it notices when the file was replaced meanwhile.

The server never ends a connection because it is quiet or because the player reads slowly. It ends when the system finds
that the other side is gone, or three seconds after the server is told to stop.

## Several players at once

Each player has a connection of its own, and the server reads the disk only as fast as that player takes the data. The
players share the line. One that has buffered enough stops reading for a while and leaves its share to the others. So
all of them play smoothly as long as the line carries what the videos need together. A film of 100 GB that lasts three
hours needs about 75 Mbit/s on average, and more in its busy moments.

Something that takes all it can get, such as a download, may take more than its share from players that are farther
away. The router at the narrowest line decides that. If it gives each connection a queue of its own (`fq_codel` or
`cake`, often under the name SQM), all get the same.

## Measuring

How fast a video arrives at a computer, through Traefik as for a player, with `$url` from step 4 of
[setup.md](setup.md):

    curl -o /dev/null -r 0-2000000000 -w '%{speed_download} bytes per second\n' "$url"

Multiply by 8 for bits. With `relay`, put the address in `announce` in place of `https://media.example` to measure the
way through the second web program. If it is slow, ask the server without Traefik and without the network:

    docker compose exec server curl -s http://127.0.0.1:8090/api/films | head -c 300
    docker compose exec server curl -o /dev/null -r 0-2000000000 -w '%{speed_download}\n' \
        http://127.0.0.1:8090/media/<id>/<file name>

If this is fast, the network or the proxy is the limit; if not, the disk. Linux keeps in memory what was read, so a
second measurement of the same film says nothing about the disk.

## HTTPS without a proxy

The Compose file for the media machine needs Traefik. Run in another way, the server can do the HTTPS itself: `tls` in
its settings names a `certificate`, with its whole chain, and its `key`. The players must trust the certificate, so it
isn't one that you signed yourself. A renewed one is used within seconds, without a restart. The web program has the
same setting.
