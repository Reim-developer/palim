//! Text encoding detection, decoding, and encoding.
//!
//! The document model is always UTF-8. A file in another encoding is
//! transcoded to UTF-8 when opened and encoded back on save, so edits,
//! the journal, and undo never deal with legacy byte layouts. A plain
//! UTF-8 file keeps the zero-copy memory-mapped path.
//!
//! Detection is honest about its strength: a byte order mark is
//! certain, a sample that is valid UTF-8 is almost certainly UTF-8,
//! and anything else is a heuristic guess the user can override with
//! reopen-with-encoding. The source of the decision is reported
//! alongside the encoding so the interface never presents a guess as
//! a fact.

use unicode_normalization::UnicodeNormalization;

use crate::error::{Error, Result};

/// Encodings Palim can open and save.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextEncoding {
    /// UTF-8 without a byte order mark.
    Utf8,
    /// UTF-8 with a byte order mark, preserved on save.
    Utf8Bom,
    /// UTF-16 little-endian, saved with a byte order mark.
    Utf16Le,
    /// UTF-16 big-endian, saved with a byte order mark.
    Utf16Be,
    /// UTF-32 little-endian, saved with a byte order mark.
    Utf32Le,
    /// UTF-32 big-endian, saved with a byte order mark.
    Utf32Be,
    /// Windows-1252 (the WHATWG superset of ISO-8859-1).
    Windows1252,
    /// Windows-1258, the legacy Vietnamese encoding.
    Windows1258,
    /// `Shift_JIS`.
    ShiftJis,
    /// GBK (simplified Chinese).
    Gbk,
    /// Big5 (traditional Chinese).
    Big5,
    /// EUC-KR (Korean).
    EucKr,
}

impl TextEncoding {
    /// Every supported encoding, in menu order.
    pub const ALL: [Self; 12] = [
        Self::Utf8,
        Self::Utf8Bom,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Utf32Le,
        Self::Utf32Be,
        Self::Windows1252,
        Self::Windows1258,
        Self::ShiftJis,
        Self::Gbk,
        Self::Big5,
        Self::EucKr,
    ];

