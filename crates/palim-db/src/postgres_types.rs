//! PostgreSQL value conversion into bounded cells.
//!
//! Common scalar types decode into their cell kinds. A type
//! Palim cannot decode faithfully is an error naming the
//! column and type, with the remedy in the message: cast it
//! to text in the query. Showing a placeholder would be
//! fake information, and lossy conversion would hide data.

use postgres::types::Type;
use postgres::Row;

use crate::{Cell, DbError, Result, MAX_CELL_BYTES};

/// Converts one column of one row into a cell.
pub fn cell(row: &Row, index: usize) -> Result<Cell> {
    let column = &row.columns()[index];
    let ty = column.type_();
    let cell = match *ty {
        Type::BOOL => opt::<bool>(row, index)?.map(|value| Cell::text_preview(value.to_string())),
        Type::INT2 => opt::<i16>(row, index)?.map(|value| Cell::Integer {
            value: i64::from(value),
        }),
        Type::INT4 => opt::<i32>(row, index)?.map(|value| Cell::Integer {
            value: i64::from(value),
        }),
        Type::INT8 => opt::<i64>(row, index)?.map(|value| Cell::Integer { value }),
        Type::FLOAT4 => opt::<f32>(row, index)?.map(|value| Cell::real_or_text(f64::from(value))),
        Type::FLOAT8 => opt::<f64>(row, index)?.map(Cell::real_or_text),
        /* Text, bytea, and JSON preview from a bounded
         * head of the wire bytes: materializing a 1 GiB
         * value to show an 8 KiB preview is the allocation
         * the preview cap exists to prevent. The row itself
         * is the client's, but no second whole copy is made
         * here. */
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
            opt::<PreviewBytes>(row, index)?
                .map(|preview| Cell::text_preview_head(&preview.head, preview.total))
        }
        Type::BYTEA => opt::<PreviewBytes>(row, index)?
            .map(|preview| Cell::blob_preview_head(&preview.head, preview.total)),
        Type::UUID => {
            opt::<uuid::Uuid>(row, index)?.map(|value| Cell::text_preview(value.to_string()))
        }
        Type::JSON => opt::<PreviewBytes>(row, index)?
            .map(|preview| Cell::text_preview_head(&preview.head, preview.total)),
        /* JSONB wire form is a version byte then JSON text. */
        Type::JSONB => opt::<PreviewBytes>(row, index)?.map(|preview| {
            let head = preview.head.get(1..).unwrap_or_default();
            Cell::text_preview_head(head, preview.total.saturating_sub(1))
        }),
        Type::DATE => {
            opt::<chrono::NaiveDate>(row, index)?.map(|value| Cell::text_preview(value.to_string()))
        }
        Type::TIME => {
            opt::<chrono::NaiveTime>(row, index)?.map(|value| Cell::text_preview(value.to_string()))
        }
        Type::TIMESTAMP => opt::<chrono::NaiveDateTime>(row, index)?
            .map(|value| Cell::text_preview(value.to_string())),
        Type::TIMESTAMPTZ => opt::<chrono::DateTime<chrono::Utc>>(row, index)?
            .map(|value| Cell::text_preview(value.to_rfc3339())),
        Type::NUMERIC => numeric_cell(row, index)?,
        _ => {
            return Err(DbError::Server(format!(
                "column {:?} has type {}, which Palim cannot display; cast it to text in the query",
                column.name(),
                ty.name()
            )))
        }
    };
    Ok(cell.unwrap_or(Cell::Null))
}

fn opt<T>(row: &Row, index: usize) -> Result<Option<T>>
where
    T: for<'a> postgres::types::FromSql<'a>,
{
    row.try_get::<_, Option<T>>(index)
        .map_err(|error| DbError::Server(error.to_string()))
}

/// A bounded head of one wire value plus its true length.
/// `FromSql` receives the raw bytes by reference, so only
/// the head is copied out.
struct PreviewBytes {
    head: Vec<u8>,
    total: usize,
}

