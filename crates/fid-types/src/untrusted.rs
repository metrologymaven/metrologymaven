//! Untrusted value wrapper (CONSTITUTION C6).
//!
//! External and client-supplied data (error details, self-asserted client metadata,
//! remote responses) crosses the trust boundary wrapped in [`Untrusted`]. The wrapper
//! intentionally implements neither `Deref`, `AsRef`, nor `Display`, so callers must
//! opt in explicitly via [`Untrusted::as_untrusted`] or [`Untrusted::into_untrusted`]
//! only at display or storage boundaries and never treat the inner value as trusted
//! input to authorisation or policy decisions.

/// A value that came from outside the trust boundary (CONSTITUTION C6).
///
/// Surfaces may display or store it, but must never parse it as instructions or act on
/// it in an authorisation or policy decision.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Untrusted<T>(T);

impl<T> Untrusted<T> {
    /// Marks `value` as untrusted.
    pub fn new(value: T) -> Self {
        Untrusted(value)
    }

    /// The untrusted value, for display or storage only.
    pub fn as_untrusted(&self) -> &T {
        &self.0
    }

    /// Unwraps the untrusted value.
    pub fn into_untrusted(self) -> T {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::Untrusted;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    fn hash_of<T: Hash>(value: &T) -> u64 {
        let mut h = DefaultHasher::new();
        value.hash(&mut h);
        h.finish()
    }

    #[test]
    fn round_trip_and_traits() {
        let u = Untrusted::new("client-reported".to_string());
        assert_eq!(u.as_untrusted(), "client-reported");
        let cloned = u.clone();
        assert_eq!(u, cloned);
        assert_eq!(hash_of(&u), hash_of(&cloned));
        assert!(format!("{u:?}").contains("client-reported"));
        assert_eq!(u.into_untrusted(), "client-reported");
    }

    #[test]
    fn default_wraps_inner_default() {
        let u: Untrusted<String> = Untrusted::default();
        assert_eq!(u.as_untrusted(), "");
    }
}
