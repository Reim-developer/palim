use memmap2::Mmap;
#[cfg(unix)]
use memmap2::UncheckedAdvice;

/// A byte source backing a piece table: owned memory or a
/// read-only file mapping. Implementations differ only in how
/// resident pages are treated after a scan; reads are slices
/// either way.
pub trait ByteSource {
    /// The source bytes.
    fn as_slice(&self) -> &[u8];

    /// Drops resident pages for `start..start + length` when
    /// the source is a large file mapping, so a full-document
    /// scan does not leave the file resident. A no-op for
    /// owned buffers, small files, and platforms without
    /// madvise. Dropped pages re-fault from the file.
    fn release_range(&self, start: usize, length: usize) {
        let _ = (start, length);
    }
}

impl ByteSource for Vec<u8> {
    fn as_slice(&self) -> &[u8] {
        self
    }
}

/// Mapped originals at least this large release their resident
/// pages after a full-document scan. Faulting a 256 MiB log in
/// to count its lines must not leave 256 MiB resident; pages
/// re-fault from the file on demand for the visible window.
#[cfg(unix)]
const RELEASE_PAGES_BYTES: usize = 16 * 1024 * 1024;

impl ByteSource for Mmap {
    fn as_slice(&self) -> &[u8] {
        self
    }

    fn release_range(&self, start: usize, length: usize) {
        #[cfg(unix)]
        if self.len() >= RELEASE_PAGES_BYTES && start < self.len() {
            let length = length.min(self.len() - start);
            // SAFETY: the mapping is file-backed and read-only,
            // so dropped pages re-fault with the file content;
            // the anonymous-mapping zeroing hazard that makes
            // DontNeed unchecked does not apply.
            let _ =
                unsafe { self.unchecked_advise_range(UncheckedAdvice::DontNeed, start, length) };
        }
        #[cfg(not(unix))]
        let _ = (start, length);
    }
}

/// The original content of a piece table, held once and never
/// copied on edit.
pub enum Original {
    /// Bytes owned by the process (untitled, transcoded, or
    /// empty documents).
    Owned(Vec<u8>),
    /// A read-only mapping of the file on disk.
    Mapped(Mmap),
}

impl ByteSource for Original {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes.as_slice(),
            Self::Mapped(map) => map.as_slice(),
        }
    }

    fn release_range(&self, start: usize, length: usize) {
        if let Self::Mapped(map) = self {
            map.release_range(start, length);
        }
    }
}