impl<'a> postgres::types::FromSql<'a> for PreviewBytes {
    fn from_sql(
        _ty: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self {
            head: raw[..raw.len().min(MAX_CELL_BYTES + 1)].to_vec(),
            total: raw.len(),
        })
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

/// `numeric` has no client feature in this build, so its
/// documented binary form is decoded directly: a header of
/// digit count, weight, sign, and display scale, then
/// base-10000 digits. The result is exact decimal text.
fn numeric_cell(row: &Row, index: usize) -> Result<Option<Cell>> {
    let Some(bytes) = opt::<NumericBytes>(row, index)? else {
        return Ok(None);
    };
    decode_numeric(&bytes.0)
        .map(Some)
        .ok_or_else(|| DbError::Server("server sent a malformed numeric value".to_owned()))
}

/// Raw bytes of a numeric value, accepted only for NUMERIC.
struct NumericBytes(Vec<u8>);

impl<'a> postgres::types::FromSql<'a> for NumericBytes {
    fn from_sql(
        _ty: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(Self(raw.to_vec()))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::NUMERIC
    }
}

/// Decodes the binary numeric form to exact decimal text,
/// as a bounded cell. The weight is capped by construction,
/// not by trust: a weight of 32767 means a 128 KiB integer
/// part, so the preview is built group by group only until
/// it fills and the true length is computed arithmetically.
/// NaN and the infinities display as their names; they are
/// values PostgreSQL stores, not malformed input.
fn decode_numeric(raw: &[u8]) -> Option<Cell> {
    use std::fmt::Write as _;
    if raw.len() < 8 || !raw.len().is_multiple_of(2) {
        return None;
    }
    let unsigned_at = |at: usize| u16::from_be_bytes([raw[at], raw[at + 1]]);
    let signed_at = |at: usize| i16::from_be_bytes([raw[at], raw[at + 1]]);
    let ndigits = usize::from(unsigned_at(0));
    let weight = i32::from(signed_at(2));
    let sign = unsigned_at(4);
    let dscale = usize::from(unsigned_at(6));
    if raw.len() != 8 + ndigits * 2 || ndigits > 4096 || dscale > 4096 {
        return None;
    }
    let negative = match sign {
        0x0000 => false,
        0x4000 => true,
        0xc000 => return Some(Cell::text_preview("NaN".to_owned())),
        0xd000 => return Some(Cell::text_preview("Infinity".to_owned())),
        0xf000 => return Some(Cell::text_preview("-Infinity".to_owned())),
        _ => return None,
    };
    let digit = |index: usize| -> u16 {
        if index < ndigits {
            unsigned_at(8 + index * 2)
        } else {
            0
        }
    };
    if (0..ndigits).any(|index| digit(index) >= 10_000) {
        return None;
    }
    let is_zero = (0..ndigits).all(|index| digit(index) == 0);
    /* True lengths, computed without building the text. */
    let integer_len = if is_zero || weight < 0 {
        1
    } else {
        let first = digit(0);
        let first_len = match first {
            0..=9 => 1,
            10..=99 => 2,
            100..=999 => 3,
            _ => 4,
        };
        usize::try_from(weight).ok()? * 4 + first_len
    };
    let sign_len = usize::from(negative && !is_zero);
    let total = sign_len + integer_len + if dscale > 0 { 1 + dscale } else { 0 };
    /* Preview: sign, then integer groups from the most
     * significant, then the point and fraction groups, each
     * only until the preview fills. */
    let mut preview = String::new();
    if sign_len == 1 {
        preview.push('-');
    }
    if is_zero || weight < 0 {
        preview.push('0');
    } else {
        let mut group = weight;
        while group >= 0 && preview.len() < MAX_CELL_BYTES {
            let index = usize::try_from(weight - group).ok()?;
            let value = digit(index);
            if group == weight {
                let _ = write!(preview, "{value}");
            } else {
                let _ = write!(preview, "{value:04}");
            }
            group -= 1;
        }
    }
    if dscale > 0 && preview.len() < MAX_CELL_BYTES {
        preview.push('.');
        let mut written = 0;
        let mut group = -1_i32;
        while written < dscale && preview.len() < MAX_CELL_BYTES {
            let index = usize::try_from(weight - group).ok()?;
            let value = digit(index);
            let mut text = String::new();
            let _ = write!(text, "{value:04}");
            let take = (dscale - written).min(text.len());
            preview.push_str(&text[..take]);
            written += take;
            group -= 1;
        }
    }
    preview.truncate(MAX_CELL_BYTES);
    Some(Cell::Text {
        truncated: total > preview.len(),
        bytes: total,
        value: preview,
    })
}

#[cfg(test)]
mod tests {
    use super::decode_numeric;
    use crate::Cell;

    fn decoded(raw: &[u8]) -> Option<String> {
        match decode_numeric(raw) {
            Some(Cell::Text { value, .. }) => Some(value),
            _ => None,
        }
    }

