//! FlashMemory engine: the memory extractor, the reconciliation engine and the retrieval math, compiled
//! into a Node.js addon (`--features node`) that the FlashMemory server loads at runtime.

pub mod extract;
pub mod js;
pub mod rank;
pub mod reconcile;
pub mod text;

#[cfg(feature = "node")]
mod node;
