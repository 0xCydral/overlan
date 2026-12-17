//! Screen sharing: the host runs the game and streams its picture and
//! sound; viewers send back their buttons, which go straight into the
//! game as players 2, 3 and 4. Viewers need no copy of the game and no
//! driver.

pub(crate) mod adpcm;
pub(crate) mod external;
mod host;
pub(crate) mod quality;
pub(crate) mod video;
mod viewer;
pub(crate) mod wire;

pub(crate) use self::host::ShareHost;
pub(crate) use self::viewer::ShareViewer;
