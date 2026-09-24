/*
 * Copyright (c) Kia Shakiba
 *
 * This source code is licensed under the GNU AGPLv3 license found in the
 * LICENSE file in the root directory of this source tree.
 */

use std::borrow::Cow;
use std::io::{self, Cursor};
use byteorder::{LittleEndian, ReadBytesExt};

use kwik::file::binary::{
	SizedChunk,
	ReadChunk,
	WriteChunk,
};

#[derive(PartialEq)]
pub enum Command {
	Get,
	Set,
}

pub struct Access {
	pub timestamp: u64,
	pub command: Command,

	/// The request's key. A v2 trace carries each request's real (anonymized)
	/// key bytes, so this is the key the production cache saw, at its real
	/// length. A v1 record carries only a u64, which is rendered in decimal --
	/// what upstream paper-benchmark sent as the key (`.to_string()`).
	///
	/// Built once, when the record is decoded, so the timed GET path only
	/// borrows it; a miss then moves it into the cache with no further copy.
	pub key: String,

	/// The object's payload, synthesized locally -- the trace carries only a
	/// `value_size`, never the bytes (see `trace_source`'s module doc).
	///
	/// `Cow<'static, [u8]>` rather than `Box<[u8]>` so the common case can
	/// borrow `ZEROS` instead of allocating. See `zero_value` for why that
	/// is sound. It still `Deref`s to `[u8]`, so `access.value.len()` and
	/// `&access.value` keep working unchanged at every call site.
	pub value: Cow<'static, [u8]>,

	pub ttl: Option<u32>,
}

/// Every synthesized value is all zeroes, so two values of the same length
/// are byte-identical and nothing is gained by giving each record its own
/// copy. This is the one shared copy they all borrow.
///
/// A plain `static`, not a `OnceLock` and not a lazily-built `Vec`: it is
/// already mapped before `main` runs, so there is no initialization, no
/// atomic to check and nothing to lock on the hot path.
///
/// Being read-only it lands in `.rodata`, not `.bss`, so it does add 1 MiB
/// to the binary on disk (measured: `.rodata` grows by exactly 1 << 20).
/// That is an acceptable trade -- the mapping is file-backed and demand
/// paged, so only the pages a run actually reads become resident, which in
/// this corpus is the first 32 KiB.
///
/// 1 MiB against a largest-observed value of 32,767 B in the trace corpus,
/// so the `Cow::Owned` fallback below is dead weight in practice and exists
/// only so correctness never depends on that headroom holding.
static ZEROS: [u8; 1 << 20] = [0u8; 1 << 20];

/// A read-only all-zero value of `len` bytes.
///
/// ## Why borrowing is sound
///
/// The bytes a record's value is *supposed* to contain are exactly `len`
/// zeroes -- `from_chunk` used to write `[0u8].repeat(len)`, which is the
/// same bytes. Nothing anywhere in this repository mutates an
/// `Access::value`: every consumer either reads its `len()` or hands the
/// bytes to a cache as a value to store. So a shared immutable buffer is
/// observationally identical to a fresh allocation per record, and the SET
/// frames put the identical bytes on the wire.
///
/// ## What it removes
///
/// `from_chunk` ran for EVERY record parsed -- GET or SET, hit or miss,
/// whether or not the value was ever sent. At the corpus' 16,439 B mean over
/// 5,852,515 records that is ~96 GB of malloc-plus-memset per replay pass,
/// paid in the load generator and charged to the cache's measured
/// throughput. Borrowing makes it zero.
#[inline]
fn zero_value(len: usize) -> Cow<'static, [u8]> {
	match ZEROS.get(..len) {
		// The overwhelmingly common case: no allocation, no memset.
		Some(zeros) => Cow::Borrowed(zeros),

		// A value larger than the shared buffer. Never seen in this corpus,
		// but a trace is just data and this must not corrupt a run if one
		// ever appears: fall back to a real allocation of the right length.
		None => Cow::Owned(vec![0u8; len]),
	}
}


