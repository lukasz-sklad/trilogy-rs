//! The viewer's window: a level drawn, walking and flying through it, doors and lifts at Space, the levels one after
//! another. The same on the desktop and in the browser; only how the window and the graphics device are made, and
//! where messages go, differ.
//!
//! Mouse: click to look around (Esc lets go). W A S D or the arrows: move; Shift faster; Space: open a door, send a
//! lift. F: fly through walls and back (Space / E up, C / Q down when flying). N / Page Down: next level, P / Page Up:
//! the one before; R: back to the start. F11 or Alt+Enter: full screen. A gamepad works too (see [`crate::pad`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use glam::camera::rh::{proj, view};
use glam::{Mat4, Vec3};
use trilogy_formats::{level, psxt};
use trilogy_vfs::{GameData, Source};
use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Fullscreen, Window, WindowId};

use crate::pad::{Action, PadInput, Pads};
use crate::render::Renderer;
use crate::scene::{self, Scene};
use crate::walk;

/// A line for whoever runs the viewer: on the terminal, or in the browser's console.
pub fn note(line: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("{line}");
    #[cfg(target_arch = "wasm32")]
    web_sys::console::log_1(&line.into());
}

/// The game's levels: `SECTnn/LnnnLEV.MAP`, in order.
pub fn levels(game: &GameData) -> Vec<String> {
    game.files()
        .into_iter()
        .filter(|f| {
            let name = f.rsplit('/').next().unwrap_or(f);
            name.len() == 11 && name.starts_with('L') && name.ends_with("LEV.MAP")
        })
        .collect()
}

/// The level's number, `111` for `SECT11/L111LEV.MAP`.
pub fn code(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.get(1..4).unwrap_or(name)
}

/// The index of level `wanted` (its number, `311`) among `levels`, or of the first without one.
pub fn find_level(levels: &[String], wanted: Option<&str>) -> Result<usize> {
    if levels.is_empty() {
        bail!("there are no levels");
    }
    let Some(wanted) = wanted else {
        return Ok(0);
    };
    levels
        .iter()
        .position(|l| code(l).eq_ignore_ascii_case(wanted))
        .ok_or_else(|| {
            let codes: Vec<&str> = levels.iter().map(|l| code(l)).collect();
            anyhow!("no level {wanted}; there are {}", codes.join(" "))
        })
}

/// The models numbered `numbers`, each read once from the chunk `chunk` finds for it. One that cannot be read is
/// reported and left out; one the level does not have is left out.
fn read_models<'a>(
    path: &str,
    kind: &str,
    numbers: impl Iterator<Item = u8>,
    chunk: impl Fn(u8) -> Option<&'a [u8]>,
) -> HashMap<u8, level::Model> {
    let mut models = HashMap::new();
    for number in numbers {
        if models.contains_key(&number) {
            continue;
        }
        match chunk(number).map(level::parse_model) {
            Some(Ok(model)) => {
                models.insert(number, model);
            }
            Some(Err(error)) => note(&format!("{path}: {kind} model {number}: {error}")),
            None => {}
        }
    }
    models
}

pub fn load_scene(game: &mut GameData, path: &str) -> Result<Scene> {
    let data = game.read(path)?;
    let file = level::parse(&data).with_context(|| format!("reading {path}"))?;
    let map = level::parse_map(file.map).with_context(|| format!("reading {path}"))?;
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let code = code(path);
    let textures = ["BIN", "B16"]
        .iter()
        .map(|extension| format!("{folder}/{code}GFX.{extension}"))
        .find(|candidate| game.files().contains(candidate))
        .ok_or_else(|| anyhow!("no textures for {path} ({folder}/{code}GFX.BIN)"))?;
    let pages =
        psxt::parse(&game.read(&textures)?).with_context(|| format!("reading {textures}"))?;
    // The models the doors and lifts name (a table that cannot be read, the scene reports).
    let doors = map.doors().unwrap_or_default();
    let lifts = map.lifts().unwrap_or_default();
    let models = scene::Models {
        doors: read_models(path, "door", doors.iter().map(|d| d.model), |n| {
            file.door_model(n)
        }),
        lifts: read_models(path, "lift", lifts.iter().map(|l| l.model), |n| {
            file.lift_model(n)
        }),
    };
    let scene = scene::build(&map, &models, &pages);
    for problem in &scene.problems {
        note(&format!("{path}: {problem}"));
    }
    note(&format!(
        "{path}: {}×{} cells, {} triangles ({} see-through), {} faces left out, {} doors, {} lifts, {} texture layers",
        map.grid.width,
        map.grid.depth,
        scene.indices.len() / 3,
        scene.see_through.len() / 3,
        scene.skipped,
        scene.doors.len(),
        scene.lifts.len(),
        scene.layers.len()
    ));
    Ok(scene)
}

