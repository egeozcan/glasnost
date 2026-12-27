//! MIX archives: the container format of the user's install.
//!
//! A MIX file is an index followed by a body. Index entries hold a 32-bit ID
//! (a hash of the file name; the names themselves are not stored), an offset
//! into the body and a size. Two layouts exist:
//!
//! - **classic**: `u16 count, u32 body size, entries`;
//! - **flagged**: `u32 flags`, then the classic header. Flag
//!   [`FLAG_ENCRYPTED`] means the header after the flags is an 80-byte RSA
//!   key source followed by the Blowfish-encrypted header, padded to whole
//!   8-byte blocks; [`FLAG_CHECKSUM`] means a 20-byte digest follows the body.
//!
//! The index reader is incremental ([`MixIndex::parse`]): given a prefix of
//! the archive it either returns the index or [`Error::Truncated`] with the
//! prefix length it needs, so callers can read archives lazily (web
//! `File.slice`, nested archives inside other archives). Use a
//! [`MixIndexReader`] to keep the cipher setup across reads.
//!
//! Layout details follow XCC's `mix_file.cpp` and OpenRA's `MixFile.cs` and
//! `PackageEntry.cs` (both GPL-3.0-or-later; XCC Copyright (C) 2000 Olaf van
//! der Spek, OpenRA Copyright (c) The OpenRA Developers and Contributors).

use blowfish::cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use blowfish::{Blowfish, BlowfishLE};

use crate::bytes::{PutLe, Reader, len_u16, len_u32, slice64, wide};
use crate::error::{Error, Result};
use crate::mix_key::{BLOWFISH_KEY_LEN, KEY_SOURCE_LEN, RsaKeyPair, RsaPublicKey};

/// Flag: a 20-byte digest follows the body.
pub const FLAG_CHECKSUM: u32 = 0x0001_0000;
/// Flag: the header is encrypted.
pub const FLAG_ENCRYPTED: u32 = 0x0002_0000;
/// Length of one index entry.
pub const ENTRY_LEN: usize = 12;
/// Length of the digest that [`FLAG_CHECKSUM`] announces.
pub const CHECKSUM_LEN: u64 = 20;
/// Blowfish block length.
const BLOCK: usize = 8;

/// Word order used when running Blowfish over the encrypted header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeaderCipher {
    /// Each 8-byte block is two big-endian words: standard Blowfish. XCC and
    /// OpenRA read little-endian words and byte-swap them before the
    /// cipher, which amounts to this.
    #[default]
    BigEndianWords,
    /// Each 8-byte block is two little-endian words (`BlowfishLE`).
    LittleEndianWords,
}

impl HeaderCipher {
    /// The cipher for `key`, its key schedule set up once (#579).
    fn keyed(self, key: &[u8; BLOWFISH_KEY_LEN]) -> Result<KeyedCipher> {
        let bad_key = |_| Error::Invalid("Blowfish key");
        Ok(match self {
            Self::BigEndianWords => {
                KeyedCipher::Big(Blowfish::new_from_slice(key).map_err(bad_key)?)
            }
            Self::LittleEndianWords => {
                KeyedCipher::Little(BlowfishLE::new_from_slice(key).map_err(bad_key)?)
            }
        })
    }

    fn apply(self, key: &[u8; BLOWFISH_KEY_LEN], data: &mut [u8], encrypt: bool) -> Result<()> {
        self.keyed(key)?.run(data, encrypt);
        Ok(())
    }
}

/// A [`HeaderCipher`] with its key set up.
enum KeyedCipher {
    Big(Blowfish),
    Little(BlowfishLE),
}

impl KeyedCipher {
    /// Runs the cipher over the whole blocks of `data`.
    fn run(&self, data: &mut [u8], encrypt: bool) {
        match self {
            Self::Big(c) => run_blocks(data, |b| {
                if encrypt {
                    c.encrypt_block(b)
                } else {
                    c.decrypt_block(b)
                }
            }),
            Self::Little(c) => run_blocks(data, |b| {
                if encrypt {
                    c.encrypt_block(b)
                } else {
                    c.decrypt_block(b)
                }
            }),
        }
    }
}

fn run_blocks(data: &mut [u8], mut f: impl FnMut(&mut Block<Blowfish>)) {
    for chunk in data.as_chunks_mut::<BLOCK>().0 {
        let mut block = Block::<Blowfish>::from(*chunk);
        f(&mut block);
        chunk.copy_from_slice(&block);
    }
}

/// How the index is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixLayout {
    /// No flags word.
    Classic,
    /// A flags word precedes the header.
    Flagged {
        /// The header is encrypted.
        encrypted: bool,
        /// A digest follows the body.
        checksum: bool,
    },
}

/// One index entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MixEntry {
    /// Name hash (see [`id_hash`]).
    pub id: u32,
    /// Offset from the start of the body.
    pub offset: u32,
    /// Size in bytes.
    pub size: u32,
}

/// A parsed MIX index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixIndex {
    /// Storage layout.
    pub layout: MixLayout,
    /// Offset of the body from the start of the archive (the header length).
    pub body_offset: u64,
    /// Body size stated by the header.
    pub body_size: u32,
    /// Entries in file order.
    pub entries: Vec<MixEntry>,
    /// Indices into `entries`, sorted by ID then file order.
    by_id: Vec<u32>,
}

/// Keys and cipher settings for reading encrypted headers.
#[derive(Clone, Debug)]
pub struct MixKeys {
    /// Key that unwraps the key source.
    pub rsa: RsaPublicKey,
    /// Blowfish word order.
    pub cipher: HeaderCipher,
}

impl Default for MixKeys {
    /// The Westwood public key with standard Blowfish.
    fn default() -> Self {
        Self {
            rsa: RsaPublicKey::westwood(),
            cipher: HeaderCipher::default(),
        }
    }
}

/// Rounds `n` up to whole Blowfish blocks.
fn round_to_block(n: usize) -> usize {
    n.div_ceil(BLOCK) * BLOCK
}

/// Reads successive prefixes of one archive with the same keys.
pub struct MixIndexReader<'a> {
    keys: &'a MixKeys,
    // Keep the large Blowfish schedule out of the caller's async state.
    pending: Option<Box<EncryptedHeader>>,
    #[cfg(test)]
    key_unwraps: usize,
}

struct EncryptedHeader {
    source: [u8; KEY_SOURCE_LEN],
    encrypted_block: [u8; BLOCK],
    first_block: [u8; BLOCK],
    cipher: KeyedCipher,
}

impl<'a> MixIndexReader<'a> {
    /// Starts reading an index.
    pub fn new(keys: &'a MixKeys) -> Self {
        Self {
            keys,
            pending: None,
            #[cfg(test)]
            key_unwraps: 0,
        }
    }

    /// Like [`MixIndex::parse`], but a retry after [`Error::Truncated`] can
    /// reuse the key schedule and decrypted first block (#579).
    pub fn parse(&mut self, prefix: &[u8]) -> Result<MixIndex> {
        self.parse_prefix(prefix, true)
    }