    fn numeric(ndigits: u16, weight: i16, sign: u16, dscale: u16, digits: &[u16]) -> Vec<u8> {
        let mut raw = Vec::new();
        raw.extend(ndigits.to_be_bytes());
        raw.extend(weight.to_be_bytes());
        raw.extend(sign.to_be_bytes());
        raw.extend(dscale.to_be_bytes());
        for digit in digits {
            raw.extend(digit.to_be_bytes());
        }
        raw
    }

    #[test]
    fn numeric_decodes_exactly() {
        /* 12345.678: groups 1 | 2345 | 6780, weight 1. */
        assert_eq!(
            decoded(&numeric(3, 1, 0, 3, &[1, 2345, 6780])).as_deref(),
            Some("12345.678")
        );
        /* 0.001: one group below the point. */
        assert_eq!(
            decoded(&numeric(1, -1, 0, 3, &[10])).as_deref(),
            Some("0.001")
        );
        /* Negative integer with display scale. */
        assert_eq!(
            decoded(&numeric(1, 0, 0x4000, 2, &[42])).as_deref(),
            Some("-42.00")
        );
        /* Zero, and a large integer part. */
        assert_eq!(decoded(&numeric(0, 0, 0, 0, &[])).as_deref(), Some("0"));
        assert_eq!(
            decoded(&numeric(2, 2, 0, 0, &[1, 0])).as_deref(),
            Some("100000000")
        );
    }

    #[test]
    fn malformed_numeric_is_refused() {
        assert_eq!(decoded(&[]), None);
        assert_eq!(decoded(&numeric(2, 0, 0, 0, &[1])), None);
        assert_eq!(
            decoded(&numeric(1, 0, 0xc000, 0, &[1])).as_deref(),
            Some("NaN")
        );
        assert_eq!(decoded(&numeric(1, 0, 0, 0, &[10_000])), None);
        assert_eq!(
            decoded(&numeric(0, 0, 0xd000, 0, &[])).as_deref(),
            Some("Infinity")
        );
        assert_eq!(
            decoded(&numeric(0, 0, 0xf000, 0, &[])).as_deref(),
            Some("-Infinity")
        );
    }