/// Walking speed, world units a second (a cell is 512); Shift doubles it.
pub const WALK_SPEED: f32 = 1536.0;
/// Flying speed; Shift makes it three times as fast.
const FLY_SPEED: f32 = 2048.0;
/// How fast a gamepad's stick turns the camera at full tilt, radians a second: around, and up or down.
const PAD_TURN: f32 = 2.6;
const PAD_PITCH: f32 = 1.8;

#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub position: Vec3,
    /// Radians; 0 looks along +z.
    pub yaw: f32,
    pub pitch: f32,
}

impl Camera {
    pub fn at_start(scene: &Scene) -> Self {
        Self {
            position: Vec3::from(scene.start()),
            yaw: scene.start_yaw,
            pitch: 0.0,
        }
    }

    /// Where the camera looks, level with the floor.
    pub fn ahead(&self) -> Vec3 {
        Vec3::new(-self.yaw.sin(), 0.0, self.yaw.cos())
    }

    /// Opens the doors and sends the lifts within reach.
    pub fn use_within_reach(&self, scene: &mut Scene) {
        let at = [self.position.x, self.position.z];
        for door in &mut scene.doors {
            door.try_open(at);
        }
        for lift in &mut scene.lifts {
            lift.try_send(at);
        }
    }

    /// Moves the doors and lifts on, the doors the camera stands in kept open; `moved` hears of the vertices of
    /// each model that moved (from which one, and the vertices from there).
    pub fn move_doors_and_lifts(
        &self,
        scene: &mut Scene,
        seconds: f32,
        mut moved: impl FnMut(usize, &[scene::Vertex]),
    ) {
        let at = [self.position.x, self.position.z];
        for door in &mut scene.doors {
            if door.update(seconds, at, &mut scene.grid) {
                door.place(&mut scene.vertices);
                moved(door.vertices.start, &scene.vertices[door.vertices.clone()]);
            }
        }
        for lift in &mut scene.lifts {
            if lift.update(seconds, &mut scene.grid) {
                lift.place(&mut scene.vertices);
                moved(lift.vertices.start, &scene.vertices[lift.vertices.clone()]);
            }
        }
    }

    /// Walks by `by` (only x and z count), the eye easing to its height over the floor it ends on.
    pub fn walk(&mut self, grid: &level::Grid, by: Vec3, seconds: f32) {
        let [x, z] = walk::walk(grid, [self.position.x, self.position.z], [by.x, by.z]);
        let Some(floor) = walk::floor(grid, [x, z]) else {
            return;
        };
        let eye = floor as f32 + scene::EYE_HEIGHT;
        let mut y = eye + (self.position.y - eye) * (-12.0 * seconds).exp();
        // Easing down from a higher floor must not leave the eye above a lower ceiling.
        if let Some((cell, _, _)) = grid.cell_at(x as i32, z as i32) {
            let below = (cell.ceiling() - 32) as f32;
            y = y.min(below.max(floor as f32 + 64.0));
        }
        self.position = Vec3::new(x, y, z);
    }

    fn forward(&self) -> Vec3 {
        Vec3::new(
            -self.yaw.sin() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.cos() * self.pitch.cos(),
        )
    }

    pub fn view_projection(&self, size: (u32, u32)) -> Mat4 {
        let aspect = size.0 as f32 / size.1.max(1) as f32;
        // wgpu's clip space is DirectX's: y up, depth 0 to 1.
        let projection = proj::directx::perspective(70f32.to_radians(), aspect, 16.0, 60_000.0);
        projection * view::look_to_mat4(self.position, self.forward(), Vec3::Y)
    }
}

pub fn adapter_name(adapter: &wgpu::Adapter) -> String {
    let info = adapter.get_info();
    format!("{} ({:?})", info.name, info.backend)
}

struct Gpu {
    /// Kept to make the surface anew when it is lost.
    instance: wgpu::Instance,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// What the frames are drawn as: the surface's format with sRGB (a browser's canvas takes only plain formats,
    /// and is drawn into through an sRGB view of them).
    view_format: wgpu::TextureFormat,
    renderer: Renderer,
}