    fn parse_prefix(&mut self, prefix: &[u8], keep_on_truncation: bool) -> Result<MixIndex> {
        let mut r = Reader::new(prefix);
        let first = r.u16()?;
        if first != 0 {
            let count = usize::from(first);
            let body_size = r.u32()?;
            let entries = read_entries(&mut r, count)?;
            return Ok(MixIndex::new(
                MixLayout::Classic,
                wide(r.pos()),
                body_size,
                entries,
            ));
        }
        let mut r = Reader::new(prefix);
        let flags = r.u32()?;
        if flags & !(FLAG_CHECKSUM | FLAG_ENCRYPTED) != 0 {
            return Err(Error::Invalid("unknown MIX flags"));
        }
        let layout = MixLayout::Flagged {
            encrypted: flags & FLAG_ENCRYPTED != 0,
            checksum: flags & FLAG_CHECKSUM != 0,
        };
        if flags & FLAG_ENCRYPTED == 0 {
            let count = usize::from(r.u16()?);
            let body_size = r.u32()?;
            let entries = read_entries(&mut r, count)?;
            return Ok(MixIndex::new(layout, wide(r.pos()), body_size, entries));
        }

        let source: [u8; KEY_SOURCE_LEN] = r.array()?;
        let enc_start = r.pos();
        // A fresh read may differ. Only reuse work whose inputs still
        // match; the flags above and all later blocks always come from it.
        if let Some(header) = self.pending.as_deref()
            && header.source == source
            && prefix[enc_start..].starts_with(&header.encrypted_block)
        {
            return header.finish(layout, prefix, enc_start);
        }
        #[cfg(test)]
        {
            self.key_unwraps += 1;
        }
        let key = self.keys.rsa.unwrap_key(&source)?;
        let encrypted_block = r.array()?;
        let mut first_block = encrypted_block;
        let cipher = self.keys.cipher.keyed(&key)?;
        cipher.run(&mut first_block, false);
        let header = EncryptedHeader {
            source,
            encrypted_block,
            first_block,
            cipher,
        };
        let result = header.finish(layout, prefix, enc_start);
        if keep_on_truncation && matches!(result, Err(Error::Truncated { .. })) {
            self.pending = Some(Box::new(header));
        }
        result
    }
}

impl EncryptedHeader {
    fn finish(&self, layout: MixLayout, prefix: &[u8], enc_start: usize) -> Result<MixIndex> {
        let count = usize::from(Reader::new(&self.first_block).u16()?);
        let enc_len = round_to_block(6 + count * ENTRY_LEN);
        let stored = Reader::at(prefix, enc_start).bytes(enc_len)?;
        // The blocks are independent, so only decrypt the remaining ones.
        let mut header = Vec::with_capacity(enc_len);
        header.extend_from_slice(&self.first_block);
        header.extend_from_slice(&stored[BLOCK..]);
        self.cipher.run(&mut header[BLOCK..], false);
        let mut h = Reader::new(&header);
        h.skip(2)?;
        let body_size = h.u32()?;
        let entries = read_entries(&mut h, count)?;
        Ok(MixIndex::new(
            layout,
            wide(enc_start + enc_len),
            body_size,
            entries,
        ))
    }
}

impl MixIndex {
    /// Reads the index from a prefix of an archive.
    ///
    /// Returns [`Error::Truncated`] with the prefix length needed when
    /// `prefix` is too short; any longer prefix (up to the whole archive)
    /// gives the same result.
    pub fn parse(prefix: &[u8], keys: &MixKeys) -> Result<Self> {
        MixIndexReader::new(keys).parse_prefix(prefix, false)
    }

    fn new(layout: MixLayout, body_offset: u64, body_size: u32, entries: Vec<MixEntry>) -> Self {
        let mut by_id: Vec<u32> = (0..len_u32(entries.len())).collect();
        by_id.sort_by_key(|&i| (entries[i as usize].id, i));
        Self {
            layout,
            body_offset,
            body_size,
            entries,
            by_id,
        }
    }

    /// The first entry (in file order) with this ID.
    pub fn find(&self, id: u32) -> Option<&MixEntry> {
        let pos = self
            .by_id
            .partition_point(|&i| self.entries[i as usize].id < id);
        let &i = self.by_id.get(pos)?;
        let e = &self.entries[i as usize];
        (e.id == id).then_some(e)
    }

    /// Whether some ID occurs more than once.
    pub fn has_duplicate_ids(&self) -> bool {
        self.by_id
            .windows(2)
            .any(|w| self.entries[w[0] as usize].id == self.entries[w[1] as usize].id)
    }

    /// Archive length implied by the header: header, body and digest.
    pub fn implied_len(&self) -> u64 {
        let digest = match self.layout {
            MixLayout::Flagged { checksum: true, .. } => CHECKSUM_LEN,
            _ => 0,
        };
        self.body_offset + u64::from(self.body_size) + digest
    }

    /// Byte range of `entry` within the archive, checked against the body.
    pub fn range(&self, entry: &MixEntry) -> Result<std::ops::Range<u64>> {
        let end = u64::from(entry.offset) + u64::from(entry.size);
        if end > u64::from(self.body_size) {
            return Err(Error::Invalid("MIX entry extends past the body"));
        }
        let start = self.body_offset + u64::from(entry.offset);
        Ok(start..start + u64::from(entry.size))
    }

    /// Strict consistency check against the archive's real length: the
    /// implied length matches exactly and every entry lies in the body.
    /// Used to recognise nested archives by content.
    pub fn check_consistent(&self, archive_len: u64) -> Result<()> {
        if self.implied_len() != archive_len {
            return Err(Error::Invalid(
                "MIX header does not match the archive length",
            ));
        }
        for e in &self.entries {
            self.range(e)?;
        }
        Ok(())
    }
}

fn read_entries(r: &mut Reader<'_>, count: usize) -> Result<Vec<MixEntry>> {
    // Check the whole index is present before allocating for it.
    let need = r.pos() + count * ENTRY_LEN;
    if r.remaining() < count * ENTRY_LEN {
        return Err(Error::Truncated { needed: wide(need) });
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(MixEntry {
            id: r.u32()?,
            offset: r.u32()?,
            size: r.u32()?,
        });
    }
    Ok(entries)
}

