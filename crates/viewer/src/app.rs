//! The viewer's window: a level drawn, walking and flying through it, doors and lifts at Space, the levels one after
//! another. The same on the desktop and in the browser; only how the window and the graphics device are made, and
//! where messages go, differ.
//!
//! Mouse: click to look around, left button fires once looking (Esc lets go). W A S D or the arrows: move;
//! Shift faster; Ctrl: fire; Space: use the switch or the door ahead (the level's logic says what it does,
//! [`crate::logic`]). L: switch on a shoulder lamp or night-vision goggles. F: fly through walls and back (Space /
//! E up, C / Q down when flying). N / Page Down: next level, P / Page Up:
//! the one before; R: back to the start. F11 or Alt+Enter: full screen. O: the menu, where another copy of the game
//! is chosen (on the desktop, see [`crate::choose`]; it also opens when no copy was found). A gamepad works too (see
//! [`crate::pad`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};

use crate::audio::{self, Audio, Bank};
use glam::camera::rh::{proj, view};
use glam::{Mat4, Vec3};
use trilogy_formats::{bank, level, palette, psxt, text};
use trilogy_vfs::{GameData, Source};
use web_time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Fullscreen, Window, WindowId};

use crate::assessment::{self, Assessment};
use crate::briefing::{self, Briefing};
use crate::campaign::{self, After, Campaign};
#[cfg(not(target_arch = "wasm32"))]
use crate::choose::{Choice, Chooser};
use crate::clock::{Clock, TICKS};
use crate::enemies::{self, EnemyArt};
use crate::hud::{self, Hud};
use crate::inventory::{Inventory, Lit};
use crate::logic::Said;
#[cfg(not(target_arch = "wasm32"))]
use crate::overlay::Overlay;
use crate::pad::{Action, PadInput, Pads};
use crate::render::Renderer;
use crate::saves::{self, Chosen};
use crate::scene::{self, Scene};
use crate::walk;
use crate::weapons::{self, WeaponArt, WeaponState};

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

/// How the mission of level `code` ended, as the player is told: where it leads, from how much of what it asks
/// was done ([`Scene::objectives`]). `None` for a level that is not one of the game's missions.
pub fn judge(campaign: &Campaign, scene: &Scene, code: &str) -> Option<After> {
    let Some(mission) = campaign.mission(code) else {
        note(&format!(
            "level {code} is not one of the game's missions: its exit leads nowhere"
        ));
        return None;
    };
    let kinds = campaign::objectives(mission);
    let percent = scene.objectives(kinds);
    let after = campaign.after(mission, percent);
    let done = format!("{percent}% of what it asks done");
    let next = match after {
        After::Next(next) => format!(
            "on to {}",
            campaign.code(next).map(dotted).unwrap_or_default()
        ),
        After::Again => "not enough: it starts again".into(),
        After::End => "the last mission".into(),
    };
    note(&format!("mission {}: {done}; {next}", dotted(code)));
    Some(after)
}

/// Where the player goes when level `current` of `levels` is done: to the next mission's level with what they have
/// (all but what belongs to the level), or to the same level with `entry`, what they had as it began, when too
/// little of what its mission asks was done. `None` when it leads nowhere: not one of the game's missions, the last
/// one, or the next one's level is not in the copy.
pub fn after_level(
    campaign: &Campaign,
    scene: &Scene,
    (levels, current): (&[String], usize),
    entry: &Inventory,
) -> Option<(usize, Inventory)> {
    match judge(campaign, scene, code(&levels[current]))? {
        After::Next(next) => {
            let next = campaign.code(next)?;
            let Some(index) = levels.iter().position(|level| code(level) == next) else {
                note(&format!("this copy has no level {next}"));
                return None;
            };
            let mut inventory = scene.inventory.clone();
            inventory.next_level();
            Some((index, inventory))
        }
        After::Again => Some((current, entry.clone())),
        After::End => None,
    }
}

