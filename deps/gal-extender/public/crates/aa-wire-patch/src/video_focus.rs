// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 korhojoa

//! Focus replies for independently hosted video displays.

/// Grant a supported focus request while respecting the host's visibility.
/// Native transient focus must retain its distinct value in the reply.
/// Other modes require a separate input-focus policy and are not admitted here.
#[must_use]
pub const fn grant(requested: u32, visible: bool) -> Option<u32> {
    match requested {
        1..=3 => Some(if visible { requested } else { 2 }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::grant;

    #[test]
    fn native_transient_has_a_reply_without_changing_its_mode() {
        assert_eq!(grant(3, true), Some(3));
    }

    #[test]
    fn hidden_display_never_grants_projected_focus() {
        for requested in 1..=3 {
            assert_eq!(grant(requested, false), Some(2));
            assert_eq!(grant(requested, true), Some(requested));
        }
    }

    #[test]
    fn unsupported_modes_are_not_silently_granted() {
        for requested in [0, 4, u32::MAX] {
            assert_eq!(grant(requested, true), None);
            assert_eq!(grant(requested, false), None);
        }
    }
}
