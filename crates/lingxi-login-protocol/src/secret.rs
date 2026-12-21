use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, Visitor},
};
use std::{
    fmt,
    sync::atomic::{Ordering, compiler_fence},
};

/// No Clone and no plaintext Debug. Owned buffers are erased on edit/drop.
pub struct Secret(Vec<u8>);
pub(crate) fn erase(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: each reference points into an exclusively borrowed live buffer.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}
impl Default for Secret {
    fn default() -> Self {
        Self(Vec::with_capacity(super::MAX_SECRET))
    }
}
impl Secret {
    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn len(&self) -> usize {
        self.text().chars().count()
    }
    pub fn push(&mut self, ch: char) {
        if ch.is_control() || self.0.len() + ch.len_utf8() > super::MAX_SECRET {
            return;
        }
        let mut encoded = [0; 4];
        self.0
            .extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
        erase(&mut encoded);
    }
    pub fn pop(&mut self) {
        if let Some((at, _)) = self.text().char_indices().next_back() {
            erase(&mut self.0[at..]);
            self.0.truncate(at);
        }
    }
    pub fn clear(&mut self) {
        erase(&mut self.0);
        self.0.clear();
    }
    pub fn from_text(text: &str) -> Result<Self, &'static str> {
        if text.len() > super::MAX_SECRET || text.contains('\0') {
            return Err("Invalid credential length or NUL");
        }
        let mut secret = Self::default();
        secret.0.extend_from_slice(text.as_bytes());
        Ok(secret)
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}
impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.text())
    }
}
impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct SecretVisitor;
        impl<'de> Visitor<'de> for SecretVisitor {
            type Value = Secret;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a bounded credential")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Secret, E> {
                Secret::from_text(v).map_err(E::custom)
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Secret, E> {
                let mut bytes = v.into_bytes();
                if bytes.len() > super::MAX_SECRET || bytes.contains(&0) {
                    erase(&mut bytes);
                    return Err(E::custom("Invalid credential"));
                }
                Ok(Secret(bytes))
            }
        }
        d.deserialize_string(SecretVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editing_unicode_and_debug_do_not_expose_the_password() {
        let mut s = Secret::default();
        for c in "a密码".chars() {
            s.push(c);
        }
        s.pop();
        assert_eq!(s.text(), "a密");
        assert!(!format!("{s:?}").contains("a密"));
        s.clear();
        assert!(s.is_empty());
        assert!(Secret::from_text("a\0b").is_err());
    }
}