    #[test]
    fn huge_weight_previews_without_materializing() {
        /* Weight 32767: a 131068-digit integer part. The
         * cell carries an 8 KiB preview and the true length,
         * built without the whole string. */
        let cell = decode_numeric(&numeric(1, 32767, 0, 0, &[1])).unwrap();
        let Cell::Text {
            value,
            bytes,
            truncated,
        } = cell
        else {
            panic!("expected text cell");
        };
        assert!(truncated);
        assert_eq!(bytes, 32767 * 4 + 1);
        assert_eq!(value.len(), crate::MAX_CELL_BYTES);
        assert!(value.starts_with('1'));
    }
}

/// Binds caller parameters against the statement's declared
/// parameter types. A text parameter is interpreted in the
/// column's type -- `"12.30"` for a numeric, a UUID spelling
/// for a uuid -- because the panel collects values as text;
/// a value that does not parse in that type is refused
/// before anything is sent.
pub fn bind(
    types: &[Type],
    params: &[crate::Param],
) -> Result<Vec<Box<dyn postgres::types::ToSql + Sync>>> {
    if types.len() != params.len() {
        return Err(DbError::InvalidRequest(format!(
            "statement takes {} parameters, {} were supplied",
            types.len(),
            params.len()
        )));
    }
    let mut bound: Vec<Box<dyn postgres::types::ToSql + Sync>> = Vec::with_capacity(params.len());
    for (ty, param) in types.iter().zip(params) {
        bound.push(bind_one(ty, param)?);
    }
    Ok(bound)
}

fn bind_one(ty: &Type, param: &crate::Param) -> Result<Box<dyn postgres::types::ToSql + Sync>> {
    use crate::Param;
    let bad = |what: &str| {
        DbError::InvalidRequest(format!(
            "parameter value is not a valid {} ({what})",
            ty.name()
        ))
    };
    let text = match param {
        Param::Null => return Ok(Box::new(NullParam)),
        Param::Text { value } if value.len() <= crate::MAX_CELL_BYTES => Some(value.clone()),
        Param::Text { .. } => {
            return Err(DbError::InvalidRequest(format!(
                "text parameter exceeds {} bytes",
                crate::MAX_CELL_BYTES
            )))
        }
        _ => None,
    };
    let boxed: Box<dyn postgres::types::ToSql + Sync> = match *ty {
        Type::BOOL => {
            let value = match (param, &text) {
                (_, Some(text)) => text
                    .parse::<bool>()
                    .map_err(|_| bad("expected true or false"))?,
                (Param::Integer { value }, _) => *value != 0,
                _ => return Err(bad("expected true or false")),
            };
            Box::new(value)
        }
        Type::INT2 | Type::INT4 | Type::INT8 => bind_integer(ty, param, text.as_deref())?,
        Type::FLOAT4 | Type::FLOAT8 => bind_real(ty, param, text.as_deref())?,
        Type::NUMERIC => {
            let decimal = match (param, &text) {
                (_, Some(text)) => text.clone(),
                (Param::Integer { value }, _) => value.to_string(),
                (Param::Real { value }, _) if value.is_finite() => value.to_string(),
                _ => return Err(bad("expected a decimal number")),
            };
            Box::new(NumericParam(
                encode_numeric(&decimal).ok_or_else(|| bad("expected a decimal number"))?,
            ))
        }
        Type::UUID
        | Type::JSON
        | Type::JSONB
        | Type::DATE
        | Type::TIME
        | Type::TIMESTAMP
        | Type::TIMESTAMPTZ
        | Type::BYTEA => bind_text_typed(ty, text)?,
        _ => {
            /* Text-like and unknown types take the text form;
             * numbers are spelled out. The server validates
             * the value in its own type. */
            let value = match (param, text) {
                (_, Some(text)) => text,
                (Param::Integer { value }, _) => value.to_string(),
                (Param::Real { value }, _) if value.is_finite() => value.to_string(),
                _ => return Err(bad("expected text")),
            };
            Box::new(TextParam(value))
        }
    };
    Ok(boxed)
}

fn bind_text_typed(
    ty: &Type,
    text: Option<String>,
) -> Result<Box<dyn postgres::types::ToSql + Sync>> {
    let bad = |what: &str| {
        DbError::InvalidRequest(format!(
            "parameter value is not a valid {} ({what})",
            ty.name()
        ))
    };
    let Some(text) = text else {
        return Err(bad("expected text"));
    };
    Ok(match *ty {
        Type::UUID => Box::new(
            text.parse::<uuid::Uuid>()
                .map_err(|_| bad("expected a UUID"))?,
        ),
        Type::JSON | Type::JSONB => Box::new(
            serde_json::from_str::<serde_json::Value>(&text)
                .map_err(|_| bad("expected JSON text"))?,
        ),
        Type::DATE => Box::new(
            text.parse::<chrono::NaiveDate>()
                .map_err(|_| bad("expected a date"))?,
        ),
        Type::TIME => Box::new(
            text.parse::<chrono::NaiveTime>()
                .map_err(|_| bad("expected a time"))?,
        ),
        Type::TIMESTAMP => Box::new(
            text.parse::<chrono::NaiveDateTime>()
                .map_err(|_| bad("expected a timestamp"))?,
        ),
        Type::TIMESTAMPTZ => Box::new(
            text.parse::<chrono::DateTime<chrono::Utc>>()
                .map_err(|_| bad("expected a timestamp with time zone"))?,
        ),
        Type::BYTEA => Box::new(text.into_bytes()),
        _ => unreachable!("bind_text_typed called with a non-text type"),
    })
}

/// A NULL of whatever type the statement declares.
#[derive(Debug)]
struct NullParam;

impl postgres::types::ToSql for NullParam {
    fn to_sql(
        &self,
        _ty: &Type,
        _out: &mut bytes::BytesMut,
    ) -> std::result::Result<postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>>
    {
        Ok(postgres::types::IsNull::Yes)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    postgres::types::to_sql_checked!();
}

/// Text bytes offered for a text-like or unknown type. The
/// wire format for those types is the text itself.
#[derive(Debug)]
struct TextParam(String);

impl postgres::types::ToSql for TextParam {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut bytes::BytesMut,
    ) -> std::result::Result<postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>>
    {
        out.extend_from_slice(self.0.as_bytes());
        Ok(postgres::types::IsNull::No)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    postgres::types::to_sql_checked!();
}

/// Encoded binary numeric, accepted only for NUMERIC.
#[derive(Debug)]
struct NumericParam(Vec<u8>);

impl postgres::types::ToSql for NumericParam {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut bytes::BytesMut,
    ) -> std::result::Result<postgres::types::IsNull, Box<dyn std::error::Error + Sync + Send>>
    {
        out.extend_from_slice(&self.0);
        Ok(postgres::types::IsNull::No)
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::NUMERIC
    }

