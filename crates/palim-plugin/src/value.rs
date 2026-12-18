//! Scalar values crossing the plugin ABI.
//!
//! Byte and text payloads do not travel as scalars; they use
//! the bounded memory convention in `text.rs`. Reference and
//! vector types are deliberately not part of the host ABI.

use serde::{Deserialize, Serialize};
use wasmi::core::ValType;
use wasmi::Val;

use crate::{PluginError, Result};

/// A scalar value passed to or returned from a plugin export.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginValue {
    /// 32-bit integer.
    I32 {
        /// The value.
        value: i32,
    },
    /// 64-bit integer.
    I64 {
        /// The value.
        value: i64,
    },
    /// 32-bit float.
    F32 {
        /// The value.
        value: f32,
    },
    /// 64-bit float.
    F64 {
        /// The value.
        value: f64,
    },
}

impl PluginValue {
    pub(crate) fn to_val(self) -> Val {
        match self {
            Self::I32 { value } => Val::I32(value),
            Self::I64 { value } => Val::I64(value),
            Self::F32 { value } => Val::F32(value.into()),
            Self::F64 { value } => Val::F64(value.into()),
        }
    }

    pub(crate) fn from_val(value: &Val) -> Result<Self> {
        match value {
            Val::I32(value) => Ok(Self::I32 { value: *value }),
            Val::I64(value) => Ok(Self::I64 { value: *value }),
            Val::F32(value) => Ok(Self::F32 {
                value: f32::from(*value),
            }),
            Val::F64(value) => Ok(Self::F64 {
                value: f64::from(*value),
            }),
            _ => Err(PluginError::InvalidCall(
                "plugin returned a non-scalar value".to_owned(),
            )),
        }
    }

    pub(crate) const fn matches(self, ty: ValType) -> bool {
        matches!(
            (self, ty),
            (Self::I32 { .. }, ValType::I32)
                | (Self::I64 { .. }, ValType::I64)
                | (Self::F32 { .. }, ValType::F32)
                | (Self::F64 { .. }, ValType::F64)
        )
    }
}
