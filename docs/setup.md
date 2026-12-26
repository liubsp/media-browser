# Setting up media-browser

From a folder of films and series to a video playing on the TV, a phone, a tablet or a computer. You need to know
Docker; you don't need to know this project. Every step ends with a way to see that it worked.

Write your own values in place of these:

| Here | Stands for |
|---|---|
| `media.example` | the name under which your devices reach the machine that holds the media, over HTTPS |
| `/srv/media` | the folder with the films and series on that machine |
| `192.168.1.20` | the address of a second machine with only the web program, if you want one |

## 1. What runs where

    THE DEVICES                                     THE MACHINE THAT HOLDS THE MEDIA

    TV, phone, tablet, computer                     Traefik  https://media.example
      |                                               |
      +------- pages and videos, HTTPS -------------> +-- /media/ and /api/ --> server --> /srv/media
                                                      |                           ^        (a disk or NFS)
                                                      +-- everything else --> web-+

- **server** (`media-browser-server`) looks through the media folder, gets descriptions and posters, and sends the
  videos.
- **web** (`media-browser-web`) makes the pages. It runs beside the server. A second one can run on another
  machine, as step 5 shows. It keeps nothing that can't be fetched again.
- **Traefik** adds HTTPS. It is yours already; this guide only adds to it.
- **The devices** show the pages in a browser or in the TV app. A video goes from the server straight to the player on
  the device, Just Player or VLC. So every device must reach `https://media.example`. For devices that can't, a second
  web program that they do reach passes the videos on.

**There is no login.** Whoever can open the pages or `/api/` can play every video and delete it from the disk. Keep both
inside your private network.

Each machine needs Docker with Compose and this repository:

    git clone https://github.com/liubsp/media-browser.git
    cd media-browser

It worked if `docker compose version` prints a version.

## 2. The server

Everything for this machine lies in `docker/media-machine/`. Your values go into two copies that Git ignores. `.env` is
for Compose and Traefik, `server.ron` for the server:

    cd docker/media-machine
    cp .env.example .env
    cp server.example.ron server.ron

Fill in what is empty in them. If something is left out, `docker compose` or the log names it.

### The media folder

Any layout will do: films loose in one folder, a folder for each series, other files among them. Only files ending in
`mkv`, `mp4`, `m4v`, `mov`, `webm`, `avi`, `ts` or `m2ts` are looked at, and subtitles beside them (`srt`, `ass`, `ssa`,
`vtt`).

Put the folder into `.env` as `MEDIA_FOLDER`. It must exist.

### Who owns the files

The server runs as one user of the machine, given by number. It must be able to read the files, and to write to their
folders if you want to delete from the pages. Ask who owns them:

    stat -c %u:%g /srv/media

Put the answer into `.env` as `MEDIA_OWNER`. If nobody should delete, set `MEDIA_READ_ONLY=true` as well: then no page
offers it.

### Media on NFS

If the folder comes from another machine over NFS, mount it on this machine first, not in the container. A line for
`/etc/fstab`:

    nas.example:/export/media  /srv/media  nfs4  _netdev,nofail  0  0

- Leave out `soft` and `softerr`: with them a slow share can damage data, says the manual of NFS.
- NFS goes by the number of the user, and the exporting machine decides. So `MEDIA_OWNER` must be the number that owns
  the files *there*. The user `0` (root) doesn't help, since most exports turn it into nobody.
- If nobody should delete, add `ro` to the options in this line as well: `MEDIA_READ_ONLY` alone doesn't cover a share
  that is mounted only after the container has started.
- NFS doesn't tell of changes that other machines make. The server finds them when it looks through the folder: every 15
  minutes, when somebody opens the library (at most once a minute), and when somebody presses *Refresh library* on the
  page *More*. This machine may also remember a folder's listing for up to a minute.
- While the other machine is away, the videos stay listed, marked *Disk offline*, and one that plays waits. Once it has
  started again, it lets nobody open a file for about a minute and a half. Then all goes on by itself.

It worked if neither line hangs, the first names the owner of the files and the second the other machine:

    stat -c %u:%g /srv/media
    findmnt /srv/media

### The settings: `server.ron`

Fill in `public_url`: `https://` and the name under which your devices reach this machine. Every video's link starts
with it, and players remember by the link where a video stopped, so choose a name to stay with. The rest may stay as it
is; the file explains it, and `settings/server.example.ron` does at more length.

