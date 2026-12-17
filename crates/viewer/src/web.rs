//! The viewer in a web page: the page reads the game the player picks (a CD image, or the files of a folder) and
//! hands it over here; the viewer then runs in the page's canvas `#trilogy`. Nothing leaves the player's computer.

use anyhow::{Context, Result, anyhow};
use trilogy_vfs::GameData;
use trilogy_vfs::memory::MemorySource;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

use crate::app::{self, App};

/// The canvas the page draws the level in.
const CANVAS: &str = "trilogy";
/// Where the page shows what went wrong.
const PROBLEM: &str = "problem";

fn document() -> Result<web_sys::Document> {
    web_sys::window()
        .and_then(|window| window.document())
        .ok_or_else(|| anyhow!("not in a web page"))
}

pub(crate) fn canvas() -> Result<HtmlCanvasElement> {
    document()?
        .get_element_by_id(CANVAS)
        .ok_or_else(|| anyhow!("the page has no #{CANVAS}"))?
        .dyn_into::<HtmlCanvasElement>()
        .map_err(|_| anyhow!("#{CANVAS} is not a canvas"))
}

pub(crate) fn set_title(title: &str) {
    if let Ok(document) = document() {
        document.set_title(title);
    }
}

/// Whether the page holds the pointer (looking around with the mouse).
pub(crate) fn pointer_locked() -> bool {
    document().is_ok_and(|document| document.pointer_lock_element().is_some())
}

/// Shows `message` in the page, and in the console.
pub(crate) fn show_problem(message: &str) {
    web_sys::console::error_1(&message.into());
    if let Some(element) = document()
        .ok()
        .and_then(|document| document.get_element_by_id(PROBLEM))
    {
        element.set_text_content(Some(message));
        let _ = element.remove_attribute("hidden");
    }
}

#[wasm_bindgen(start)]
fn init() {
    std::panic::set_hook(Box::new(|info| show_problem(&info.to_string())));
}

/// Resumes Web Audio from a user gesture (browsers require an explicit interaction).
#[wasm_bindgen(js_name = resumeAudio)]
pub fn resume_audio() {
    crate::audio::resume_web_audio();
}

/// Starts the viewer at `level` (its number, `311`) or the first, and in `cell` of it (`39,100`) or at its start.
fn start(game: GameData, level: Option<String>, cell: Option<String>) -> Result<()> {
    let levels = app::levels(&game);
    let current = app::find_level(&levels, level.as_deref())
        .with_context(|| format!("in {}", game_name(&game)))?;
    let mut app = App::new(game, levels, current, false)?;
    // A cell that cannot be read leaves the player at the start: the console says why.
    if let Some(cell) = cell.filter(|cell| !cell.trim().is_empty()) {
        match app::parse_cell(&cell) {
            Ok(cell) => app = app.in_cell(cell),
            Err(error) => app::note(&format!("{error:#}")),
        }
    }
    app.spawn()
}

fn game_name(game: &GameData) -> String {
    use trilogy_vfs::Source;
    game.describe()
}

fn js_error(error: anyhow::Error) -> JsError {
    JsError::new(&format!("{error:#}"))
}

/// Opens a CD image read whole (`bytes`, from the file `name`) and starts the viewer at `level` (its number,
/// `311`), or the first, in `cell` of it (`39,100`) or at its start.
#[wasm_bindgen(js_name = openImage)]
pub fn open_image(
    name: String,
    bytes: Vec<u8>,
    level: Option<String>,
    cell: Option<String>,
) -> Result<(), JsError> {
    let source = trilogy_vfs::open_bytes(bytes, &name).map_err(|e| js_error(e.into()))?;
    let game = GameData::new(source).map_err(|e| js_error(e.into()))?;
    start(game, level, cell).map_err(js_error)
}

/// The files of a folder, gathered one at a time, then opened together.
#[wasm_bindgen]
#[derive(Default)]
pub struct Folder {
    files: MemorySource,
}

#[wasm_bindgen]
impl Folder {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a file by its path inside the folder (`TRILOGY/CD/GFX/FONT1GFX.BND`).
    pub fn add(&mut self, path: &str, bytes: Vec<u8>) {
        self.files.insert(path, bytes);
    }

    /// Finds the game in the files and starts the viewer at `level`, or the first, in `cell` of it or at its start.
    pub fn open(self, level: Option<String>, cell: Option<String>) -> Result<(), JsError> {
        let game = GameData::new(Box::new(self.files)).map_err(|e| js_error(e.into()))?;
        start(game, level, cell).map_err(js_error)
    }
}