use core::arch::x86_64::{_mm_clflush, _mm_sfence};

impl SizedChunk for Access {
	fn chunk_size() -> usize {
		25
	}
}




impl ReadChunk for Access {
	fn from_chunk(buf: &[u8]) -> io::Result<Self> {
		let mut rdr = Cursor::new(buf);

		let timestamp = rdr.read_u64::<LittleEndian>()?;

		let command_byte = rdr.read_u8()?;
		let command = Command::from_byte(command_byte)?;

		// A v1 record's key is a u64 standing in for the real key, which the
		// v1 format dropped. It is rendered in decimal, as upstream did, so
		// every backend stores one key type whatever the trace format.
		//
		// Measure before comparing builds: this String used to be parse()d
		// back to a u64 inside the timed GET path, and that heap read was
		// allocator-placement-sensitive enough to manufacture a ~150-200 ns
		// per-op difference between builds (see the findings doc). The key
		// is now only hashed there, but it is still a heap read.
		let key = rdr.read_u64::<LittleEndian>()?.to_string();

		let value_size = rdr.read_u32::<LittleEndian>()?;

		// Was `[0u8].repeat(value_size as usize).into()`, i.e. a fresh
		// allocate-and-zero on every single record. `zero_value` borrows one
		// shared zero buffer instead; the bytes are identical, so NOTHING
		// changes on the wire. See `zero_value` for the full argument.
		let value = zero_value(value_size as usize);

		// NOTE if this is ever re-enabled: `value` no longer owns a private
		// allocation, it borrows `ZEROS`. Flushing it would evict the ONE
		// shared buffer every record points at, not this record's own bytes,
		// which is a different experiment from the one this code was written
		// for. Allocate a private buffer here first if you want the old
		// behaviour back.
		/*
        unsafe {
           let ptr = value.as_ptr();
            for i in (0..value.len()).step_by(64) {
                _mm_clflush(ptr.add(i) as *const u8);
            }
            _mm_sfence(); // Block until all cache lines are flushed to RAM
        }
		*/

		let ttl = match rdr.read_u32::<LittleEndian>()? {
			0 => None,
			ttl => Some(ttl),
		};

		let access = Access {
			timestamp,
			command,

			key,
			value,

			ttl,
		};

		Ok(access)
	}
}

impl WriteChunk for Access {
	fn as_chunk(&self, buf: &mut Vec<u8>) -> io::Result<()> {
		// v1 has room for a u64 key only, so only a decimal key round-trips.
		let key: u64 = self.key.parse().map_err(|_| io::Error::new(
			io::ErrorKind::InvalidInput,
			"a v1 record can only hold a decimal u64 key",
		))?;

		let size = self.value.len() as u32;

		buf.extend_from_slice(&self.timestamp.to_le_bytes());
		buf.extend_from_slice(&self.command.as_byte().to_le_bytes());
		buf.extend_from_slice(&key.to_le_bytes());
		buf.extend_from_slice(&size.to_le_bytes());
		buf.extend_from_slice(&self.ttl.unwrap_or(0).to_le_bytes());

		Ok(())
	}
}

/// v2 trace files: a 64-byte header, then variable-length records
/// `u64 ts | u8 cmd | u8 key_len | u32 value_size | u32 ttl | key bytes`.
/// `traces/twitter/tools-twitter2paper` defines the layout (see its module
/// doc); these constants and `V2Header` must stay in step with it.
pub const V2_MAGIC: &[u8; 8] = b"PBTRACE2";

/// Byte 8 of a v2 file. It sits where a v1 record keeps its command byte and
/// is not a valid command, so a v1-only reader stops on it instead of
/// replaying the header as a record.
pub const V2_NOT_A_RECORD: u8 = 0xFF;
pub const V2_VERSION: u8 = 2;
pub const V2_HEADER_LEN: usize = 64;

