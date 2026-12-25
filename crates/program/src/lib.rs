//! What the server and the web program have in common as programs: their settings file, their log, how they are told to
//! stop, and the connections they accept.

pub mod serve;
pub mod settings;
pub mod start;
pub mod tls;
