# SDL_GameControllerDB

`gamecontrollerdb.txt` is the community database of gamepad mappings used by
SDL (https://github.com/mdqinc/SDL_GameControllerDB), taken unmodified from
commit `3fcd764d7663159540146fc2840e044938581c1e` (2026-12-17). The licence is
zlib, see `LICENSE`.

Overlan Play compiles the file into its binary and hands the lines of the
running platform to SDL at start-up, so more controllers work the moment they
are plugged in. It is never downloaded at run time.

To update it, replace `gamecontrollerdb.txt` with a newer copy of the file
from that repository and change the commit and date above.
