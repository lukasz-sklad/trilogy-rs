//! `trilogy-viewer`: walk or fly through the levels of your own copy of the game in a window (controls in
//! [`trilogy_viewer::app`]), or draw one frame of a level into a PNG file.

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::path::{Path, PathBuf};

    use anyhow::{Context, Result, bail};
    use clap::Parser;
    use glam::Vec3;
    use trilogy_viewer::app::{self, App, Camera, WALK_SPEED, note};
    use trilogy_viewer::bundle;
    use trilogy_viewer::campaign;
    use trilogy_viewer::choose::{self, Chooser};
    use trilogy_viewer::hud::{self, Hud};
    use trilogy_viewer::locate;
    use trilogy_viewer::overlay::Overlay;
    use trilogy_viewer::render::Renderer;
    use trilogy_viewer::scene::Said;
    use trilogy_viewer::weapons::WeaponState;

    /// What pictures without a window are drawn as.
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

    /// Walk through the levels of your own copy of the game. DATA is a folder (an installed copy or a copied CD),
    /// a CD image (.iso, .dmg, .bin) or its cue sheet.
    #[derive(Parser)]
    #[command(name = "trilogy-viewer", version)]
    struct Args {
        /// Your copy of the game. Left out: the one in this AppImage, if it has one, else the one used last, or one
        /// found in your home folder or on a memory card or USB drive (and remembered).
        data: Option<PathBuf>,
        /// The level to open, by its number (111 is the first)
        #[arg(long)]
        level: Option<String>,
        /// Start in this cell of the level, x,z as the window's title names it (39,100), not at the level's start
        #[arg(long, value_parser = parse_cell)]
        cell: Option<(u16, u16)>,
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
        /// Walk forward this many seconds before --screenshot, using switches and doors on the way and picking
        /// things up; at the level's exit the walk ends and what comes next is drawn from its start (to try walls,
        /// doors, switches, pickups and going on to the next mission)
        #[arg(long)]
        walk: Option<f32>,
        /// With --screenshot, draw the briefing of the level's mission as it awaits a key (after --walk, of the
        /// mission the walk ended on)
        #[arg(long)]
        briefing: bool,
        /// With --screenshot, draw the screen where games are saved, with the slots saved on this computer
        #[arg(long)]
        saves: bool,
        /// With --screenshot, draw the assessment of the level's mission all counted, as it awaits a key (after a
        /// --walk that reached the exit, of the mission the walk ended)
        #[arg(long)]
        assessment: bool,
        /// Open full screen (F11 or Alt+Enter switches)
        #[arg(long)]
        fullscreen: bool,
        /// Open with the menu where the copy of the game is chosen (as when none is found); with --screenshot, draw
        /// the menu
        #[arg(long)]
        choose: bool,
        /// Make an AppImage with your copy of the game in it, beside the AppImage this runs from, and quit. It is
        /// for you alone: never share it.
        #[arg(long)]
        make_appimage: bool,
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

    fn parse_cell(text: &str) -> Result<(u16, u16), String> {
        app::parse_cell(text).map_err(|error| format!("{error:#}"))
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

    /// A picture drawn without a window, to be written as a PNG.
    struct Offscreen {
        device: wgpu::Device,
        queue: wgpu::Queue,
        target: wgpu::Texture,
        size: (u32, u32),
    }

    impl Offscreen {
        fn new(size: (u32, u32)) -> Result<Self> {
            let instance = wgpu::Instance::default();
            let adapter = pollster::block_on(
                instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
            )
            .context("no graphics adapter")?;
            note(&format!("drawing with {}", app::adapter_name(&adapter)));
            let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("screenshot"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            Ok(Self {
                device,
                queue,
                target,
                size,
            })
        }

        fn view(&self) -> wgpu::TextureView {
            self.target.create_view(&Default::default())
        }

        /// Writes what was drawn into `out`.
        fn save(&self, out: &Path) -> Result<()> {
            let (width, height) = self.size;
            let row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
                * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size: u64::from(row) * u64::from(height),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = self.device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                self.target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: Some(height),
                    },
                },
                self.target.size(),
            );
            self.queue.submit([encoder.finish()]);
            let slice = buffer.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            self.device.poll(wgpu::PollType::wait_indefinitely())?;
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
    }

    /// Draws one frame of a level without a window and writes it as a PNG.
    fn screenshot(
        args: &Args,
        game: &mut trilogy_vfs::GameData,
        (levels, current): (&[String], usize),
        out: &Path,
    ) -> Result<()> {
        let mut scene = app::load_scene(game, &levels[current])?;
        let scene = &mut scene;
        let mut hud = app::read_hud(game, &levels[current]);
        let hud = &mut hud;
        let entry = scene.inventory.clone();
        // The level drawn: another when the walk goes on to the next mission.
        let mut here = current;
        // The assessment of the mission the walk ended, as the level's exit was reached.
        let mut ended = None;
        // How many steps of the walk (of a 60th) the player has been on the level drawn: a bonus mission's
        // countdown is that much on.
        let mut steps_on_level = 0u32;
        let offscreen = Offscreen::new(args.size)?;
        // --at, when given, says where the camera is, and the cell is not used.
        let mut camera = match args.cell.filter(|_| args.at.is_none()) {
            Some(cell) => Camera::at_cell(scene, cell).unwrap_or_else(|| {
                note(&format!(
                    "the level has no cell {},{} (it has {}×{}): drawn from the start",
                    cell.0, cell.1, scene.grid.width, scene.grid.depth
                ));
                Camera::at_start(scene)
            }),
            None => Camera::at_start(scene),
        };
        if let Some(at) = args.at {
            camera.position = Vec3::from(at);
        }
        if let Some([yaw, pitch]) = args.look {
            camera.yaw = yaw.to_radians();
            camera.pitch = pitch.to_radians();
        }
        if let Some(seconds) = args.walk {
            let tick = 1.0 / 60.0;
            let mut told = Vec::new();
            // What is where the player starts runs first, as in the window's first frame of a level (no time yet).
            // Then steps of a 60th (a part step at the end is left out), each moving the player first and then
            // running what is where they are now, as the window does.
            let mut exited = where_they_are(scene, &camera, hud, &mut told);
            for _ in 0..(seconds.clamp(0.0, 600.0) * 60.0) as usize {
                if exited || scene.inventory.dead {
                    break;
                }
                camera.walk(&scene.grid, camera.ahead() * WALK_SPEED * tick, tick);
                steps_on_level += 1;
                let standing_floor = camera.standing_floor(&scene.grid);
                scene.update_player(tick, standing_floor);
                scene.update(tick, camera.position.to_array());
                scene.update_enemies(tick, camera.position.to_array(), camera.right());
                hud.update(tick);
                if !scene.inventory.dead {
                    exited = where_they_are(scene, &camera, hud, &mut told);
                }
                if !exited && !scene.inventory.dead {
                    camera.move_doors_and_lifts(scene, tick, |_, _| {});
                }
            }
            if scene.inventory.dead {
                note(&format!(
                    "level {}: died; starting again",
                    app::code(&levels[here])
                ));
                match app::load_scene(game, &levels[here]) {
                    Ok(loaded) => {
                        *scene = loaded;
                        scene.inventory = entry;
                        *hud = app::read_hud(game, &levels[here]);
                        camera = Camera::at_start(scene);
                        steps_on_level = 0;
                        told.clear();
                        where_they_are(scene, &camera, hud, &mut told);
                    }
                    Err(error) => note(&format!("{error:#}")),
                }
            } else if exited {
                // The briefings are read only now, when a mission is judged.
                let campaign = app::read_campaign(game);
                if args.assessment {
                    ended = Some(app::read_assessment(game, &campaign, scene, &levels[here]));
                }
                let after = app::after_level(&campaign, scene, (levels, current), &entry);
                // As the window does: one that cannot be opened leaves the player where they are.
                match after.map(|(next, inventory)| {
                    (next, inventory, app::load_scene(game, &levels[next]))
                }) {
                    Some((next, inventory, Ok(loaded))) => {
                        *scene = loaded;
                        scene.inventory = inventory;
                        *hud = app::read_hud(game, &levels[next]);
                        camera = Camera::at_start(scene);
                        here = next;
                        steps_on_level = 0;
                        note(&format!(
                            "on level {} with {:?}",
                            app::code(&levels[next]),
                            scene.inventory
                        ));
                        // Its start too, as its first frame; an exit there is not taken.
                        told.clear();
                        where_they_are(scene, &camera, hud, &mut told);
                    }
                    Some((_, _, Err(error))) => note(&format!("{error:#}")),
                    None => {}
                }
            }
        }
        scene.place_enemies(camera.right());
        scene.sort_see_through(camera.position.to_array());
        let mut renderer = Renderer::new(&offscreen.device, FORMAT);
        renderer.load(&offscreen.device, &offscreen.queue, scene)?;
        note(&format!(
            "camera at {:?}, yaw {:.0}°, pitch {:.0}°",
            camera.position.to_array(),
            camera.yaw.to_degrees(),
            camera.pitch.to_degrees()
        ));
        renderer.draw(
            &offscreen.device,
            &offscreen.queue,
            &offscreen.view(),
            args.size,
            camera.view_projection(args.size),
            camera.position.to_array(),
        );
        let mut layer = hud::Layer::new(&offscreen.device, FORMAT);
        let briefing = if args.briefing {
            let campaign = app::read_campaign(game);
            let briefing = app::read_briefing(game, &campaign, &levels[here]);
            if briefing.is_none() {
                note(&format!(
                    "no briefing for level {}: its panels drawn",
                    app::code(&levels[here])
                ));
            }
            briefing
        } else {
            None
        };
        let saves = args
            .saves
            .then(|| app::read_saves(game, &levels[here], true))
            .flatten();
        let assessment = match ended {
            Some(ended) => ended,
            None if args.assessment => {
                let campaign = app::read_campaign(game);
                app::read_assessment(game, &campaign, scene, &levels[here])
            }
            None => None,
        };
        if args.assessment && assessment.is_none() {
            note("no assessment of this mission: the panels drawn");
        }
        let picture = match (saves, assessment, briefing) {
            (Some(mut screen), _, _) => screen.draw(args.size),
            // All counted: a key awaited (no more than three shares of 100, a frame each).
            (None, Some(mut assessment), _) => {
                for _ in 0..12 {
                    assessment.run(1.0);
                }
                assessment.draw(args.size)
            }
            // Up, and the level loaded: a key awaited.
            (None, None, Some(mut briefing)) => {
                briefing.run(1.0);
                briefing.draw(args.size);
                briefing.loaded();
                briefing.draw(args.size)
            }
            // A bonus mission's countdown, as far on as the player has been on the level.
            (None, None, None) => {
                let campaign = app::read_campaign(game);
                let mission = campaign.mission(app::code(&levels[here]));
                let countdown = mission
                    .and_then(campaign::time)
                    .map(|seconds| hud::Countdown::seconds(seconds - steps_on_level as f32 / 60.0));
                let weapons = app::read_weapon(game, scene.inventory.weapon);
                let state = WeaponState::default();
                let blips = scene.enemies.tracker_blips(
                    camera.position.to_array(),
                    camera.ahead().to_array(),
                    camera.right(),
                );
                hud.draw(
                    Some(hud::Status::of(&scene.inventory)),
                    state.drawn(&weapons, scene.inventory.weapon),
                    Some(&blips),
                    countdown,
                    args.size,
                )
            }
        };
        if let Some(picture) = picture {
            layer.write(&offscreen.device, &offscreen.queue, &picture);
        }
        layer.draw(&offscreen.device, &offscreen.queue, &offscreen.view());
        offscreen.save(out)
    }

    /// Runs what is where the player is, as the window does each frame of a walk: the switch or the door ahead
    /// (the walk uses all it meets), the cell's action, and what lies there to pick up (in the exit's cell too,
    /// before the level ends). Tells what came of it, once each time it changes (`told`, the last). Returns whether
    /// the level's exit was reached.
    fn where_they_are(
        scene: &mut trilogy_viewer::scene::Scene,
        camera: &Camera,
        hud: &mut Hud,
        told: &mut Vec<Said>,
    ) -> bool {
        let tell = |said: Vec<Said>, hud: &mut Hud| {
            for said in said {
                note(&said.to_string());
                hud.say(said);
            }
        };
        let mut exited = false;
        for said in [
            camera.use_ahead(scene),
            scene.walk_into([camera.position.x, camera.position.z]),
        ] {
            if !said.is_empty() && said != *told {
                told.clone_from(&said);
                exited |= said.contains(&Said::Exit);
                tell(said, hud);
            }
        }
        tell(scene.pick_up(camera.feet()), hud);
        exited
    }

    /// Draws the menu where a copy of the game is chosen, as it opens (over `copy` when one is open), into a PNG.
    fn menu_screenshot(args: &Args, copy: Option<&Path>, out: &Path) -> Result<()> {
        let offscreen = Offscreen::new(args.size)?;
        let mut overlay = Overlay::new(&offscreen.device, FORMAT);
        let mut chooser = Chooser::new(copy, copy.is_some());
        if copy.is_some() && bundle::offer().is_some() {
            chooser = chooser.offer_appimage();
        }
        let view = offscreen.view();
        let scale = choose::scale(args.size.1, 1.0);
        // The first frame lays the text out; the second is drawn as the window shows it.
        for _ in 0..2 {
            overlay.draw(
                &offscreen.device,
                &offscreen.queue,
                &view,
                args.size,
                scale,
                Some(choose::BACKGROUND),
                |ui| {
                    chooser.ui(ui);
                },
            );
        }
        offscreen.save(out)
    }

    pub fn main() -> Result<()> {
        let args = Args::parse();
        let data = args
            .data
            .clone()
            .or_else(bundle::game_inside)
            .or_else(locate::game);
        if args.make_appimage {
            return make_appimage(data);
        }
        if args.choose
            && let Some(out) = &args.screenshot
        {
            // As the window would: over the copy only if it opens.
            let copy = data.filter(|path| trilogy_vfs::open_game(path).is_ok());
            return menu_screenshot(&args, copy.as_deref(), out);
        }
        // None found: the window opens with the menu, to show where it is.
        let Some(data) = data else {
            if args.screenshot.is_some() {
                bail!(
                    "no copy of the game found: give its path (a CD image, its cue sheet or the game's \
                     folder), as in: trilogy-viewer /path/to/copy.iso"
                );
            }
            return App::without_game(args.fullscreen)
                .starting_at(args.level, args.cell)
                .run();
        };
        if let Some(out) = &args.screenshot {
            let (mut game, levels, current) = open(&args, &data)?;
            return screenshot(&args, &mut game, (&levels, current), out);
        }
        let found = open(&args, &data);
        // The copy opened and has the level asked for (not its first): what fails from here is that level.
        let level_failed = found.as_ref().is_ok_and(|&(_, _, current)| current != 0);
        let opened = found
            .and_then(|(game, levels, current)| App::new(game, levels, current, args.fullscreen))
            .map(|app| match args.cell {
                Some(cell) => app.in_cell(cell),
                None => app,
            });
        let app = match opened {
            Ok(app) => app.opened_from(&data),
            // A copy given by hand that does not open is an error (as for a script); one found or remembered,
            // or any with --choose, leaves the menu open to show another.
            Err(error) if args.choose || args.data.is_none() => {
                note(&format!("{}: {error:#}", data.display()));
                let app = App::failed_to_open(&data, &error, args.fullscreen)
                    .starting_at(args.level.clone(), args.cell);
                if level_failed {
                    app.level_failed_in(&data)
                } else {
                    app
                }
            }
            Err(error) => return Err(error),
        };
        let app = if args.choose { app.choose() } else { app };
        app.run()
    }

    /// Makes an AppImage with the copy of the game at `data` in it, beside the AppImage this runs from.
    fn make_appimage(data: Option<PathBuf>) -> Result<()> {
        let appimage = bundle::running_appimage()
            .context("--make-appimage works only in trilogy-rs's AppImage")?;
        let out = bundle::offer().context("the game is in this AppImage already")?;
        let copy = data.context(
            "no copy of the game found: give its path, as in: --make-appimage /path/to/copy.iso",
        )?;
        note(&format!("making {} with {}", out.display(), copy.display()));
        let mut told = 0;
        bundle::make(&appimage, &copy, &out, |done, of| {
            let tenths = done * 10 / of;
            if tenths > told {
                told = tenths;
                note(&format!("{}%", tenths * 10));
            }
        })?;
        note(&format!(
            "wrote {}: start that one from now on. Your copy of the game is in it: keep it to yourself, never \
             share it.",
            out.display()
        ));
        Ok(())
    }

    /// Opens the copy at `data`, and finds the level to begin with in it.
    fn open(args: &Args, data: &Path) -> Result<(trilogy_vfs::GameData, Vec<String>, usize)> {
        let game = trilogy_vfs::open_game(data)?;
        let levels = app::levels(&game);
        let current = app::find_level(&levels, args.level.as_deref())
            .with_context(|| format!("in {}", trilogy_vfs::Source::describe(&game)))?;
        // A copy given by hand is the one to open next time without it.
        if args.data.is_some() {
            locate::remember(data);
        }
        Ok((game, levels, current))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> anyhow::Result<()> {
    desktop::main()
}
