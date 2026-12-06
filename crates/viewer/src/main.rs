//! `trilogy-viewer`: walk or fly through the levels of your own copy of the game.
//!
//! Mouse: click to look around (Esc lets go). W A S D or the arrows: move; Shift faster; Space: open a door. F: fly
//! through walls and back (Space / E up, C / Q down when flying). N / Page Down: next level, P / Page Up: the one before; R: back to
//! the start. F11 or Alt+Enter: full screen.

mod animation;
mod clock;
mod doors;
mod lifts;
mod lighting;
mod render;
mod scene;
mod walk;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail};
use clap::Parser;
use glam::camera::rh::{proj, view};
use glam::{Mat4, Vec3};
use trilogy_formats::{level, psxt};
use trilogy_vfs::{GameData, Source};
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Fullscreen, Window, WindowId};

use render::Renderer;
use scene::Scene;

/// Walk through the levels of your own copy of the game. DATA is a folder (an installed copy or a copied CD),
/// a CD image (.iso, .dmg, .bin) or its cue sheet.
#[derive(Parser)]
#[command(name = "trilogy-viewer", version)]
struct Args {
    data: PathBuf,
    /// The level to open, by its number (111 is the first)
    #[arg(long)]
    level: Option<String>,
    /// Draw one frame into this PNG file and quit, without a window
    #[arg(long)]
    screenshot: Option<PathBuf>,
    /// Where to look from for --screenshot: x,y,z in world units (default: the start)
    #[arg(long, value_parser = parse_triple, allow_hyphen_values = true)]
    at: Option<[f32; 3]>,
    /// Which way to look for --screenshot: yaw,pitch in degrees
    #[arg(long, value_parser = parse_pair, allow_hyphen_values = true)]
    look: Option<[f32; 2]>,
    /// Picture size for --screenshot
    #[arg(long, default_value = "1280x720", value_parser = parse_size)]
    size: (u32, u32),
    /// Walk forward this many seconds before --screenshot, opening doors on the way (to try walls and doors)
    #[arg(long)]
    walk: Option<f32>,
    /// Open full screen (F11 or Alt+Enter switches)
    #[arg(long)]
    fullscreen: bool,
}

fn parse_numbers<const N: usize>(text: &str, separator: char) -> Result<[f32; N], String> {
    let numbers: Vec<f32> = text
        .split(separator)
        .map(|n| n.trim().parse::<f32>().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    numbers
        .try_into()
        .map_err(|_| format!("{N} numbers wanted, separated by '{separator}'"))
}

fn parse_triple(text: &str) -> Result<[f32; 3], String> {
    parse_numbers(text, ',')
}

fn parse_pair(text: &str) -> Result<[f32; 2], String> {
    parse_numbers(text, ',')
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let [w, h] = parse_numbers::<2>(text, 'x')?;
    if !(16.0..=8192.0).contains(&w) || !(16.0..=8192.0).contains(&h) {
        return Err("16 to 8192 pixels each way".into());
    }
    Ok((w as u32, h as u32))
}

/// The game's levels: `SECTnn/LnnnLEV.MAP`, in order.
fn levels(game: &GameData) -> Vec<String> {
    game.files()
        .into_iter()
        .filter(|f| {
            let name = f.rsplit('/').next().unwrap_or(f);
            name.len() == 11 && name.starts_with('L') && name.ends_with("LEV.MAP")
        })
        .collect()
}

/// The level's number, `111` for `SECT11/L111LEV.MAP`.
fn code(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.get(1..4).unwrap_or(name)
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
            Some(Err(error)) => eprintln!("{path}: {kind} model {number}: {error}"),
            None => {}
        }
    }
    models
}

fn load_scene(game: &mut GameData, path: &str) -> Result<Scene> {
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
        eprintln!("{path}: {problem}");
    }
    eprintln!(
        "{path}: {}×{} cells, {} triangles, {} faces left out, {} doors, {} lifts, {} texture layers",
        map.grid.width,
        map.grid.depth,
        scene.indices.len() / 3,
        scene.skipped,
        scene.doors.len(),
        scene.lifts.len(),
        scene.layers.len()
    );
    Ok(scene)
}

/// Walking speed, world units a second (a cell is 512); Shift doubles it.
const WALK_SPEED: f32 = 1536.0;
/// Flying speed; Shift makes it three times as fast.
const FLY_SPEED: f32 = 2048.0;

#[derive(Debug, Clone, Copy)]
struct Camera {
    position: Vec3,
    /// Radians; 0 looks along +z.
    yaw: f32,
    pitch: f32,
}

impl Camera {
    fn at_start(scene: &Scene) -> Self {
        Self {
            position: Vec3::from(scene.start()),
            yaw: scene.start_yaw,
            pitch: 0.0,
        }
    }

