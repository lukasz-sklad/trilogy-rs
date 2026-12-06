//! `trilogy-viewer`: walk or fly through the levels of your own copy of the game, on the desktop (the
//! `trilogy-viewer` program) or in a web page (built for `wasm32`, see `web/`).

mod animation;
pub mod app;
mod clock;
mod doors;
mod lifts;
mod lighting;
mod pad;
pub mod render;
pub mod scene;
mod walk;
#[cfg(target_arch = "wasm32")]
mod web;