/// The graphics device for `window`, its surface set up and a renderer with no level yet. In the browser WebGPU is
/// used where there is one, else WebGL 2.
async fn connect(window: Arc<Window>) -> Result<Gpu> {
    #[cfg(not(target_arch = "wasm32"))]
    let instance = wgpu::Instance::default();
    #[cfg(target_arch = "wasm32")]
    let instance = wgpu::util::new_instance_with_webgpu_detection(
        wgpu::InstanceDescriptor::new_without_display_handle(),
    )
    .await;
    #[cfg(not(target_arch = "wasm32"))]
    let no_surface = "the window cannot be drawn into";
    #[cfg(target_arch = "wasm32")]
    let no_surface = "the browser gives this page neither WebGPU nor WebGL 2 (is hardware acceleration on in \
                      its settings?)";
    let surface = instance
        .create_surface(window.clone())
        .context(no_surface)?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        })
        .await
        .context("no graphics adapter for this window")?;
    note(&format!("drawing with {}", adapter_name(&adapter)));
    // A browser's adapter can take less than the defaults (WebGL 2): ask for what it has.
    #[cfg(target_arch = "wasm32")]
    let descriptor = wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    };
    #[cfg(not(target_arch = "wasm32"))]
    let descriptor = wgpu::DeviceDescriptor::default();
    let (device, queue) = adapter.request_device(&descriptor).await?;
    let size = window.inner_size();
    let mut config = surface
        .get_default_config(&adapter, size.width.max(1), size.height.max(1))
        .ok_or_else(|| anyhow!("the window cannot be drawn into"))?;
    let view_format = config.format.add_srgb_suffix();
    if view_format != config.format {
        config.view_formats.push(view_format);
    }
    surface.configure(&device, &config);
    let renderer = Renderer::new(&device, view_format);
    Ok(Gpu {
        instance,
        window,
        surface,
        device,
        queue,
        config,
        view_format,
        renderer,
    })
}

pub struct App {
    game: GameData,
    levels: Vec<String>,
    current: usize,
    scene: Scene,
    camera: Camera,
    /// Walking (false: flying through everything).
    walking: bool,
    /// Where flying began: back there when landing somewhere there is no room to stand.
    took_off: Vec3,
    /// The cell the title names.
    cell: Option<(u16, u16)>,
    /// Whether the window has been made (the device may still be on its way).
    started: bool,
    gpu: Option<Gpu>,
    /// In the browser the device comes later, here.
    #[cfg(target_arch = "wasm32")]
    pending: std::rc::Rc<std::cell::RefCell<Option<Result<Gpu>>>>,
    /// In the browser, whether the pointer has been seen locked since looking began (the browser lets it go itself,
    /// at Esc).
    #[cfg(target_arch = "wasm32")]
    lock_seen: bool,
    /// Whether the window opens full screen (a page's canvas goes full screen only at a key).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    fullscreen: bool,
    keys: HashSet<KeyCode>,
    pads: Pads,
    /// Whether the window has the focus: one in the background hears neither keys nor gamepads.
    focused: bool,
    looking: bool,
    last_frame: Instant,
    error: Option<anyhow::Error>,
}

impl App {
    /// The viewer for `game`, at level `current` of `levels`.
    pub fn new(
        mut game: GameData,
        levels: Vec<String>,
        current: usize,
        fullscreen: bool,
    ) -> Result<Self> {
        let scene = load_scene(&mut game, &levels[current])?;
        let camera = Camera::at_start(&scene);
        Ok(Self {
            game,
            levels,
            current,
            scene,
            camera,
            walking: true,
            took_off: camera.position,
            cell: None,
            started: false,
            gpu: None,
            #[cfg(target_arch = "wasm32")]
            pending: Default::default(),
            #[cfg(target_arch = "wasm32")]
            lock_seen: false,
            fullscreen,
            keys: HashSet::new(),
            pads: Pads::new(),
            focused: true,
            looking: false,
            last_frame: Instant::now(),
            error: None,
        })
    }

    /// Runs the viewer in a window until it is closed.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run(mut self) -> Result<()> {
        let event_loop = EventLoop::new()?;
        event_loop.run_app(&mut self)?;
        match self.error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Starts the viewer in the page's canvas; it runs on after this returns.
    #[cfg(target_arch = "wasm32")]
    pub fn spawn(self) -> Result<()> {
        use winit::platform::web::EventLoopExtWebSys;
        EventLoop::new()?.spawn_app(self);
        Ok(())
    }

