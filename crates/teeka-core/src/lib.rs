//! Teeka core: the format-agnostic, store-agnostic pieces.
//!
//! - [`anchor`]: W3C Web Annotation text selectors over frozen snapshots,
//!   re-anchoring by quote, and drift detection. Used for source snapshots
//!   and for phrases inside a document section.
//! - [`pointer`](mod@pointer): section pointers over permanent line IDs, the move map that
//!   move/swap/reorder patches carry, and refs from a section to a source span.
//!
//! This crate is Apache-2.0 and never depends on pijul. The store crate
//! implements [`pointer::LineGraph`] with pijul-core and lives apart, because
//! linking pijul-core makes a binary GPL-3.0.

pub mod anchor;
pub mod pointer;