    /// Display label, also the stable identifier used by frontends.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Utf32Le => "UTF-32 LE",
            Self::Utf32Be => "UTF-32 BE",
            Self::Windows1252 => "Windows-1252",
            Self::Windows1258 => "Windows-1258",
            Self::ShiftJis => "Shift_JIS",
            Self::Gbk => "GBK",
            Self::Big5 => "Big5",
            Self::EucKr => "EUC-KR",
        }
    }

    /// Parses a label produced by [`TextEncoding::label`].
    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|enc| enc.label() == label)
    }

    /// Whether files in this encoding can stay on the zero-copy
    /// memory-mapped path (plain UTF-8 only; a BOM must be stripped).
    #[must_use]
    pub const fn is_plain_utf8(self) -> bool {
        matches!(self, Self::Utf8)
    }

    fn legacy(self) -> Option<&'static encoding_rs::Encoding> {
        match self {
            Self::Windows1252 => Some(encoding_rs::WINDOWS_1252),
            Self::Windows1258 => Some(encoding_rs::WINDOWS_1258),
            Self::ShiftJis => Some(encoding_rs::SHIFT_JIS),
            Self::Gbk => Some(encoding_rs::GBK),
            Self::Big5 => Some(encoding_rs::BIG5),
            Self::EucKr => Some(encoding_rs::EUC_KR),
            _ => None,
        }
    }

    /// Decodes `bytes` to UTF-8 text. A leading byte order mark
    /// matching this encoding is stripped. Invalid sequences become
    /// U+FFFD and are reported through the returned flag rather than
    /// failing, matching how editors open damaged files; the flag
    /// lets the caller warn instead of silently losing bytes.
    #[must_use]
    pub fn decode(self, bytes: &[u8]) -> (String, bool) {
        match self {
            Self::Utf8 | Self::Utf8Bom => {
                let body = strip_bom(bytes, &[0xef, 0xbb, 0xbf]);
                std::str::from_utf8(body).map_or_else(
                    |_| (String::from_utf8_lossy(body).into_owned(), true),
                    |text| (text.to_owned(), false),
                )
            }
            Self::Utf16Le => decode_utf16(strip_bom(bytes, &[0xff, 0xfe]), true),
            Self::Utf16Be => decode_utf16(strip_bom(bytes, &[0xfe, 0xff]), false),
            Self::Utf32Le => decode_utf32(strip_bom(bytes, &[0xff, 0xfe, 0, 0]), true),
            Self::Utf32Be => decode_utf32(strip_bom(bytes, &[0, 0, 0xfe, 0xff]), false),
            _ => {
                let Some(encoding) = self.legacy() else {
                    return (String::new(), true);
                };
                let (text, _, had_errors) = encoding.decode(bytes);
                // Legacy Vietnamese stores combining marks; compose
                // to the precomposed form modern text uses.
                (text.nfc().collect(), had_errors)
            }
        }
    }

    /// Encodes UTF-8 `text` into this encoding, including the byte
    /// order mark where the encoding carries one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unmappable`] if the text contains characters
    /// the encoding cannot represent. Saving never substitutes
    /// placeholder bytes silently.
    pub fn encode(self, text: &str) -> Result<Vec<u8>> {
        match self {
            Self::Utf8 => Ok(text.as_bytes().to_vec()),
            Self::Utf8Bom => {
                let mut out = vec![0xef, 0xbb, 0xbf];
                out.extend_from_slice(text.as_bytes());
                Ok(out)
            }
            Self::Utf16Le => Ok(encode_utf16(text, true)),
            Self::Utf16Be => Ok(encode_utf16(text, false)),
            Self::Utf32Le => Ok(encode_utf32(text, true)),
            Self::Utf32Be => Ok(encode_utf32(text, false)),
            Self::Windows1252 | Self::Windows1258 => {
                // Decompose precomposed characters (Vietnamese tone
                // letters) into the combining sequences legacy
                // encodings actually store, then map through the
                // reverse decode table. The WHATWG encoder in
                // encoding_rs drops those combining marks, which
                // would make legacy Vietnamese uneditable.
                let decomposed: String = text.nfd().collect();
                encode_single_byte(self, &decomposed)
            }
            _ => {
                let Some(encoding) = self.legacy() else {
                    return Err(Error::Unmappable {
                        encoding: self.label(),
                    });
                };
                let decomposed: String = text.nfd().collect();
                let (bytes, _, had_errors) = encoding.encode(&decomposed);
                if had_errors {
                    return Err(Error::Unmappable {
                        encoding: self.label(),
                    });
                }
                Ok(bytes.into_owned())
            }
        }
    }
}

