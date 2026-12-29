#![allow(unsafe_code)]

pub(super) mod snap;

use std::{io, mem, ptr, slice};

use iced::{Color, widget::image::Handle};
use swash::scale::{Render, ScaleContext, Source, image::Image};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, RECT, SIZE},
        Graphics::Gdi::{
            AC_SRC_ALPHA, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
            CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
            DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_NOPREFIX,
            DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FF_DONTCARE, FW_NORMAL,
            GdiFlush, GetMonitorInfoW, HBITMAP, HDC, HFONT, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
            MonitorFromWindow, OUT_DEFAULT_PRECIS, SelectObject, SetBkMode, SetTextColor,
            TRANSPARENT,
        },
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetForegroundWindow, HWND_TOPMOST, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos, ULW_ALPHA,
                UpdateLayeredWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::w,
};

use super::{Corner, Scene};

#[derive(Default)]
pub struct Overlay {
    window: Option<Window>,
    presented: Option<(Scene, Display)>,
    failed: bool,
}

impl Overlay {
    pub fn failed(&self) -> bool {
        self.failed
    }

    pub(crate) fn sync(&mut self, scene: Option<Scene>) -> io::Result<bool> {
        let Some(scene) = scene else {
            *self = Self::default();
            return Ok(false);
        };
        if self.failed {
            return Ok(false);
        }
        let result = self.present(scene);
        if result.is_err() {
            self.window = None;
            self.presented = None;
            self.failed = true;
        }
        result.map(|()| true)
    }

    fn present(&mut self, scene: Scene) -> io::Result<()> {
        let display = Display::foreground()?;
        if self
            .presented
            .as_ref()
            .is_some_and(|(previous, old_display)| *old_display == display && *previous == scene)
        {
            return Ok(());
        }
        let layout = Layout::new(&scene, display);
        let opening = self.window.is_none();
        let window = match &mut self.window {
            Some(window) => window,
            slot => slot.insert(Window::new(&layout)?),
        };
        window.present(&scene, &layout, opening)?;
        self.presented = Some((scene, display));
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Display {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    dpi: i32,
}

impl Display {
    fn foreground() -> io::Result<Self> {
        // The foreground HWND is only a monitor and DPI lookup hint.
        Self::for_window(unsafe { GetForegroundWindow() })
    }

    fn for_window(hwnd: HWND) -> io::Result<Self> {
        let mut info = MONITORINFO {
            cbSize: mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // Both queries accept a borrowed HWND and do not retain it.
        let (success, dpi) = unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
            (
                GetMonitorInfoW(monitor, &mut info),
                if hwnd.is_null() {
                    96
                } else {
                    GetDpiForWindow(hwnd)
                },
            )
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            left: info.rcWork.left,
            top: info.rcWork.top,
            right: info.rcWork.right,
            bottom: info.rcWork.bottom,
            dpi: dpi.clamp(96, 384) as i32,
        })
    }

    fn scale(self, units: i32) -> i32 {
        (units * self.dpi + 48) / 96
    }
}

struct Layout {
    display: Display,
    origin: POINT,
    width: i32,
    height: i32,
    gap: i32,
    row: i32,
    camera: i32,
}

impl Layout {
    fn new(scene: &Scene, mut display: Display) -> Self {
        let rows = scene.people.len() as i32 + i32::from(scene.more > 0);
        let cameras = scene.cameras.len() as i32;
        let width = if cameras > 0 { 220 } else { 176 };
        let height = rows * 34 + cameras * 148 - 4;
        let screen_width = (display.right - display.left).max(1);
        let screen_height = (display.bottom - display.top).max(1);
        display.dpi = display
            .dpi
            .min(screen_width * 96 / (width + 24))
            .min(screen_height * 96 / (height + 42))
            .max(24);
        let gap = display.scale(4);
        let row = display.scale(30);
        let camera = display.scale(144);
        let width = display.scale(width);
        let height = rows * (row + gap) + cameras * (camera + gap) - gap;
        let pad = display.scale(12);
        let x = match scene.corner {
            Corner::TopLeft | Corner::BottomLeft => display.left + pad,
            Corner::TopRight | Corner::BottomRight => display.right - pad - width,
        };
        let y = match scene.corner {
            Corner::TopLeft | Corner::TopRight => display.top + pad,
            Corner::BottomLeft | Corner::BottomRight => display.bottom - pad - height,
        };
        Self {
            display,
            origin: POINT { x, y },
            width,
            height,
            gap,
            row,
            camera,
        }
    }

