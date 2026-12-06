//! Shared by the `orb` CLI and `orb-server`: one definition of what an object
//! id, a branch name, a pack and a signed request are, so the two sides cannot
//! drift apart on anything security-relevant.

pub mod api;
pub mod names;
pub mod object;
pub mod pack;
pub mod sig;

pub use object::{hash_data, is_valid_object_id, ObjectId, ObjectKind};