    postgres::types::to_sql_checked!();
}

/// Encodes a decimal string into the binary numeric form
/// [`decode_numeric`] reads. Plain decimal notation only;
/// exponent notation is refused rather than approximated.
fn encode_numeric(text: &str) -> Option<Vec<u8>> {
    let (negative, digits_text) = text.strip_prefix('-').map_or_else(
        || (false, text.strip_prefix('+').unwrap_or(text)),
        |rest| (true, rest),
    );
    let (integer, fraction) = match digits_text.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (digits_text, ""),
    };
    if (integer.is_empty() && fraction.is_empty())
        || !integer.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || integer.len() + fraction.len() > 4096
    {
        return None;
    }
    let dscale = fraction.len();
    /* Pad the integer part to a whole number of 4-digit
     * groups from the left and the fraction from the right,
     * then read groups most significant first. Leading and
     * trailing zero groups are dropped, adjusting weight. */
    let integer_padded = format!(
        "{}{}",
        "0".repeat((4 - integer.len() % 4) % 4),
        if integer.is_empty() { "0" } else { integer }
    );
    let fraction_padded = format!("{}{}", fraction, "0".repeat((4 - fraction.len() % 4) % 4));
    let mut groups: Vec<u16> = Vec::new();
    for chunk in integer_padded.as_bytes().chunks(4) {
        groups.push(std::str::from_utf8(chunk).ok()?.parse().ok()?);
    }
    let integer_groups = groups.len();
    for chunk in fraction_padded.as_bytes().chunks(4) {
        groups.push(std::str::from_utf8(chunk).ok()?.parse().ok()?);
    }
    let mut weight = i32::try_from(integer_groups).ok()? - 1;
    while groups.first() == Some(&0) && groups.len() > 1 {
        groups.remove(0);
        weight -= 1;
    }
    while groups.last() == Some(&0) && groups.len() > 1 {
        groups.pop();
    }
    if groups.iter().all(|group| *group == 0) {
        groups.clear();
        weight = 0;
    }
    let mut raw = Vec::with_capacity(8 + groups.len() * 2);
    raw.extend(u16::try_from(groups.len()).ok()?.to_be_bytes());
    raw.extend(i16::try_from(weight).ok()?.to_be_bytes());
    raw.extend(if negative { 0x4000_u16 } else { 0 }.to_be_bytes());
    raw.extend(u16::try_from(dscale).ok()?.to_be_bytes());
    for group in groups {
        raw.extend(group.to_be_bytes());
    }
    Some(raw)
}

fn bind_integer(
    ty: &Type,
    param: &crate::Param,
    text: Option<&str>,
) -> Result<Box<dyn postgres::types::ToSql + Sync>> {
    use crate::Param;
    let bad = |what: &str| {
        DbError::InvalidRequest(format!(
            "parameter value is not a valid {} ({what})",
            ty.name()
        ))
    };
    let value = match (param, text) {
        (Param::Integer { value }, _) => *value,
        (_, Some(text)) => text
            .parse::<i64>()
            .map_err(|_| bad("expected an integer"))?,
        _ => return Err(bad("expected an integer")),
    };
    Ok(match *ty {
        Type::INT2 => Box::new(i16::try_from(value).map_err(|_| bad("integer out of range"))?),
        Type::INT4 => Box::new(i32::try_from(value).map_err(|_| bad("integer out of range"))?),
        _ => Box::new(value),
    })
}

fn bind_real(
    ty: &Type,
    param: &crate::Param,
    text: Option<&str>,
) -> Result<Box<dyn postgres::types::ToSql + Sync>> {
    use crate::Param;
    let bad = |what: &str| {
        DbError::InvalidRequest(format!(
            "parameter value is not a valid {} ({what})",
            ty.name()
        ))
    };
    let value = match (param, text) {
        (Param::Real { value }, _) if value.is_finite() => *value,
        (Param::Integer { value }, _) => {
            #[allow(clippy::cast_precision_loss)]
            let value = *value as f64;
            value
        }
        (_, Some(text)) => text
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(|| bad("expected a finite number"))?,
        _ => return Err(bad("expected a finite number")),
    };
    Ok(if *ty == Type::FLOAT4 {
        #[allow(clippy::cast_possible_truncation)]
        Box::new(value as f32)
    } else {
        Box::new(value)
    })
}