/// Encodes through the reverse of the decode table, so every byte
/// that decodes to a character encodes back to that byte.
fn encode_single_byte(encoding: TextEncoding, text: &str) -> Result<Vec<u8>> {
    let Some(legacy) = encoding.legacy() else {
        return Err(Error::Unmappable {
            encoding: encoding.label(),
        });
    };
    let mut table = std::collections::HashMap::new();
    for byte in 0..=u8::MAX {
        let input = [byte];
        let (decoded, _, had_errors) = legacy.decode(&input);
        if !had_errors {
            let mut chars = decoded.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                table.entry(ch).or_insert(byte);
            }
        }
    }
    // The input is decomposed, but legacy encodings compose the
    // vowel modifier (circumflex, breve, horn) into one byte and
    // store only the tone as a combining mark. Recompose greedily:
    // a base plus modifier that exists as one byte wins over the
    // separate parts.
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut index = 0;
    while index < chars.len() {
        // Canonical decomposition orders tone marks before vowel
        // modifiers (e + dot-below + circumflex), but the legacy
        // byte composes base + modifier. Look through the mark run
        // for a modifier that composes, emit it first, then the
        // remaining marks.
        if chars[index].is_alphabetic() {
            let mut end = index + 1;
            while end < chars.len() && ('\u{300}'..='\u{36f}').contains(&chars[end]) {
                end += 1;
            }
            if end > index + 1 {
                let modifier = (index + 1..end).find(|&at| {
                    let pair: String = [chars[index], chars[at]].iter().collect();
                    let composed: Vec<char> = pair.nfc().collect();
                    composed.len() == 1 && table.contains_key(&composed[0])
                });
                if let Some(at) = modifier {
                    let pair: String = [chars[index], chars[at]].iter().collect();
                    let composed: Vec<char> = pair.nfc().collect();
                    out.push(table[&composed[0]]);
                    let mut failed = false;
                    for (offset, mark) in chars[index + 1..end].iter().enumerate() {
                        if index + 1 + offset == at {
                            continue;
                        }
                        if let Some(byte) = table.get(mark) {
                            out.push(*byte);
                        } else {
                            failed = true;
                        }
                    }
                    if failed {
                        return Err(Error::Unmappable {
                            encoding: encoding.label(),
                        });
                    }
                    index = end;
                    continue;
                }
            }
        }
        if index + 1 < chars.len() {
            let pair: String = chars[index..index + 2].iter().collect();
            let composed: Vec<char> = pair.nfc().collect();
            if composed.len() == 1 {
                if let Some(byte) = table.get(&composed[0]) {
                    out.push(*byte);
                    index += 2;
                    continue;
                }
            }
        }
        if let Some(byte) = table.get(&chars[index]) {
            out.push(*byte);
            index += 1;
        } else {
            return Err(Error::Unmappable {
                encoding: encoding.label(),
            });
        }
    }
    Ok(out)
}

fn strip_bom<'a>(bytes: &'a [u8], bom: &[u8]) -> &'a [u8] {
    bytes.strip_prefix(bom).unwrap_or(bytes)
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> (String, bool) {
    let mut had_errors = !bytes.len().is_multiple_of(2);
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    let mut text = String::with_capacity(units.len());
    for unit in char::decode_utf16(units) {
        if let Ok(ch) = unit {
            text.push(ch);
        } else {
            had_errors = true;
            text.push('\u{fffd}');
        }
    }
    (text, had_errors)
}

fn decode_utf32(bytes: &[u8], little_endian: bool) -> (String, bool) {
    let mut had_errors = !bytes.len().is_multiple_of(4);
    let mut text = String::with_capacity(bytes.len() / 4);
    for chunk in bytes.as_chunks::<4>().0 {
        let value = if little_endian {
            u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        } else {
            u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        };
        if let Some(ch) = char::from_u32(value) {
            text.push(ch);
        } else {
            had_errors = true;
            text.push('\u{fffd}');
        }
    }
    (text, had_errors)
}

fn encode_utf16(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = if little_endian {
        vec![0xff, 0xfe]
    } else {
        vec![0xfe, 0xff]
    };
    for unit in text.encode_utf16() {
        out.extend_from_slice(&if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        });
    }
    out
}

fn encode_utf32(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = if little_endian {
        vec![0xff, 0xfe, 0, 0]
    } else {
        vec![0, 0, 0xfe, 0xff]
    };
    for ch in text.chars() {
        let value = ch as u32;
        out.extend_from_slice(&if little_endian {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        });
    }
    out
}

/// How an encoding decision was reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Detection {
    /// A byte order mark named the encoding.
    ByteOrderMark,
    /// The sampled bytes are valid UTF-8.
    ValidUtf8,
    /// A heuristic guess; the user may need to override it.
    Heuristic,
    /// The user chose this encoding explicitly.
    UserSpecified,
}

impl Detection {
    /// Short label for status tooltips.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ByteOrderMark => "byte order mark",
            Self::ValidUtf8 => "valid UTF-8",
            Self::Heuristic => "detected, may be wrong",
            Self::UserSpecified => "chosen by user",
        }
    }
}

