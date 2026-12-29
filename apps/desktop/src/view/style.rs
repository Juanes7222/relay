use iced::{
    Background, Border, Color, Font, Theme, color, font,
    theme::Palette,
    widget::{button, checkbox, container, text, text_input},
};

use super::{App, Message};

pub const BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::DEFAULT
};
pub const MEDIUM: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};
pub const ICONS: Font = Font::with_name("lucide");
pub const COPY: char = '\u{e09e}';
pub const PENCIL: char = '\u{e1f9}';
pub const TRASH: char = '\u{e18e}';
pub const VOLUME_X: char = '\u{e1ac}';
pub const PHONE: char = '\u{e133}';
pub const HASH: char = '\u{e0ef}';
pub const VOLUME_2: char = '\u{e1ab}';
pub const USERS: char = '\u{e1a4}';
pub const SETTINGS_2: char = '\u{e245}';
pub const SETTINGS: char = '\u{e154}';
pub const PLUS: char = '\u{e13d}';
pub const SEARCH: char = '\u{e151}';
pub const X: char = '\u{e1b2}';
pub const MIC: char = '\u{e118}';
pub const MIC_OFF: char = '\u{e119}';
pub const HEADPHONES: char = '\u{e0f1}';
pub const HEADPHONE_OFF: char = '\u{e629}';
pub const PHONE_OFF: char = '\u{e138}';
pub const CHEVRON_DOWN: char = '\u{e06d}';
pub const AUDIO_LINES: char = '\u{e55a}';
pub const LOG_OUT: char = '\u{e10e}';
pub const VIDEO: char = '\u{e1a5}';
pub const APP_WINDOW: char = '\u{e426}';
pub const MAXIMIZE: char = '\u{e112}';
pub const MINIMIZE: char = '\u{e11a}';
pub const REFRESH_CW: char = '\u{e145}';
pub const MONITOR_UP: char = '\u{e422}';
pub const PLAY: char = '\u{e13c}';
pub const CHEVRON_LEFT: char = '\u{e06e}';
pub const CHEVRON_RIGHT: char = '\u{e06f}';
pub const ARROW_LEFT: char = '\u{e048}';
pub const EYE: char = '\u{e0ba}';
pub const MONITOR: char = '\u{e11d}';
pub const ACTIVITY: char = '\u{e038}';
pub const CLOUD_OFF: char = '\u{e08d}';
pub const CHECK: char = '\u{e06c}';
pub const PALETTE: char = '\u{e1dd}';
pub const USER_ROUND: char = '\u{e468}';
pub const LOCK_KEYHOLE: char = '\u{e531}';
pub const TICKET: char = '\u{e20f}';
pub const SERVER: char = '\u{e153}';
pub const GLOBE: char = '\u{e0e8}';
pub const KEYBOARD: char = '\u{e284}';
pub const CIRCLE_ALERT: char = '\u{e077}';

#[derive(Clone, Copy)]
pub struct Colors {
    pub base: Color,
    pub sidebar: Color,
    pub raised: Color,
    pub hover: Color,
    pub line: Color,
    pub title: Color,
    pub body: Color,
    pub muted: Color,
    pub accent: Color,
    pub selected: Color,
    pub live: Color,
    pub danger: Color,
}

pub(super) const NIGHT: Colors = Colors {
    base: color!(0x1b1b24),
    sidebar: color!(0x14141d),
    raised: color!(0x242430),
    hover: color!(0x30303e),
    line: color!(0x373743),
    title: color!(0xf8f6f4),
    body: color!(0xdcdbe2),
    muted: color!(0xa5a4b3),
    accent: color!(0xffb878),
    selected: color!(0x40302c),
    live: color!(0x79dbac),
    danger: color!(0xff9394),
};

pub(super) const DAY: Colors = Colors {
    base: color!(0xfffefd),
    sidebar: color!(0xf5f3f2),
    raised: color!(0xf7f6f4),
    hover: color!(0xeae7e4),
    line: color!(0xe5e1e1),
    title: color!(0x22212a),
    body: color!(0x383842),
    muted: color!(0x64616c),
    accent: color!(0x994512),
    selected: color!(0xffe7cf),
    live: color!(0x15754b),
    danger: color!(0xb82547),
};

pub fn colors(theme: &Theme) -> Colors {
    if theme.palette().background == NIGHT.base {
        NIGHT
    } else {
        DAY
    }
}

pub fn theme(app: &App) -> Theme {
    palette_theme(app.prefs.dark)
}

