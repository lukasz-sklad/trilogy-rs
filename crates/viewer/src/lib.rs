//! `trilogy-viewer`: walk or fly through the levels of your own copy of the game, on the desktop (the
//! `trilogy-viewer` program) or in a web page (built for `wasm32`, see `web/`).

mod animation;
pub mod app;
pub mod assessment;
pub mod audio;
pub mod briefing;
#[cfg(not(target_arch = "wasm32"))]
pub mod bundle;
pub mod campaign;
#[cfg(not(target_arch = "wasm32"))]
pub mod choose;
mod clock;
mod doors;
mod effects;
pub mod enemies;
pub mod hud;
mod inventory;
mod lifts;
mod lighting;
#[cfg(not(target_arch = "wasm32"))]
pub mod locate;
mod logic;
mod objects;
#[cfg(not(target_arch = "wasm32"))]
pub mod overlay;
pub mod pad;
mod panels;
mod pickups;
pub mod render;
pub mod saves;
pub mod scene;
mod vents;
mod walk;
pub mod weapons;
#[cfg(target_arch = "wasm32")]
mod web;
