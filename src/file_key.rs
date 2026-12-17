//! The key a file is shared with: that of the drive it is in.

use std::{fmt, str::FromStr, sync::LazyLock};

use anyhow::{Context, Result};
use data_encoding::{Encoding, HEXLOWER_PERMISSIVE, Specification};

/// z-base-32, which JS Hypercore programs print keys in.
static Z_BASE_32: LazyLock<Encoding> = LazyLock::new(|| {
    let mut specification = Specification::new();
    specification
        .symbols
        .push_str("ybndrfg8ejkmcpqxot1uwisza345h769");
    specification
        .encoding()
        .expect("the symbols are 32 different ones")
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileKey(pub(crate) [u8; 32]);

impl fmt::Display for FileKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&Z_BASE_32.encode(&self.0))
    }
}

/// Reads z-base-32 and hex, as JS does.
impl FromStr for FileKey {
    type Err = anyhow::Error;

    fn from_str(key: &str) -> Result<Self> {
        let encoding = match key.len() {
            64 => &HEXLOWER_PERMISSIVE,
            _ => &*Z_BASE_32,
        };
        let bytes = encoding.decode(key.as_bytes()).ok();
        let bytes = bytes.and_then(|bytes| bytes.try_into().ok());
        Ok(Self(bytes.with_context(|| {
            format!("{key:?} is not a key, which is 52 letters and digits")
        })?))
    }
}

#[cfg(test)]
mod test {
    use super::*;

    /// The z-base-32 is from JS `hypercore-id-encoding`.
    #[test]
    fn keys_are_written_as_in_js() {
        let key = FileKey(std::array::from_fn(|index| index as u8 * 8));
        let hex = "0008101820283038404850586068707880889098a0a8b0b8c0c8d0d8e0e8f0f8";
        let z_base_32 = "yyrbygbyfyadoonekbcgy4doxnyetrrawnwmbqgy3depta8e6dhy";
        assert_eq!(key.to_string(), z_base_32);
        assert_eq!(z_base_32.parse::<FileKey>().unwrap(), key);
        assert_eq!(hex.parse::<FileKey>().unwrap(), key);
        assert_eq!(hex.to_uppercase().parse::<FileKey>().unwrap(), key);
    }

    #[test]
    fn what_is_not_a_key_is_an_error() {
        for text in [
            "",
            "hello",
            &"y".repeat(51),
            &"y".repeat(64),
            &"l".repeat(52),
        ] {
            assert!(text.parse::<FileKey>().is_err(), "{text:?}");
        }
    }
}