pub fn palette_theme(dark: bool) -> Theme {
    let c = if dark { NIGHT } else { DAY };
    Theme::custom(
        if dark { "Relay Dusk" } else { "Relay Dawn" },
        Palette {
            background: c.base,
            text: c.body,
            primary: c.accent,
            success: c.live,
            warning: c.accent,
            danger: c.danger,
        },
    )
}

pub fn surface(background: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(background.into()),
        border: Border::default().rounded(radius),
        ..Default::default()
    }
}

pub fn plate(theme: &Theme) -> container::Style {
    surface(colors(theme).raised, 14.0)
}

pub(super) fn session_checkbox(theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    let c = colors(theme);
    let mut style = checkbox::primary(theme, status);
    style.border = style.border.rounded(5);
    style.text_color = Some(c.body);
    match status {
        checkbox::Status::Active { is_checked: true }
        | checkbox::Status::Hovered { is_checked: true } => {
            let fill = if matches!(status, checkbox::Status::Hovered { .. }) {
                color!(0xffa668)
            } else {
                NIGHT.accent
            };
            style.background = fill.into();
            style.border.color = fill;
            style.icon_color = color!(0x402030);
        }
        checkbox::Status::Active { is_checked: false } => style.border.color = c.muted,
        _ => {}
    }
    style
}

pub(super) fn provider_button(theme: &Theme, status: button::Status) -> button::Style {
    let c = colors(theme);
    let (background, edge) = match status {
        button::Status::Active if c.base == DAY.base => (Color::WHITE, color!(0xd6d2d7)),
        button::Status::Active => (c.raised, color!(0x494955)),
        button::Status::Hovered => (c.raised, c.muted),
        button::Status::Pressed => (c.hover, c.muted),
        button::Status::Disabled => (c.raised, c.line),
    };
    button::Style {
        background: Some(background.into()),
        text_color: if status == button::Status::Disabled {
            c.muted
        } else {
            c.title
        },
        border: Border::default().rounded(11).width(1).color(edge),
        shadow: iced::Shadow {
            color: Color::BLACK.scale_alpha(0.05),
            offset: iced::Vector::new(0., 2.),
            blur_radius: 4.,
        },
        ..Default::default()
    }
}

pub fn heading(label: impl Into<String>, size: u32) -> text::Text<'static> {
    text(label.into())
        .font(MEDIUM)
        .size(size)
        .style(|theme| text::Style {
            color: Some(colors(theme).title),
        })
}

pub fn quiet<'a>(label: impl Into<String>) -> text::Text<'a> {
    text(label.into()).size(13).style(|theme| text::Style {
        color: Some(colors(theme).muted),
    })
}

pub fn icon<'a>(glyph: char) -> text::Text<'a> {
    text(glyph.to_string()).font(ICONS).size(17).center()
}

pub fn field_icon(code_point: char) -> text_input::Icon<Font> {
    text_input::Icon {
        font: ICONS,
        code_point,
        size: Some(16.into()),
        spacing: 10.,
        side: text_input::Side::Left,
    }
}

pub fn field<'a>(placeholder: &str, value: &str) -> text_input::TextInput<'a, Message> {
    text_input(placeholder, value)
        .size(15)
        .padding(12)
        .style(|theme, status| {
            let c = colors(theme);
            let edge = match status {
                text_input::Status::Focused { .. } => c.accent,
                text_input::Status::Hovered => c.muted,
                _ => c.line,
            };
            text_input::Style {
                background: Background::Color(c.raised),
                border: Border::default()
                    .rounded(10)
                    .width(if matches!(status, text_input::Status::Focused { .. }) {
                        1.6
                    } else {
                        1.
                    })
                    .color(edge),
                placeholder: c.muted,
                value: c.title,
                icon: c.muted,
                selection: c.accent.scale_alpha(0.35),
            }
        })
}

#[derive(Clone, Copy)]
pub enum Tone {
    Subtle,
    Link,
    Quiet,
    Menu,
    Selected,
    Primary,
    Danger,
    Live,
}