/// Cheap pre-check on the first bytes of an entry of `len` bytes: could it
/// be a MIX archive? Plain headers must already imply exactly `len`;
/// encrypted ones need the full parse.
pub fn may_be_mix(probe: &[u8], len: u64) -> bool {
    let u16_at = |i: usize| {
        probe
            .get(i..i + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let u32_at = |i: usize| {
        probe
            .get(i..i + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let implied =
        |count: u16, body: u32, header: u64| header + 12 * u64::from(count) + u64::from(body);
    match (u16_at(0), u32_at(0)) {
        (Some(count), _) if count != 0 => {
            u32_at(2).is_some_and(|body| implied(count, body, 6) == len)
        }
        (_, Some(flags)) => {
            if flags & !(FLAG_CHECKSUM | FLAG_ENCRYPTED) != 0 {
                return false;
            }
            if flags & FLAG_ENCRYPTED != 0 {
                // Smallest encrypted header: flags, key source, one block.
                return len >= 92;
            }
            let digest = if flags & FLAG_CHECKSUM != 0 {
                CHECKSUM_LEN
            } else {
                0
            };
            match (u16_at(4), u32_at(6)) {
                (Some(count), Some(body)) => implied(count, body, 10) + digest == len,
                _ => false,
            }
        }
        _ => false,
    }
}

/// A whole archive held in memory.
#[derive(Clone, Debug)]
pub struct MixArchive<'a> {
    /// The index.
    pub index: MixIndex,
    data: &'a [u8],
}

impl<'a> MixArchive<'a> {
    /// Parses the index of `data`.
    pub fn new(data: &'a [u8], keys: &MixKeys) -> Result<Self> {
        Ok(Self {
            index: MixIndex::parse(data, keys)?,
            data,
        })
    }

    /// Contents of `entry`.
    pub fn read(&self, entry: &MixEntry) -> Result<&'a [u8]> {
        let r = self.index.range(entry)?;
        slice64(self.data, r.start, r.end - r.start)
    }

    /// Contents of the file with this ID, if present.
    pub fn get(&self, id: u32) -> Option<Result<&'a [u8]>> {
        self.index.find(id).map(|e| self.read(e))
    }
}

/// ID of a file name in TS/RA2-era archives: CRC-32 of the upper-cased name,
/// padded to a multiple of four bytes. The padding is the remainder
/// `len % 4` as a byte, then copies of the first byte of the last partial
/// group. (Port of `PackageEntry.HashFilename`, CRC32 case, OpenRA.)
pub fn id_hash(name: &str) -> u32 {
    id_hash_bytes(name.as_bytes())
}

/// [`id_hash`] of a name given as bytes (names in the user's data files
/// are bytes with no encoding).
pub fn id_hash_bytes(name: &[u8]) -> u32 {
    let upper = name.iter().map(u8::to_ascii_uppercase);
    crc32_iter(upper.chain(group_padding(name).map(|b| b.to_ascii_uppercase())))
}

/// The bytes that pad `data` to a multiple of four (the padding rule of
/// [`id_hash`]): none when the length is a multiple of four, else the
/// remainder `len % 4` as a byte, then copies of the first byte of the last
/// partial group. The padding is computed on the stack (#579).
pub fn group_padding(data: &[u8]) -> impl Iterator<Item = u8> + use<> {
    let rem = data.len() % 4;
    // `rem` is 0..=3; with 0 nothing is taken.
    let fill = if rem == 0 { 0 } else { data[data.len() - rem] };
    let pad = [rem as u8, fill, fill];
    pad.into_iter().take(if rem == 0 { 0 } else { 4 - rem })
}

/// ID of a file name in classic (earlier) archives: a rotate-and-add over
/// the upper-cased name as little-endian words, zero padded.
pub fn id_hash_classic(name: &str) -> u32 {
    let mut buf: Vec<u8> = name.bytes().map(|b| b.to_ascii_uppercase()).collect();
    buf.resize(buf.len().div_ceil(4) * 4, 0);
    buf.as_chunks::<4>().0.iter().fold(0u32, |acc, w| {
        acc.rotate_left(1).wrapping_add(u32::from_le_bytes(*w))
    })
}

/// Standard CRC-32 (reflected polynomial 0xEDB88320, initial and final
/// value all ones).
pub fn crc32(data: &[u8]) -> u32 {
    crc32_iter(data.iter().copied())
}

/// [`crc32`] of a byte sequence given as an iterator, so a padded or
/// case-folded name needs no buffer (#579, #575).
pub fn crc32_iter(data: impl IntoIterator<Item = u8>) -> u32 {
    const fn table() -> [u32; 256] {
        let mut t = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    }
    const TABLE: [u32; 256] = table();
    !data.into_iter().fold(!0u32, |crc, b| {
        TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8)
    })
}

/// How [`MixWriter`] lays out the index.
#[derive(Clone, Debug)]
pub enum WriteLayout {
    /// Classic layout.
    Classic,
    /// Flags word, plain header.
    Plain,
    /// Flags word, encrypted header.
    Encrypted {
        /// Blowfish key for the header.
        key: [u8; BLOWFISH_KEY_LEN],
        /// Key pair that wraps the key (normally [`RsaKeyPair::synthetic`]).
        rsa: RsaKeyPair,
        /// Blowfish word order.
        cipher: HeaderCipher,
    },
}

/// Order of the entries in a written index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IndexOrder {
    /// Ascending by ID read as a signed 32-bit integer: the order the public
    /// format prescribes.
    #[default]
    SignedAscending,
    /// Ascending by ID read as unsigned (for tests of lookups in archives
    /// that do not follow the format).
    UnsignedAscending,
    /// The order of [`MixWriter::files`].
    AsGiven,
}

/// Writes synthetic MIX archives.
#[derive(Clone, Debug)]
pub struct MixWriter {
    /// Index layout.
    pub layout: WriteLayout,
    /// Files as (ID, contents), stored in this order in the body; the index
    /// lists them in signed ID order (see [`MixWriter::write_ordered`]).
    pub files: Vec<(u32, Vec<u8>)>,
}

impl MixWriter {
    /// Serialises the archive with its index in signed ID order.
    ///
    /// # Panics
    /// Panics if:
    /// - there are more than 65,535 files;
    /// - the total body exceeds `u32::MAX` bytes (4 GiB - 1);
    /// - `layout` is [`WriteLayout::Classic`] and the file list is empty;
    /// - `layout` is [`WriteLayout::Encrypted`] and the RSA key cannot wrap
    ///   keys (a writer-side programming error); or
    /// - the total archive length exceeds `isize::MAX` (the contiguous
    ///   `Vec<u8>` allocation limit, notably on 32-bit targets such as
    ///   `wasm32`; use [`MixWriter::write_slices_to`] or
    ///   [`MixWriter::write_slices_with`] to stream larger archives without
    ///   that contiguous buffer limit).
    pub fn write(&self) -> Vec<u8> {
        self.write_ordered(IndexOrder::SignedAscending)
    }

    /// Serialises the archive with its index in the given order.
    ///
    /// # Panics
    /// As [`MixWriter::write`] (format limits and the contiguous `Vec<u8>`
    /// `isize::MAX` length limit; use [`MixWriter::write_slices_to`] or
    /// [`MixWriter::write_slices_with`] to stream without that buffer limit).
    pub fn write_ordered(&self, order: IndexOrder) -> Vec<u8> {
        write_borrowed(&self.layout, &self.files, order)
    }

