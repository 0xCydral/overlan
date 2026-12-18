# libretro-database: maximum users

`players.txt` is a compact table made from the `metadat/maxusers` lists of
libretro-database (https://github.com/libretro/libretro-database), taken from
commit `cfa993720857619c41e117863462e857fa3db9a9` (2026-12-16). The lists say
how many people can play each game at once (the "users" field). The database
is licensed CC BY-SA 4.0, see `LICENSE`; `players.txt` is an adaptation of it
(names reduced to lowercase keys, regions merged) and is shared under the same
licence.

Overlan compiles the file into the app and looks games up by name when the
library is shown, so the library can say "2 players" for Contra instead of the
NES's four. It is never downloaded at run time.

Covered: NES, SNES, Genesis, Game Boy / Color, Game Boy Advance and Nintendo 64
(libretro-database has no lists for the other consoles; those use the short
hand-made list in `apps/overlan/src/play/players/curated.txt`).

## Updating

Download the six lists, then run the generator:

```sh
mkdir lists && cd lists
for n in "Nintendo - Nintendo Entertainment System" \
         "Nintendo - Super Nintendo Entertainment System" \
         "Sega - Mega Drive - Genesis" "Nintendo - Game Boy" \
         "Nintendo - Game Boy Color" "Nintendo - Game Boy Advance" \
         "Nintendo - Nintendo 64"; do
  curl -sL -o "$n.dat" "https://raw.githubusercontent.com/libretro/libretro-database/master/metadat/maxusers/${n// /%20}.dat"
done
cd .. && cargo run -p overlan-players -- lists third_party/libretro_maxusers/players.txt
```

Then change the commit and date above.