    fn title(&self) -> String {
        format!(
            "trilogy-viewer: level {} ({}/{}), {} (F: {})",
            code(&self.levels[self.current]),
            self.current + 1,
            self.levels.len(),
            if self.walking { "walking" } else { "flying" },
            if self.walking { "fly" } else { "walk" },
        ) + &self
            .cell
            .map(|(x, z)| format!(", cell {x},{z}"))
            .unwrap_or_default()
    }

    fn show_title(&self) {
        let title = self.title();
        if let Some(gpu) = &self.gpu {
            gpu.window.set_title(&title);
        }
        #[cfg(target_arch = "wasm32")]
        crate::web::set_title(&title);
    }

    /// Does what a key or a gamepad's button asks for.
    fn act(&mut self, action: Action) {
        match action {
            Action::Use if self.walking => self.camera.use_within_reach(&mut self.scene),
            Action::Use => {}
            Action::ToggleFlying => self.toggle_walking(),
            Action::NextLevel => self.switch(1),
            Action::PreviousLevel => self.switch(-1),
            Action::Reset => self.reset(),
            Action::Fullscreen => self.toggle_fullscreen(),
        }
    }

    fn reset(&mut self) {
        self.camera = Camera::at_start(&self.scene);
        self.took_off = self.camera.position;
    }

    /// Walking to flying, or back: landing where the camera is if there is room to stand, else where flying began,
    /// else (a door has closed there since) flying on.
    fn toggle_walking(&mut self) {
        let stands = |at: Vec3| walk::stands(&self.scene.grid, [at.x, at.z]);
        if self.walking {
            self.took_off = self.camera.position;
        } else if !stands(self.camera.position) {
            if !stands(self.took_off) {
                note("no room to stand here, nor where flying began: still flying");
                return;
            }
            self.camera.position = self.took_off;
        }
        self.walking = !self.walking;
        self.show_title();
    }

    /// Goes `step` levels on (back when negative), past any that cannot be opened.
    fn switch(&mut self, step: isize) {
        let count = self.levels.len() as isize;
        let mut next = self.current as isize;
        for _ in 0..count {
            next = (next + step).rem_euclid(count);
            match self.open_level(next as usize) {
                Ok(()) => return,
                Err(error) => note(&format!("{error:#}")),
            }
        }
    }

    /// Opens level `index`, keeping the one shown if it cannot be.
    fn open_level(&mut self, index: usize) -> Result<()> {
        let scene = load_scene(&mut self.game, &self.levels[index])?;
        if let Some(gpu) = &mut self.gpu {
            gpu.renderer.load(&gpu.device, &gpu.queue, &scene)?;
        }
        self.scene = scene;
        self.current = index;
        self.reset();
        self.show_title();
        Ok(())
    }

    fn set_looking(&mut self, looking: bool) {
        let Some(gpu) = &self.gpu else { return };
        let grabbed = !looking
            || gpu.window.set_cursor_grab(CursorGrabMode::Locked).is_ok()
            || gpu.window.set_cursor_grab(CursorGrabMode::Confined).is_ok();
        if !looking {
            let _ = gpu.window.set_cursor_grab(CursorGrabMode::None);
        }
        self.looking = looking && grabbed;
        // Hidden only when grabbed: else the mouse would be lost and still not look around.
        gpu.window.set_cursor_visible(!self.looking);
        #[cfg(target_arch = "wasm32")]
        {
            self.lock_seen = false;
        }
    }

    fn toggle_fullscreen(&self) {
        if let Some(gpu) = &self.gpu {
            let full = gpu.window.fullscreen().is_some();
            gpu.window
                .set_fullscreen((!full).then_some(Fullscreen::Borderless(None)));
        }
    }

