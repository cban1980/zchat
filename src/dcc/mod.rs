//! DCC: direct client-to-client file transfers and chats.
//!
//! [`proto`] parses and formats the `DCC …` CTCP messages; [`engine`] runs
//! the connections. Both are toolkit-independent; the desktop client's
//! `ui::dcc` ties them to buffers, commands and the transfers window.
//! DCC always runs in the desktop client, also in bouncer mode: the
//! offers travel over IRC (through the core), the files go straight
//! between the two clients.

pub mod engine;
pub mod proto;