    /// Where the camera looks, level with the floor.
    fn ahead(&self) -> Vec3 {
        Vec3::new(-self.yaw.sin(), 0.0, self.yaw.cos())
    }

    /// Opens the doors and sends the lifts within reach.
    fn use_within_reach(&self, scene: &mut Scene) {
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
    fn move_doors_and_lifts(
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
    fn walk(&mut self, grid: &trilogy_formats::level::Grid, by: Vec3, seconds: f32) {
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

    fn view_projection(&self, size: (u32, u32)) -> Mat4 {
        let aspect = size.0 as f32 / size.1.max(1) as f32;
        // wgpu's clip space is DirectX's: y up, depth 0 to 1.
        let projection = proj::directx::perspective(70f32.to_radians(), aspect, 16.0, 60_000.0);
        projection * view::look_to_mat4(self.position, self.forward(), Vec3::Y)
    }
}

fn adapter_name(adapter: &wgpu::Adapter) -> String {
    let info = adapter.get_info();
    format!("{} ({:?})", info.name, info.backend)
}

/// Draws one frame without a window and writes it as a PNG.
fn screenshot(args: &Args, scene: &mut Scene, out: &std::path::Path) -> Result<()> {
    let instance = wgpu::Instance::default();
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .context("no graphics adapter")?;
    eprintln!("drawing with {}", adapter_name(&adapter));
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let (width, height) = args.size;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screenshot"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut camera = Camera::at_start(scene);
    if let Some(at) = args.at {
        camera.position = Vec3::from(at);
    }
    if let Some([yaw, pitch]) = args.look {
        camera.yaw = yaw.to_radians();
        camera.pitch = pitch.to_radians();
    }
    if let Some(seconds) = args.walk {
        let tick = 1.0 / 60.0;
        // Steps of a 60th: a part step at the end is left out.
        for _ in 0..(seconds.clamp(0.0, 600.0) * 60.0) as usize {
            scene.update(tick);
            camera.use_within_reach(scene);
            camera.move_doors_and_lifts(scene, tick, |_, _| {});
            camera.walk(&scene.grid, camera.ahead() * WALK_SPEED * tick, tick);
        }
    }
    let mut renderer = Renderer::new(&device, format);
    renderer.load(&device, &queue, scene)?;
    eprintln!(
        "camera at {:?}, yaw {:.0}°, pitch {:.0}°",
        camera.position.to_array(),
        camera.yaw.to_degrees(),
        camera.pitch.to_degrees()
    );
    let view = target.create_view(&Default::default());
    renderer.draw(
        &device,
        &queue,
        &view,
        (width, height),
        camera.view_projection((width, height)),
        camera.position.to_array(),
    );
    let row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        target.size(),
    );
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely())?;
    let mapped = slice.get_mapped_range()?;
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for line in mapped.chunks(row as usize).take(height as usize) {
        pixels.extend_from_slice(&line[..(width * 4) as usize]);
    }
    if let Some(folder) = out.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(out)?);
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    eprintln!("wrote {}", out.display());
    Ok(())
}

struct Gpu {
    /// Kept to make the surface anew when it is lost.
    instance: wgpu::Instance,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
}

struct App {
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
    gpu: Option<Gpu>,
    /// Whether the window opens full screen.
    fullscreen: bool,
    keys: HashSet<KeyCode>,
    looking: bool,
    last_frame: Instant,
    error: Option<anyhow::Error>,
}