    fn make_window(&self, event_loop: &ActiveEventLoop) -> Result<Arc<Window>> {
        let attributes = Window::default_attributes().with_title(self.title());
        // Maximised: the picture is drawn at the window's size, so a larger window is a sharper picture.
        #[cfg(not(target_arch = "wasm32"))]
        let attributes = attributes
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 800))
            .with_maximized(true)
            .with_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
        // The page's canvas, sized by the page.
        #[cfg(target_arch = "wasm32")]
        let attributes = {
            use winit::platform::web::WindowAttributesExtWebSys;
            attributes.with_canvas(Some(crate::web::canvas()?))
        };
        Ok(Arc::new(event_loop.create_window(attributes)?))
    }

    /// Takes the device made for the window, and shows the level with it.
    fn use_gpu(&mut self, gpu: Result<Gpu>) -> Result<()> {
        let mut gpu = gpu?;
        gpu.renderer.load(&gpu.device, &gpu.queue, &self.scene)?;
        self.gpu = Some(gpu);
        self.show_title();
        self.last_frame = Instant::now();
        Ok(())
    }

    /// Stops at an error: on the desktop the window closes and `run` returns it; in the browser the page shows it.
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: anyhow::Error) {
        #[cfg(target_arch = "wasm32")]
        crate::web::show_problem(&format!("{error:#}"));
        self.error = Some(error);
        event_loop.exit();
    }

    /// Runs the viewer on by the `elapsed` seconds since the last frame. Moving (the camera, doors and lifts) takes
    /// no more than a tenth of a second at once, so that a slow frame does not carry through walls; lights and
    /// animated textures take the time as it is.
    fn update(&mut self, elapsed: f32) {
        let seconds = elapsed.min(0.1);
        #[cfg(target_arch = "wasm32")]
        if self.looking {
            if crate::web::pointer_locked() {
                self.lock_seen = true;
            } else if self.lock_seen {
                self.set_looking(false);
            }
        }
        let pad = match self.pads.poll() {
            pad if self.focused => pad,
            _ => PadInput::default(),
        };
        for &action in &pad.actions {
            self.act(action);
        }
        let held = |codes: &[KeyCode]| codes.iter().any(|c| self.keys.contains(c));
        let fast = held(&[KeyCode::ShiftLeft, KeyCode::ShiftRight]) || pad.fast;
        let speed = match (self.walking, fast) {
            (true, false) => WALK_SPEED,
            (true, true) => WALK_SPEED * 2.0,
            (false, false) => FLY_SPEED,
            (false, true) => FLY_SPEED * 3.0,
        };
        let forward = if self.walking {
            self.camera.ahead()
        } else {
            self.camera.forward()
        };
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        // Keys and buttons go at full speed; a stick as far as it leans.
        let mut keyed = Vec3::ZERO;
        if held(&[KeyCode::KeyW, KeyCode::ArrowUp]) || pad.forward {
            keyed += forward;
        }
        if held(&[KeyCode::KeyS, KeyCode::ArrowDown]) || pad.back {
            keyed -= forward;
        }
        if held(&[KeyCode::KeyD]) {
            keyed += right;
        }
        if held(&[KeyCode::KeyA]) {
            keyed -= right;
        }
        if !self.walking {
            if held(&[KeyCode::Space, KeyCode::KeyE]) || pad.up {
                keyed += Vec3::Y;
            }
            if held(&[KeyCode::KeyC, KeyCode::KeyQ]) || pad.down {
                keyed -= Vec3::Y;
            }
        }
        let [across, ahead] = pad.moving;
        let motion =
            (keyed.normalize_or_zero() + forward * ahead + right * across).clamp_length_max(1.0);
        if self.walking {
            self.camera
                .walk(&self.scene.grid, motion * speed * seconds, seconds);
        } else {
            self.camera.position += motion * speed * seconds;
        }
        let changes = self.scene.update(elapsed);
        if let Some(gpu) = &self.gpu {
            if changes.lights {
                gpu.renderer
                    .write_lights(&gpu.queue, &self.scene.lights.colours());
            }
            if let Some(range) = changes.vertices {
                gpu.renderer
                    .write_vertices(&gpu.queue, range.start, &self.scene.vertices[range]);
            }
        }
        let gpu = &self.gpu;
        self.camera
            .move_doors_and_lifts(&mut self.scene, seconds, |first, vertices| {
                if let Some(gpu) = gpu {
                    gpu.renderer.write_vertices(&gpu.queue, first, vertices);
                }
            });
        if self.scene.sort_see_through(self.camera.position.to_array())
            && let Some(gpu) = &self.gpu
        {
            gpu.renderer.write_see_through(&gpu.queue, &self.scene);
        }
        let cell = self
            .scene
            .grid
            .locate(self.camera.position.x as i32, self.camera.position.z as i32);
        if cell != self.cell {
            self.cell = cell;
            self.show_title();
        }
        // The arrows turn when the mouse is not looking.
        let turn = 2.0 * seconds;
        if held(&[KeyCode::ArrowLeft]) || pad.turn_left {
            self.camera.yaw -= turn;
        }
        if held(&[KeyCode::ArrowRight]) || pad.turn_right {
            self.camera.yaw += turn;
        }
        let [x, y] = pad.looking;
        self.camera.yaw += x * PAD_TURN * seconds;
        self.camera.pitch = (self.camera.pitch + y * PAD_PITCH * seconds).clamp(-1.5, 1.5);
    }

    fn draw(&mut self) {
        let Some(gpu) = &mut self.gpu else { return };
        // A suboptimal frame is still shown; the surface is configured anew once it has been (not while it is held).
        let (frame, suboptimal) = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Outdated => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            // A lost surface cannot be configured again: it is made anew for the same window.
            wgpu::CurrentSurfaceTexture::Lost => {
                match gpu.instance.create_surface(gpu.window.clone()) {
                    Ok(surface) => {
                        surface.configure(&gpu.device, &gpu.config);
                        gpu.surface = surface;
                    }
                    Err(error) => note(&format!("the window's surface was lost: {error}")),
                }
                return;
            }
            // Minimised, behind other windows, or slow: try at the next frame.
            _ => return,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gpu.view_format),
            ..Default::default()
        });
        let size = (gpu.config.width, gpu.config.height);
        gpu.renderer.draw(
            &gpu.device,
            &gpu.queue,
            &view,
            size,
            self.camera.view_projection(size),
            self.camera.position.to_array(),
        );
        gpu.window.pre_present_notify();
        gpu.queue.present(frame);
        if suboptimal {
            gpu.surface.configure(&gpu.device, &gpu.config);
        }
    }

    fn pressed(&mut self, event_loop: &ActiveEventLoop, key: KeyCode) {
        let alt = [KeyCode::AltLeft, KeyCode::AltRight]
            .iter()
            .any(|k| self.keys.contains(k));
        match key {
            KeyCode::F11 => self.act(Action::Fullscreen),
            KeyCode::Enter | KeyCode::NumpadEnter if alt => self.act(Action::Fullscreen),
            KeyCode::Escape if self.looking => self.set_looking(false),
            // A page is not closed from inside it.
            KeyCode::Escape if cfg!(not(target_arch = "wasm32")) => event_loop.exit(),
            KeyCode::KeyN | KeyCode::PageDown => self.act(Action::NextLevel),
            KeyCode::KeyP | KeyCode::PageUp => self.act(Action::PreviousLevel),
            KeyCode::KeyR => self.act(Action::Reset),
            KeyCode::KeyF => self.act(Action::ToggleFlying),
            KeyCode::Space => self.act(Action::Use),
            _ => {}
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.started {
            return;
        }
        self.started = true;
        let window = match self.make_window(event_loop) {
            Ok(window) => window,
            Err(error) => return self.fail(event_loop, error),
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Err(error) = self.use_gpu(pollster::block_on(connect(window))) {
            self.fail(event_loop, error);
        }
        // The browser cannot wait here: the device arrives later, and the next frame takes it up.
        #[cfg(target_arch = "wasm32")]
        {
            let pending = self.pending.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let gpu = connect(window.clone()).await;
                *pending.borrow_mut() = Some(gpu);
                window.request_redraw();
            });
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu
                    && size.width > 0
                    && size.height > 0
                {
                    gpu.config.width = size.width;
                    gpu.config.height = size.height;
                    gpu.surface.configure(&gpu.device, &gpu.config);
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(key),
                        state,
                        repeat,
                        ..
                    },
                ..
            } => match state {
                ElementState::Pressed => {
                    self.keys.insert(key);
                    if !repeat {
                        self.pressed(event_loop, key);
                    }
                }
                ElementState::Released => {
                    self.keys.remove(&key);
                }
            },
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => self.set_looking(true),
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                if !focused {
                    self.keys.clear();
                    self.set_looking(false);
                }
            }
            WindowEvent::RedrawRequested => {
                #[cfg(target_arch = "wasm32")]
                if self.gpu.is_none() {
                    let arrived = self.pending.borrow_mut().take();
                    match arrived.map(|gpu| self.use_gpu(gpu)) {
                        Some(Err(error)) => return self.fail(event_loop, error),
                        Some(Ok(())) => {}
                        None => return,
                    }
                }
                let now = Instant::now();
                let elapsed = (now - self.last_frame).as_secs_f32();
                self.last_frame = now;
                self.update(elapsed);
                self.draw();
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta } = event
            && self.looking
        {
            self.camera.yaw += delta.0 as f32 * 0.003;
            self.camera.pitch = (self.camera.pitch - delta.1 as f32 * 0.003).clamp(-1.5, 1.5);
        }
    }
}
