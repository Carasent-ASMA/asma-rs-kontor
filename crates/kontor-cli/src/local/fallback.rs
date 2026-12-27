//! The free `openrouter/` fallback restriction both standard-input
//! selections share: how a canonical model id stands under it, where a
//! chain's restricted entries must sit, and the earliest instant a set of
//! prerequisite proofs holds until. Nothing here reads a clock, a file or a
//! policy.

use kontor_core::id::Timestamp;

/// The canonical model id prefix of a route through openrouter, in any ASCII
/// case.
const OPENROUTER: &str = "openrouter/";
/// The exact suffix of the only `openrouter/` model ids that may be walked.
const FREE: &str = ":free";

/// How a canonical model id stands under the restriction, read from the id
/// alone: never from an alias, a provider, an account, a tier or an ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fallback {
    /// Not an `openrouter/` id: the restriction does not apply.
    Ordinary,
    /// A free `openrouter/` id: walked only after earlier exhaustion.
    Free,
    /// Any other `openrouter/` id: never walked.
    Paid,
}

impl Fallback {
    /// How `model` stands.
    pub(super) fn of(model: &str) -> Self {
        let openrouter = model
            .get(..OPENROUTER.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(OPENROUTER));
        if openrouter && model.ends_with(FREE) {
            Self::Free
        } else if openrouter {
            Self::Paid
        } else {
            Self::Ordinary
        }
    }
}

/// Where the restricted entries start, and whether they are exactly the
/// chain's final step after at least one earlier step, for `entries` given as
/// (step, restricted) in chain order; `None` when none is restricted. The
/// answer is the same under any order inside a step.
pub(super) fn final_group(entries: &[(u16, bool)]) -> Option<(usize, bool)> {
    let start = entries.iter().position(|&(_, restricted)| restricted)?;
    let &(step, _) = entries.get(start)?;
    let opens_step = start
        .checked_sub(1)
        .and_then(|before| entries.get(before))
        .is_some_and(|&(before, _)| step > before);
    let whole_step = entries
        .iter()
        .skip(start)
        .all(|&(other, restricted)| restricted && other == step);
    Some((start, opens_step && whole_step))
}

/// The earliest of `untils`, or `None` when there is none or any is missing:
/// one unproven prerequisite leaves the whole group unproven.
pub(super) fn earliest(untils: impl IntoIterator<Item = Option<Timestamp>>) -> Option<Timestamp> {
    untils
        .into_iter()
        .try_fold(None, |so_far: Option<Timestamp>, until| {
            until.map(|until| Some(so_far.map_or(until, |before| earlier(before, until))))
        })
        .flatten()
}

/// The earlier of two instants.
pub(super) fn earlier(left: Timestamp, right: Timestamp) -> Timestamp {
    if left.duration_since(right).is_negative() {
        left
    } else {
        right
    }
}

#[cfg(test)]
mod tests {
    use super::{Fallback, final_group};

    #[test]
    fn only_the_openrouter_namespace_is_restricted_and_only_exact_free_walks() {
        let cases = [
            ("openrouter/zeta:free", Fallback::Free),
            ("OpenRouter/zeta:free", Fallback::Free),
            ("openrouter/zeta", Fallback::Paid),
            ("openrouter/zeta:FREE", Fallback::Paid),
            ("openrouter/zeta:free-trial", Fallback::Paid),
            ("vendor/openrouter/zeta:free", Fallback::Ordinary),
            ("zeta:free", Fallback::Ordinary),
            ("openrouter", Fallback::Ordinary),
        ];
        for (model, expected) in cases {
            assert_eq!(Fallback::of(model), expected, "{model}");
        }
    }

    #[test]
    fn restricted_entries_must_be_exactly_a_final_step_after_another() {
        type Case<'a> = (&'a [(u16, bool)], Option<(usize, bool)>);
        let cases: [Case<'_>; 6] = [
            (&[(1, false), (2, false)], None),
            (&[(1, false), (2, true), (2, true)], Some((1, true))),
            (&[(1, true), (2, false)], Some((0, false))),
            (&[(1, true)], Some((0, false))),
            (&[(1, false), (2, false), (2, true)], Some((2, false))),
            (&[(1, false), (2, true), (3, true)], Some((1, false))),
        ];
        for (entries, expected) in cases {
            assert_eq!(final_group(entries), expected, "{entries:?}");
        }
    }
}