    /// Consumes the writer and serialises the archive with its index in signed
    /// ID order, dropping each entry's buffer as it is copied into the output.
    ///
    /// # Panics
    /// As [`MixWriter::write`] (format limits and the contiguous `Vec<u8>`
    /// `isize::MAX` length limit; use [`MixWriter::write_slices_to`] or
    /// [`MixWriter::write_slices_with`] to stream without that buffer limit).
    pub fn into_bytes(self) -> Vec<u8> {
        self.into_bytes_ordered(IndexOrder::SignedAscending)
    }

    /// Consumes the writer and serialises the archive with its index in the
    /// given order, dropping each entry's buffer as it is copied into the
    /// output.
    ///
    /// # Panics
    /// As [`MixWriter::write`] (format limits and the contiguous `Vec<u8>`
    /// `isize::MAX` length limit; use [`MixWriter::write_slices_to`] or
    /// [`MixWriter::write_slices_with`] to stream without that buffer limit).
    pub fn into_bytes_ordered(self, order: IndexOrder) -> Vec<u8> {
        let (mut out, _) = build_prefix(&self.layout, &self.files, order, Destination::Buffer);
        for (_, data) in self.files {
            out.extend_from_slice(&data);
        }
        out
    }

    /// Serialises borrowed `(ID, contents)` slices with the index in signed ID
    /// order, allocating the output buffer once without cloning payloads.
    ///
    /// # Panics
    /// As [`MixWriter::write`] (format limits and the contiguous `Vec<u8>`
    /// `isize::MAX` length limit; use [`MixWriter::write_slices_to`] or
    /// [`MixWriter::write_slices_with`] to stream without that buffer limit).
    pub fn write_slices(layout: &WriteLayout, files: &[(u32, &[u8])]) -> Vec<u8> {
        Self::write_slices_ordered(layout, files, IndexOrder::SignedAscending)
    }

    /// Serialises borrowed `(ID, contents)` slices with the index in the given
    /// order, allocating the output buffer once without cloning payloads.
    ///
    /// # Panics
    /// As [`MixWriter::write`] (format limits and the contiguous `Vec<u8>`
    /// `isize::MAX` length limit; use [`MixWriter::write_slices_to`] or
    /// [`MixWriter::write_slices_with`] to stream without that buffer limit).
    pub fn write_slices_ordered(
        layout: &WriteLayout,
        files: &[(u32, &[u8])],
        order: IndexOrder,
    ) -> Vec<u8> {
        write_borrowed(layout, files, order)
    }

    /// Streams borrowed `(ID, contents)` slices directly to `writer` without
    /// buffering the whole archive in memory. Returns the total bytes written.
    ///
    /// # Errors
    /// Returns any I/O error from writing to `writer`.
    ///
    /// # Panics
    /// Panics on format limits:
    /// - more than 65,535 files;
    /// - total body exceeding `u32::MAX` bytes (4 GiB - 1);
    /// - an empty file list with [`WriteLayout::Classic`]; or
    /// - an invalid RSA key wrap with [`WriteLayout::Encrypted`].
    ///
    /// Unlike the `Vec<u8>` writers (such as [`MixWriter::write`] and
    /// [`MixWriter::write_slices_ordered`]), streaming does not allocate a
    /// contiguous archive buffer, so any valid `u32::MAX` body is accepted
    /// even on 32-bit targets such as `wasm32`.
    pub fn write_slices_to<W: std::io::Write>(
        layout: &WriteLayout,
        files: &[(u32, &[u8])],
        order: IndexOrder,
        writer: &mut W,
    ) -> std::io::Result<u64> {
        let (prefix, total) = build_prefix(layout, files, order, Destination::Stream);
        write_prefix_and_body(&prefix, files, writer)?;
        Ok(total)
    }

    /// Builds and validates the archive prefix before calling `open(total_len)`
    /// to obtain the destination writer, then streams the archive and flushes
    /// it. Returns the total bytes written.
    ///
    /// Because the prefix is built before `open` runs, invalid inputs panic
    /// without opening or creating any destination.
    ///
    /// # Errors
    /// Returns any I/O error from `open`, writing, or flushing.
    ///
    /// # Panics
    /// As [`MixWriter::write_slices_to`]: panics on format limits (more than
    /// 65,535 files, total body exceeding `u32::MAX` bytes (4 GiB - 1), an
    /// empty file list with [`WriteLayout::Classic`], or an invalid RSA key
    /// wrap with [`WriteLayout::Encrypted`]), without the contiguous `Vec<u8>`
    /// `isize::MAX` buffer limit.
    pub fn write_slices_with<W: std::io::Write>(
        layout: &WriteLayout,
        files: &[(u32, &[u8])],
        order: IndexOrder,
        open: impl FnOnce(u64) -> std::io::Result<W>,
    ) -> std::io::Result<u64> {
        let (prefix, total) = build_prefix(layout, files, order, Destination::Stream);
        let mut writer = open(total)?;
        write_prefix_and_body(&prefix, files, &mut writer)?;
        writer.flush()?;
        Ok(total)
    }
}

enum Destination {
    Buffer,
    Stream,
}

fn write_borrowed<T: AsRef<[u8]>>(
    layout: &WriteLayout,
    files: &[(u32, T)],
    order: IndexOrder,
) -> Vec<u8> {
    let (mut out, _) = build_prefix(layout, files, order, Destination::Buffer);
    for (_, data) in files {
        out.extend_from_slice(data.as_ref());
    }
    out
}

/// Computes the total byte length for contiguous `Vec<u8>` archive writers,
/// panicking if it exceeds Rust's `isize::MAX` allocation bound.
#[allow(clippy::expect_used)]
fn checked_vec_len(prefix_len: usize, body_size: u32) -> usize {
    usize::try_from(body_size)
        .ok()
        .and_then(|body_len| prefix_len.checked_add(body_len))
        .filter(|&total| total <= isize::MAX as usize)
        .expect("MIX archive length exceeds contiguous Vec<u8> limit (isize::MAX)")
}

fn write_prefix_and_body<W: std::io::Write>(
    prefix: &[u8],
    files: &[(u32, &[u8])],
    writer: &mut W,
) -> std::io::Result<()> {
    writer.write_all(prefix)?;
    for &(_, data) in files {
        writer.write_all(data)?;
    }
    Ok(())
}