    fn raster_size(&self) -> (i32, i32, i32) {
        (self.width, self.height, self.display.dpi)
    }
}

struct Window {
    handle: HWND,
    surface: Surface,
}

impl Window {
    fn new(layout: &Layout) -> io::Result<Self> {
        let surface = Surface::new(layout)?;
        // The built-in STATIC class needs no window procedure. Iced pumps its messages
        // on this same thread, which also owns and destroys the returned HWND.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("Static"),
                w!("Relay game overlay"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            handle: window,
            surface,
        })
    }

    fn present(&mut self, scene: &Scene, layout: &Layout, opening: bool) -> io::Result<()> {
        if self.surface.raster_size != layout.raster_size() {
            self.surface = Surface::new(layout)?;
        }
        self.surface.paint(scene, layout);
        let size = SIZE {
            cx: layout.width,
            cy: layout.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // The DIB remains selected into this live source DC until the synchronous copy returns.
        let updated = unsafe {
            UpdateLayeredWindow(
                self.handle,
                ptr::null_mut(),
                &layout.origin,
                &size,
                self.surface.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            )
        };
        if updated == 0 {
            return Err(io::Error::last_os_error());
        }
        // Show only after the first frame has been copied and leave the game's focus intact.
        if opening
            && unsafe {
                SetWindowPos(
                    self.handle,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )
            } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // This HWND belongs to the Iced thread that owns this value.
        unsafe { DestroyWindow(self.handle) };
    }
}

struct Surface {
    raster_size: (i32, i32, i32),
    dc: HDC,
    bitmap: HBITMAP,
    font: HFONT,
    bits: *mut u32,
    badges: Vec<(char, Image)>,
}

impl Surface {
    fn new(layout: &Layout) -> io::Result<Self> {
        let badges = badge_masks(layout.display.scale(17))?;
        // The DC and its selected GDI objects are owned by this surface and the UI thread.
        unsafe {
            let dc = CreateCompatibleDC(ptr::null_mut());
            if dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut surface = Self {
                raster_size: layout.raster_size(),
                dc,
                bitmap: ptr::null_mut(),
                font: ptr::null_mut(),
                bits: ptr::null_mut(),
                badges,
            };
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: layout.width,
                    biHeight: -layout.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = ptr::null_mut();
            surface.bitmap =
                CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            surface.bits = bits.cast();
            surface.font = CreateFontW(
                -layout.display.scale(13),
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_DEFAULT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                ANTIALIASED_QUALITY.into(),
                (DEFAULT_PITCH | FF_DONTCARE).into(),
                w!("Segoe UI"),
            );
            if surface.bitmap.is_null()
                || surface.bits.is_null()
                || surface.font.is_null()
                || SelectObject(dc, surface.bitmap).is_null()
                || SelectObject(dc, surface.font).is_null()
            {
                return Err(io::Error::last_os_error());
            }
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, 0x00f7edf1);
            Ok(surface)
        }
    }

