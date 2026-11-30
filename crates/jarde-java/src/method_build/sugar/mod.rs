//! Bounded expression and statement sugar recovery (postfix/field copies, array initializers, compound updates).

pub(super) mod array_init;
pub(super) mod compound;
pub(super) mod postfix;

pub(crate) use array_init::*;
pub(crate) use compound::*;
pub(crate) use postfix::*;