/// Detects the encoding of a byte sample (the head of a file is
/// enough; callers pass at most a few hundred kilobytes).
#[must_use]
pub fn detect(sample: &[u8]) -> (TextEncoding, Detection) {
    // UTF-32 BOMs share a prefix with UTF-16 LE, so test them first.
    if sample.starts_with(&[0xff, 0xfe, 0, 0]) {
        return (TextEncoding::Utf32Le, Detection::ByteOrderMark);
    }
    if sample.starts_with(&[0, 0, 0xfe, 0xff]) {
        return (TextEncoding::Utf32Be, Detection::ByteOrderMark);
    }
    if sample.starts_with(&[0xef, 0xbb, 0xbf]) {
        return (TextEncoding::Utf8Bom, Detection::ByteOrderMark);
    }
    if sample.starts_with(&[0xff, 0xfe]) {
        return (TextEncoding::Utf16Le, Detection::ByteOrderMark);
    }
    if sample.starts_with(&[0xfe, 0xff]) {
        return (TextEncoding::Utf16Be, Detection::ByteOrderMark);
    }
    if sample.is_empty() {
        return (TextEncoding::Utf8, Detection::ValidUtf8);
    }
    // NUL patterns: UTF-16/32 text without a BOM is mostly ASCII,
    // so one byte of each unit is zero. Check before UTF-8 validity,
    // because NUL is itself valid UTF-8.
    if let Some(encoding) = nul_pattern(sample) {
        return (encoding, Detection::Heuristic);
    }
    if utf8_sample_valid(sample) {
        return (TextEncoding::Utf8, Detection::ValidUtf8);
    }
    // Not UTF-8 and no BOM: a legacy single-byte encoding is the
    // safest editable fallback. Windows-1252 decodes every byte, so
    // nothing is lost; the user can reopen as Windows-1258 or a CJK
    // encoding when the guess is wrong.
    (TextEncoding::Windows1252, Detection::Heuristic)
}

fn nul_pattern(sample: &[u8]) -> Option<TextEncoding> {
    /* UTF-32 first: its pattern also matches UTF-16 on one side. */
    let quads = sample.len() / 4;
    if quads >= 8 {
        let le = (0..quads)
            .filter(|i| {
                sample[i * 4] != 0
                    && sample[i * 4 + 1] == 0
                    && sample[i * 4 + 2] == 0
                    && sample[i * 4 + 3] == 0
            })
            .count();
        let be = (0..quads)
            .filter(|i| {
                sample[i * 4] == 0
                    && sample[i * 4 + 1] == 0
                    && sample[i * 4 + 2] == 0
                    && sample[i * 4 + 3] != 0
            })
            .count();
        if le * 2 > quads {
            return Some(TextEncoding::Utf32Le);
        }
        if be * 2 > quads {
            return Some(TextEncoding::Utf32Be);
        }
    }
    let pairs = sample.len() / 2;
    if pairs < 8 {
        return None;
    }
    let even_zeros = (0..pairs).filter(|i| sample[i * 2] == 0).count();
    let odd_zeros = (0..pairs).filter(|i| sample[i * 2 + 1] == 0).count();
    // ASCII-heavy UTF-16: roughly half the units have a zero byte on
    // one side and almost none on the other.
    if odd_zeros * 2 > pairs && even_zeros * 8 < pairs {
        return Some(TextEncoding::Utf16Le);
    }
    if even_zeros * 2 > pairs && odd_zeros * 8 < pairs {
        return Some(TextEncoding::Utf16Be);
    }
    None
}

/// Whether the sample is valid UTF-8, tolerating a multi-byte
/// character cut off at the sample boundary.
const fn utf8_sample_valid(sample: &[u8]) -> bool {
    match std::str::from_utf8(sample) {
        Ok(_) => true,
        Err(error) => {
            // Valid up to an incomplete final character.
            error.error_len().is_none() && error.valid_up_to() > 0
        }
    }
}