/// The fixed part of a v2 record, before its key bytes.
pub const V2_FIXED_LEN: usize = 18;

pub struct V2Header {
	pub records: u64,
	pub first_ts: u64,
	pub last_ts: u64,
	pub key_bytes: u64,
	pub body_bytes: u64,
}

impl V2Header {
	/// Whether a file or stream that begins with `prefix` is a v2 trace.
	pub fn is_v2(prefix: &[u8]) -> bool {
		prefix.len() > 8 && &prefix[..8] == V2_MAGIC && prefix[8] == V2_NOT_A_RECORD
	}

	pub fn decode(h: &[u8; V2_HEADER_LEN]) -> io::Result<Self> {
		let invalid = |msg: String| io::Error::new(io::ErrorKind::InvalidData, msg);

		if !Self::is_v2(h) {
			return Err(invalid("not a v2 trace: bad magic".to_string()));
		}

		if h[9] != V2_VERSION {
			return Err(invalid(format!("unsupported trace version {}", h[9])));
		}

		let header_len = u16::from_le_bytes([h[10], h[11]]) as usize;

		if header_len != V2_HEADER_LEN {
			return Err(invalid(format!("unexpected v2 header length {header_len}")));
		}

		let u64_at = |at: usize| u64::from_le_bytes(h[at..at + 8].try_into().unwrap());

		Ok(V2Header {
			records: u64_at(16),
			first_ts: u64_at(24),
			last_ts: u64_at(32),
			key_bytes: u64_at(40),
			body_bytes: u64_at(48),
		})
	}
}

impl Access {
	/// Builds an access from one v2 record: its fixed part and its key bytes.
	pub fn from_v2(fixed: &[u8; V2_FIXED_LEN], key: Vec<u8>) -> io::Result<Self> {
		let timestamp = u64::from_le_bytes(fixed[0..8].try_into().unwrap());
		let command = Command::from_byte(fixed[8])?;
		let value_size = u32::from_le_bytes(fixed[10..14].try_into().unwrap());
		let ttl = u32::from_le_bytes(fixed[14..18].try_into().unwrap());

		// The converter only writes printable-ASCII keys, so this never fails
		// on a good trace; a failure means a corrupt or misaligned record.
		let key = String::from_utf8(key).map_err(|_| io::Error::new(
			io::ErrorKind::InvalidData,
			"v2 record key is not UTF-8",
		))?;

		Ok(Access {
			timestamp,
			command,
			key,
			value: zero_value(value_size as usize),
			ttl: match ttl {
				0 => None,
				ttl => Some(ttl),
			},
		})
	}
}

impl Command {
	fn from_byte(byte: u8) -> io::Result<Self> {
		match byte {
			0 => Ok(Command::Get),
			1 => Ok(Command::Set),

			_ => Err(io::Error::new(
				io::ErrorKind::InvalidData,
				"Invalid command byte."
			)),
		}
	}

	fn as_byte(&self) -> u8 {
		match self {
			Command::Get => 0,
			Command::Set => 1,
		}
	}
}

#[cfg(test)]
mod layout_tests {
	use super::*;

