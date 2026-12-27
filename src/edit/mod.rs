//! Cuts films and puts them together without a loss: what is not touched is copied as it is.

pub mod cut;
pub mod decode;
pub mod render;
pub mod source;
pub mod write;

#[cfg(test)]
mod tests;