/// Writes the prefix directly into the destination buffer and returns the
/// full archive length. Streaming needs space only for the prefix, even when
/// the full archive would exceed the contiguous allocation limit.
#[allow(clippy::expect_used)]
fn build_prefix<T: AsRef<[u8]>>(
    layout: &WriteLayout,
    files: &[(u32, T)],
    order: IndexOrder,
    destination: Destination,
) -> (Vec<u8>, u64) {
    let file_count = len_u16(files.len());
    let mut entries = Vec::with_capacity(files.len());
    let mut body_size = 0u32;
    for (id, data) in files {
        let size = len_u32(data.as_ref().len());
        entries.push(MixEntry {
            id: *id,
            offset: body_size,
            size,
        });
        body_size = body_size
            .checked_add(size)
            .expect("MIX body length exceeds the format's 32-bit size fields");
    }
    match order {
        IndexOrder::SignedAscending => entries.sort_by_key(|e| (e.id as i32, e.offset)),
        IndexOrder::UnsignedAscending => entries.sort(),
        IndexOrder::AsGiven => {}
    }
    let plain_len = 6 + entries.len() * ENTRY_LEN;
    let prefix_len = match layout {
        WriteLayout::Classic => {
            assert!(!entries.is_empty(), "a classic MIX needs at least one file");
            plain_len
        }
        WriteLayout::Plain => 4 + plain_len,
        WriteLayout::Encrypted { .. } => 4 + KEY_SOURCE_LEN + round_to_block(plain_len),
    };
    let mut out = Vec::with_capacity(match destination {
        Destination::Buffer => checked_vec_len(prefix_len, body_size),
        Destination::Stream => prefix_len,
    });
    match layout {
        WriteLayout::Classic => {}
        WriteLayout::Plain => out.put_u32(0),
        WriteLayout::Encrypted { key, rsa, .. } => {
            out.put_u32(FLAG_ENCRYPTED);
            out.extend_from_slice(&rsa.wrap_key(key).expect("synthetic key wraps"));
        }
    }
    let header_start = out.len();
    out.put_u16(file_count);
    out.put_u32(body_size);
    for e in entries {
        out.put_u32(e.id);
        out.put_u32(e.offset);
        out.put_u32(e.size);
    }
    if let WriteLayout::Encrypted { key, cipher, .. } = layout {
        out.resize(prefix_len, 0);
        cipher
            .apply(key, &mut out[header_start..], true)
            .expect("56-byte key is valid");
    }
    (out, wide(prefix_len) + u64::from(body_size))
}

/// A synthetic archive: invented files in each layout.
struct SyntheticMix {
    layout: &'static str,
}

impl SyntheticMix {
    fn writer(&self) -> MixWriter {
        let mut rng = crate::synth::SynthRng::new(42);
        let files = (0..6)
            .map(|i| {
                let mut data = vec![0u8; 20 + 37 * i];
                rng.fill(&mut data);
                (id_hash(&format!("synthetic-{i}.bin")), data)
            })
            .collect();
        let layout = match self.layout {
            "classic" => WriteLayout::Classic,
            "plain" => WriteLayout::Plain,
            _ => {
                let mut key = [0u8; BLOWFISH_KEY_LEN];
                rng.fill(&mut key);
                WriteLayout::Encrypted {
                    key,
                    rsa: RsaKeyPair::synthetic(),
                    cipher: HeaderCipher::BigEndianWords,
                }
            }
        };
        MixWriter { layout, files }
    }
}

impl crate::fixture::FixtureWriter for SyntheticMix {
    fn format(&self) -> &'static str {
        "mix"
    }
    fn name(&self) -> String {
        format!("{}-6files", self.layout)
    }
    fn extension(&self) -> &'static str {
        "mix"
    }
    fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.writer().write());
    }
}

