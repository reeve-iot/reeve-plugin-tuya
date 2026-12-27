use std::fmt;

pub const LENGTH: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Key(pub(crate) [u8; LENGTH]);

impl Key {
    pub fn parse(text: &str) -> Option<Key> {
        text.as_bytes().try_into().ok().map(Key)
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(***)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_has_sixteen_bytes_and_is_never_printed() {
        let key = Key::parse("0123456789abcdef").unwrap();

        assert!(!format!("{key:?}").contains("0123"));
        assert_eq!(Key::parse("0123456789abcde"), None);
        assert_eq!(Key::parse("0123456789abcdef0"), None);
    }
}
