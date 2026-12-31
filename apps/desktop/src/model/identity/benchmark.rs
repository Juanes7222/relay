//! Opt-in release benchmark. See packaging/windows/measure-identity.ps1.
use super::*;
use crate::model::{Line, Member, tests::voice_room};
use iced::{
    Font, Point, Rectangle, Renderer, Size,
    advanced::{
        Layout, Shell, clipboard,
        graphics::{Viewport, damage},
        layout::Limits,
        renderer::{self, Renderer as _},
        widget::Tree,
    },
    mouse, window,
};
use relay_client_sdk::federation::{Profile, PublicProfile};
use relay_protocol::control::{BANNER_BYTES, LOOP_FRAMES, PICTURE_BYTES};
use std::{io::Write, thread, time::Duration};

fn fixture(banner: bool) -> String {
    let frames: Vec<_> = (0..LOOP_FRAMES)
        .map(|i| {
            Arc::new(RgbaImage::from_fn(240, 120, |x, y| {
                let t = i as u32 * 8;
                let v = (x + t) % 240;
                image::Rgba([v as u8, (y * 2) as u8, (v ^ y) as u8, 255])
            }))
        })
        .collect();
    let source = Source {
        poster: frames[0].clone(),
        frames,
    };
    thumbnail::encode_motion(
        &source,
        Crop {
            banner,
            ..Crop::default()
        },
        !banner,
        || true,
    )
    .unwrap()
    .encoded
}

fn room(count: usize) -> App {
    let mut app = voice_room();
    app.call = None;
    app.initializing = false;
    app.width = 1280.;
    app.prefs.scale = 100;
    app.pane = Pane::Chat;
    let community = app.community.unwrap();
    let account = app.account.as_mut().unwrap();
    let channel = &mut account.catalog.channels.get_mut(&community).unwrap()[0];
    channel.kind = relay_client_sdk::control::Kind::Text;
    app.channel = Some(channel.id);
    for i in 0..count {
        let id = Uuid::from_u128(i as u128 + 1);
        let key = Uuid::new_v4();
        let label = format!("Member {i:03}");
        app.members.push(Member {
            user_id: id,
            username: label.clone(),
            display_name: None,
            picture_id: Some(key),
            role: Role::Member,
        });
        app.pictures.images.insert(
            key,
            Handle::from_rgba(128, 128, vec![i as u8; PICTURE_BYTES]),
        );
        app.pictures.animated.insert(key);
        if i < 20 {
            app.chat.lines.insert(
                i as u64,
                Line {
                    id: i.to_string(),
                    author_id: id.to_string(),
                    sequence: i as u64,
                    author: label,
                    body: "See you in the voice room.".into(),
                    unix_ms: 1_800_000_000_000,
                    revision: 0,
                    reply: None,
                    command_result: false,
                    attachment: None,
                },
            );
        }
    }
    app
}

fn open_profile(app: &mut App, index: usize) {
    let member = &app.members[index];
    if let Some((_, Some(old))) = &app.federation.peer
        && let Some(id) = old.banner_id
    {
        app.pictures.images.remove(&id);
        app.pictures.animated.remove(&id);
        app.pictures.loops.retain(|(key, _)| *key != id);
    }
    let banner = Uuid::new_v4();
    app.pictures
        .images
        .insert(banner, Handle::from_rgba(540, 180, vec![127; BANNER_BYTES]));
    app.pictures.animated.insert(banner);
    app.federation.peer = Some((
        member.user_id,
        Some(PublicProfile {
            picture_id: member.picture_id,
            banner_id: Some(banner),
            id: member.user_id,
            username: member.username.clone(),
            profile: Profile {
                display_name: None,
                avatar_url: None,
            },
            accounts: Vec::new(),
        }),
    ));
}