/// Fixture writers for this module. The encrypted one uses
/// [`RsaKeyPair::synthetic`], so parse it with that key's public half.
pub fn fixture_writers() -> Vec<Box<dyn crate::fixture::FixtureWriter>> {
    ["classic", "plain", "encrypted"]
        .into_iter()
        .map(|layout| Box::new(SyntheticMix { layout }) as Box<dyn crate::fixture::FixtureWriter>)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synth::SynthRng;

    fn files(seed: u64, n: usize) -> Vec<(u32, Vec<u8>)> {
        let mut rng = SynthRng::new(seed);
        (0..n)
            .map(|i| {
                let mut data = vec![0u8; (rng.next_u64() % 300) as usize];
                rng.fill(&mut data);
                (id_hash(&format!("synthetic{i}.bin")), data)
            })
            .collect()
    }

    fn synthetic_keys(cipher: HeaderCipher) -> MixKeys {
        MixKeys {
            rsa: RsaKeyPair::synthetic().public().clone(),
            cipher,
        }
    }

    fn check(layout: WriteLayout, keys: &MixKeys) {
        let files = files(3, 17);
        let bytes = MixWriter {
            layout,
            files: files.clone(),
        }
        .write();
        let archive = MixArchive::new(&bytes, keys).unwrap();
        archive.index.check_consistent(wide(bytes.len())).unwrap();
        assert_eq!(archive.index.entries.len(), files.len());
        for (id, data) in &files {
            assert_eq!(archive.get(*id).unwrap().unwrap(), data.as_slice());
        }
        // Every shorter prefix asks for more, and the stated need suffices.
        let header_len = archive.index.body_offset as usize;
        for cut in 0..header_len {
            match MixIndex::parse(&bytes[..cut], keys) {
                Err(Error::Truncated { needed }) => {
                    assert!(needed as usize > cut, "cut {cut} needs {needed}")
                }
                other => panic!("prefix {cut}: {other:?}"),
            }
        }
        assert_eq!(
            MixIndex::parse(&bytes[..header_len], keys).unwrap(),
            archive.index
        );
    }

    #[test]
    fn classic_round_trip() {
        check(WriteLayout::Classic, &MixKeys::default());
    }

    #[test]
    fn plain_round_trip() {
        check(WriteLayout::Plain, &MixKeys::default());
    }

    #[test]
    fn encrypted_round_trip_both_word_orders() {
        for cipher in [
            HeaderCipher::BigEndianWords,
            HeaderCipher::LittleEndianWords,
        ] {
            let mut key = [0u8; BLOWFISH_KEY_LEN];
            SynthRng::new(11).fill(&mut key);
            check(
                WriteLayout::Encrypted {
                    key,
                    rsa: RsaKeyPair::synthetic(),
                    cipher,
                },
                &synthetic_keys(cipher),
            );
        }
    }

    #[test]
    fn encrypted_prefix_retries_unwrap_the_key_once() {
        for cipher in [
            HeaderCipher::BigEndianWords,
            HeaderCipher::LittleEndianWords,
        ] {
            let keys = synthetic_keys(cipher);
            let bytes = MixWriter {
                layout: WriteLayout::Encrypted {
                    key: [7; BLOWFISH_KEY_LEN],
                    rsa: RsaKeyPair::synthetic(),
                    cipher,
                },
                files: files(579, 500),
            }
            .write();
            let expected = MixIndex::parse(&bytes, &keys).unwrap();
            let needed = expected.body_offset;
            let mut reader = MixIndexReader::new(&keys);
            for cut in [4 + KEY_SOURCE_LEN + BLOCK, 4096, needed as usize - 1] {
                assert_eq!(
                    reader.parse(&bytes[..cut]),
                    Err(Error::Truncated { needed })
                );
            }
            assert_eq!(reader.parse(&bytes[..needed as usize]), Ok(expected));
            assert_eq!(reader.key_unwraps, 1);
        }
    }

    #[test]
    fn encrypted_retry_uses_the_current_bytes() {
        let keys = synthetic_keys(HeaderCipher::BigEndianWords);
        let bytes = SyntheticMix {
            layout: "encrypted",
        }
        .writer()
        .write();
        let first = 4 + KEY_SOURCE_LEN;
        // Change just the flags, key source, first block or a later block.
        // Even a malformed retry must agree with a fresh parse.
        for at in [3, 4, first, first + BLOCK] {
            let mut reader = MixIndexReader::new(&keys);
            assert!(matches!(
                reader.parse(&bytes[..first + BLOCK]),
                Err(Error::Truncated { .. })
            ));
            let mut changed = bytes.clone();
            changed[at] ^= 0x80;
            assert_eq!(reader.parse(&changed), MixIndex::parse(&changed, &keys));
        }
    }

    #[test]
    fn word_orders_differ() {
        // A round trip cannot tell the two orders apart; this shows they
        // really are different ciphers, so the choice matters for real files.
        let key = [7u8; BLOWFISH_KEY_LEN];
        let mut a = *b"synthblk";
        let mut b = a;
        HeaderCipher::BigEndianWords
            .apply(&key, &mut a, true)
            .unwrap();
        HeaderCipher::LittleEndianWords
            .apply(&key, &mut b, true)
            .unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn blowfish_big_endian_matches_published_vector() {
        // Eric Young's Blowfish test vectors (ECB): key and plaintext all
        // zero bytes give 4EF997456198DD78. Expanded to 56 key bytes by
        // repetition, which is equivalent for the key schedule.
        let key = [0u8; BLOWFISH_KEY_LEN];
        let mut block = [0u8; 8];
        HeaderCipher::BigEndianWords
            .apply(&key, &mut block, true)
            .unwrap();
        assert_eq!(block, [0x4E, 0xF9, 0x97, 0x45, 0x61, 0x98, 0xDD, 0x78]);
    }

    #[test]
    fn crc32_reference() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn id_hash_padding_rule() {
        // Padding follows the rule in the doc comment, checked by building
        // the padded buffer by hand.
        assert_eq!(id_hash("abcd"), crc32(b"ABCD"));
        assert_eq!(id_hash("abcde"), crc32(b"ABCDE\x01EE"));
        assert_eq!(id_hash("abcdef"), crc32(b"ABCDEF\x02E"));
        assert_eq!(id_hash("abcdefg"), crc32(b"ABCDEFG\x03"));
        assert_eq!(id_hash("Some.File"), id_hash("SOME.FILE"));
        assert_eq!(id_hash(""), crc32(b""));
    }

    #[test]
    fn classic_hash_rotates_and_adds() {
        let w = u32::from_le_bytes(*b"ABCD");
        let v = u32::from_le_bytes([b'E', 0, 0, 0]);
        assert_eq!(id_hash_classic("abcde"), w.rotate_left(1).wrapping_add(v));
    }

    #[test]
    fn rejects_unknown_flags_and_bad_ranges() {
        let flags = [0, 0, 0, 0x80];
        assert_eq!(
            MixIndex::parse(&flags, &MixKeys::default()),
            Err(Error::Invalid("unknown MIX flags"))
        );
        let bytes = MixWriter {
            layout: WriteLayout::Plain,
            files: files(1, 2),
        }
        .write();
        let index = MixIndex::parse(&bytes, &MixKeys::default()).unwrap();
        assert!(index.check_consistent(wide(bytes.len()) + 1).is_err());
        let past = MixEntry {
            id: 0,
            offset: index.body_size,
            size: 1,
        };
        assert!(index.range(&past).is_err());
    }

    #[test]
    fn zero_copy_and_consuming_writers_match_write_ordered() {
        let mut key = [0u8; BLOWFISH_KEY_LEN];
        SynthRng::new(99).fill(&mut key);
        let layouts = [
            WriteLayout::Classic,
            WriteLayout::Plain,
            WriteLayout::Encrypted {
                key,
                rsa: RsaKeyPair::synthetic(),
                cipher: HeaderCipher::BigEndianWords,
            },
            WriteLayout::Encrypted {
                key,
                rsa: RsaKeyPair::synthetic(),
                cipher: HeaderCipher::LittleEndianWords,
            },
        ];
        let entries = files(77, 13);
        let slices: Vec<(u32, &[u8])> = entries
            .iter()
            .map(|(id, data)| (*id, data.as_slice()))
            .collect();
        for layout in &layouts {
            for order in [
                IndexOrder::SignedAscending,
                IndexOrder::UnsignedAscending,
                IndexOrder::AsGiven,
            ] {
                let writer = MixWriter {
                    layout: layout.clone(),
                    files: entries.clone(),
                };
                let expected = writer.write_ordered(order);
                assert_eq!(
                    MixWriter::write_slices_ordered(layout, &slices, order),
                    expected
                );
                let mut streamed = Vec::new();
                let written =
                    MixWriter::write_slices_to(layout, &slices, order, &mut streamed).unwrap();
                assert_eq!(written, wide(expected.len()));
                assert_eq!(streamed, expected);
                let mut streamed_with = Vec::new();
                let written_with = MixWriter::write_slices_with(layout, &slices, order, |total| {
                    assert_eq!(total, wide(expected.len()));
                    Ok(&mut streamed_with)
                })
                .unwrap();
                assert_eq!(written_with, wide(expected.len()));
                assert_eq!(streamed_with, expected);
                assert_eq!(writer.into_bytes_ordered(order), expected);
            }
            assert_eq!(
                MixWriter::write_slices(layout, &slices),
                MixWriter {
                    layout: layout.clone(),
                    files: entries.clone(),
                }
                .into_bytes()
            );
        }
    }

    #[test]
    fn writers_match_independent_format_layout() {
        // Independently constructed expected bytes covering duplicate IDs,
        // zero-length files (both mid-body and trailing), and signed-ID
        // boundaries (0x0000_0000, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF).
        let input: &[(u32, &[u8])] = &[
            (0x7FFF_FFFF, b"max-pos"), // off 0,  len 7
            (0x8000_0000, b""),        // off 7,  len 0 (duplicate + empty)
            (0x8000_0000, b"min-neg"), // off 7,  len 7 (same offset as above)
            (0x0000_0000, b"zero-a"),  // off 14, len 6
            (0xFFFF_FFFF, b""),        // off 20, len 0 (duplicate + empty)
            (0x0000_0000, b"zero-b"),  // off 20, len 6
            (0xFFFF_FFFF, b"neg-one"), // off 26, len 7
            (0x0000_0000, b""),        // off 33, len 0 (trailing empty)
        ];
        let body: &[u8] = b"max-posmin-negzero-azero-bneg-one";
        assert_eq!(body.len(), 33);

        type ExpectedEntry = (u32, u32, u32);
        let expected_entries: [(IndexOrder, &[ExpectedEntry]); 3] = [
            (
                IndexOrder::AsGiven,
                &[
                    (0x7FFF_FFFF, 0, 7),
                    (0x8000_0000, 7, 0),
                    (0x8000_0000, 7, 7),
                    (0x0000_0000, 14, 6),
                    (0xFFFF_FFFF, 20, 0),
                    (0x0000_0000, 20, 6),
                    (0xFFFF_FFFF, 26, 7),
                    (0x0000_0000, 33, 0),
                ],
            ),
            (
                IndexOrder::SignedAscending,
                &[
                    (0x8000_0000, 7, 0),
                    (0x8000_0000, 7, 7),
                    (0xFFFF_FFFF, 20, 0),
                    (0xFFFF_FFFF, 26, 7),
                    (0x0000_0000, 14, 6),
                    (0x0000_0000, 20, 6),
                    (0x0000_0000, 33, 0),
                    (0x7FFF_FFFF, 0, 7),
                ],
            ),
            (
                IndexOrder::UnsignedAscending,
                &[
                    (0x0000_0000, 14, 6),
                    (0x0000_0000, 20, 6),
                    (0x0000_0000, 33, 0),
                    (0x7FFF_FFFF, 0, 7),
                    (0x8000_0000, 7, 0),
                    (0x8000_0000, 7, 7),
                    (0xFFFF_FFFF, 20, 0),
                    (0xFFFF_FFFF, 26, 7),
                ],
            ),
        ];

        let mut key = [0u8; BLOWFISH_KEY_LEN];
        for (i, b) in key.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(13).wrapping_add(5);
        }
        let rsa = RsaKeyPair::synthetic();
        let layouts = [
            (WriteLayout::Classic, MixKeys::default()),
            (WriteLayout::Plain, MixKeys::default()),
            (
                WriteLayout::Encrypted {
                    key,
                    rsa: rsa.clone(),
                    cipher: HeaderCipher::BigEndianWords,
                },
                synthetic_keys(HeaderCipher::BigEndianWords),
            ),
            (
                WriteLayout::Encrypted {
                    key,
                    rsa: rsa.clone(),
                    cipher: HeaderCipher::LittleEndianWords,
                },
                synthetic_keys(HeaderCipher::LittleEndianWords),
            ),
        ];

        let owned_files: Vec<(u32, Vec<u8>)> =
            input.iter().map(|&(id, d)| (id, d.to_vec())).collect();

        for (order, entries) in expected_entries {
            // Raw classic header: u16 count (8) + u32 body_size (33) + 8 * 12 = 102 bytes.
            let mut raw_header = Vec::with_capacity(6 + entries.len() * 12);
            raw_header.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            raw_header.extend_from_slice(&(body.len() as u32).to_le_bytes());
            for &(id, offset, size) in entries {
                raw_header.extend_from_slice(&id.to_le_bytes());
                raw_header.extend_from_slice(&offset.to_le_bytes());
                raw_header.extend_from_slice(&size.to_le_bytes());
            }
            assert_eq!(raw_header.len(), 102);

            for (layout, keys) in &layouts {
                let mut expected = Vec::new();
                let expected_body_offset: u64 = match layout {
                    WriteLayout::Classic => {
                        expected.extend_from_slice(&raw_header);
                        102
                    }
                    WriteLayout::Plain => {
                        expected.extend_from_slice(&0u32.to_le_bytes());
                        expected.extend_from_slice(&raw_header);
                        106
                    }
                    WriteLayout::Encrypted { key, rsa, cipher } => {
                        expected.extend_from_slice(&FLAG_ENCRYPTED.to_le_bytes());
                        expected.extend_from_slice(&rsa.wrap_key(key).unwrap());
                        let mut padded = raw_header.clone();
                        // 102 bytes padded to 8-byte Blowfish blocks -> 104 bytes.
                        padded.extend_from_slice(&[0, 0]);
                        assert_eq!(padded.len(), 104);
                        match cipher {
                            HeaderCipher::BigEndianWords => {
                                let bf: Blowfish = Blowfish::new_from_slice(key).unwrap();
                                for chunk in padded.as_chunks_mut::<8>().0 {
                                    let mut block = Block::<Blowfish>::from(*chunk);
                                    bf.encrypt_block(&mut block);
                                    chunk.copy_from_slice(&block);
                                }
                            }
                            HeaderCipher::LittleEndianWords => {
                                let bf: BlowfishLE = BlowfishLE::new_from_slice(key).unwrap();
                                for chunk in padded.as_chunks_mut::<8>().0 {
                                    let mut block = Block::<BlowfishLE>::from(*chunk);
                                    bf.encrypt_block(&mut block);
                                    chunk.copy_from_slice(&block);
                                }
                            }
                        }
                        expected.extend_from_slice(&padded);
                        4 + 80 + 104
                    }
                };
                expected.extend_from_slice(body);

                let writer = MixWriter {
                    layout: layout.clone(),
                    files: owned_files.clone(),
                };
                assert_eq!(writer.write_ordered(order), expected);
                assert_eq!(
                    MixWriter::write_slices_ordered(layout, input, order),
                    expected
                );
                assert_eq!(writer.into_bytes_ordered(order), expected);

                let mut to_buf = Vec::new();
                let to_len = MixWriter::write_slices_to(layout, input, order, &mut to_buf).unwrap();
                assert_eq!(to_len, expected.len() as u64);
                assert_eq!(to_buf, expected);

                let mut with_buf = Vec::new();
                let with_len = MixWriter::write_slices_with(layout, input, order, |total| {
                    assert_eq!(total, expected.len() as u64);
                    Ok(&mut with_buf)
                })
                .unwrap();
                assert_eq!(with_len, expected.len() as u64);
                assert_eq!(with_buf, expected);

                let parsed = MixArchive::new(&expected, keys).unwrap();
                assert_eq!(parsed.index.body_offset, expected_body_offset);
                assert_eq!(parsed.index.body_size, body.len() as u32);
                assert!(parsed.index.has_duplicate_ids());
                parsed
                    .index
                    .check_consistent(expected.len() as u64)
                    .unwrap();
                let got_entries: Vec<(u32, u32, u32)> = parsed
                    .index
                    .entries
                    .iter()
                    .map(|e| (e.id, e.offset, e.size))
                    .collect();
                assert_eq!(got_entries, entries);
                for e in &parsed.index.entries {
                    let start = e.offset as usize;
                    let end = start + e.size as usize;
                    assert_eq!(parsed.read(e).unwrap(), &body[start..end]);
                }
            }
        }

        // Empty Plain archive is 10 zero bytes: 4-byte flags + 2-byte count + 4-byte body size.
        assert_eq!(
            MixWriter::write_slices_ordered(&WriteLayout::Plain, &[], IndexOrder::AsGiven),
            vec![0u8; 10]
        );
    }

    #[test]
    fn streaming_writer_handles_u32_max_body() {
        // 65,535 * 65,537 == (2^16 - 1) * (2^16 + 1) == 2^32 - 1 == u32::MAX.
        const COUNT: usize = u16::MAX as usize;
        const CHUNK_LEN: usize = 65_537;
        const EXPECTED_PREFIX_LEN: usize = 4 + 2 + 4 + COUNT * ENTRY_LEN;
        const EXPECTED_TOTAL: u64 = EXPECTED_PREFIX_LEN as u64 + u32::MAX as u64;
        assert_eq!(EXPECTED_TOTAL, 4_295_753_725);

        let chunk = vec![0xA5u8; CHUNK_LEN];
        let slices: Vec<(u32, &[u8])> = (0..COUNT).map(|i| (i as u32, chunk.as_slice())).collect();

        let sink_len = MixWriter::write_slices_to(
            &WriteLayout::Plain,
            &slices,
            IndexOrder::SignedAscending,
            &mut std::io::sink(),
        )
        .unwrap();
        assert_eq!(sink_len, EXPECTED_TOTAL);

        struct PrefixCapture {
            prefix: Vec<u8>,
            limit: usize,
            written: u64,
        }
        impl std::io::Write for PrefixCapture {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.prefix.len() < self.limit {
                    let take = (self.limit - self.prefix.len()).min(buf.len());
                    self.prefix.extend_from_slice(&buf[..take]);
                }
                self.written += buf.len() as u64;
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut capture = PrefixCapture {
            prefix: Vec::with_capacity(EXPECTED_PREFIX_LEN),
            limit: EXPECTED_PREFIX_LEN,
            written: 0,
        };
        let with_len = MixWriter::write_slices_with(
            &WriteLayout::Plain,
            &slices,
            IndexOrder::AsGiven,
            |total| {
                assert_eq!(total, EXPECTED_TOTAL);
                Ok(&mut capture)
            },
        )
        .unwrap();
        assert_eq!(with_len, EXPECTED_TOTAL);
        assert_eq!(capture.written, EXPECTED_TOTAL);

        let index = MixIndex::parse(&capture.prefix, &MixKeys::default()).unwrap();
        assert_eq!(index.body_offset, EXPECTED_PREFIX_LEN as u64);
        assert_eq!(index.body_size, u32::MAX);
        assert_eq!(index.entries.len(), COUNT);
        assert_eq!(
            index.entries[0],
            MixEntry {
                id: 0,
                offset: 0,
                size: CHUNK_LEN as u32,
            }
        );
        assert_eq!(
            index.entries[COUNT - 1],
            MixEntry {
                id: (COUNT - 1) as u32,
                offset: ((COUNT - 1) * CHUNK_LEN) as u32,
                size: CHUNK_LEN as u32,
            }
        );
        index.check_consistent(EXPECTED_TOTAL).unwrap();

        // Overflowing u32::MAX by 1 byte panics before `open` is called.
        let bigger = vec![0x5Au8; CHUNK_LEN + 1];
        let mut overflow_slices = slices;
        overflow_slices[COUNT - 1].1 = bigger.as_slice();
        let mut opened = false;
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = MixWriter::write_slices_with(
                &WriteLayout::Plain,
                &overflow_slices,
                IndexOrder::AsGiven,
                |_| {
                    opened = true;
                    Ok(std::io::sink())
                },
            );
        }));
        assert!(res.is_err());
        assert!(!opened);
    }

    #[test]
    fn write_slices_with_validates_before_opening() {
        let too_many: Vec<(u32, &[u8])> = (0..65_536u32).map(|i| (i, &[][..])).collect();
        let mut opened = false;
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = MixWriter::write_slices_with(
                &WriteLayout::Plain,
                &too_many,
                IndexOrder::AsGiven,
                |_| {
                    opened = true;
                    Ok(std::io::sink())
                },
            );
        }));
        assert!(res.is_err());
        assert!(!opened);

        let mut classic_opened = false;
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = MixWriter::write_slices_with(
                &WriteLayout::Classic,
                &[],
                IndexOrder::AsGiven,
                |_| {
                    classic_opened = true;
                    Ok(std::io::sink())
                },
            );
        }));
        assert!(res.is_err());
        assert!(!classic_opened);
    }

    #[test]
    fn write_slices_with_flushes_and_propagates_flush_error() {
        struct FlushTracker {
            buf: Vec<u8>,
            flushed: bool,
            fail_flush: bool,
        }
        impl std::io::Write for FlushTracker {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.buf.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.flushed = true;
                if self.fail_flush {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "simulated flush failure",
                    ))
                } else {
                    Ok(())
                }
            }
        }

        let input: &[(u32, &[u8])] = &[(id_hash("a.bin"), b"payload")];
        let mut ok_writer = FlushTracker {
            buf: Vec::new(),
            flushed: false,
            fail_flush: false,
        };
        let written =
            MixWriter::write_slices_with(&WriteLayout::Plain, input, IndexOrder::AsGiven, |_| {
                Ok(&mut ok_writer)
            })
            .unwrap();
        assert!(ok_writer.flushed);
        assert_eq!(written, wide(ok_writer.buf.len()));

        let err =
            MixWriter::write_slices_with(&WriteLayout::Plain, input, IndexOrder::AsGiven, |_| {
                Ok(FlushTracker {
                    buf: Vec::new(),
                    flushed: false,
                    fail_flush: true,
                })
            })
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::WriteZero);
    }

    #[test]
    fn checked_vec_len_enforces_isize_max_bound() {
        assert_eq!(checked_vec_len(10, 0), 10);
        assert_eq!(checked_vec_len(10, 100), 110);
        assert_eq!(checked_vec_len(isize::MAX as usize, 0), isize::MAX as usize);
        assert_eq!(
            checked_vec_len(isize::MAX as usize - 10, 10),
            isize::MAX as usize
        );

        for (prefix_len, body_size) in [
            (isize::MAX as usize, 1),
            (isize::MAX as usize + 1, 0),
            (usize::MAX, 1),
        ] {
            let res = std::panic::catch_unwind(|| checked_vec_len(prefix_len, body_size));
            assert!(
                res.is_err(),
                "expected panic for prefix_len={prefix_len}, body_size={body_size}"
            );
        }
    }

    #[test]
    fn empty_classic_archive_panics_for_all_writers() {
        let empty = MixWriter {
            layout: WriteLayout::Classic,
            files: Vec::new(),
        };
        assert!(std::panic::catch_unwind(|| empty.write()).is_err());
        assert!(std::panic::catch_unwind(|| empty.clone().into_bytes()).is_err());
        assert!(
            std::panic::catch_unwind(|| MixWriter::write_slices(&WriteLayout::Classic, &[]))
                .is_err()
        );
        assert!(
            std::panic::catch_unwind(|| {
                let _ = MixWriter::write_slices_to(
                    &WriteLayout::Classic,
                    &[],
                    IndexOrder::SignedAscending,
                    &mut std::io::sink(),
                );
            })
            .is_err()
        );
    }
}