For descriptions and posters the server needs a key for TMDB, which is free. Make an account at
[themoviedb.org](https://www.themoviedb.org), open *Settings*, then *API*, and copy either the API key or the read
access token to `tmdb_key`, as `Some("your key")`. TMDB is told titles, years, seasons and episodes, and nothing else.
Without a key the server asks nobody outside and shows pictures out of the videos.

**A second disk** is a second root, so that one can be away without the other. No root may lie inside another. Add
`(name: "More", path: "/more"),` to `roots` in `server.ron`, and write `compose.override.yaml` beside `compose.yaml`.
Compose reads it by itself, and Git ignores it:

```yaml
services:
  server:
    volumes:
      - type: bind
        source: /srv/more
        target: /more
        read_only: "${MEDIA_READ_ONLY:-false}"
        bind: {propagation: rslave, create_host_path: false}
```

Once the server runs, `docker compose up -d` brings it in. `MEDIA_OWNER` needs the same rights there as in the first
folder. To take the disk out, remove both entries and run the same command: its videos leave the pages, and have their
old links if it comes back under the same name.

### Traefik and the name

The programs need one host name. Traefik sends `/media/` and `/api/` to the server and the rest to the web program.
`compose.yaml` tells it this by labels, which a Traefik of version 3 reads from Docker. In `.env`:

| Value | What it is |
|---|---|
| `PUBLIC_NAME` | The name in `public_url`, without `https://`: `media.example`. |
| `TRAEFIK_NETWORK` | The Docker network that Traefik is on: `docker inspect <Traefik's container> --format '{{json .NetworkSettings.Networks}}'` |
| `TRAEFIK_ENTRYPOINT` | The entry point for port 443, under `entryPoints` in Traefik's static configuration. |
| `TRAEFIK_RESOLVER` | Only if Traefik gets the certificates itself: the name under `certificatesResolvers`. Otherwise it uses the certificates you gave it. |

Neither program has a port on the machine itself: only Traefik reaches them.

### Start it

    docker compose up -d server
    docker compose logs -f server

The first time this builds the image, which takes some minutes. Ctrl+C ends the log, not the server.

It worked if the log says after about ten seconds how many videos were found, and `docker compose ps` calls the
container *healthy*:

    the root "Media" was scanned: 112 videos

After later starts it says `112 videos known from before` instead. If it names a setting, correct that and run
`docker compose restart server`: by itself the container tries again only after a longer and longer wait.

This tells whether it may delete, on a second disk with `/more`:

    docker compose exec server sh -c 'touch /media/.test && rm /media/.test && echo it may delete'

After each start the pages offer *Delete* only once the server has looked through the folder.

## 3. The web program

It runs beside the server, and there is nothing to set. Start it:

    docker compose up -d
    docker compose logs web

It worked if the log says `the server answers at http://media-browser-server:8090`. If the server can't be reached, now
or later, the pages say so and come back by themselves once it answers. A warning before that line is no fault: the
server takes a little longer to start.

## 4. Traefik

### What Traefik must not do

- **No login in front of `/media/` and `/api/`.** Players and a second web program can't log in.
- **No `buffering`, `compress`, `rateLimit` or `inFlightReq` middleware** on the server's router. They are for pages,
  not for files of 100 GB that are read for hours.
- **No `writeTimeout`.** It ends a video in the middle. Traefik has none unless you set one. If your entry point has one
  for other reasons, take it off for the server alone, from Traefik 3.8 on, in `compose.override.yaml`:

      services:
        server:
          labels:
            traefik.http.routers.media-browser-server.respondingtimeouts.writetimeout: "0"

The other timeouts can stay as they are. A connection that Traefik closes during a long pause does no harm: the player
asks for the rest.

### The certificate

It must be one that your devices trust without help. Android's players and the TV app don't accept an authority that you
have added to the device yourself. A certificate from Let's Encrypt works in a private network as well: with the DNS
challenge nothing has to be reachable from outside.

### See that it worked

From another computer:

    curl https://media.example/api/about

answers with a short line in braces, which names TMDB if you gave a key. Then the first 100 bytes of a film, by its
link:

    id=$(curl -s https://media.example/api/films | grep -o '"id":"[^"]*"' | head -1 | cut -d'"' -f4)
    url=$(curl -s "https://media.example/api/items/$id" | grep -o '"url":"[^"]*"' | cut -d'"' -f4)
    curl -s -o /dev/null -r 0-99 -w '%{http_code}\n' "$url"

must print `206`. `000` means that the name in `public_url` leads nowhere. Now `https://media.example` shows the
library in a browser.

## 5. A second web program elsewhere

Leave this step out if every device reaches `https://media.example` and an address typed once into the TV app is no
trouble. A second web program on a Linux machine in the devices' own network is good for three things:

- The TV app finds it by itself.
- The pages open quickly where the server is far away.
- With `relay` it passes the videos on to devices that reach it but not the server.

Everything for it lies in `docker/web-only/`. Copy its settings and fill in what is empty:

    cd docker/web-only
    cp web.example.ron web.ron

- `server_url` is the server's public address, `https://media.example`. This machine must reach it.
- `announce` holds the address of this machine, such as `http://192.168.1.20:8080`. Let your router always give it the
  same one. No name ending in `.local`: not every TV can look that up.
- `relay` is `false`, which sends the players to the server. Set it to `true` if a device can't reach the server.

### If the videos come through this machine

    player  <--- HTTP ---  web, http://192.168.1.20:8080  <--- HTTPS ---  server, https://media.example

- The files pass as they are. Nothing is converted or kept, so a small machine will do. Its line carries each video
  twice, in and out.
- The links then begin with the address in `announce`, and a player finds its place in a video by the link. If that
  address changes, or `relay` does, videos start from the beginning once. For the same reason a device should always open
  the same one of the two web programs, or it has two places in each video.
- The players never see the server's certificate, so for them it needn't be a trusted one.
- The videos go over plain HTTP between this machine and the devices, unless its `tls` is set. The address in `announce` then begins with `https://`.

### Starting it

The container has the machine's own network, or its announcement would never reach the TV. If the machine has a
firewall, open port 8080 for TCP and port 5353 for UDP, for the devices' network only.

In three cases write `compose.override.yaml` beside `compose.yaml`. It begins with

```yaml
services:
  web:
```

and below that comes what applies.

**The server's certificate is from an authority of your own.** Put the authority's certificate, in PEM form, beside it
as `ca.pem`. The program then trusts this authority and no other. Players that fetch from the
server themselves still need a certificate as in step 4.

```yaml
    volumes: [{type: bind, source: ./ca.pem, target: /config/ca.pem, read_only: true, bind: {create_host_path: false}}]
    environment: {SSL_CERT_FILE: /config/ca.pem}
```

**Port 8080 is taken.** Choose another in `listen` and `announce`, and tell the health check:

```yaml
    healthcheck: {test: curl -fsS -o /dev/null http://127.0.0.1:8081/icon.svg}
```

**The machine is too weak to build the image.** Let it take the image from a registry of your own, as
[step 8](#images-from-a-registry-of-your-own) shows.

Start it:

    docker compose up -d
    docker compose logs web

It worked if the log says `the server answers at https://media.example` and `http://192.168.1.20:8080` shows the
library. This shows the announcement, on a Mac:

    dns-sd -B _media-browser._tcp

and on Linux:

    avahi-browse -rt _media-browser._tcp

## 6. The devices

A device needs a player, nothing else. The player remembers by the link where a video stopped, so it goes on there
when you open it again, also from the other web program, unless one of the two has `relay` on. Only VLC on a Mac
doesn't. The row of recently played videos belongs to the browser or app and the address it opens.

### Google TV

1. Install **Just Player** from the Play Store.
2. Get the app: the file `media-browser-<version>.apk` from this project's releases, or build it with the signing key
   you always use, since an update must have the same one:

       cd android
       ./gradlew assembleRelease -PmediaBrowserSigning=<file with the key's place and passwords>

   The file is then `android/app/build/outputs/apk/release/app-release.apk`.
3. Switch on the TV's developer options and in them network debugging, as [Android's
   guide](https://developer.android.com/studio/debug/dev-options) says. Then from a computer with `adb`:

       adb connect 192.168.1.30:5555
       adb install -r media-browser-<version>.apk

   with the TV's address. The TV asks whether to allow this computer.
4. Open **Media Browser**. It lists the libraries it finds in its network: press OK on yours. Otherwise type the address, such as
   `192.168.1.20:8080` or `https://media.example`.

To change the address later, hold Back on the remote, or choose *More* in the menu and then *Change address*.

It worked if OK on a film and OK on *Play* start it in Just Player, and if it goes on where it stopped when you open it
again.

Just Player forgets the chosen sound and subtitles each time a video is opened. For subtitles that come by themselves,
switch on captions in the TV's accessibility settings. Of the subtitle files beside a video it finds those that name the
TV's own language, such as `Dune (2021).en.srt`, or none, such as `Dune (2021).srt`.

### Android phones and tablets

Install Just Player and open the address in the browser. The TV app installs here, too. *More*, in the menu, lets you
choose VLC instead. VLC may begin a video from the start once Android has ended it in the background; Just Player
doesn't.

### iPhone and iPad

Install VLC and open the address in Safari.

### Computers

Install VLC and open the address in a browser. *Play* downloads a small playlist file, which ends in `.xspf`. Open it,
and VLC plays the video. Let the browser always open files of this type, where it offers that; then *Play* is enough.

On Windows VLC remembers where a video stopped. On a Mac it starts from the beginning each time, since there it
remembers places only in files on the computer itself.

It worked if the video starts in VLC.

### On the home screen

The pages can be kept like an app. iPhone and iPad: *Share*, then *Add to Home Screen*. Android: the browser's menu,
then *Add to home screen*.

## 7. Leaving things out: `.mediaignore`

A text file named `.mediaignore` at the top of a media folder, such as `/srv/media/.mediaignore`, says what the library
leaves out. It is written like a `.gitignore`, with `sudo` if the folder belongs to another user.

One film, and everything with "trailer" in its name:

    Dune (2021).mkv
    *trailer*

A folder with all that is in it, wherever it lies:

    Kids/

Everything but one folder:

    /*
    !/Series/

- Capitals count: `*trailer*` doesn't match `Trailer`.
- A square bracket that belongs to a name needs a backslash: `Ponyo \[2008\].mkv`.
- Lines that begin with `#` are comments.

A change counts within about 15 seconds, on NFS as well, and without a restart. Nothing is deleted, and what you let in
again has its old link. But don't move a video into a folder that is left out: for the server it is then gone, and
players lose the place where it stopped.

It worked if the log says so and the pages no longer show it:

    the root "Media" has other rules in its .mediaignore: 3 known videos are left out

Once all is let in again, it says `0 known videos are left out`.

## 8. Later

### Changing settings

After a change in a `.ron` file:

    docker compose restart

After a change in `.env` or `compose.override.yaml`:

    docker compose up -d

It worked if `docker compose ps` calls the containers *healthy* after some seconds. A container that starts again and
again has settings it can't use, and its log says which.

### Images from a registry of your own

The machines can take finished images from a registry instead of building them. Build them on any computer, at the top
of the repository, and push them:

    for program in server web; do
      docker buildx build --pull --platform linux/amd64 -f docker/$program.Dockerfile \
        -t registry.example/media-browser-$program --push .
    done

Then name them in `compose.override.yaml` beside `compose.yaml`; in `docker/web-only/` leave out `server`:

```yaml
services:
  server:
    image: registry.example/media-browser-server
    pull_policy: !reset null
    build: !reset null
  web:
    image: registry.example/media-browser-web
    pull_policy: !reset null
    build: !reset null
```

To update, `docker compose pull` takes the place of `docker compose build --pull`.

### Updating

Make a backup first, as the next section shows: a new version may change how the server keeps the links, and the old one
then can't read them any more. Then, in `docker/media-machine/` and in `docker/web-only/` on a second machine:

    git pull
    docker compose build --pull
    docker compose up -d

If there are two machines, update them together. Where a new version of the one can't talk to the old version of the
other, the pages say *The server and these pages are of different versions*. If the new version needs a value that you
don't have yet, `docker compose` or the log names it, and the example beside your file explains it. `--pull` takes the
newest Debian that is published, with its ffmpeg and fixes.

It worked if `docker compose ps` calls the containers *healthy*. One for which nothing changed goes on running as it was.
A video that is playing stops when the server restarts: open it again, and it goes on where it stopped. The app can be
updated at any time, like in step 6; it keeps its address and its list.

The old images stay on the disk. `docker image prune` and `docker builder prune` remove those without a name and what
was kept for the next build, for everything in Docker on that machine, and ask first.

### Backing up

Two things of the media machine are nowhere else. Keep copies of both on another machine:

- `.env`, `server.ron` and, if you wrote one, `compose.override.yaml`. The links also depend on `public_url` and on the
  names of the roots.
- The volume `data`, for the links of videos that were renamed or moved. All else in it is read or fetched again.

For a second web program it is `web.ron`, `compose.override.yaml` and `ca.pem`. In `docker/media-machine/`:

    docker compose stop server
    docker run --rm --user root -v media-browser_data:/data --entrypoint tar media-browser-server \
        -cz -C /data . > media-browser-data.tar.gz
    docker compose start server

It worked if this lists `links.sqlite`:

    tar -tzf media-browser-data.tar.gz | grep sqlite

To put it back, also on a new machine or after the volume was lost, first put your files in their places. Then:

    docker compose up --no-start
    docker compose stop server
    docker run --rm -i --user root -v media-browser_data:/data --entrypoint tar media-browser-server \
        -xz -C /data < media-browser-data.tar.gz
    docker compose up -d

The first line makes the images and the volume where they are missing. The files belong to the user of the time of the
backup. If `MEDIA_OWNER` is another one now, hand them over before the last line, as the next section shows. Otherwise
the server can't write down new links, and its log says so only when there is one.

`docker compose down` keeps the volume. `docker compose down -v` deletes it.

### If you change `MEDIA_OWNER` later

What the server wrote before belongs to the old user. Hand it over, here to 1026:100:

    docker compose stop server
    docker run --rm --user root -v media-browser_data:/data --entrypoint chown media-browser-server \
        -R 1026:100 /data
    docker compose up -d

### What changes a link

Players find the place where a video stopped by its link. A changed link means that the video starts from the beginning.

| What you do | The link |
|---|---|
| restart, update, look again, build anew | stays |
| rename or move a video, replace it by a better version, edit its tags | stays, as long as the server recognises it |
| delete a video on the pages, and later put it there again | is a new one |
| copy the library to another disk and mount that, under the same root name | stays, if the files keep their times, see below |
| lose the volume `data` | stays, but not for videos that were ever renamed or moved |
| change the `name` of a root | stays as long as the server has its data and recognises the videos |
| change `public_url` | changes for every video. The server warns about it when it starts |

**A library on a new disk** must have the old files' times, as `rsync -a <old>/ <new>/` or `cp -a` make it. Without
them the server takes it for a folder whose disk isn't mounted, and every video stays *Disk offline*. This puts them
right without copying the videos again:

    rsync -a --size-only <old>/ <new>/
    docker compose restart server

Keep the old disk until the library plays from the new one.

### Deleting

Everyone who can open the pages can delete a film, an episode, a season or a series, after a question that names it and
says how many videos, subtitles and other files go. They are gone from the disk at once, not in a trash. If the files
changed since the question, or it was open for too long, nothing is deleted and the page asks again. The log names
every file.

- **What belongs to the video by its name goes with it:** its subtitles, also those in a folder such as `Subs`, and pictures
  and texts such as `<name>.nfo` and `<name>-poster.jpg`.
- **The rest of its folder goes completely or not at all.** It goes if no other film or episode is left there and every file
  surely came with the video: `poster.jpg` and the like, samples, trailers, extras, descriptions such as `.nfo`. One other
  file is enough to keep them all: a photo, a song, a document. The question then says *Some other files stay*.
- **Beside a film that lies loose** in the media folder, or in a folder that only sorts, such as `Films` or `Downloads`, only
  what has its name goes.
- **What `.mediaignore` leaves out** stays.
- **Folders that are empty then** go too, but never the media folder itself.

The question shows the first few names of the pictures, texts and extras that would go. Look at them before you press
*Delete*.

A video that is playing can be deleted: it plays on while the player keeps its connection. On NFS its folder then goes up
to a minute after the player has closed it.

Nobody can delete with `MEDIA_READ_ONLY=true`, where the server's user has no right to write, or
through a symbolic link to another folder.

## 9. When something doesn't work

First look at `docker compose ps` and `docker compose logs`.

| What you see | What to check |
|---|---|
| Compose: `required variable … is missing a value` | It is empty in `.env`, or `.env` isn't there: step 2. |
| Compose: `bind source path does not exist` | It names the path: `MEDIA_FOLDER` in `.env`, or `server.ron`, or `web.ron`, which has to be copied from the example. |
| Compose: `network … not found` or `… declared as external, but could not be found` | `TRAEFIK_NETWORK` in `.env` isn't the name of Traefik's network. |
| A container restarts again and again, `the settings file … is not valid` | The log names the line, the setting and what is expected. If it names no setting, a comma or a quotation mark is missing there or after the setting before it. `Expected option`: the value must stand in `Some(…)`. |
| `cannot read the settings file` | `server.ron` must be readable for `MEDIA_OWNER`, `web.ron` for user 1000. |
| `cannot write to links.sqlite` | You changed `MEDIA_OWNER`: hand over the data as in step 8. |
| `cannot use /data/links.sqlite` | Another version of the server wrote it. Start that version again, or put back the backup that you made with this one. |
| `404 page not found`, plain text without a picture | Traefik has no route. The container isn't *healthy* yet, `PUBLIC_NAME` isn't the name you opened, or Traefik has no entry point called `TRAEFIK_ENTRYPOINT`: its log then says `No valid entryPoint`. |
| `Gateway Timeout` or `Bad Gateway` | Traefik knows the container but can't reach it: `TRAEFIK_NETWORK` must be the one they share. |
| *The library can't be reached* on the pages | On the media machine: `docker compose exec web curl http://media-browser-server:8090/health` must end without a message. For a second web program `docker compose logs web` names the address it asks, which is `server_url` in `web.ron`, and why that fails. A message about a certificate: `server_url` must hold the name, not the number, and an authority of your own needs `ca.pem`, step 5. |
| *It isn't there any more* on every page of a second web program | `server_url` in `web.ron` has something after the name, such as `/api`. |
| *The server and these pages are of different versions* | One of the two machines wasn't updated, see step 8. Do there what stands under *Updating*. |
| No videos, `the root "Media" is not available` | The log says why: usually the share isn't mounted, or the user has no right to read. Videos known from before stay, marked *Disk offline*. |
| `stale file handle`, in the log or from Docker when the container starts | The other machine now exports another disk or was set up anew. On this machine `sudo umount -l /srv/media && sudo mount /srv/media`, then `docker compose up -d` and `docker compose restart server`. The links stay if the same files are there. |
| *No videos yet* under *Folders*, and the log says `the root "Media" was scanned: 0 videos` | The folder is empty for the container: `docker compose exec server ls /media`. If the machine itself sees files there, the disk was mounted later: `docker compose restart server`. |
| `is not the folder it was and holds none of its videos` | The disk isn't mounted, or the library was copied without the files' times, see step 8. Its videos stay in the list, marked *Disk offline*, and come back with it. |
| A new video is missing | *Refresh library* on the page *More*. The file shows once it has stayed the same for 10 seconds. A name in `.mediaignore`? |
| *Can't be read yet* under *More*, *Folders* | The file isn't complete or it is damaged. The server tries again by itself, for as long as it takes, and the video then appears everywhere. |
| An HDR film without the badge *HDR*, its picture pale | Its file names HDR only on the outside, in the container of the MKV, and the ffprobe of the image doesn't pass that on. It plays as it should. |
| No descriptions or posters | `docker compose logs server \| grep -i key`: `no key for a metadata provider is set`, or `TMDB refuses the key`? A video whose name leads to nothing convincing keeps its name and a picture out of the video. |
| No *Delete* on the pages | After a start, wait until the server has looked through the folder. Otherwise it may not write there: `MEDIA_OWNER` and `MEDIA_READ_ONLY` in `.env`, on NFS the owner on the exporting machine. |
| *… are still there* after a deletion | The log says why, in the line `couldn't delete`. *Try again* once that is solved. |
| The app doesn't find the library | It must be on the same network as the second web program, `announce` must be set, and UDP port 5353 must be open. Typing the address always works. |
| The app: *has a certificate this device doesn't trust* | The certificate in step 4. |
| The page opens, but the player shows an error | The device must reach `https://media.example` itself: open it in the device's browser. If that works, look at `public_url` in `server.ron`: every video's link starts with it. A device that can't reach it needs a second web program with `relay`, step 5. With `relay` on, the device must reach the address in `announce` instead. |
| *… didn't open. Is it installed on this device?* | The player from step 6. |
| *Play* on a computer only saves a file | Open the file with VLC, and let the browser always open files of this type. |
| A video stalls | The line carries less than all that play now need: videos are never made smaller. [streaming.md](streaming.md) shows how to measure it. |
| A video starts from the beginning | Its link has changed, see step 8, or the player forgot: Just Player keeps the last 100. VLC on a Mac always starts from the beginning. |
