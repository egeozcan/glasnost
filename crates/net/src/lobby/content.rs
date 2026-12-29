//! A room can offer one immutable ZIP and/or the exact bytes of a generated
//! layout. The hub knows their sizes and identity, never their file paths.
//! Receivers pull one small window at a time over the reliable lobby link.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// SHA-256 of the entire offer, including its description and file boundaries.
pub type ContentId = [u8; 32];

/// Below the 64 KiB link limit with room for both message headers.
pub const CHUNK_BYTES: u32 = 48 * 1024;
/// At most 192 KiB in flight per guest. Another request acknowledges the window.
pub const WINDOW_BYTES: u32 = CHUNK_BYTES * 4;
/// As in the mod loader. Independent of the additional layout limit.
pub const MAX_ZIP: u32 = 64 * 1024 * 1024;
/// An accepted generator result has the same limit as one package layout.
pub const MAX_LAYOUT: u32 = 4 * 1024 * 1024;

/// Lua capabilities disclosed before accepting a room. Checked again after parsing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scripts {
    /// A custom opponent for Lua seats.
    pub ai: bool,
    /// Event programs that can affect all sides.
    pub gameplay: bool,
    /// The archive contains designs. Only the finished layout enters play.
    pub generators: bool,
}

/// Small enough for the normal room preview. The content is frozen until the
/// last member leaves, independent of which member currently hosts the room.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    /// Name from mod.json or the label of a standalone generated layout.
    pub name: String,
    /// Exact ZIP length, zero for a standalone layout.
    pub zip_len: u32,
    /// Length of the optional generated layout after the ZIP.
    pub layout_len: u32,
    /// Code carried in the ZIP.
    pub scripts: Scripts,
    /// The identity every member must confirm.
    pub id: ContentId,
}

impl Offer {
    /// Make a description directly from the immutable selected files.
    pub fn new(name: &str, scripts: Scripts, zip: &[u8], layout: &[u8]) -> Option<Self> {
        let mut offer = Self {
            name: name.into(),
            zip_len: zip.len().try_into().ok()?,
            layout_len: layout.len().try_into().ok()?,
            scripts,
            id: [0; 32],
        };
        if !offer.valid() {
            return None;
        }
        let mut hash = Sha256::new();
        hash.update(b"glasnost room content v1");
        hash.update(postcard::to_allocvec(&offer).expect("an offer serializes"));
        hash.update(zip);
        hash.update(layout);
        offer.id = hash.finalize().into();
        Some(offer)
    }

    /// Check untrusted metadata before displaying it or accepting any bytes.
    pub fn valid(&self) -> bool {
        self.zip_len <= MAX_ZIP
            && self.layout_len <= MAX_LAYOUT
            && self.size() > 0
            && (self.zip_len > 0
                || (self.scripts == Scripts::default() && self.name == "Generated map"))
            && (1..=32).contains(&self.name.len())
            && self.name.trim() == self.name
            && self
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" _-.'()".contains(&c))
    }

    /// Total bytes on the link, excluding framing.
    pub fn size(&self) -> u32 {
        self.zip_len.saturating_add(self.layout_len)
    }

    /// End of the requested window, clipped to the content.
    pub fn window_end(&self, offset: u32) -> u32 {
        offset.saturating_add(WINDOW_BYTES).min(self.size())
    }
}

/// One piece of the ZIP followed by the optional generated layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    /// Offer being served.
    pub id: ContentId,
    /// Byte offset, starting at zero.
    pub offset: u32,
    /// One full chunk, except for the final one.
    pub bytes: Vec<u8>,
}

impl Chunk {
    /// Validate at both hops. Never let a peer skip bytes or overrun a window.
    pub fn fits(&self, id: &ContentId, next: u32, end: u32) -> bool {
        self.id == *id
            && self.offset == next
            && next < end
            && self.bytes.len() == (end - next).min(CHUNK_BYTES) as usize
    }
}