pub fn paint(tone: Tone) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, state| {
        let c = colors(theme);
        let (mut bg, mut fg) = match tone {
            Tone::Subtle => (c.hover, c.title),
            Tone::Link => (Color::TRANSPARENT, c.accent),
            Tone::Quiet => (Color::TRANSPARENT, c.muted),
            Tone::Menu => (Color::TRANSPARENT, c.body),
            Tone::Selected => (c.selected, c.accent),
            Tone::Primary => (color!(0xffb878), color!(0x291b11)),
            Tone::Danger => (c.danger.scale_alpha(0.14), c.danger),
            Tone::Live => (c.live.scale_alpha(0.11), c.live),
        };
        match state {
            button::Status::Disabled => {
                bg = c.hover;
                fg = c.muted;
            }
            button::Status::Pressed => {
                bg = if matches!(tone, Tone::Primary) {
                    color!(0xf59e62)
                } else {
                    fg.scale_alpha(0.27)
                };
            }
            button::Status::Hovered => match tone {
                Tone::Primary => bg = color!(0xffcc99),
                Tone::Menu | Tone::Quiet | Tone::Subtle => {
                    bg = c.muted.scale_alpha(0.17);
                    fg = c.title;
                }
                _ => bg = fg.scale_alpha(0.22),
            },
            _ => {}
        }
        button::Style {
            background: Some(bg.into()),
            text_color: fg,
            border: Border::default().rounded(9),
            ..Default::default()
        }
    }
}

pub(super) fn send_button(theme: &Theme, state: button::Status) -> button::Style {
    let c = colors(theme);
    let mut style = button::Style {
        border: Border::default().rounded(14),
        text_color: color!(0x342134),
        ..Default::default()
    };
    if state == button::Status::Disabled {
        style.background = Some(c.hover.into());
        style.text_color = c.muted;
        return style;
    }
    let (coral, amber) = match state {
        button::Status::Hovered => (color!(0xff9282), color!(0xffd28c)),
        button::Status::Pressed => (color!(0xf67567), color!(0xffad63)),
        _ => (color!(0xff817b), color!(0xffc580)),
    };
    style.background = Some(
        iced::gradient::Linear::new(iced::Radians(0.85))
            .add_stop(0., coral)
            .add_stop(1., amber)
            .into(),
    );
    if state != button::Status::Pressed {
        style.shadow = iced::Shadow {
            color: color!(0xe06945).scale_alpha(0.19),
            offset: iced::Vector::new(0., 2.),
            blur_radius: 5.,
        };
    }
    style
}

pub fn command<'a>(label: impl Into<String>, action: Message) -> button::Button<'a, Message> {
    button(text(label.into()).font(MEDIUM).size(14))
        .padding([9, 13])
        .on_press(action)
        .style(paint(Tone::Subtle))
}

pub fn primary<'a>(
    label: impl Into<String>,
    action: Option<Message>,
) -> button::Button<'a, Message> {
    button(text(label.into()).font(MEDIUM).size(14).center())
        .padding([10, 15])
        .on_press_maybe(action)
        .style(paint(Tone::Primary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Rectangle, Renderer, Size,
        advanced::{
            Layout, graphics,
            layout::Limits,
            renderer::{self, Headless, Renderer as _},
            widget::Tree,
        },
        mouse,
    };

    #[test]
    fn toolbar_icons_are_centered_by_their_visible_bounds() {
        graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(include_bytes!("../../assets/lucide.ttf").as_slice().into());
        let mut renderer = Renderer::new(Font::DEFAULT, 16.into());
        let size = Size::new(36., 36.);
        let area = Rectangle::with_size(size);
        for glyph in [
            MIC,
            MIC_OFF,
            HEADPHONES,
            HEADPHONE_OFF,
            KEYBOARD,
            SETTINGS_2,
            PLUS,
            X,
            MONITOR_UP,
            VIDEO,
            REFRESH_CW,
            ARROW_LEFT,
            CHEVRON_LEFT,
            CHEVRON_RIGHT,
            APP_WINDOW,
            EYE,
            MAXIMIZE,
            MINIMIZE,
            VOLUME_2,
            VOLUME_X,
        ] {
            let mut view: crate::view::View<'_> = icon(glyph).size(18).width(36).height(36).into();
            let widget = view.as_widget_mut();
            let mut tree = Tree::new(&*widget);
            let node = widget.layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
            renderer.reset(area);
            widget.draw(
                &tree,
                &mut renderer,
                &Theme::Light,
                &renderer::Style {
                    text_color: Color::BLACK,
                },
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &area,
            );
            let pixels = renderer.screenshot(Size::new(36, 36), 1., Color::WHITE);
            let (mut x0, mut x1, mut y0, mut y1) = (36, 0, 36, 0);
            for (i, pixel) in pixels.chunks_exact(4).enumerate() {
                if pixel[0] < 160 {
                    let (x, y) = (i % 36, i / 36);
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
            }
            assert!(x0 < x1 && y0 < y1);
            assert!(
                (34..=36).contains(&(x0 + x1)) && (34..=36).contains(&(y0 + y1)),
                "{glyph:?} bounds ({x0}, {y0}) to ({x1}, {y1})"
            );
        }
    }
}