	/// Pins the on-disk record layout.
	///
	/// `tools/trace_fill` rewrites these trace files using its own hard-coded
	/// copy of this layout. It is dependency-free on purpose, so that
	/// preparing a trace never rebuilds paper-cache and can run while a sweep
	/// is timing -- which means it cannot share this code and must be kept in
	/// step by hand. If this test needs changing, `Record::decode`/`encode`
	/// and `CHUNK` in that tool must change with it, or it will silently
	/// corrupt every trace it touches.
	#[test]
	fn the_record_layout_is_pinned_at_25_bytes() {
		assert_eq!(Access::chunk_size(), 25);

		let access = Access {
			timestamp: 0x0807_0605_0403_0201,
			command: Command::Set,
			key: 0x100F_0E0D_0C0B_0A09u64.to_string(),
			value: Cow::Owned(vec![0u8; 0x1234]),
			ttl: Some(0x1716_1514),
		};

		let mut buf = Vec::new();
		access.as_chunk(&mut buf).unwrap();

		assert_eq!(buf.len(), 25, "record grew or shrank");
		assert_eq!(&buf[0..8], &[1, 2, 3, 4, 5, 6, 7, 8], "timestamp u64 LE");
		assert_eq!(buf[8], 1, "command byte, SET == 1");
		assert_eq!(&buf[9..17], &[9, 10, 11, 12, 13, 14, 15, 16], "key u64 LE");
		assert_eq!(&buf[17..21], &[0x34, 0x12, 0, 0], "value_size u32 LE");
		assert_eq!(&buf[21..25], &[0x14, 0x15, 0x16, 0x17], "ttl u32 LE");
	}

	#[test]
	fn a_record_survives_a_round_trip() {
		let access = Access {
			timestamp: 12345,
			command: Command::Get,
			key: 0xDEAD_BEEF_1234_5678u64.to_string(),
			value: Cow::Owned(vec![0u8; 4096]),
			ttl: Some(900),
		};

		let mut buf = Vec::new();
		access.as_chunk(&mut buf).unwrap();
		let back = Access::from_chunk(&buf).unwrap();

		assert_eq!(back.timestamp, access.timestamp);
		assert!(back.command == Command::Get);
		assert_eq!(back.key, access.key);
		assert_eq!(back.value.len(), access.value.len());
		assert_eq!(back.ttl, access.ttl);
	}

	/// `ttl == 0` on disk is the "no TTL" sentinel, not a zero-second TTL.
	/// Every GET record in the Twitter traces carries 0 here, which is why
	/// `tools/trace_fill` has to source a filled GET's TTL from a SET.
	#[test]
	fn a_zero_ttl_decodes_as_none() {
		let mut buf = vec![0u8; 25];
		buf[8] = 0;

		assert_eq!(Access::from_chunk(&buf).unwrap().ttl, None);

		buf[21..25].copy_from_slice(&300u32.to_le_bytes());

		assert_eq!(Access::from_chunk(&buf).unwrap().ttl, Some(300));
	}
}

/// The shared zero buffer is a performance change that must be a semantic
/// no-op: a decoded value has to have exactly the length the record asked
/// for and contain exactly the bytes the old `[0u8].repeat(n)` produced.
#[cfg(test)]
mod shared_value_tests {
	use super::*;

	fn chunk(value_size: u32) -> Vec<u8> {
		let mut buf = vec![0u8; 25];
		buf[8] = 0; // GET
		buf[17..21].copy_from_slice(&value_size.to_le_bytes());
		buf
	}

	/// The exact bytes the old code produced, for every size class that
	/// matters: empty, tiny, a page, the corpus mean, and the largest value
	/// observed in the corpus (32,767 B).
	#[test]
	fn a_decoded_value_is_byte_identical_to_a_fresh_allocation() {
		for n in [0u32, 1, 64, 4096, 16_439, 32_767] {
			let value = Access::from_chunk(&chunk(n)).unwrap().value;

			assert_eq!(value.len(), n as usize, "wrong length for {n}");
			assert_eq!(&*value, &[0u8].repeat(n as usize)[..], "wrong bytes for {n}");
		}
	}

	/// The point of the change: nothing in the corpus' size range allocates.
	#[test]
	fn a_corpus_sized_value_borrows_rather_than_allocating() {
		for n in [0u32, 16_439, 32_767, (1 << 20) as u32] {
			assert!(
				matches!(Access::from_chunk(&chunk(n)).unwrap().value, Cow::Borrowed(_)),
				"{n} B should have come from the shared buffer",
			);
		}
	}

