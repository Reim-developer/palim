//! PostgreSQL value conversion into bounded cells.
//!
//! Common scalar types decode into their cell kinds. A type
//! Palim cannot decode faithfully is an error naming the
//! column and type, with the remedy in the message: cast it
//! to text in the query. Showing a placeholder would be
//! fake information, and lossy conversion would hide data.

use postgres::types::Type;
use postgres::Row;

use crate::{Cell, DbError, Result};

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
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
            opt::<String>(row, index)?.map(Cell::text_preview)
        }
        Type::BYTEA => opt::<Vec<u8>>(row, index)?.map(|bytes| Cell::blob_preview(&bytes)),
        Type::UUID => {
            opt::<uuid::Uuid>(row, index)?.map(|value| Cell::text_preview(value.to_string()))
        }
        Type::JSON | Type::JSONB => {
            opt::<serde_json::Value>(row, index)?.map(|value| Cell::text_preview(value.to_string()))
        }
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

/// `numeric` has no client feature in this build, so its
/// documented binary form is decoded directly: a header of
/// digit count, weight, sign, and display scale, then
/// base-10000 digits. The result is exact decimal text.
fn numeric_cell(row: &Row, index: usize) -> Result<Option<Cell>> {
    let Some(bytes) = opt::<NumericBytes>(row, index)? else {
        return Ok(None);
    };
    decode_numeric(&bytes.0)
        .map(|text| Some(Cell::text_preview(text)))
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

/// Decodes the binary numeric form to exact decimal text.
/// Returns `None` for any malformed input, including the
/// NaN and infinity signs, which are reported by the caller
/// as malformed rather than displayed as numbers.
fn decode_numeric(raw: &[u8]) -> Option<String> {
    if raw.len() < 8 || raw.len() % 2 != 0 {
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
        /* NaN (0xc000) and the infinities are not numbers
         * this cell can carry honestly. */
        _ => return None,
    };
    let digits: Vec<u16> = (0..ndigits).map(|i| unsigned_at(8 + i * 2)).collect();
    if digits.iter().any(|digit| *digit >= 10_000) {
        return None;
    }
    /* Each digit group is four decimal digits. The first
     * group sits at 10^(4*weight); groups below weight -1
     * are fractional. Build the integer and fractional
     * strings group by group, padding missing groups. */
    let mut integer = String::new();
    let mut fraction = String::new();
    for group in (0..=weight).rev() {
        let index = usize::try_from(weight - group).ok()?;
        let value = digits.get(index).copied().unwrap_or(0);
        if integer.is_empty() {
            integer.push_str(&value.to_string());
        } else {
            {
                use std::fmt::Write as _;
                let _ = write!(integer, "{value:04}");
            }
        }
    }
    if integer.is_empty() {
        integer.push('0');
    }
    let mut group = -1_i32;
    while fraction.len() < dscale {
        let index = usize::try_from(weight - group).ok()?;
        let value = digits.get(index).copied().unwrap_or(0);
        {
            use std::fmt::Write as _;
            let _ = write!(fraction, "{value:04}");
        }
        group -= 1;
        if group < -4096 {
            return None;
        }
    }
    fraction.truncate(dscale);
    let sign_text = if negative && (integer != "0" || fraction.bytes().any(|b| b != b'0')) {
        "-"
    } else {
        ""
    };
    if dscale == 0 {
        Some(format!("{sign_text}{integer}"))
    } else {
        Some(format!("{sign_text}{integer}.{fraction}"))
    }
}

#[cfg(test)]
mod tests {
    use super::decode_numeric;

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
            decode_numeric(&numeric(3, 1, 0, 3, &[1, 2345, 6780])).as_deref(),
            Some("12345.678")
        );
        /* 0.001: one group below the point. */
        assert_eq!(
            decode_numeric(&numeric(1, -1, 0, 3, &[10])).as_deref(),
            Some("0.001")
        );
        /* Negative integer with display scale. */
        assert_eq!(
            decode_numeric(&numeric(1, 0, 0x4000, 2, &[42])).as_deref(),
            Some("-42.00")
        );
        /* Zero, and a large integer part. */
        assert_eq!(
            decode_numeric(&numeric(0, 0, 0, 0, &[])).as_deref(),
            Some("0")
        );
        assert_eq!(
            decode_numeric(&numeric(2, 2, 0, 0, &[1, 0])).as_deref(),
            Some("100000000")
        );
    }

    #[test]
    fn malformed_numeric_is_refused() {
        assert_eq!(decode_numeric(&[]), None);
        assert_eq!(decode_numeric(&numeric(2, 0, 0, 0, &[1])), None);
        assert_eq!(decode_numeric(&numeric(1, 0, 0xc000, 0, &[1])), None);
        assert_eq!(decode_numeric(&numeric(1, 0, 0, 0, &[10_000])), None);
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
