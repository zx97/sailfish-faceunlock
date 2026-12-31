//! Shared tract type aliases and error mapping.

use tract_onnx::prelude::*;

/// A tract model that has been optimised and can be run repeatedly.
pub type Runnable = SimplePlan<TypedFact, Box<dyn TypedOp>, TypedModel>;

/// Error type used across the crate.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn error(msg: impl Into<String>) -> Error {
    Box::new(std::io::Error::new(std::io::ErrorKind::Other, msg.into()))
}