	/// ...and correctness does not depend on that, so a value past the end of
	/// the shared buffer still decodes correctly, by allocating.
	#[test]
	fn an_oversized_value_falls_back_to_an_owned_allocation() {
		let n = (1 << 20) + 1;
		let value = Access::from_chunk(&chunk(n as u32)).unwrap().value;

		assert!(matches!(value, Cow::Owned(_)), "should not have borrowed");
		assert_eq!(value.len(), n);
		assert!(value.iter().all(|&b| b == 0));
	}
}

/// The v2 record and header decoding, against bytes laid out by hand exactly
/// as `tools-twitter2paper` writes them.
#[cfg(test)]
mod v2_tests {
	use super::*;

	fn header(records: u64, first: u64, last: u64, key_bytes: u64, body: u64) -> [u8; V2_HEADER_LEN] {
		let mut h = [0u8; V2_HEADER_LEN];
		h[0..8].copy_from_slice(V2_MAGIC);
		h[8] = V2_NOT_A_RECORD;
		h[9] = V2_VERSION;
		h[10..12].copy_from_slice(&(V2_HEADER_LEN as u16).to_le_bytes());
		h[16..24].copy_from_slice(&records.to_le_bytes());
		h[24..32].copy_from_slice(&first.to_le_bytes());
		h[32..40].copy_from_slice(&last.to_le_bytes());
		h[40..48].copy_from_slice(&key_bytes.to_le_bytes());
		h[48..56].copy_from_slice(&body.to_le_bytes());
		h
	}

	#[test]
	fn a_header_decodes_field_by_field() {
		let h = V2Header::decode(&header(3, 1000, 5000, 42, 96)).unwrap();

		assert_eq!((h.records, h.first_ts, h.last_ts, h.key_bytes, h.body_bytes), (3, 1000, 5000, 42, 96));
	}

	#[test]
	fn a_v1_record_is_not_mistaken_for_a_v2_header() {
		let mut v1 = vec![0u8; 25];
		v1[0..8].copy_from_slice(V2_MAGIC); // even a timestamp that spells the magic...
		v1[8] = 1; // ...is a v1 record, because byte 8 is a valid command

		assert!(!V2Header::is_v2(&v1));
		assert!(V2Header::is_v2(&header(0, 0, 0, 0, 0)));
	}

	#[test]
	fn a_wrong_version_is_rejected() {
		let mut h = header(0, 0, 0, 0, 0);
		h[9] = 3;

		assert!(V2Header::decode(&h).is_err());
	}

	#[test]
	fn a_record_carries_its_real_key_bytes() {
		let key = b"Y~S288lhSR8~88Syh688S6C28UUR6U6~hSh6hhylh~l"; // 43 B, cluster19's second row
		let mut fixed = [0u8; V2_FIXED_LEN];
		fixed[0..8].copy_from_slice(&1234u64.to_le_bytes());
		fixed[8] = 0;
		fixed[9] = key.len() as u8;
		fixed[10..14].copy_from_slice(&85u32.to_le_bytes());
		fixed[14..18].copy_from_slice(&27_397u32.to_le_bytes());

		let access = Access::from_v2(&fixed, key.to_vec()).unwrap();

		assert_eq!(access.timestamp, 1234);
		assert!(access.command == Command::Get);
		assert_eq!(access.key.as_bytes(), key);
		assert_eq!(access.key.len(), 43, "the key keeps its real length");
		assert_eq!(access.value.len(), 85);
		assert_eq!(access.ttl, Some(27_397));
	}

	#[test]
	fn a_bad_command_byte_or_non_utf8_key_is_an_error() {
		let mut fixed = [0u8; V2_FIXED_LEN];
		fixed[8] = V2_NOT_A_RECORD;
		assert!(Access::from_v2(&fixed, b"k".to_vec()).is_err());

		fixed[8] = 0;
		assert!(Access::from_v2(&fixed, vec![0xFF, 0xFE]).is_err());
	}
}