/// Line ending style of a document.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineEnding {
    /// Unix `\n`.
    Lf,
    /// Windows `\r\n`.
    CrLf,
}

impl LineEnding {
    /// Display label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
        }
    }

    /// Parses a label produced by [`LineEnding::label`].
    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "LF" => Some(Self::Lf),
            "CRLF" => Some(Self::CrLf),
            _ => None,
        }
    }

    /// Detects the dominant line ending in decoded text. Text with
    /// no newline defaults to LF.
    #[must_use]
    pub fn detect(text: &str) -> Self {
        let crlf = text.matches("\r\n").count();
        let lf = text.matches('\n').count() - crlf;
        if crlf > lf {
            Self::CrLf
        } else {
            Self::Lf
        }
    }

    /// Rewrites every line ending in `text` to this style. Mixed
    /// endings are normalized; a lone `\r` is left alone.
    #[must_use]
    pub fn apply(self, text: &str) -> String {
        let normalized = text.replace("\r\n", "\n");
        match self {
            Self::Lf => normalized,
            Self::CrLf => normalized.replace('\n', "\r\n"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_byte_order_marks() {
        assert_eq!(detect(&[0xef, 0xbb, 0xbf, b'a']).0, TextEncoding::Utf8Bom);
        assert_eq!(detect(&[0xff, 0xfe, b'a', 0]).0, TextEncoding::Utf16Le);
        assert_eq!(detect(&[0xfe, 0xff, 0, b'a']).0, TextEncoding::Utf16Be);
        assert_eq!(
            detect(&[0xff, 0xfe, 0, 0, b'a', 0, 0, 0]).0,
            TextEncoding::Utf32Le
        );
        assert_eq!(
            detect(&[0, 0, 0xfe, 0xff, 0, 0, 0, b'a']).0,
            TextEncoding::Utf32Be
        );
    }

    #[test]
    fn detects_utf8_and_legacy_fallback() {
        assert_eq!(detect("xin chào".as_bytes()).0, TextEncoding::Utf8);
        // 0xe9 alone is not valid UTF-8.
        let (encoding, source) = detect(b"caf\xe9 ferm\xe9, tr\xe8s bien");
        assert_eq!(encoding, TextEncoding::Windows1252);
        assert_eq!(source, Detection::Heuristic);
    }

    #[test]
    fn detects_utf16_without_bom() {
        let bytes: Vec<u8> = "hello world, this is a longer line"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(detect(&bytes).0, TextEncoding::Utf16Le);
    }

    #[test]
    fn utf16_round_trip() {
        let bytes = TextEncoding::Utf16Le.encode("chào 🎉").unwrap();
        assert!(bytes.starts_with(&[0xff, 0xfe]));
        let (text, errors) = TextEncoding::Utf16Le.decode(&bytes);
        assert_eq!(text, "chào 🎉");
        assert!(!errors);
    }

    #[test]
    fn windows1258_vietnamese_round_trip() {
        let bytes = TextEncoding::Windows1258.encode("tiếng Việt").unwrap();
        let (text, errors) = TextEncoding::Windows1258.decode(&bytes);
        assert_eq!(text, "tiếng Việt");
        assert!(!errors);
    }

    #[test]
    fn unmappable_characters_error_instead_of_substituting() {
        assert!(TextEncoding::Windows1252.encode("emoji 🎉").is_err());
    }

    #[test]
    fn line_endings_detect_and_apply() {
        assert_eq!(LineEnding::detect("a\r\nb\r\nc\n"), LineEnding::CrLf);
        assert_eq!(LineEnding::detect("a\nb\nc\r\n"), LineEnding::Lf);
        assert_eq!(LineEnding::CrLf.apply("a\nb\r\nc"), "a\r\nb\r\nc");
        assert_eq!(LineEnding::Lf.apply("a\r\nb\nc"), "a\nb\nc");
    }
}