    fn paint(&mut self, scene: &Scene, layout: &Layout) {
        let width = layout.width as usize;
        let length = width * layout.height as usize;
        let scale = |units| layout.display.scale(units);
        let mut labels = Vec::new();
        let right = layout.width - scale(8);
        // The selected 32-bit, top-down DIB has a tightly packed row of u32s.
        // No GDI operations use its pixels while this mutable slice is live.
        let pixels = unsafe {
            self.bits.write_bytes(0, length);
            slice::from_raw_parts_mut(self.bits, length)
        };
        for (index, person) in scene.people.iter().enumerate() {
            let top = index as i32 * (layout.row + layout.gap);
            let row = &mut pixels[top as usize * width..(top + layout.row) as usize * width];
            let edge = if person.speaking {
                0xff69_e4ab
            } else {
                0xff37_3342
            };
            let background = if person.speaking {
                0xff19_362d
            } else {
                0xff21_1e2b
            };
            paint_row(row, width, edge, background);
            let radius = scale(11);
            let color = avatar_color(person.color);
            for (y, line) in row.chunks_exact_mut(width).enumerate() {
                for (x, pixel) in line.iter_mut().take(scale(27) as usize).enumerate() {
                    let distance =
                        (x as i32 - scale(15)).pow(2) + (y as i32 - layout.row / 2).pow(2);
                    if distance <= radius.pow(2) {
                        *pixel = if distance > (radius - scale(2)).pow(2) {
                            edge
                        } else {
                            color
                        };
                    }
                }
            }
            let initial = person
                .name
                .chars()
                .next()
                .map_or_else(String::new, |ch| ch.to_uppercase().collect());
            let mut end = right;
            for glyph in person.badges.into_iter().rev().flatten() {
                if let Some((_, mask)) = self.badges.iter().find(|(key, _)| *key == glyph) {
                    paint_badge(row, width, end as usize, mask);
                    end -= mask.placement.width as i32 + scale(5);
                }
            }
            labels.push((initial, scale(11), scale(30), top, layout.row));
            labels.push((person.name.clone(), scale(34), end, top, layout.row));
        }
        let mut y = scene.people.len() as i32 * (layout.row + layout.gap);
        if scene.more > 0 {
            let row = &mut pixels[y as usize * width..(y + layout.row) as usize * width];
            paint_row(row, width, 0xff37_3342, 0xff21_1e2b);
            labels.push((
                format!("+{} in call", scene.more),
                scale(10),
                right,
                y,
                layout.row,
            ));
            y += layout.row + layout.gap;
        }
        for camera in &scene.cameras {
            let card = &mut pixels[y as usize * width..(y + layout.camera) as usize * width];
            card.fill(0xff21_1e2b);
            let label = scale(22);
            paint_camera(&mut card[label as usize * width..], width, &camera.frame);
            labels.push((camera.name.clone(), scale(10), right, y, label));
            y += layout.camera + layout.gap;
        }
        // GDI writes RGB text into opaque cards and may clear the corresponding alpha bytes.
        // Flush its batch before restoring alpha through the DIB pointer.
        unsafe {
            for (name, x, right, y, height) in labels {
                let wide: Vec<_> = name.encode_utf16().collect();
                let mut rect = RECT {
                    left: x,
                    top: y,
                    right,
                    bottom: y + height,
                };
                DrawTextW(
                    self.dc,
                    wide.as_ptr(),
                    wide.len() as i32,
                    &mut rect,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
            GdiFlush();
            for pixel in slice::from_raw_parts_mut(self.bits, length) {
                if *pixel != 0 {
                    *pixel |= 0xff00_0000;
                }
            }
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // Deleting the DC releases its selections before we delete the objects themselves.
        unsafe {
            DeleteDC(self.dc);
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

// Rasterize the bundled Lucide outlines once per surface, including after DPI changes.
fn badge_masks(size: i32) -> io::Result<Vec<(char, Image)>> {
    use crate::view::{HEADPHONE_OFF, MIC_OFF, VOLUME_X};
    let font = swash::FontRef::from_index(include_bytes!("../../assets/lucide.ttf"), 0)
        .ok_or_else(|| io::Error::other("Invalid overlay icon font"))?;
    let mut context = ScaleContext::new();
    let mut scaler = context.builder(font).size(size as f32).build();
    let render = Render::new(&[Source::Outline]);
    [MIC_OFF, HEADPHONE_OFF, VOLUME_X]
        .into_iter()
        .map(|glyph| {
            let id = font.charmap().map(glyph);
            let mask = render
                .render(&mut scaler, id)
                .filter(|mask| id != 0 && mask.placement.width > 0)
                .ok_or_else(|| io::Error::other("Missing overlay audio icon"))?;
            Ok((glyph, mask))
        })
        .collect()
}

fn paint_badge(row: &mut [u32], width: usize, right: usize, mask: &Image) {
    let size = mask.placement.width as usize;
    let left = right.saturating_sub(size);
    let top = (row.len() / width).saturating_sub(mask.placement.height as usize) / 2;
    for (line, coverage) in row
        .chunks_exact_mut(width)
        .skip(top)
        .zip(mask.data.chunks_exact(size))
    {
        for (pixel, &alpha) in line.iter_mut().skip(left).zip(coverage) {
            let [_, r, g, b] = pixel.to_be_bytes();
            let mix = |base: u8, ink: u8| {
                let a = u32::from(alpha);
                ((u32::from(base) * (255 - a) + u32::from(ink) * a + 127) / 255) as u8
            };
            *pixel = u32::from_be_bytes([255, mix(r, 255), mix(g, 147), mix(b, 148)]);
        }
    }
}

fn paint_row(pixels: &mut [u32], width: usize, edge: u32, fill: u32) {
    let height = pixels.len() / width;
    for (index, row) in pixels.chunks_exact_mut(width).enumerate() {
        row.fill(edge);
        if index > 0 && index + 1 < height {
            row[1..width - 1].fill(fill);
        }
    }
}

fn avatar_color(color: Color) -> u32 {
    let [r, g, b, _] = color.into_rgba8();
    u32::from_be_bytes([255, r / 2, g / 2, b / 2])
}

fn paint_camera(target: &mut [u32], width: usize, frame: &Handle) {
    let Handle::Rgba {
        width: source_width,
        height: source_height,
        pixels,
        ..
    } = frame
    else {
        return;
    };
    let (source_width, source_height) = (*source_width as usize, *source_height as usize);
    let height = target.len() / width;
    if source_width == 0
        || source_height == 0
        || source_width
            .checked_mul(source_height)
            .and_then(|size| size.checked_mul(4))
            != Some(pixels.len())
    {
        return;
    }
    let scale = (width as f64 / source_width as f64).min(height as f64 / source_height as f64);
    let (image_width, image_height) = (
        (source_width as f64 * scale) as usize,
        (source_height as f64 * scale) as usize,
    );
    let left = (width - image_width) / 2;
    let top = (height - image_height) / 2;
    for (y, row) in target
        .chunks_exact_mut(width)
        .skip(top)
        .take(image_height)
        .enumerate()
    {
        let offset = y * source_height / image_height * source_width;
        for (x, pixel) in row[left..left + image_width].iter_mut().enumerate() {
            let source = 4 * (offset + x * source_width / image_width);
            let (r, g, b) = (pixels[source], pixels[source + 1], pixels[source + 2]);
            *pixel = u32::from_be_bytes([255, r, g, b]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{Camera, Person};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, IsWindow, IsWindowVisible,
    };

    fn scene(corner: Corner) -> Scene {
        Scene {
            corner,
            people: vec![Person {
                name: "Speaker".into(),
                color: Color::WHITE,
                speaking: true,
                badges: [None; 3],
            }],
            cameras: vec![Camera {
                name: "Camera".into(),
                frame: Handle::from_rgba(1, 1, vec![25, 50, 75, 255]),
            }],
            more: 0,
        }
    }

    #[test]
    fn audio_badges_keep_their_space_beside_long_names() {
        use crate::view::{HEADPHONE_OFF, MIC_OFF, VOLUME_X};

        for dpi in [96, 144, 192] {
            let display = Display {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
                dpi,
            };
            let mut scene = scene(Corner::TopRight);
            scene.cameras.clear();
            scene.people.clear();
            for (name, badges) in [
                ("Mira", [Some(MIC_OFF), None, None]),
                ("Luna", [None, Some(HEADPHONE_OFF), None]),
                (
                    "A very long username that needs truncation",
                    [Some(MIC_OFF), Some(HEADPHONE_OFF), None],
                ),
                ("Sam", [None, None, Some(VOLUME_X)]),
                (
                    "Another long username",
                    [Some(MIC_OFF), Some(HEADPHONE_OFF), Some(VOLUME_X)],
                ),
            ] {
                scene.people.push(Person {
                    name: name.into(),
                    color: Color::from_rgb(0.63, 0.5, 0.95),
                    speaking: false,
                    badges,
                });
            }
            let layout = Layout::new(&scene, display);
            let mut surface = Surface::new(&layout).unwrap();
            surface.paint(&scene, &layout);
            let width = layout.width as usize;
            // The surface owns the DIB and paint has flushed GDI.
            let pixels =
                unsafe { slice::from_raw_parts(surface.bits, width * layout.height as usize) };
            let status = |index: usize| {
                let y = index * (layout.row + layout.gap) as usize;
                pixels[y * width..(y + layout.row as usize) * width]
                    .chunks_exact(width)
                    .flat_map(|line| &line[width - display.scale(26) as usize..])
                    .copied()
                    .collect::<Vec<_>>()
            };
            let is_coral = |pixel: &u32| {
                let [_, r, g, _] = pixel.to_be_bytes();
                r > 180 && r > g.saturating_add(50)
            };
            for index in 0..4 {
                assert!(status(index).iter().any(is_coral));
            }
            assert_ne!(status(0), status(1));
            assert_eq!(status(1), status(2));
            assert_ne!(status(0), status(3));
            assert_eq!(status(3), status(4));
            let first = 2 * (layout.row + layout.gap) as usize;
            assert!(
                pixels[first * width..(first + layout.row as usize) * width]
                    .chunks_exact(width)
                    .any(|line| line
                        [width - display.scale(46) as usize..width - display.scale(26) as usize]
                        .iter()
                        .any(is_coral))
            );
        }
    }

    #[test]
    fn compositor_anchors_and_paints_on_a_monitor_left_of_primary() {
        let display = Display {
            left: -800,
            top: 0,
            right: 0,
            bottom: 600,
            dpi: 144,
        };
        let scene = scene(Corner::BottomRight);
        let layout = Layout::new(&scene, display);
        assert_eq!(layout.origin.x + layout.width, -18);
        assert_eq!(layout.origin.y + layout.height, 582);
        let mut surface = Surface::new(&layout).unwrap();
        surface.paint(&scene, &layout);
        let width = layout.width as usize;
        let size = width * layout.height as usize;
        // Painting has flushed the DIB, and the test owns the surface until it drops.
        let pixels = unsafe { slice::from_raw_parts(surface.bits, size) };
        assert_eq!(pixels[0], 0xff69_e4ab);
        assert_eq!(pixels[width * layout.row as usize], 0);
        assert_eq!(pixels[size - width / 2], 0xff19_324b);
    }

    #[test]
    #[ignore = "opens a small overlay briefly on the foreground Windows monitor"]
    fn native_overlay_shows_without_activation_and_destroys_its_window() {
        let mut overlay = Overlay::default();
        let previous_active = unsafe { GetForegroundWindow() };
        assert!(overlay.sync(Some(scene(Corner::TopRight))).unwrap());
        let hwnd = overlay.window.as_ref().unwrap().handle;
        // The overlay owns this HWND until sync drops it.
        let (styles, visible, active) = unsafe {
            (
                GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
                IsWindowVisible(hwnd),
                GetForegroundWindow(),
            )
        };
        assert_ne!(visible, 0);
        let required = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        assert_eq!(styles & required, required);
        assert_eq!(active, previous_active);
        assert!(!overlay.sync(None).unwrap());
        // IsWindow accepts a stale HWND and reports whether it is still valid.
        assert_eq!(unsafe { IsWindow(hwnd) }, 0);
    }
}