#[test]
#[ignore = "release CPU and memory benchmark with simulated users"]
fn animated_roster() {
    let mode = std::env::var("RELAY_BENCH_MODE").unwrap();
    let count = std::env::var("RELAY_BENCH_USERS")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let duration = Duration::from_secs(
        std::env::var("RELAY_BENCH_SECONDS")
            .unwrap()
            .parse()
            .unwrap(),
    );
    let avatar = fixture(false);
    let banner = fixture(true);
    let mut app = room(count);
    app.prefs.reduce_motion = mode == "reduced";
    if matches!(mode.as_str(), "profile" | "both" | "reduced" | "switch") {
        open_profile(&mut app, 0);
    }
    let size = Size::new(1280, 800);
    let viewport = Viewport::with_physical_size(size, 1.);
    let bounds = Rectangle::with_size(viewport.logical_size());
    let theme = crate::view::theme(&app);
    let mut renderer = Renderer::new(Font::DEFAULT, 16.into());
    let mut previous = renderer.layers().to_vec();
    let mut pixels = tiny_skia::Pixmap::new(size.width, size.height).unwrap();
    let mut mask = tiny_skia::Mask::new(size.width, size.height).unwrap();
    let mut tree = Tree::empty();
    let mut loads = 0;
    let mut frames = 0;
    let mut painted = 0;
    let mut peak_cache = 0;
    let mut switch = 0;
    let mut cost = Vec::new();
    let mut start = None;
    let warm = Instant::now();
    loop {
        let now = Instant::now();
        if start.is_none() && now.duration_since(warm) >= Duration::from_secs(1) {
            println!("BEGIN");
            std::io::stdout().flush().unwrap();
            start = Some(now);
        }
        if let Some(start) = start {
            if now.duration_since(start) >= duration {
                break;
            }
            let index = now.duration_since(start).as_millis() as usize / 500;
            if mode == "switch" && index != switch {
                switch = index;
                open_profile(&mut app, index % count);
            }
        }
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        let mut view = crate::view::view(&app);
        let widget = view.as_widget_mut();
        tree.diff(&*widget);
        let node = widget.layout(
            &mut tree,
            &renderer,
            &Limits::new(Size::ZERO, bounds.size()),
        );
        let layout = Layout::new(&node);
        let cursor = match mode.as_str() {
            "hover" => mouse::Cursor::Available(Point::new(1094., 122.)),
            "both" => mouse::Cursor::Available(Point::new(1094., 416.)),
            _ => mouse::Cursor::Unavailable,
        };
        renderer.reset(bounds);
        widget.update(
            &mut tree,
            &iced::Event::Window(window::Event::RedrawRequested(now)),
            layout,
            cursor,
            &renderer,
            &mut clipboard::Null,
            &mut shell,
            &bounds,
        );
        let next = shell.redraw_request();
        widget.draw(
            &tree,
            &mut renderer,
            &theme,
            &renderer::Style {
                text_color: theme.palette().text,
            },
            layout,
            cursor,
            &bounds,
        );
        drop(view);
        // Use the same changed-region calculation as Iced's software compositor.
        let regions = damage::diff(
            &previous,
            renderer.layers(),
            |layer| vec![layer.bounds],
            iced_tiny_skia::Layer::damage,
        );
        if !regions.is_empty() {
            previous = renderer.layers().to_vec();
            let regions = damage::group(regions, bounds);
            renderer.draw(
                &mut pixels.as_mut(),
                &mut mask,
                &viewport,
                &regions,
                theme.palette().background,
            );
            if start.is_some() {
                painted += 1;
            }
        }
        let mut loaded = false;
        for msg in messages {
            if let Message::LoadMotion(key, round, wide) = msg {
                if app.pictures.loops.iter().any(|(id, _)| *id == key) {
                    continue;
                }
                let data = if wide { &banner } else { &avatar };
                app.pictures
                    .cache_motion(key, thumbnail::decode_motion(data, round, wide).unwrap());
                loads += 1;
                loaded = true;
            }
        }
        peak_cache = peak_cache.max(app.pictures.loops.len());
        if start.is_some() {
            frames += 1;
            cost.push(now.elapsed().as_micros());
        }
        let mut wake = match next {
            window::RedrawRequest::At(at) => at,
            window::RedrawRequest::NextFrame => now + Duration::from_millis(16),
            window::RedrawRequest::Wait => now + Duration::from_secs(2),
        };
        if loaded {
            wake = now;
        }
        if let Some(start) = start {
            wake = wake.min(start + duration);
            if mode == "switch" {
                wake = wake.min(start + Duration::from_millis((switch + 1) as u64 * 500));
            }
        } else {
            wake = wake.min(warm + Duration::from_secs(1));
        }
        thread::sleep(wake.saturating_duration_since(Instant::now()));
    }
    cost.sort_unstable();
    println!(
        "END {frames} {painted} {loads} {peak_cache} {}",
        cost[cost.len() * 95 / 100]
    );
    std::io::stdout().flush().unwrap();
    thread::sleep(Duration::from_millis(200));
    match mode.as_str() {
        "idle" | "reduced" => assert_eq!(loads, 0),
        "hover" => assert_eq!(loads, 1),
        "profile" => assert_eq!(loads, 2),
        "both" => assert_eq!(loads, 3),
        "switch" => assert!(loads >= 4),
        _ => panic!("Unknown mode"),
    }
    assert!(peak_cache <= 6);
}

#[test]
#[ignore = "measure local video decoding with a supplied clip"]
fn video_import_cost() {
    let path = PathBuf::from(std::env::var_os("RELAY_BENCH_CLIP").unwrap());
    for _ in 0..5 {
        let now = Instant::now();
        let video = thumbnail::load(&path).unwrap();
        println!(
            "Decoded {} frames in {} ms",
            video.frames.len(),
            now.elapsed().as_millis()
        );
    }
}
