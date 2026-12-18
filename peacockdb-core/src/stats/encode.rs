//! A physical value as both counts read it, each value encoded alone: an INT32 or INT64 as its
//! 8 little-endian bytes widened to 64 bits, a BOOLEAN as one byte, an INT96 as its 12 bytes, a
//! FLOAT or DOUBLE widened, with one NaN and one zero, then its 8 bytes, and a byte array as its
//! length in 4 bytes and then its bytes. A set's tuple is its columns' encodings in turn.

use datafusion::arrow::datatypes::DataType;
use datafusion::parquet::data_type::{ByteArray, FixedLenByteArray, Int96};

/// How a column's values become `i128` for its range: integers, dates, timestamps and decimals
/// do, an unsigned one by its declared type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Units {
    Signed,
    Unsigned,
    None,
}

/// A dictionary, as the file's Arrow schema may hint one, is its values' type.
pub(crate) fn units(data_type: &DataType) -> Units {
    match data_type {
        DataType::Dictionary(_, values) => units(values),
        DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::Date32
        | DataType::Date64
        | DataType::Timestamp(..)
        | DataType::Decimal128(..) => Units::Signed,
        DataType::UInt8 | DataType::UInt16 | DataType::UInt32 | DataType::UInt64 => Units::Unsigned,
        _ => Units::None,
    }
}

pub(crate) trait Physical {
    fn encode(&self, out: &mut Vec<u8>);

    /// The value in `units`; a decimal stored as bytes is their big-endian two's complement.
    fn as_i128(&self, units: Units) -> Option<i128>;

    /// The value's length in bytes, which a string or binary column's mean is of.
    fn byte_len(&self) -> usize {
        0
    }
}

impl Physical for bool {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self));
    }

    fn as_i128(&self, _units: Units) -> Option<i128> {
        None
    }
}

impl Physical for i32 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&i64::from(*self).to_le_bytes());
    }

    fn as_i128(&self, units: Units) -> Option<i128> {
        match units {
            Units::Signed => Some(i128::from(*self)),
            Units::Unsigned => Some(i128::from(*self as u32)),
            Units::None => None,
        }
    }
}

impl Physical for i64 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }

    fn as_i128(&self, units: Units) -> Option<i128> {
        match units {
            Units::Signed => Some(i128::from(*self)),
            Units::Unsigned => Some(i128::from(*self as u64)),
            Units::None => None,
        }
    }
}

impl Physical for Int96 {
    fn encode(&self, out: &mut Vec<u8>) {
        for word in self.data() {
            out.extend_from_slice(&word.to_le_bytes());
        }
    }

    fn as_i128(&self, _units: Units) -> Option<i128> {
        None
    }
}

fn encode_float(value: f64, out: &mut Vec<u8>) {
    let value = match value {
        v if v.is_nan() => f64::NAN,
        v if v == 0.0 => 0.0,
        v => v,
    };
    out.extend_from_slice(&value.to_bits().to_le_bytes());
}

impl Physical for f32 {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_float(f64::from(*self), out);
    }

    fn as_i128(&self, _units: Units) -> Option<i128> {
        None
    }
}

impl Physical for f64 {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_float(*self, out);
    }

    fn as_i128(&self, _units: Units) -> Option<i128> {
        None
    }
}

impl Physical for ByteArray {
    fn encode(&self, out: &mut Vec<u8>) {
        let bytes = self.data();
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(bytes);
    }

    fn as_i128(&self, units: Units) -> Option<i128> {
        match units {
            Units::Signed => big_endian(self.data()),
            Units::Unsigned | Units::None => None,
        }
    }

    fn byte_len(&self) -> usize {
        self.len()
    }
}

impl Physical for FixedLenByteArray {
    fn encode(&self, out: &mut Vec<u8>) {
        (**self).encode(out)
    }

    fn as_i128(&self, units: Units) -> Option<i128> {
        (**self).as_i128(units)
    }

    fn byte_len(&self) -> usize {
        (**self).byte_len()
    }
}

/// A decimal's unscaled value from its big-endian two's complement, up to 16 bytes.
pub(crate) fn big_endian(bytes: &[u8]) -> Option<i128> {
    let first = *bytes.first()?;
    if bytes.len() > 16 {
        return None;
    }
    let mut wide = [if first & 0x80 == 0 { 0 } else { 0xff }; 16];
    wide[16 - bytes.len()..].copy_from_slice(bytes);
    Some(i128::from_be_bytes(wide))
}