/// A level's number as the game writes its mission: `112` as `1.1.2`.
fn dotted(code: &str) -> String {
    code.chars().map(String::from).collect::<Vec<_>>().join(".")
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

/// A cell of a level as the title names it: two numbers, x and z, with anything that is not a digit between them
/// (`39,100`, `39.100`, `39-100`).
pub fn parse_cell(text: &str) -> Result<(u16, u16)> {
    let numbers: Vec<&str> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|number| !number.is_empty())
        .collect();
    let [x, z] = numbers[..] else {
        bail!("a cell is two numbers, x and z, as in 39,100: not {text:?}");
    };
    let number = |n: &str| {
        n.parse::<u16>()
            .with_context(|| format!("no cell {text:?}: {n} is too large"))
    };
    Ok((number(x)?, number(z)?))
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

/// Loads the level's sound bank and its CD track into `audio` (nothing when there is no audio).
pub fn load_audio(game: &mut GameData, path: &str, music_on: bool, audio: Option<&mut Audio>) {
    let Some(audio) = audio else { return };
    let code = code(path);
    let text = game
        .read(&format!("SFX/{code}SFX.TXT"))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let bank = text.map_or_else(
        |_| Bank::default(),
        |text| Bank::load(&text, &mut |name| game.read(name).ok()),
    );
    audio.set_bank(bank);
    let track = audio::music_track(code);
    let music = if track >= 2 {
        let ogg_names = [
            format!("Music/alien-{track:02}.ogg"),
            format!("alien-{track:02}.ogg"),
        ];
        let mut decoded = None;
        for candidate in &ogg_names {
            match game.read(candidate) {
                Ok(bytes) => {
                    let started = Instant::now();
                    match audio::Sound::from_ogg(&bytes) {
                        Ok(sound) => {
                            note(&format!(
                                "music: loaded {candidate} in {:.1} ms",
                                started.elapsed().as_secs_f64() * 1000.0
                            ));
                            decoded = Some(Arc::new(sound));
                            break;
                        }
                        Err(error) => note(&format!(
                            "music: cannot decode {candidate} after {:.1} ms: {error:#}",
                            started.elapsed().as_secs_f64() * 1000.0
                        )),
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => note(&format!("music: cannot read {candidate}: {error}")),
            }
        }
        if decoded.is_none() {
            let wav_names = [
                format!("Music/track{track:02}.wav"),
                format!("track{track:02}.wav"),
            ];
            for candidate in &wav_names {
                if let Ok(bytes) = game.read(candidate) {
                    match trilogy_formats::sound::parse_wav(&bytes) {
                        Ok(wav) => {
                            note(&format!("music: loaded {candidate}"));
                            decoded = Some(Arc::new(audio::Sound::from_wav(wav)));
                            break;
                        }
                        Err(error) => note(&format!("music: cannot decode {candidate}: {error}")),
                    }
                }
            }
        }
        if decoded.is_none() {
            note(&format!(
                "music: track {track:02} not found (expected Music/alien-{track:02}.ogg or Music/track{track:02}.wav)"
            ));
        }
        decoded
    } else {
        None
    };
    audio.set_music(music);
    audio.music(music_on);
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
        // Without them, switches, objects and pickups are not drawn; they still work.
        switches: read_switches(game, code.starts_with('3'))
            .inspect_err(|error| note(&format!("switches and objects not drawn: {error:#}")))
            .ok(),
        pickups: read_pickups(game)
            .inspect_err(|error| note(&format!("pickups not drawn: {error:#}")))
            .ok(),
    };
    let enemy_art = read_enemies(game, &map);
    // The effects' art (EXPLGFX.BND), when it can be read: a missing file is fine, a broken one is told.
    let effects = match game.read("GFX/EXPLGFX.BND") {
        Ok(bytes) => match psxt::parse(&bytes) {
            Ok(file) => Some(file),
            Err(error) => {
                note(&format!("effects not drawn: {error:#}"));
                None
            }
        },
        Err(_) => None,
    };
    let scene = scene::build_with_enemies(
        &map,
        &models,
        &pages,
        &enemy_art,
        code == "161",
        effects.as_ref(),
    );
    for problem in &scene.problems {
        note(&format!("{path}: {problem}"));
    }
    note(&format!(
        "{path}: {}×{} cells, {} triangles ({} see-through), {} faces left out, {} doors, {} lifts, {} pickups, \
         {} enemies, {} vents, {} objects, {} texture layers",
        map.grid.width,
        map.grid.depth,
        scene.indices.len() / 3,
        scene.see_through.len() / 3,
        scene.skipped,
        scene.doors.len(),
        scene.lifts.len(),
        scene.pickups.items.iter().flatten().count(),
        scene.enemies.items.iter().flatten().count(),
        scene.vents.items.iter().flatten().count(),
        scene.props.items.iter().flatten().count(),
        scene.layers.len()
    ));
    Ok(scene)
}

/// The models of a bundle of them, by the number in each one's name (`M000`...).
fn read_bundle_models(game: &mut GameData, path: &str) -> Result<HashMap<u8, level::Model>> {
    let data = game.read(path)?;
    Ok(bank::parse(&data)
        .with_context(|| format!("reading {path}"))?
        .entries
        .iter()
        .filter_map(|entry| {
            let number = std::str::from_utf8(entry.id.get(1..)?).ok()?.parse().ok()?;
            Some((number, level::parse_model(entry.data).ok()?))
        })
        .collect())
}

/// The pickups' models (`GFX/PICKMOD.BND`, by kind) and their textures (`GFX/PICKGFX.BND`).
fn read_pickups(game: &mut GameData) -> Result<scene::PickupModels> {
    let models = read_bundle_models(game, "GFX/PICKMOD.BND")?;
    let textures = "GFX/PICKGFX.BND";
    let textures =
        psxt::parse(&game.read(textures)?).with_context(|| format!("reading {textures}"))?;
    Ok(scene::PickupModels { models, textures })
}

/// The models of the switches on walls (`GFX/OBJ3D.BND`) and their textures (`LANGUAGE/PNL0GFX?.BND`, `PNL1` for
/// the `alien` ones of the third section), in the system's language where the game has it.
fn read_switches(game: &mut GameData, alien: bool) -> Result<scene::Switches> {
    let models = read_bundle_models(game, "GFX/OBJ3D.BND")?;
    let set = if alien { '1' } else { '0' };
    let textures = panel_file(&game.files(), set)
        .map(|(name, _)| name)
        .ok_or_else(|| anyhow!("no LANGUAGE/PNL{set}GFX?.BND"))?;
    let textures =
        psxt::parse(&game.read(&textures)?).with_context(|| format!("reading {textures}"))?;
    Ok(scene::Switches {
        models,
        textures,
        alien,
    })
}

/// The panel page of set `set` (`LANGUAGE/PNL{set}GFX?.BND`, `1` for the third section) and the letter of its
/// language: in the system's language where the copy has it, else in English, else in the one it has.
fn panel_file(files: &[String], set: char) -> Option<(String, char)> {
    [language_letter(), 'E']
        .into_iter()
        .map(|letter| (format!("LANGUAGE/PNL{set}GFX{letter}.BND"), letter))
        .find(|(name, _)| files.contains(name))
        .or_else(|| {
            let prefix = format!("LANGUAGE/PNL{set}GFX");
            files.iter().find_map(|name| {
                let letter = name.strip_prefix(&prefix)?.strip_suffix(".BND")?;
                let mut letters = letter.chars();
                let letter = letters.next().filter(|_| letters.next().is_none())?;
                Some((name.clone(), letter))
            })
        })
}

/// The panels and the game's messages for level `path` ([`crate::hud`]): the panel page of its section
/// (`LANGUAGE/PNL0GFX?.BND`, `PNL1` in the third), and the string table in the same language. Without either, a
/// HUD with no panels, or no messages.
pub fn read_hud(game: &mut GameData, path: &str) -> Hud {
    let Some((art, letter)) = read_panels(game, path) else {
        return Hud::default();
    };
    let lines = read_strings(game, letter)
        .map(|data| text::parse_string_table(&data))
        .unwrap_or_default();
    Hud::new(art, lines)
}

/// The set of panels level `path` has: `1` for the third chapter's, `0` for the others'.
fn panel_set(path: &str) -> char {
    if code(path).starts_with('3') {
        '1'
    } else {
        '0'
    }
}

/// The panel page of level `path`'s section ([`read_hud`]), if it can be read, and the letter of its language;
/// `None` when the copy has no panel page.
fn read_panels(game: &mut GameData, path: &str) -> Option<(Option<hud::Art>, char)> {
    let set = panel_set(path);
    let Some((panels, letter)) = panel_file(&game.files(), set) else {
        note(&format!("no LANGUAGE/PNL{set}GFX?.BND: no panels"));
        return None;
    };
    let art = game
        .read(&panels)
        .map_err(anyhow::Error::from)
        .and_then(|data| psxt::parse(&data).with_context(|| format!("reading {panels}")))
        .map(|file| hud::Art::new(&file))
        .inspect_err(|error| note(&format!("no panels: {error:#}")))
        .ok()
        .flatten();
    Some((art, letter))
}

/// The game's string table in the language of letter `letter`, as it is in the file.
fn read_strings(game: &mut GameData, letter: char) -> Option<Vec<u8>> {
    let strings = match letter {
        'F' => "LANGUAGE/FREN.BIN",
        'I' => "LANGUAGE/ITAL.BIN",
        'S' => "LANGUAGE/SPAN.BIN",
        _ => "LANGUAGE/ENGL.BIN",
    };
    game.read(strings)
        .inspect_err(|error| note(&format!("no messages: {error:#}")))
        .ok()
}

/// The briefing before level `path`'s mission ([`crate::briefing`]): its text from the briefings in the language
/// of the panels (else in English, else in another), the chapter's picture, the game's lines and the panels' small
/// font. `None` when the level is no mission of the campaign, or the copy has no font to write it with.
pub fn read_briefing(game: &mut GameData, campaign: &Campaign, path: &str) -> Option<Briefing> {
    let mission = campaign.mission(code(path))?;
    let Some((Some(art), letter)) = read_panels(game, path) else {
        note("no font for the briefing: none shown");
        return None;
    };
    let lines = read_strings(game, letter)
        .map(|data| data.split(|&b| b == 0).map(<[u8]>::to_vec).collect())
        .unwrap_or_default();
    let files = game.files();
    let mut names: Vec<String> = [letter, 'E']
        .into_iter()
        .map(|letter| format!("LANGUAGE/MISSION{letter}.TXT"))
        .collect();
    names.extend(
        files
            .iter()
            .filter(|name| name.starts_with("LANGUAGE/MISSION") && name.ends_with(".TXT"))
            .cloned(),
    );
    let text = names
        .iter()
        .filter(|name| files.contains(name))
        .find_map(|name| {
            game.read(name)
                .inspect_err(|error| note(&format!("{name}: {error}")))
                .ok()
                .and_then(|data| briefing::text(&data, mission))
        })
        .unwrap_or_else(|| {
            note(&format!("no briefing for mission {}", mission + 1));
            Vec::new()
        });
    let file = briefing::picture_file(mission);
    let picture = game
        .read(file)
        .map_err(anyhow::Error::from)
        .and_then(|data| psxt::parse(&data).with_context(|| format!("reading {file}")))
        .map(|file| briefing::picture(&file.pages))
        .unwrap_or_else(|error| {
            note(&format!("no picture for the briefing: {error:#}"));
            Vec::new()
        });
    Some(Briefing::new(art, picture, text, lines))
}

/// The screen where games are saved (else loaded) at level `path` ([`crate::saves`]): in the panels' small font,
/// with the game's lines. `None` when the copy has no font to write it with.
pub fn read_saves(game: &mut GameData, path: &str, saving: bool) -> Option<saves::Screen> {
    let Some((Some(art), letter)) = read_panels(game, path) else {
        note("no font for the saved games");
        return None;
    };
    let lines = read_strings(game, letter)
        .map(|data| data.split(|&b| b == 0).map(<[u8]>::to_vec).collect())
        .unwrap_or_default();
    Some(saves::Screen::new(art, lines, saves::names(), saving))
}

/// The assessment of level `path`'s mission as the player leaves `scene` ([`crate::assessment`]): the menus'
/// picture, font and colours, with the game's lines in the language of the panels. `None` when the level is no
/// mission of the campaign, the game shows none after it, or the copy has no font to write it with.
pub fn read_assessment(
    game: &mut GameData,
    campaign: &Campaign,
    scene: &Scene,
    path: &str,
) -> Option<Assessment> {
    let mission = campaign.mission(code(path))?;
    if !assessment::shown_after(mission) {
        return None;
    }
    let shares = scene.assessment(campaign::objectives(mission));
    note(&format!(
        "mission assessment: aliens {}%, secret areas {}%, mission {}%",
        shares[0], shares[1], shares[2]
    ));
    let mut pages = |name: &str| {
        game.read(name)
            .map_err(anyhow::Error::from)
            .and_then(|data| psxt::parse(&data).with_context(|| format!("reading {name}")))
            .inspect_err(|error| note(&format!("{error:#}")))
            .ok()
    };
    let Some(font) = pages(assessment::FONT_FILE)
        .as_ref()
        .and_then(assessment::Font::new)
    else {
        note("no font for the mission assessment: none shown");
        return None;
    };
    let picture = pages(assessment::PICTURE_FILE)
        .map(|file| file.pages)
        .unwrap_or_default();
    let colours = game
        .read(assessment::COLOURS_FILE)
        .map_err(anyhow::Error::from)
        .and_then(|data| {
            palette::parse_vga(&data)
                .with_context(|| format!("reading {}", assessment::COLOURS_FILE))
        })
        .inspect_err(|error| note(&format!("{error:#}")))
        .unwrap_or_default();
    let letter = panel_file(&game.files(), panel_set(path)).map_or('E', |(_, letter)| letter);
    let lines = read_strings(game, letter)
        .map(|data| data.split(|&b| b == 0).map(<[u8]>::to_vec).collect())
        .unwrap_or_default();
    Some(Assessment::new(
        font, &picture, &colours, lines, letter, shares,
    ))
}

/// The missions in order, from the headings of the copy's briefings (`LANGUAGE/MISSION?.TXT`): those in the
/// system's language, else in English, else in another language (the French ones have no headings), the first with
/// all the missions (a mission's place says what it asks); without, the one with the most. Without any, exits lead
/// nowhere.
pub fn read_campaign(game: &mut GameData) -> Campaign {
    let files = game.files();
    let mut names: Vec<String> = [language_letter(), 'E']
        .into_iter()
        .map(|letter| format!("LANGUAGE/MISSION{letter}.TXT"))
        .collect();
    names.extend(
        files
            .iter()
            .filter(|name| name.starts_with("LANGUAGE/MISSION") && name.ends_with(".TXT"))
            .cloned(),
    );
    let mut best = Campaign::default();
    for name in names.iter().filter(|name| files.contains(name)) {
        match game.read(name) {
            Ok(data) => {
                let campaign = Campaign::from_briefings(&text::decode_cp850(&data));
                if campaign.len() == campaign::MISSIONS {
                    return campaign;
                }
                if campaign.len() > best.len() {
                    best = campaign;
                }
            }
            Err(error) => note(&format!("{name}: {error}")),
        }
    }
    if best.is_empty() {
        note(
            "no briefings with the missions' headings (LANGUAGE/MISSION?.TXT): the levels' exits lead nowhere",
        );
    } else {
        note(&format!(
            "the briefings name {} of the {} missions: those after a missing one may be judged by another's rules",
            best.len(),
            campaign::MISSIONS
        ));
    }
    best
}

/// The letter the game's files in the system's language end with: French, Italian or Spanish, else English.
fn language_letter() -> char {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let language = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
            .unwrap_or_default();
        match language.get(..2) {
            Some("fr") => 'F',
            Some("it") => 'I',
            Some("es") => 'S',
            _ => 'E',
        }
    }
    #[cfg(target_arch = "wasm32")]
    'E'
}

fn read_weapon_into(game: &mut GameData, art: &mut WeaponArt, weapon: usize) {
    if let Some(path) = weapons::FILES.get(weapon) {
        match game
            .read(path)
            .map_err(anyhow::Error::from)
            .and_then(|data| WeaponArt::decode_weapon(weapon, &data))
        {
            Ok(sprites) => art.weapons[weapon] = Some(sprites),
            Err(error) => note(&format!("{path}: weapon sprites not loaded: {error:#}")),
        }
    }
}

/// Decodes only the single first-person weapon sprite bank `weapon`, skipping any missing or unreadable bundle
/// with a note.
pub fn read_weapon(game: &mut GameData, weapon: usize) -> WeaponArt {
    let mut art = WeaponArt::default();
    read_weapon_into(game, &mut art, weapon);
    art
}

/// Decodes the five first-person weapon sprite banks (`GFX/MM9.B16` etc.), skipping any missing or unreadable
/// bundle with a note.
pub fn read_weapons(game: &mut GameData) -> WeaponArt {
    let mut art = WeaponArt::default();
    for weapon in 0..weapons::FILES.len() {
        read_weapon_into(game, &mut art, weapon);
    }
    art
}

/// Decodes the enemy sprite banks (`NME/*.B16`) needed by `map`, skipping any missing or unreadable bundle
/// with a note.
pub fn read_enemies(game: &mut GameData, map: &level::Map) -> EnemyArt {
    let mut art = EnemyArt::default();
    let mut needed = [false; enemies::KINDS];
    for enemy in map.enemies().unwrap_or_default() {
        if let Some(slot) = usize::from(enemy.kind)
            .checked_sub(1)
            .filter(|&i| i < enemies::KINDS)
        {
            needed[slot] = true;
            if enemy.kind == 8 {
                needed[5] = true;
            } else if enemy.kind == 9 {
                needed[4] = true;
            }
        }
    }
    for (idx, load) in needed.into_iter().enumerate() {
        if !load {
            continue;
        }
        let kind = (idx + 1) as u8;
        let Some(path) = enemies::file_path(kind) else {
            continue;
        };
        match game
            .read(path)
            .map_err(anyhow::Error::from)
            .and_then(|data| EnemyArt::decode_kind(kind, &data))
        {
            Ok(sprites) => art.kinds[idx] = Some(sprites),
            Err(error) => note(&format!("{path}: enemy sprites not loaded: {error:#}")),
        }
    }
    art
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

    /// In the middle of cell `(x, z)` of the level, on its floor, looking as at the start. `None` when the level has
    /// no such cell.
    pub fn at_cell(scene: &Scene, (x, z): (u16, u16)) -> Option<Self> {
        scene.grid.cell(x, z)?;
        let (cx, floor, cz) = scene.grid.cell_centre(x, z);
        Some(Self {
            position: Vec3::new(cx as f32, floor as f32 + scene::EYE_HEIGHT, cz as f32),
            yaw: scene.start_yaw,
            pitch: 0.0,
        })
    }

    /// Where the player's feet are, under the camera.
    pub fn feet(&self) -> [f32; 3] {
        (self.position - Vec3::Y * scene::EYE_HEIGHT).to_array()
    }

    /// The cell kind under the player when standing on the floor rather than falling (`TRILOGY.EXE` at 0x65dd3).
    pub fn standing_floor(&self, grid: &level::Grid) -> Option<u8> {
        let at = [self.position.x, self.position.z];
        let floor = walk::floor(grid, at)?;
        if self.position.y - (floor as f32 + scene::EYE_HEIGHT) >= 16.0 {
            return None;
        }
        let (cell, _, _) = grid.cell_at(at[0].round() as i32, at[1].round() as i32)?;
        Some(cell.kind())
    }

    /// Where the camera looks, level with the floor.
    pub fn ahead(&self) -> Vec3 {
        Vec3::new(-self.yaw.sin(), 0.0, self.yaw.cos())
    }

    /// The camera's horizontal right vector for facing billboard sprites.
    pub fn right(&self) -> [f32; 3] {
        self.ahead().cross(Vec3::Y).normalize_or(Vec3::X).to_array()
    }

    /// Uses the switch or the door ahead. Returns what the player is told.
    pub fn use_ahead(&self, scene: &mut Scene) -> Vec<Said> {
        let ahead = self.ahead();
        scene.use_ahead(
            [self.position.x, self.position.z],
            self.position.y - scene::EYE_HEIGHT,
            [ahead.x, ahead.z],
        )
    }

    /// Fires a shot of the weapon in hand along the camera's forward direction. Returns what the player is told.
    pub fn shoot(&self, scene: &mut Scene) -> Vec<Said> {
        let weapon = scene.inventory.weapon;
        let damage = weapons::damage(weapon);
        scene.shoot(
            self.position.to_array(),
            self.forward().to_array(),
            damage,
            weapon,
        )
    }

    /// Throws one secondary weapon (the pulse rifle's grenade, or a seismic charge) along the camera's view.
    pub fn throw_grenade(&self, scene: &mut Scene) -> bool {
        scene.throw_grenade(self.position.to_array(), self.forward().to_array())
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
    /// What is shown over the level.
    hud: hud::Layer,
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
    let hud = hud::Layer::new(&device, view_format);
    Ok(Gpu {
        instance,
        window,
        surface,
        device,
        queue,
        config,
        view_format,
        renderer,
        hud,
    })
}

/// A mission about to start: its level, what the player carries into it, and the game's settings a loaded game
/// brings (taken once the level is open).
struct Next {
    index: usize,
    inventory: Inventory,
    settings: Option<u8>,
}

/// A copy of the game, and the level of it shown.
struct Viewer {
    /// The game's audio: `None` on machines without an output device (and on the web).
    audio: Option<Audio>,
    /// The music plays (M toggles it).
    music_on: bool,
    /// The flamethrower's looping stream is sounding.
    flame_on: bool,
    game: GameData,
    /// Where the copy was opened from (on the desktop): the menu opens there.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    copy: Option<std::path::PathBuf>,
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
    /// What walking into the cell the player is in told them: said once while they stay.
    told: Vec<Said>,
    /// What is shown over the level.
    hud: Hud,
    /// Decoded weapon sprite art and the current weapon's animation state.
    weapons_art: WeaponArt,
    weapon_state: WeaponState,
    /// The game's missions in order.
    campaign: Campaign,
    /// What the player had as the level began: they have it again when its mission starts again.
    entry: Inventory,
    /// The game's ticks left in a bonus mission, and the clock that counts them (as the world's, no more than a
    /// second at once).
    time_left: Option<u32>,
    clock: Clock,
    /// The level is done (its exit reached, its time up): what comes next is up to [`Viewer::finish`].
    finished: bool,
    /// The player died on this frame: what comes next is up to [`Viewer::died`].
    died: bool,
    /// The level has just begun: the time of the frame it began in was before it.
    begun: bool,
    /// The briefing of the mission about to begin, while it is shown: the level waits for it.
    briefing: Option<Briefing>,
    /// The mission the briefing is before, while its level is still to be loaded.
    next: Option<Next>,
    /// The assessment of the mission just done, while it is shown: the level waits for it, and the mission it
    /// leads to (none when it leads nowhere) begins after it.
    assessment: Option<Assessment>,
    after_assessment: Option<Next>,
    /// The screen where games are saved and loaded, while it is open: the level waits behind it.
    saves: Option<saves::Screen>,
    /// The game's settings, as a saved game brings them, for the games saved after it.
    settings: u8,
}

impl Viewer {
    /// `game` at level `current` of `levels`.
    fn new(mut game: GameData, levels: Vec<String>, current: usize) -> Result<Self> {
        let mut audio = Audio::new();
        load_audio(&mut game, &levels[current], true, audio.as_mut());
        let mut scene = load_scene(&mut game, &levels[current])?;
        let hud = read_hud(&mut game, &levels[current]);
        let weapons_art = read_weapons(&mut game);
        let campaign = read_campaign(&mut game);
        let camera = Camera::at_start(&scene);
        scene.place_enemies(camera.right());
        let mut viewer = Self {
            game,
            music_on: true,
            flame_on: false,
            audio,
            copy: None,
            levels,
            current,
            scene,
            camera,
            walking: true,
            took_off: camera.position,
            cell: None,
            told: Vec::new(),
            hud,
            weapons_art,
            weapon_state: WeaponState::default(),
            campaign,
            entry: Inventory::default(),
            time_left: None,
            clock: Clock::default(),
            finished: false,
            died: false,
            begun: false,
            briefing: None,
            next: None,
            assessment: None,
            after_assessment: None,
            saves: None,
            settings: saves::NEW_SETTINGS,
        };
        viewer.begin();
        // A mission of the campaign starts with its briefing, the level already loaded.
        viewer.briefing = read_briefing(
            &mut viewer.game,
            &viewer.campaign,
            &viewer.levels[viewer.current],
        );
        Ok(viewer)
    }

    /// The level has just begun: what the player has is kept for when its mission starts again, a bonus mission's
    /// time starts.
    fn begin(&mut self) {
        self.entry = self.scene.inventory.clone();
        self.weapon_state.sync(&self.scene.inventory);
        self.told.clear();
        self.finished = false;
        self.died = false;
        let mission = self.campaign.mission(code(&self.levels[self.current]));
        let seconds = mission.and_then(campaign::time);
        if let Some(seconds) = seconds {
            note(&format!("a bonus mission: {seconds:.0} seconds"));
        }
        self.time_left = seconds.map(|seconds| (seconds * TICKS) as u32);
        self.clock = Clock::default();
        self.begun = true;
    }

    /// After the level is done: on to the next mission with what the player has (all but what belongs to the
    /// level), or this one again as it began when too little of what it asks was done. The game assesses most
    /// missions first ([`Viewer::run_assessment`]); a mission's level loads under its briefing
    /// ([`Viewer::run_briefing`]).
    fn finish(&mut self, gpu: Option<&mut Gpu>) {
        self.finished = false;
        let after = after_level(
            &self.campaign,
            &self.scene,
            (&self.levels, self.current),
            &self.entry,
        );
        let next = after.map(|(index, inventory)| Next {
            index,
            inventory,
            settings: None,
        });
        self.assessment = read_assessment(
            &mut self.game,
            &self.campaign,
            &self.scene,
            &self.levels[self.current],
        );
        if self.assessment.is_some() {
            self.after_assessment = next;
        } else if let Some(next) = next {
            self.start_mission(next, gpu);
        }
    }

    /// When the player dies: restarts the current mission from its beginning with what they carried at its entry.
    fn died(&mut self, gpu: Option<&mut Gpu>) {
        self.died = false;
        self.finished = false;
        self.time_left = None;
        note(&format!(
            "level {}: died; starting again",
            code(&self.levels[self.current])
        ));
        let again = Next {
            index: self.current,
            inventory: self.entry.clone(),
            settings: None,
        };
        self.start_mission(again, gpu);
    }

    /// Whether a screen covers the level, which waits behind it: a briefing, an assessment, or the screen where
    /// games are saved.
    fn covered(&self) -> bool {
        self.briefing.is_some() || self.assessment.is_some() || self.saves.is_some()
    }

    /// Whether a screen that any key goes on from is up: an assessment or a briefing.
    fn awaits_key(&self) -> bool {
        self.assessment.is_some() || self.briefing.is_some()
    }

    /// A key or a button goes on from the assessment or the briefing on the screen.
    fn press(&mut self) {
        if let Some(assessment) = &mut self.assessment {
            assessment.press();
        } else if let Some(briefing) = &mut self.briefing {
            briefing.press();
        }
    }

    /// Runs the assessment on by `elapsed` seconds, a key or a button `pressed` or not: when it is over, the
    /// mission it leads to starts ([`Viewer::start_mission`]). Returns whether a level was loaded.
    fn run_assessment(&mut self, elapsed: f32, pressed: bool, gpu: Option<&mut Gpu>) -> bool {
        let Some(assessment) = &mut self.assessment else {
            return false;
        };
        assessment.run(elapsed);
        if pressed {
            assessment.press();
        }
        if !assessment.over() {
            return false;
        }
        self.assessment = None;
        self.hud.forget();
        let Some(next) = self.after_assessment.take() else {
            return false;
        };
        // With a briefing, the level loads under it later.
        self.start_mission(next, gpu);
        self.briefing.is_none()
    }

    /// Starts mission `next`: its level loads under its briefing ([`Viewer::run_briefing`]), or at once when it has
    /// none.
    fn start_mission(&mut self, next: Next, gpu: Option<&mut Gpu>) {
        self.briefing = read_briefing(&mut self.game, &self.campaign, &self.levels[next.index]);
        if self.briefing.is_some() {
            self.next = Some(next);
        } else if let Err(error) = self.enter(next, gpu) {
            note(&format!("{error:#}"));
        }
    }

    /// Opens the level of mission `next`, the player carrying what they carry into it, and takes the settings it
    /// brings; if it cannot be opened, nothing changes.
    fn enter(&mut self, next: Next, gpu: Option<&mut Gpu>) -> Result<()> {
        self.open_level(next.index, gpu, Some(next.inventory))?;
        if let Some(settings) = next.settings {
            self.settings = settings;
        }
        Ok(())
    }

    /// Opens the screen where games are saved (else loaded), not over another screen. Returns whether it opened.
    fn open_saves(&mut self, saving: bool) -> bool {
        if !self.covered() {
            self.saves = read_saves(&mut self.game, &self.levels[self.current], saving);
        }
        self.saves.is_some()
    }

    /// Closes the screen where games are saved: the level goes on, its panels drawn anew.
    fn close_saves(&mut self) {
        self.saves = None;
        self.hud.forget();
    }

    /// Does what was chosen on the screen where games are saved: saves the mission the player is in, with what they
    /// carry now, in its slot (as the game's menu does); or loads the game in its slot: its mission from the start
    /// (under its briefing) with what it carries. What cannot be done is said on the screen, which stays.
    fn saved_or_loaded(&mut self, chosen: Chosen, gpu: Option<&mut Gpu>) {
        let failed = match chosen {
            Chosen::Save { slot, name } => match self.save(slot, &name) {
                Ok(()) => return self.close_saves(),
                Err(error) => {
                    note(&format!("the game was not saved: {error:#}"));
                    saves::line::NOT_WRITTEN
                }
            },
            Chosen::Load { slot } => match self.load(slot) {
                Ok(next) => {
                    self.close_saves();
                    return self.start_mission(next, gpu);
                }
                Err(error) => {
                    note(&format!(
                        "the game in slot {slot} was not loaded: {error:#}"
                    ));
                    saves::line::INVALID
                }
            },
        };
        if let Some(screen) = &mut self.saves {
            screen.failed(failed);
        }
    }

    /// Whether the copy's briefings name all the missions: a saved game's mission is its place among them, so
    /// with one missing those after it would be taken for others.
    fn all_missions(&self) -> Result<()> {
        if self.campaign.len() != campaign::MISSIONS {
            bail!(
                "the copy's briefings name {} of the {} missions: a saved game's could be taken for another",
                self.campaign.len(),
                campaign::MISSIONS
            );
        }
        Ok(())
    }

    /// Saves the mission the player is in, with what they carry now, in slot `slot` named `name`.
    fn save(&self, slot: usize, name: &[u8]) -> Result<()> {
        self.all_missions()?;
        if self.scene.inventory.dead {
            bail!("cannot save after dying");
        }
        let code = code(&self.levels[self.current]);
        let mission = self
            .campaign
            .mission(code)
            .with_context(|| format!("level {code} is not one of the game's missions"))?;
        let saved = saves::saved(mission as u8, &self.scene.inventory, self.settings);
        saves::write(slot, &saves::file(name, saved))?;
        note(&format!(
            "saved in slot {slot} ({}): mission {}",
            saves::file_name(slot),
            dotted(code)
        ));
        Ok(())
    }

    /// The game saved in slot `slot`: the level of its mission, what the player carries into it and the settings it
    /// brings.
    fn load(&self, slot: usize) -> Result<Next> {
        self.all_missions()?;
        let file = saves::read(slot).with_context(|| format!("no {}", saves::file_name(slot)))?;
        let saved = trilogy_formats::save::read(&file)?.saved;
        let mission = usize::from(saved.mission);
        let code = self
            .campaign
            .code(mission)
            .with_context(|| format!("there is no mission {}", mission + 1))?;
        let index = self
            .levels
            .iter()
            .position(|path| self::code(path) == code)
            .with_context(|| format!("the copy has no level {code}"))?;
        note(&format!("loading slot {slot}: mission {}", dotted(code)));
        Ok(Next {
            index,
            inventory: saves::inventory(&saved),
            settings: Some(saves::settings(saved.settings, self.settings)),
        })
    }

    /// Runs the briefing on by `elapsed` seconds, a key or a button `pressed` or not: the level loads once the
    /// briefing has been shown saying so, and begins when it is over. Returns whether a level was loaded.
    fn run_briefing(&mut self, elapsed: f32, pressed: bool, gpu: Option<&mut Gpu>) -> bool {
        let Some(briefing) = &mut self.briefing else {
            return false;
        };
        briefing.run(elapsed);
        if pressed {
            briefing.press();
        }
        let loading = briefing.loading();
        let mut loaded = false;
        if loading && let Some(next) = self.next.take() {
            loaded = true;
            // One that cannot be opened leaves the player where they are, in the mission as it was (not begun
            // again): the briefing goes at once.
            if let Err(error) = self.enter(next, gpu) {
                note(&format!("{error:#}"));
                self.briefing = None;
                self.hud.forget();
                return loaded;
            }
        }
        let Some(briefing) = &mut self.briefing else {
            return loaded;
        };
        if loading {
            briefing.loaded();
        }
        if briefing.over() {
            self.briefing = None;
            // What the panels show is drawn anew over what the briefing left.
            self.hud.forget();
            self.begin();
        }
        loaded
    }

    /// Tells the player `said`: on the screen what the game shows, the rest (and all of it) in the terminal. The
    /// level's exit ends it.
    fn tell(&mut self, said: &[Said]) {
        for &said in said {
            note(&said.to_string());
            self.hud.say(said);
            self.finished |= said == Said::Exit;
        }
    }

    /// Uses the switch or the door ahead, and tells the player what came of it.
    fn use_ahead(&mut self) {
        let said = self.camera.use_ahead(&mut self.scene);
        self.tell(&said);
    }

    /// Throws one secondary weapon along the camera's view; returns whether one was thrown.
    fn throw_grenade(&mut self) -> bool {
        self.camera.throw_grenade(&mut self.scene)
    }

    /// The music on or off (M).
    fn toggle_music(&mut self) {
        self.music_on = !self.music_on;
        if let Some(audio) = &self.audio {
            audio.music(self.music_on);
        }
        note(if self.music_on {
            "music on"
        } else {
            "music off"
        });
    }

    /// Picks up what lies near the player and they want, telling them what.
    fn pick_up(&mut self) {
        let said = self.scene.pick_up(self.camera.feet());
        self.tell(&said);
    }

    /// Runs the action of the cell the player is in, telling them what came of it once while they stay.
    fn walk_into(&mut self) {
        let at = [self.camera.position.x, self.camera.position.z];
        let said = self.scene.walk_into(at);
        if said != self.told {
            self.tell(&said);
        }
        self.told = said;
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

    fn reset(&mut self) {
        self.camera = Camera::at_start(&self.scene);
        self.took_off = self.camera.position;
    }

    /// Puts the player in cell `cell` of the level: walking if there is room to stand there, else flying. Going
    /// straight to a cell, they skip the briefing.
    fn go_to(&mut self, cell: (u16, u16)) {
        self.briefing = None;
        self.assessment = None;
        self.after_assessment = None;
        self.saves = None;
        let Some(camera) = Camera::at_cell(&self.scene, cell) else {
            note(&format!(
                "level {} has no cell {},{} (it has {}×{}): at the start",
                code(&self.levels[self.current]),
                cell.0,
                cell.1,
                self.scene.grid.width,
                self.scene.grid.depth
            ));
            return;
        };
        self.camera = camera;
        self.took_off = camera.position;
        self.walking = walk::stands(&self.scene.grid, [camera.position.x, camera.position.z]);
        if !self.walking {
            note(&format!(
                "no room to stand in cell {},{}: flying (F lands)",
                cell.0, cell.1
            ));
        }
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
    }

    /// Goes `step` levels on (back when negative), past any that cannot be opened.
    fn switch(&mut self, step: isize, mut gpu: Option<&mut Gpu>) {
        let count = self.levels.len() as isize;
        let mut next = self.current as isize;
        for _ in 0..count {
            next = (next + step).rem_euclid(count);
            match self.open_level(next as usize, gpu.as_deref_mut(), None) {
                Ok(()) => return,
                Err(error) => note(&format!("{error:#}")),
            }
        }
    }

    /// Opens level `index`, the player with `inventory` (else as a new game starts), keeping the one shown if it
    /// cannot be.
    fn open_level(
        &mut self,
        index: usize,
        gpu: Option<&mut Gpu>,
        inventory: Option<Inventory>,
    ) -> Result<()> {
        let mut scene = load_scene(&mut self.game, &self.levels[index])?;
        if let Some(inventory) = inventory {
            scene.inventory = inventory;
        }
        let camera = Camera::at_start(&scene);
        scene.place_enemies(camera.right());
        if let Some(gpu) = gpu {
            gpu.renderer.load(&gpu.device, &gpu.queue, &scene)?;
        }
        load_audio(
            &mut self.game,
            &self.levels[index],
            self.music_on,
            self.audio.as_mut(),
        );
        self.hud = read_hud(&mut self.game, &self.levels[index]);
        self.scene = scene;
        self.current = index;
        self.reset();
        self.begin();
        Ok(())
    }

    /// Runs the level on by the `elapsed` seconds since the last frame, with the keys held and what the gamepads
    /// ask for. Moving (the camera, doors and lifts) takes no more than a tenth of a second at once, so that a slow
    /// frame does not carry through walls; lights and animated textures take the time as it is.
    fn update(
        &mut self,
        elapsed: f32,
        keys: &HashSet<KeyCode>,
        pad: &PadInput,
        mouse_fire: bool,
        gpu: Option<&Gpu>,
    ) {
        // A level opened in this frame (by the pad, before this update) starts its time from now.
        let elapsed = if std::mem::take(&mut self.begun) {
            0.0
        } else {
            elapsed
        };
        let seconds = elapsed.min(0.1);
        let held = |codes: &[KeyCode]| codes.iter().any(|c| keys.contains(c));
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
        let standing_floor = self
            .walking
            .then(|| self.camera.standing_floor(&self.scene.grid))
            .flatten();
        let was_dead = self.scene.inventory.dead;
        self.scene.update_player(elapsed, standing_floor);
        if !was_dead && self.scene.inventory.dead {
            self.died = true;
        }
        let can_fire = self.walking && !self.scene.inventory.dead;
        if !can_fire {
            self.weapon_state.clear_queued_fire();
        }
        let firing =
            (mouse_fire || held(&[KeyCode::ControlLeft, KeyCode::ControlRight]) || pad.fire)
                && can_fire;
        // The flamethrower's stream stops when the trigger is released or the weapon is put away.
        let flame_firing = firing && self.scene.inventory.weapon == 3;
        if self.flame_on && !flame_firing {
            self.flame_on = false;
            if let Some(audio) = &self.audio {
                audio.play_cue(crate::audio::Cue::WeaponStop("0503-fla"));
            }
        } else if flame_firing {
            self.flame_on = true;
        }
        let moving = self.walking && motion.length_squared() > 0.0;
        for _ in 0..self.weapon_state.run_ticks(elapsed) {
            if self.finished || self.scene.inventory.dead {
                break;
            }
            if self
                .weapon_state
                .step(&mut self.scene.inventory, firing, moving)
            {
                let said = self.camera.shoot(&mut self.scene);
                self.tell(&said);
            }
        }
        let was_dead = self.scene.inventory.dead;
        let changes = self.scene.update(elapsed, self.camera.position.to_array());
        for cue in changes.cues {
            if let Some(audio) = &self.audio {
                audio.play_cue(cue);
            }
        }
        if !changes.said.is_empty() {
            self.tell(&changes.said);
        }
        // A barrel's blast there can kill the player, as enemy attacks and floors can elsewhere.
        if !was_dead && self.scene.inventory.dead {
            self.died = true;
        }
        if let Some(left) = &mut self.time_left {
            *left = left.saturating_sub(self.clock.run(elapsed));
            if *left == 0 {
                self.time_left = None;
                note("the bonus mission's time is up");
                self.finished = true;
            }
        }
        let enemy_verts = if self.finished {
            None
        } else {
            let was_dead = self.scene.inventory.dead;
            let verts = self.scene.update_enemies(
                elapsed,
                self.camera.position.to_array(),
                self.camera.right(),
            );
            if !was_dead && self.scene.inventory.dead {
                self.died = true;
            }
            verts
        };
        self.hud.update(elapsed);
        if let Some(gpu) = gpu {
            if changes.lights {
                gpu.renderer
                    .write_lights(&gpu.queue, &self.scene.lights.colours());
            }
            if let Some(range) = changes.vertices {
                gpu.renderer
                    .write_vertices(&gpu.queue, range.start, &self.scene.vertices[range]);
            }
            for range in changes
                .panels
                .into_iter()
                .chain(changes.pickups)
                .chain(changes.objects)
                .chain(enemy_verts)
            {
                gpu.renderer
                    .write_vertices(&gpu.queue, range.start, &self.scene.vertices[range]);
            }
        }
        if self.walking && !self.scene.inventory.dead {
            if !self.finished {
                self.walk_into();
            }
            self.pick_up();
        }
        self.camera
            .move_doors_and_lifts(&mut self.scene, seconds, |first, vertices| {
                if let Some(gpu) = gpu {
                    gpu.renderer.write_vertices(&gpu.queue, first, vertices);
                }
            });
        if self.scene.sort_see_through(self.camera.position.to_array())
            && let Some(gpu) = gpu
        {
            gpu.renderer.write_see_through(&gpu.queue, &self.scene);
        }
        self.cell = self
            .scene
            .grid
            .locate(self.camera.position.x as i32, self.camera.position.z as i32);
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
}

/// Where to start in a copy of the game: a level (its number) and a cell of it, when asked for.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
struct Wanted {
    level: Option<String>,
    cell: Option<(u16, u16)>,
    /// The copies the level did not open in: chosen again, each opens at its first level (other copies still get
    /// the level and cell).
    failed_in: HashSet<std::path::PathBuf>,
}

/// A copy's path as the copies the level failed in are kept: the same copy reached another way is the same.
#[cfg(not(target_arch = "wasm32"))]
fn copy_key(path: &std::path::Path) -> std::path::PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

pub struct App {
    /// The copy of the game shown: none yet when it is to be chosen in the menu.
    viewer: Option<Viewer>,
    /// The menu where a copy of the game is chosen, while it is open.
    #[cfg(not(target_arch = "wasm32"))]
    chooser: Option<Chooser>,
    /// What draws the menu (made with the device).
    #[cfg(not(target_arch = "wasm32"))]
    overlay: Option<Overlay>,
    /// Where the mouse is in the window, when it is in it.
    #[cfg(not(target_arch = "wasm32"))]
    cursor: Option<winit::dpi::PhysicalPosition<f64>>,
    /// What was chosen in the menu at the last frame, to be done.
    #[cfg(not(target_arch = "wasm32"))]
    choice: Option<Choice>,
    /// An AppImage with the game being made.
    #[cfg(not(target_arch = "wasm32"))]
    making: Option<crate::bundle::Making>,
    /// How the making of the last one went, for the menu.
    #[cfg(not(target_arch = "wasm32"))]
    made: Option<crate::bundle::Progress>,
    /// Where to start in the first copy chosen in the menu, as the command line asked.
    #[cfg(not(target_arch = "wasm32"))]
    wanted: Wanted,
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
    mouse_fire: bool,
    pad_fire: bool,
    last_frame: Instant,
    error: Option<anyhow::Error>,
}

impl App {
    /// The viewer for `game`, at level `current` of `levels`.
    pub fn new(
        game: GameData,
        levels: Vec<String>,
        current: usize,
        fullscreen: bool,
    ) -> Result<Self> {
        Ok(Self::with(
            Some(Viewer::new(game, levels, current)?),
            fullscreen,
        ))
    }

    /// The window with no game in it yet: the menu, to choose one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn without_game(fullscreen: bool) -> Self {
        Self::with(None, fullscreen).choose()
    }

    /// The window with the menu, in the folder of the copy at `path`, which did not open: the menu says why.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn failed_to_open(path: &std::path::Path, error: &anyhow::Error, fullscreen: bool) -> Self {
        let mut app = Self::with(None, fullscreen);
        let mut chooser = Chooser::new(Some(path), false);
        chooser.problem(path, error);
        app.chooser = Some(chooser);
        app
    }

    /// Starts in cell `cell` of the level (as the title names it) rather than at the level's start.
    pub fn in_cell(mut self, cell: (u16, u16)) -> Self {
        if let Some(viewer) = &mut self.viewer {
            viewer.go_to(cell);
        }
        self
    }

    /// Starts the first copy chosen in the menu at `level` (its number) and in `cell` of it, as the command line
    /// asked: when no copy was found, or the one found did not open.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn starting_at(mut self, level: Option<String>, cell: Option<(u16, u16)>) -> Self {
        self.wanted = Wanted {
            level,
            cell,
            failed_in: HashSet::new(),
        };
        self
    }

    /// Says that the level asked for did not open in the copy at `path`: chosen in the menu, it opens at its
    /// first level.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn level_failed_in(mut self, path: &std::path::Path) -> Self {
        self.wanted.failed_in.insert(copy_key(path));
        self
    }

    /// Says where the copy shown was opened from: the menu opens there.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn opened_from(mut self, path: &std::path::Path) -> Self {
        if let Some(viewer) = &mut self.viewer {
            viewer.copy = Some(path.to_owned());
        }
        self
    }

    /// Opens the menu where a copy of the game is chosen, over the game shown.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn choose(mut self) -> Self {
        self.open_menu();
        self
    }

    fn with(viewer: Option<Viewer>, fullscreen: bool) -> Self {
        Self {
            viewer,
            #[cfg(not(target_arch = "wasm32"))]
            chooser: None,
            #[cfg(not(target_arch = "wasm32"))]
            overlay: None,
            #[cfg(not(target_arch = "wasm32"))]
            cursor: None,
            #[cfg(not(target_arch = "wasm32"))]
            choice: None,
            #[cfg(not(target_arch = "wasm32"))]
            making: None,
            #[cfg(not(target_arch = "wasm32"))]
            made: None,
            #[cfg(not(target_arch = "wasm32"))]
            wanted: Wanted::default(),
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
            mouse_fire: false,
            pad_fire: false,
            last_frame: Instant::now(),
            error: None,
        }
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
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(chooser) = &self.chooser {
            return chooser.texts().window_title.to_owned();
        }
        self.viewer
            .as_ref()
            .map_or_else(|| "trilogy-viewer".to_owned(), Viewer::title)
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
            Action::Fullscreen => return self.toggle_fullscreen(),
            #[cfg(not(target_arch = "wasm32"))]
            Action::Menu => return self.open_menu(),
            // The page has its own menu: ☰ goes full screen there.
            #[cfg(target_arch = "wasm32")]
            Action::Menu => return self.toggle_fullscreen(),
            _ => {}
        }
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        // A briefing or an assessment waits for a key, and the screen where games are saved for its own.
        if viewer.covered() {
            return;
        }
        match action {
            Action::Use if viewer.walking => viewer.use_ahead(),
            Action::NextWeapon => viewer.weapon_state.next(&viewer.scene.inventory),
            Action::Light => {
                if let Some(lit) = viewer.scene.use_light() {
                    note(match lit {
                        Lit::Lamp => "shoulder lamp on",
                        Lit::Goggles => "night-vision goggles on",
                    });
                    if let Some(gpu) = &self.gpu {
                        gpu.renderer
                            .write_lights(&gpu.queue, &viewer.scene.lights.colours());
                    }
                }
            }
            Action::ToggleFlying => viewer.toggle_walking(),
            Action::ToggleMusic => viewer.toggle_music(),
            Action::Throw if viewer.walking => {
                if !viewer.throw_grenade() {
                    note("no grenades or charges to throw");
                }
            }
            Action::NextLevel | Action::PreviousLevel => {
                let step = if action == Action::NextLevel { 1 } else { -1 };
                viewer.switch(step, self.gpu.as_mut());
                // The time the level took to load is not the player's.
                self.last_frame = Instant::now();
            }
            Action::Reset => viewer.reset(),
            Action::Save | Action::Load if viewer.open_saves(action == Action::Save) => {
                self.set_looking(false);
            }
            _ => {}
        }
        self.show_title();
    }

    /// A key pressed (`text` what it types, `repeat` held down) on the screen where games are saved: the arrows
    /// choose, Enter names a slot and saves it or loads it, Esc stops naming or closes the screen.
    fn key_in_saves(&mut self, key: KeyCode, text: Option<&str>, repeat: bool) {
        let alt = [KeyCode::AltLeft, KeyCode::AltRight]
            .iter()
            .any(|k| self.keys.contains(k));
        let enter = matches!(key, KeyCode::Enter | KeyCode::NumpadEnter);
        if !repeat && (key == KeyCode::F11 || (alt && enter)) {
            return self.act(Action::Fullscreen);
        }
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let new_name = dotted(code(&viewer.levels[viewer.current]));
        let Some(screen) = &mut viewer.saves else {
            return;
        };
        let mut chosen = None;
        match key {
            KeyCode::ArrowUp => screen.up(),
            KeyCode::ArrowDown => screen.down(),
            KeyCode::ArrowLeft | KeyCode::ArrowRight if !repeat => screen.switch(),
            KeyCode::F5 if !repeat && !screen.saving => screen.switch(),
            KeyCode::F9 if !repeat && screen.saving => screen.switch(),
            KeyCode::Backspace => screen.back(),
            KeyCode::Escape if !repeat => {
                if screen.cancel() {
                    viewer.close_saves();
                }
            }
            _ if enter && !repeat => chosen = screen.confirm(new_name.as_bytes()),
            _ => {
                for letter in text.unwrap_or_default().chars() {
                    screen.typed(letter);
                }
            }
        }
        if let Some(chosen) = chosen {
            viewer.saved_or_loaded(chosen, self.gpu.as_mut());
            // The time a level took to load is not the player's.
            self.last_frame = Instant::now();
            self.show_title();
        }
    }

    /// A gamepad's button pressed on the screen where games are saved: the D-pad as the arrows, A as Enter, B and
    /// Back / Select as Esc.
    fn button_in_saves(&mut self, button: gilrs::Button) {
        use gilrs::Button;
        let key = match button {
            Button::DPadUp => KeyCode::ArrowUp,
            Button::DPadDown => KeyCode::ArrowDown,
            Button::DPadLeft => KeyCode::ArrowLeft,
            Button::DPadRight => KeyCode::ArrowRight,
            Button::South => KeyCode::Enter,
            Button::East | Button::Select => KeyCode::Escape,
            _ => return,
        };
        self.key_in_saves(key, None, false);
    }

    /// Opens the menu where a copy of the game is chosen, in the folder of the one shown.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_menu(&mut self) {
        if self.chooser.is_some() {
            return;
        }
        let copy = self
            .viewer
            .as_ref()
            .and_then(|viewer| viewer.copy.as_deref());
        let mut chooser = Chooser::new(copy, self.viewer.is_some());
        if copy.is_some() && crate::bundle::offer().is_some() {
            chooser = chooser.offer_appimage();
        }
        if let Some(progress) = &self.made {
            chooser.show_making(progress);
        }
        self.chooser = Some(chooser);
        self.set_looking(false);
        // What the mouse did before belongs to the game; where it is now, to the menu.
        let pointer = self.pointer();
        if let Some(overlay) = &mut self.overlay {
            overlay.start_afresh();
            if let Some(pointer) = pointer {
                overlay.push(egui::Event::PointerMoved(pointer));
            }
        }
        self.show_title();
    }

    /// Pixels to a point for the menu in the window as it is.
    #[cfg(not(target_arch = "wasm32"))]
    fn menu_scale(&self) -> f32 {
        self.gpu.as_ref().map_or(1.0, |gpu| {
            crate::choose::scale(gpu.config.height, gpu.window.scale_factor() as f32)
        })
    }

    /// Where the mouse is, in the menu's points.
    #[cfg(not(target_arch = "wasm32"))]
    fn pointer(&self) -> Option<egui::Pos2> {
        let scale = self.menu_scale();
        self.cursor
            .map(|at| egui::pos2(at.x as f32, at.y as f32) / scale)
    }

    /// Closes the menu, when there is a game to go back to.
    #[cfg(not(target_arch = "wasm32"))]
    fn close_menu(&mut self) {
        if self.viewer.is_some() {
            self.chooser = None;
            self.keys.clear();
            self.show_title();
            // How the making ended is told once.
            if self.making.is_none() {
                self.made = None;
            }
        }
    }

    /// Makes an AppImage with the copy shown in it, beside the AppImage this runs from, unless one is being made.
    #[cfg(not(target_arch = "wasm32"))]
    fn make_appimage(&mut self) {
        use crate::bundle::{self, Making, Progress};
        let copy = self.viewer.as_ref().and_then(|viewer| viewer.copy.clone());
        let (None, Some(appimage), Some(out), Some(copy)) = (
            &self.making,
            bundle::running_appimage(),
            bundle::offer(),
            copy,
        ) else {
            return;
        };
        note(&format!("making {} with {}", out.display(), copy.display()));
        self.making = Some(Making::start(appimage, copy, out));
        self.tell_making(Progress::Files(0, 0));
    }

    /// Takes in how the making of an AppImage with the game goes.
    #[cfg(not(target_arch = "wasm32"))]
    fn follow_making(&mut self) {
        use crate::bundle::Progress;
        let Some(making) = &self.making else {
            return;
        };
        for progress in making.poll() {
            match &progress {
                Progress::Done(path) => {
                    note(&format!("wrote {}", path.display()));
                    self.making = None;
                }
                Progress::Failed(error) => {
                    note(&format!("no AppImage with the game made: {error}"));
                    self.making = None;
                }
                Progress::Files(..) => {}
            }
            self.tell_making(progress);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn tell_making(&mut self, progress: crate::bundle::Progress) {
        if let Some(chooser) = &mut self.chooser {
            chooser.show_making(&progress);
        }
        self.made = Some(progress);
    }

    /// Does what was chosen in the menu.
    #[cfg(not(target_arch = "wasm32"))]
    fn chosen(&mut self, event_loop: &ActiveEventLoop, choice: Choice) {
        match choice {
            Choice::Quit => event_loop.exit(),
            Choice::Back => self.close_menu(),
            Choice::MakeAppImage => self.make_appimage(),
            Choice::Open(path) => match self.open_copy(&path) {
                Ok(()) => {
                    crate::locate::remember(&path);
                    self.close_menu();
                }
                Err(error) => {
                    note(&format!("{}: {error:#}", path.display()));
                    if let Some(chooser) = &mut self.chooser {
                        chooser.problem(&path, &error);
                    }
                }
            },
        }
    }

    /// Opens the copy of the game at `path` at its first level, in place of the one shown.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_copy(&mut self, path: &std::path::Path) -> Result<()> {
        let game = trilogy_vfs::open_game(path)?;
        let levels = levels(&game);
        if levels.is_empty() {
            bail!("no levels of the game are in it");
        }
        // The level and cell the command line asked for, in the first copy that opens; one it does not have, the
        // first. A copy that does not open leaves them for the next; one the level did not open in, chosen again,
        // opens at its first level.
        let key = copy_key(path);
        let (current, cell) = if self.wanted.failed_in.contains(&key) {
            (0, None)
        } else {
            match self.wanted.level.as_deref() {
                None => (0, self.wanted.cell),
                Some(level) => match find_level(&levels, Some(level)) {
                    Ok(current) => (current, self.wanted.cell),
                    // The cell was one of that level: not used in another.
                    Err(error) => {
                        note(&format!("{error:#}: at the first level's start"));
                        (0, None)
                    }
                },
            }
        };
        let opened = Viewer::new(game, levels, current).and_then(|mut viewer| {
            if let Some(cell) = cell {
                viewer.go_to(cell);
            }
            viewer.copy = Some(path.to_owned());
            if let Some(gpu) = &mut self.gpu {
                gpu.renderer.load(&gpu.device, &gpu.queue, &viewer.scene)?;
            }
            Ok(viewer)
        });
        let viewer = match opened {
            Ok(viewer) => viewer,
            // The level asked for is what did not open: this copy, chosen again, opens at its first.
            Err(error) if current != 0 => {
                self.wanted.failed_in.insert(key);
                bail!("{error:#} (choose the copy again to open it at its first level)");
            }
            Err(error) => return Err(error),
        };
        self.wanted = Wanted::default();
        note(&format!("opened {}", path.display()));
        self.viewer = Some(viewer);
        self.last_frame = Instant::now();
        Ok(())
    }

    /// A key pressed (or held: `repeat`) while the menu is open.
    #[cfg(not(target_arch = "wasm32"))]
    fn key_in_menu(&mut self, event_loop: &ActiveEventLoop, key: KeyCode, repeat: bool) {
        let alt = [KeyCode::AltLeft, KeyCode::AltRight]
            .iter()
            .any(|k| self.keys.contains(k));
        match key {
            KeyCode::F11 if !repeat => self.toggle_fullscreen(),
            KeyCode::Enter | KeyCode::NumpadEnter if alt => {
                if !repeat {
                    self.toggle_fullscreen();
                }
            }
            _ => {
                if let Some(choice) = self.chooser.as_mut().and_then(|c| c.key(key, repeat)) {
                    self.chosen(event_loop, choice);
                }
            }
        }
    }

    /// Takes what the mouse does to the menu, while it is open. Whether it was the menu's.
    #[cfg(not(target_arch = "wasm32"))]
    fn mouse_in_menu(&mut self, event: &WindowEvent) -> bool {
        use winit::event::MouseScrollDelta;
        if self.chooser.is_none() {
            return false;
        }
        let scale = self.menu_scale();
        let pointer = self.pointer();
        let Some(overlay) = &mut self.overlay else {
            return false;
        };
        match event {
            WindowEvent::CursorMoved { .. } => {
                if let Some(pointer) = pointer {
                    overlay.push(egui::Event::PointerMoved(pointer));
                }
            }
            WindowEvent::CursorLeft { .. } => overlay.push(egui::Event::PointerGone),
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => egui::PointerButton::Primary,
                    MouseButton::Right => egui::PointerButton::Secondary,
                    MouseButton::Middle => egui::PointerButton::Middle,
                    _ => return true,
                };
                let Some(pos) = pointer else { return true };
                overlay.push(egui::Event::PointerButton {
                    pos,
                    button,
                    pressed: *state == ElementState::Pressed,
                    modifiers: Default::default(),
                });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (unit, delta) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        (egui::MouseWheelUnit::Line, egui::vec2(*x, *y))
                    }
                    MouseScrollDelta::PixelDelta(at) => (
                        egui::MouseWheelUnit::Point,
                        egui::vec2(at.x as f32, at.y as f32) / scale,
                    ),
                };
                overlay.push(egui::Event::MouseWheel {
                    unit,
                    delta,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Default::default(),
                });
            }
            _ => return false,
        }
        true
    }

    fn set_looking(&mut self, looking: bool) {
        let Some(gpu) = &self.gpu else { return };
        let grabbed = !looking
            || gpu.window.set_cursor_grab(CursorGrabMode::Locked).is_ok()
            || gpu.window.set_cursor_grab(CursorGrabMode::Confined).is_ok();
        if !looking {
            let _ = gpu.window.set_cursor_grab(CursorGrabMode::None);
            self.mouse_fire = false;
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
        if let Some(viewer) = &self.viewer {
            gpu.renderer.load(&gpu.device, &gpu.queue, &viewer.scene)?;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.overlay = Some(Overlay::new(&gpu.device, gpu.view_format));
        }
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

    /// Runs on by the `elapsed` seconds since the last frame: the menu while it is open, else the level.
    fn update(&mut self, event_loop: &ActiveEventLoop, elapsed: f32) {
        #[cfg(target_arch = "wasm32")]
        let _ = event_loop;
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
        #[cfg(not(target_arch = "wasm32"))]
        self.follow_making();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(chooser) = &mut self.chooser {
            if let Some(choice) = chooser.pad(&pad, elapsed) {
                self.chosen(event_loop, choice);
            }
            return;
        }
        // The buttons go to the screen where games are saved if it was open before them (not the one that opens it).
        let in_saves = self
            .viewer
            .as_ref()
            .is_some_and(|viewer| viewer.saves.is_some());
        for &action in &pad.actions {
            self.act(action);
        }
        if in_saves {
            for &button in &pad.buttons {
                self.button_in_saves(button);
            }
        }
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        let (cell, current) = (viewer.cell, viewer.current);
        // Any button but those that open the menu or go full screen goes on from a briefing or an assessment.
        let pressed = pad.buttons.iter().any(|&button| {
            !matches!(
                crate::pad::action(button),
                Some(Action::Menu | Action::Fullscreen)
            )
        });
        if !viewer.covered() && pad.fire && !self.pad_fire {
            viewer.weapon_state.queue_fire();
        }
        self.pad_fire = pad.fire;
        if viewer.saves.is_some() {
            // The level waits.
        } else if viewer.assessment.is_some() {
            if viewer.run_assessment(elapsed, pressed, self.gpu.as_mut()) {
                // The time the next level took to load is not the player's.
                self.last_frame = Instant::now();
            }
        } else if viewer.briefing.is_some() {
            if viewer.run_briefing(elapsed, pressed, self.gpu.as_mut()) {
                // The time the level took to load is not the briefing's.
                self.last_frame = Instant::now();
            }
        } else {
            viewer.update(
                elapsed,
                &self.keys,
                &pad,
                self.mouse_fire,
                self.gpu.as_ref(),
            );
            if viewer.died {
                viewer.died(self.gpu.as_mut());
                self.last_frame = Instant::now();
            } else if viewer.finished && !viewer.scene.inventory.dead {
                viewer.finish(self.gpu.as_mut());
                // The time the next level took to load is not the player's.
                self.last_frame = Instant::now();
            }
        }
        if viewer.cell != cell || viewer.current != current {
            self.show_title();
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
        if let Some(viewer) = &mut self.viewer {
            gpu.renderer.draw(
                &gpu.device,
                &gpu.queue,
                &view,
                size,
                viewer.camera.view_projection(size),
                viewer.camera.position.to_array(),
            );
            // The screen where games are saved, an assessment or a briefing covers the level and its panels.
            let picture = if let Some(screen) = &mut viewer.saves {
                screen.draw(size)
            } else if let Some(assessment) = &mut viewer.assessment {
                assessment.draw(size)
            } else if let Some(briefing) = &mut viewer.briefing {
                briefing.draw(size)
            } else {
                let countdown = viewer.time_left.map(hud::Countdown::new);
                let weapon = viewer
                    .walking
                    .then(|| {
                        viewer
                            .weapon_state
                            .drawn(&viewer.weapons_art, viewer.scene.inventory.weapon)
                    })
                    .flatten();
                let blips = viewer.scene.enemies.tracker_blips(
                    viewer.camera.position.to_array(),
                    viewer.camera.ahead().to_array(),
                    viewer.camera.right(),
                );
                viewer.hud.draw(
                    Some(hud::Status::of(&viewer.scene.inventory)),
                    weapon,
                    Some(&blips),
                    countdown,
                    size,
                )
            };
            if let Some(picture) = picture {
                gpu.hud.write(&gpu.device, &gpu.queue, &picture);
            }
            gpu.hud.draw(&gpu.device, &gpu.queue, &view);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(chooser), Some(overlay)) = (&mut self.chooser, &mut self.overlay) {
            let scale = crate::choose::scale(size.1, gpu.window.scale_factor() as f32);
            // Over the level when there is one, else over the menu's own background.
            let background = self.viewer.is_none().then_some(crate::choose::BACKGROUND);
            let mut choice = None;
            overlay.draw(
                &gpu.device,
                &gpu.queue,
                &view,
                size,
                scale,
                background,
                |ui| {
                    if let Some(chosen) = chooser.ui(ui) {
                        choice = Some(chosen);
                    }
                },
            );
            self.choice = choice;
        }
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
            // Any other key goes on from a briefing or an assessment (Alt alone may start Alt+Enter), and does
            // nothing else.
            KeyCode::AltLeft | KeyCode::AltRight => {}
            _ if self.viewer.as_ref().is_some_and(Viewer::awaits_key) => {
                if let Some(viewer) = &mut self.viewer {
                    viewer.press();
                }
            }
            KeyCode::KeyN | KeyCode::PageDown => self.act(Action::NextLevel),
            KeyCode::KeyP | KeyCode::PageUp => self.act(Action::PreviousLevel),
            KeyCode::KeyR => self.act(Action::Reset),
            KeyCode::F5 => self.act(Action::Save),
            KeyCode::F9 => self.act(Action::Load),
            KeyCode::KeyF => self.act(Action::ToggleFlying),
            KeyCode::KeyL => self.act(Action::Light),
            KeyCode::KeyG => self.act(Action::Throw),
            KeyCode::KeyM => self.act(Action::ToggleMusic),
            KeyCode::Space => self.act(Action::Use),
            KeyCode::Digit1
            | KeyCode::Digit2
            | KeyCode::Digit3
            | KeyCode::Digit4
            | KeyCode::Digit5 => {
                let weapon = match key {
                    KeyCode::Digit1 => 0,
                    KeyCode::Digit2 => 1,
                    KeyCode::Digit3 => 2,
                    KeyCode::Digit4 => 3,
                    _ => 4,
                };
                if let Some(viewer) = &mut self.viewer
                    && !viewer.covered()
                {
                    viewer.weapon_state.select(&viewer.scene.inventory, weapon);
                }
            }
            KeyCode::ControlLeft | KeyCode::ControlRight => {
                if let Some(viewer) = &mut self.viewer
                    && !viewer.covered()
                {
                    viewer.weapon_state.queue_fire();
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            KeyCode::KeyO => self.act(Action::Menu),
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
        #[cfg(not(target_arch = "wasm32"))]
        {
            // Followed also while the game is shown, for when the menu opens.
            match &event {
                WindowEvent::CursorMoved { position, .. } => self.cursor = Some(*position),
                WindowEvent::CursorLeft { .. } => self.cursor = None,
                _ => {}
            }
            if self.mouse_in_menu(&event) {
                return;
            }
        }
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
                        text,
                        ..
                    },
                ..
            } => match state {
                ElementState::Pressed => {
                    self.keys.insert(key);
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.chooser.is_some() {
                        return self.key_in_menu(event_loop, key, repeat);
                    }
                    if self
                        .viewer
                        .as_ref()
                        .is_some_and(|viewer| viewer.saves.is_some())
                    {
                        return self.key_in_saves(key, text.as_deref(), repeat);
                    }
                    if !repeat {
                        self.pressed(event_loop, key);
                    }
                }
                ElementState::Released => {
                    self.keys.remove(&key);
                }
            },
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    if !self.looking {
                        self.set_looking(true);
                    } else if let Some(viewer) = &mut self.viewer
                        && !viewer.covered()
                    {
                        self.mouse_fire = true;
                        viewer.weapon_state.queue_fire();
                    }
                }
                ElementState::Released => self.mouse_fire = false,
            },
            // The right button throws a grenade or a seismic charge, as the original's secondary fire.
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Right,
                ..
            } => {
                if self.looking
                    && let Some(viewer) = &mut self.viewer
                    && !viewer.covered()
                    && viewer.walking
                {
                    viewer.throw_grenade();
                }
            }
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                if !focused {
                    self.keys.clear();
                    self.pad_fire = false;
                    if let Some(viewer) = &mut self.viewer {
                        viewer.weapon_state.clear_queued_fire();
                        if let Some(audio) = &viewer.audio {
                            audio.pause(true);
                        }
                    }
                    self.set_looking(false);
                } else if let Some(viewer) = &self.viewer
                    && let Some(audio) = &viewer.audio
                {
                    audio.pause(false);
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
                self.update(event_loop, elapsed);
                self.draw();
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(choice) = self.choice.take() {
                    self.chosen(event_loop, choice);
                }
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
            && let Some(viewer) = &mut self.viewer
            // The level waits behind a briefing as it begins, an assessment as it ends, and the screen where games
            // are saved.
            && !viewer.covered()
        {
            viewer.camera.yaw += delta.0 as f32 * 0.003;
            viewer.camera.pitch = (viewer.camera.pitch - delta.1 as f32 * 0.003).clamp(-1.5, 1.5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_are_taken_in_the_language_the_copy_has() {
        let files = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        // Only French: French, whatever the system's language.
        let only = files(&["LANGUAGE/PNL0GFXF.BND", "LANGUAGE/PNL1GFXF.16"]);
        assert_eq!(
            panel_file(&only, '0'),
            Some(("LANGUAGE/PNL0GFXF.BND".to_string(), 'F'))
        );
        assert_eq!(panel_file(&only, '1'), None);
        // English, when the system's language is not there.
        let some = files(&["LANGUAGE/PNL0GFXE.BND", "LANGUAGE/PNL0GFXQ.BND"]);
        assert_eq!(panel_file(&some, '0').map(|(_, letter)| letter), Some('E'));
    }

    #[test]
    fn missions_are_read_from_briefings_with_headings() {
        let game = |files: &[(&str, &[u8])]| {
            let mut source = trilogy_vfs::memory::MemorySource::default();
            source.insert(trilogy_vfs::MARKER, Vec::new());
            for &(name, data) in files {
                source.insert(name, data.to_vec());
            }
            GameData::new(Box::new(source)).unwrap()
        };
        // The French briefings have no headings: others are read, whatever the system's language.
        let without = b"*\r\nText\r\n#\r\n*\r\n".as_slice();
        let some = b"1.1.1 One\r\n*\r\nText\r\n1.1.2 Two\r\n".as_slice();
        let mut copy = game(&[
            ("LANGUAGE/MISSIONF.TXT", without),
            ("LANGUAGE/MISSIONQ.TXT", some),
        ]);
        assert_eq!(read_campaign(&mut copy).mission("112"), Some(1));
        let mut copy = game(&[("LANGUAGE/MISSIONF.TXT", without)]);
        assert!(read_campaign(&mut copy).is_empty());
        // Those with all the missions before those with some, whatever the language.
        let all: String = (0..campaign::MISSIONS)
            .map(|n| format!("{}.{}.{} Title\r\n*\r\n", 1 + n / 10, n % 10, 1))
            .collect();
        let mut copy = game(&[
            ("LANGUAGE/MISSIONA.TXT", some),
            ("LANGUAGE/MISSIONZ.TXT", all.as_bytes()),
        ]);
        let campaign = read_campaign(&mut copy);
        assert_eq!(campaign.len(), campaign::MISSIONS);
        assert_eq!(campaign.mission("121"), Some(2));
    }

    #[test]
    fn a_cell_is_two_numbers_with_anything_between_them() {
        for text in ["39,100", "39.100", "39-100", " 39 x 100 ", "(39, 100)"] {
            assert_eq!(parse_cell(text).unwrap(), (39, 100), "{text}");
        }
        for text in ["", "39", "39,100,2", "x,z", "70000,1"] {
            assert!(parse_cell(text).is_err(), "{text}");
        }
    }
}
