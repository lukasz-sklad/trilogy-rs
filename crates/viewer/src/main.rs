//! `trilogy-viewer`: walk or fly through the levels of your own copy of the game in a window (controls in
//! [`trilogy_viewer::app`]), or draw one frame of a level into a PNG file.

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
mod locate;

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::path::PathBuf;

    use anyhow::{Context, Result};
    use clap::Parser;
    use glam::Vec3;
    use trilogy_viewer::app::{self, App, Camera, WALK_SPEED, note};
    use trilogy_viewer::render::Renderer;
    use trilogy_viewer::scene::Scene;

    /// Walk through the levels of your own copy of the game. DATA is a folder (an installed copy or a copied CD),
    /// a CD image (.iso, .dmg, .bin) or its cue sheet.
    #[derive(Parser)]
    #[command(name = "trilogy-viewer", version)]
    struct Args {
        /// Your copy of the game. Left out: the one used last, or one found in your home folder or on a memory
        /// card or USB drive (and remembered).
        data: Option<PathBuf>,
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

    /// Draws one frame without a window and writes it as a PNG.
    fn screenshot(args: &Args, scene: &mut Scene, out: &std::path::Path) -> Result<()> {
        let instance = wgpu::Instance::default();
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .context("no graphics adapter")?;
        note(&format!("drawing with {}", app::adapter_name(&adapter)));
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
        scene.sort_see_through(camera.position.to_array());
        let mut renderer = Renderer::new(&device, format);
        renderer.load(&device, &queue, scene)?;
        note(&format!(
            "camera at {:?}, yaw {:.0}°, pitch {:.0}°",
            camera.position.to_array(),
            camera.yaw.to_degrees(),
            camera.pitch.to_degrees()
        ));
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
        note(&format!("wrote {}", out.display()));
        Ok(())
    }

    pub fn main() -> Result<()> {
        let args = Args::parse();
        let data = match &args.data {
            Some(path) => path.clone(),
            None => crate::locate::game()?,
        };
        let mut game = trilogy_vfs::open_game(&data)?;
        let levels = app::levels(&game);
        let current = app::find_level(&levels, args.level.as_deref())
            .with_context(|| format!("in {}", trilogy_vfs::Source::describe(&game)))?;
        // A copy given by hand is the one to open next time without it.
        if args.data.is_some() && !levels.is_empty() {
            crate::locate::remember(&data);
        }
        if let Some(out) = &args.screenshot {
            let mut scene = app::load_scene(&mut game, &levels[current])?;
            return screenshot(&args, &mut scene, out);
        }
        App::new(game, levels, current, args.fullscreen)?.run()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> anyhow::Result<()> {
    desktop::main()
}
