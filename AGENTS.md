# media-browser

A private media library for TVs, phones, tablets and computers. Private, non-commercial use, published under MIT.

## Vision

- One library of films and series, kept as plain files, that every device browses in the same pages: big tiles, few
  controls, as easy with a TV's remote as with a finger or a mouse.
- The player on the device plays the original file, untouched and seekable, as fast as the network allows, and goes on
  where it stopped. So a video's link never changes while its file is there.
- Files need no order, names or side files of ours: the server works out what they are, and copes with files that come,
  go, move or can't be read yet, also on a network disk that is away for a while.
- Server and pages can run on different machines and networks. A device needs to reach only the pages it opens, which
  pass the videos on if need be.
- No accounts and no logins: it belongs in a private network. What was played stays on the device.

## Scope

- Self-hosted with containers behind a reverse proxy, for a household: a few devices at once, up to about a thousand
  videos among any number of other files. Work on what that needs, and leave out set-ups, options and tests nobody uses.
- The repository describes no particular installation: no addresses, names, machines or networks of one, in code,
  settings, docs or commit messages. Examples use `media.example` and `192.168.1.x`. Why: it is public, and whoever sets
  it up needs the general case.

## Licences and names

- Any dependency, code or asset may be used whose licence lets us use and share it free of charge, copyleft (GPL,
  AGPL) and non-commercial ones included. Never ask about a licence, nor pass over the best choice for one.
- Our own code is MIT. Where a dependency asks for more, the released programs follow its terms (such as the GPL for
  the whole program, or extra notices); the release build generates the notices.
- Media metadata and artwork are fetched at run time into the user's own data directory and never committed.
- Real product names may appear (Just Player, VLC, Google TV, TMDB).
