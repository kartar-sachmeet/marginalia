//! Files from a computer: a web page, served by the tablet itself, for dropping
//! documents onto it and managing what's there from any computer's browser.
//!
//! It is off until switched on in the settings, which show its address and a
//! code. The code buys the browser a cookie; everything else needs the cookie.
//! Connections are served on their own threads, but the library belongs to the
//! app, so anything touching it is a `Request` the app answers from its loop.

mod files;
mod http;
mod server;

pub use files::{delete_document, Files};
pub use server::{WebServer, PORT};

use serde::{Deserialize, Serialize};
use std::io::Read;

const CODE_DIGITS: usize = 6;
const TOKEN_BYTES: usize = 24;

/// What lets a browser in; made anew each time the page is switched on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Access {
    /// Typed into the page once per browser.
    pub code: String,
    /// The cookie it gets for that.
    pub token: String,
}

impl Access {
    pub fn new() -> std::io::Result<Self> {
        let mut random = [0u8; CODE_DIGITS + TOKEN_BYTES];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let (digits, token) = random.split_at(CODE_DIGITS);
        Ok(Self {
            code: digits.iter().map(|byte| char::from(b'0' + byte % 10)).collect(),
            token: token.iter().map(|byte| format!("{byte:02x}")).collect(),
        })
    }
}