impl App {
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
                eprintln!("no room to stand here, nor where flying began: still flying");
                return;
            }
            self.camera.position = self.took_off;
        }
        self.walking = !self.walking;
        if let Some(gpu) = &self.gpu {
            gpu.window.set_title(&self.title());
        }
    }

    /// Goes `step` levels on (back when negative), past any that cannot be opened.
    fn switch(&mut self, step: isize) {
        let count = self.levels.len() as isize;
        let mut next = self.current as isize;
        for _ in 0..count {
            next = (next + step).rem_euclid(count);
            match self.open_level(next as usize) {
                Ok(()) => return,
                Err(error) => eprintln!("{error:#}"),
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
        if let Some(gpu) = &self.gpu {
            gpu.window.set_title(&self.title());
        }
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
    }

    fn toggle_fullscreen(&self) {
        if let Some(gpu) = &self.gpu {
            let full = gpu.window.fullscreen().is_some();
            gpu.window
                .set_fullscreen((!full).then_some(Fullscreen::Borderless(None)));
        }
    }

    fn start_gpu(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        // Maximised: the picture is drawn at the window's size, so a larger window is a sharper picture.
        let window = Arc::new(
            event_loop.create_window(
                Window::default_attributes()
                    .with_title(self.title())
                    .with_inner_size(winit::dpi::LogicalSize::new(1280, 800))
                    .with_maximized(true)
                    .with_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None))),
            )?,
        );
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone())?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .context("no graphics adapter for this window")?;
        eprintln!("drawing with {}", adapter_name(&adapter));
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        let size = window.inner_size();
        let config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| anyhow!("the window cannot be drawn into"))?;
        surface.configure(&device, &config);
        let mut renderer = Renderer::new(&device, config.format);
        renderer.load(&device, &queue, &self.scene)?;
        self.gpu = Some(Gpu {
            instance,
            window,
            surface,
            device,
            queue,
            config,
            renderer,
        });
        Ok(())
    }

    /// Runs the viewer on by the `elapsed` seconds since the last frame. Moving (the camera, doors and lifts) takes
    /// no more than a tenth of a second at once, so that a slow frame does not carry through walls; lights and
    /// animated textures take the time as it is.
    fn update(&mut self, elapsed: f32) {
        let seconds = elapsed.min(0.1);
        let held = |codes: &[KeyCode]| codes.iter().any(|c| self.keys.contains(c));
        let fast = held(&[KeyCode::ShiftLeft, KeyCode::ShiftRight]);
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
        let mut motion = Vec3::ZERO;
        if held(&[KeyCode::KeyW, KeyCode::ArrowUp]) {
            motion += forward;
        }
        if held(&[KeyCode::KeyS, KeyCode::ArrowDown]) {
            motion -= forward;
        }
        if held(&[KeyCode::KeyD]) {
            motion += right;
        }
        if held(&[KeyCode::KeyA]) {
            motion -= right;
        }
        if self.walking {
            let by = motion.normalize_or_zero() * speed * seconds;
            self.camera.walk(&self.scene.grid, by, seconds);
        } else {
            if held(&[KeyCode::Space, KeyCode::KeyE]) {
                motion += Vec3::Y;
            }
            if held(&[KeyCode::KeyC, KeyCode::KeyQ]) {
                motion -= Vec3::Y;
            }
            self.camera.position += motion.normalize_or_zero() * speed * seconds;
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
        let cell = self
            .scene
            .grid
            .locate(self.camera.position.x as i32, self.camera.position.z as i32);
        if cell != self.cell {
            self.cell = cell;
            if let Some(gpu) = &self.gpu {
                gpu.window.set_title(&self.title());
            }
        }
        // The arrows turn when the mouse is not looking.
        let turn = 2.0 * seconds;
        if held(&[KeyCode::ArrowLeft]) {
            self.camera.yaw -= turn;
        }
        if held(&[KeyCode::ArrowRight]) {
            self.camera.yaw += turn;
        }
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
                    Err(error) => eprintln!("the window's surface was lost: {error}"),
                }
                return;
            }
            // Minimised, behind other windows, or slow: try at the next frame.
            _ => return,
        };
        let view = frame.texture.create_view(&Default::default());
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
            KeyCode::F11 => self.toggle_fullscreen(),
            KeyCode::Enter | KeyCode::NumpadEnter if alt => self.toggle_fullscreen(),
            KeyCode::Escape if self.looking => self.set_looking(false),
            KeyCode::Escape => event_loop.exit(),
            KeyCode::KeyN | KeyCode::PageDown => self.switch(1),
            KeyCode::KeyP | KeyCode::PageUp => self.switch(-1),
            KeyCode::KeyR => self.reset(),
            KeyCode::KeyF => self.toggle_walking(),
            KeyCode::Space if self.walking => self.camera.use_within_reach(&mut self.scene),
            _ => {}
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_none()
            && let Err(error) = self.start_gpu(event_loop)
        {
            self.error = Some(error);
            event_loop.exit();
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
            WindowEvent::Focused(false) => {
                self.keys.clear();
                self.set_looking(false);
            }
            WindowEvent::RedrawRequested => {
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

fn main() -> Result<()> {
    let args = Args::parse();
    let mut game = trilogy_vfs::open_game(&args.data)?;
    let levels = levels(&game);
    if levels.is_empty() {
        bail!("no levels in {}", game.describe());
    }
    let current = match &args.level {
        Some(wanted) => levels
            .iter()
            .position(|l| code(l).eq_ignore_ascii_case(wanted))
            .ok_or_else(|| {
                let codes: Vec<&str> = levels.iter().map(|l| code(l)).collect();
                anyhow!("no level {wanted}; there are {}", codes.join(" "))
            })?,
        None => 0,
    };
    let mut scene = load_scene(&mut game, &levels[current])?;
    if let Some(out) = &args.screenshot {
        return screenshot(&args, &mut scene, out);
    }
    let camera = Camera::at_start(&scene);
    let mut app = App {
        game,
        levels,
        current,
        scene,
        camera,
        walking: true,
        took_off: camera.position,
        cell: None,
        gpu: None,
        fullscreen: args.fullscreen,
        keys: HashSet::new(),
        looking: false,
        last_frame: Instant::now(),
        error: None,
    };
    let event_loop = EventLoop::new()?;
    event_loop.run_app(&mut app)?;
    match app.error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
