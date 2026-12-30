use super::*;
use crate::model::ActiveCall;
use iced::{
    Point, Rectangle, Renderer, Theme, mouse,
    widget::{
        canvas::{self, Frame, Geometry, Path, Stroke},
        column,
    },
};

pub(super) fn status(call: &ActiveCall) -> &'static str {
    match call.status {
        "Recovering" => "Reconnecting",
        "Connected" if call.handle.mode == crate::call::Mode::Direct => "Direct call",
        other => other,
    }
}

fn signal(connected: bool) -> View<'static> {
    if !connected {
        return icon(REFRESH_CW).size(16).style(text::primary).into();
    }
    let mut bars = row![].align_y(Alignment::End).spacing(2);
    for height in [5, 9, 13, 17] {
        bars = bars.push(
            container(Space::new())
                .width(3)
                .height(height)
                .style(|theme| surface(colors(theme).live, 2.)),
        );
    }
    bars.into()
}

pub(super) fn toggle(app: &App, call: &ActiveCall) -> View<'static> {
    let connected = call.status == "Connected";
    let mut label = row![signal(connected), text(status(call)).font(MEDIUM).size(14)]
        .spacing(8)
        .align_y(Alignment::Center);
    if !compact(app)
        && connected
        && let Some(ms) = call.network.ice_rtt_ms
    {
        label = label.push(quiet(format!("{ms:.0} ms")));
    }
    let label = label.push(icon(if app.diagnostics { X } else { CHEVRON_DOWN }).size(14));
    tooltip(
        button(label)
            .padding([9, 11])
            .style(paint(if connected {
                Tone::Live
            } else {
                Tone::Selected
            }))
            .on_press(Message::Diagnostics),
        text(if app.diagnostics {
            "Hide connection details"
        } else {
            "Show connection details"
        })
        .size(13),
        tooltip::Position::Bottom,
    )
    .gap(6)
    .padding(7)
    .style(plate)
    .into()
}

fn metric(title: &'static str, value: String, small: bool) -> View<'static> {
    column![
        quiet(title).font(MEDIUM),
        heading(value, if small { 17 } else { 22 }).font(BOLD)
    ]
    .spacing(4)
    .width(Fill)
    .into()
}

fn detail(name: &'static str, value: impl ToString) -> View<'static> {
    row![quiet(name).width(Fill), heading(value.to_string(), 14)]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
}

pub(super) fn panel(app: &App, call: &ActiveCall) -> View<'static> {
    let stats = &call.network;
    let small = compact(app);
    let connected = call.status == "Connected";
    let received = stats.packets_received > 0 || stats.packets_lost > 0;
    let direct = call.handle.mode == crate::call::Mode::Direct;
    let route = match stats.turn_relay {
        Some(true) => "Via TURN relay",
        Some(false) if direct => "Direct to peer",
        Some(false) => "Direct to server",
        None => "Checking route",
    };
    let message = match call.status {
        "Recovering" => "Audio is paused. Relay is trying to reconnect automatically.",
        "Waiting for peer" => {
            "Ask the other participant to choose Join direct (LAN/VPN) in this channel."
        }
        "Joining" if direct => "Connecting to the other participant…",
        "Joining" => "Connecting to the voice server…",
        _ if call.audio.waiting_for_output => {
            "Your output device is unavailable. Check your audio settings."
        }
        _ if call.audio.waiting_for_input => {
            "Your microphone is unavailable. Check your audio settings."
        }
        _ if !received => "Waiting for incoming media to measure jitter and packet loss.",
        _ if direct => {
            "Latency measures the round trip to the other participant. Jitter shows how much packet timing varies."
        }
        _ => {
            "Latency measures the round trip to the server. Jitter shows how much packet timing varies."
        }
    };
    let mut body = column![
        row![
            heading(
                if call.status == "Recovering" {
                    "Restoring voice connection"
                } else {
                    "Call connection"
                },
                18
            )
            .width(Fill),
            connected.then(|| quiet(route).font(MEDIUM)),
        ]
        .align_y(Alignment::Center),
        quiet(message).size(14),
    ]
    .spacing(12);
    if connected {
        let latency = stats
            .ice_rtt_ms
            .map_or_else(|| "—".into(), |ms| format!("{ms:.0} ms"));
        let jitter = if received {
            format!("{:.1} ms", stats.max_rtp_jitter_ms)
        } else {
            "—".into()
        };
        let lost = if received {
            stats.packets_lost.max(0).to_string()
        } else {
            "—".into()
        };
        body = body.push(divider()).push(
            row![
                metric("Latency", latency, small),
                metric("Jitter", jitter, small),
                metric("Packets lost", lost, small)
            ]
            .spacing(10),
        );
        if call.latency.len() >= 2 && stats.ice_rtt_ms.is_some() {
            let samples: Vec<_> = call.latency.iter().map(|(_, ms)| *ms as f32).collect();
            let max = samples.iter().copied().fold(0., f32::max);
            body = body
                .push(canvas::Canvas::new(Trend(samples)).width(Fill).height(48))
                .push(row![
                    quiet("Recent latency").width(Fill),
                    quiet(format!("Peak {max:.0} ms"))
                ]);
        }
    }
    body = body.push(divider()).push(
        button(
            row![
                icon(if call.connection_details {
                    CHEVRON_DOWN
                } else {
                    CHEVRON_RIGHT
                })
                .size(15),
                text("Technical details").font(MEDIUM).size(14)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 3])
        .style(paint(Tone::Quiet))
        .on_press(Message::ConnectionDetails),
    );
    if call.connection_details {
        let audio = column![
            detail(
                "Playout buffer",
                if connected && call.audio.playout.current_target_ms > 0 {
                    format!("{} ms", call.audio.playout.current_target_ms)
                } else {
                    "—".into()
                }
            ),
            detail("Audio underruns", call.audio.underruns),
            detail("Audio overruns", call.audio.overruns),
        ]
        .spacing(8)
        .width(Fill);
        let network = column![
            detail("Packets received", stats.packets_received),
            detail("Signaling resumes", stats.signaling_resumes),
            detail("Negotiations", stats.negotiations),
        ]
        .spacing(8)
        .width(Fill);
        if !connected {
            body = body.push(quiet("Last available counters"));
        }
        if small {
            body = body.push(audio).push(network);
        } else {
            body = body.push(row![audio, network].spacing(36));
        }
    }
    container(body)
        .padding(if small { 14 } else { 20 })
        .width(Fill)
        .style(|theme| {
            let c = colors(theme);
            container::Style {
                border: Border::default().rounded(16).color(c.line).width(1),
                ..surface(c.raised, 16.)
            }
        })
        .into()
}

struct Trend(Vec<f32>);

impl canvas::Program<Message> for Trend {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let c = colors(theme);
        let max = self.0.iter().copied().fold(1., f32::max);
        let point = |i: usize, ms: f32| {
            Point::new(
                4. + (bounds.width - 8.) * i as f32 / (self.0.len() - 1) as f32,
                bounds.height - 4. - (bounds.height - 8.) * ms / max,
            )
        };
        for y in [4., bounds.height / 2., bounds.height - 4.] {
            frame.stroke(
                &Path::line(Point::new(0., y), Point::new(bounds.width, y)),
                Stroke::default().with_color(c.line),
            );
        }
        let line = Path::new(|path| {
            path.move_to(point(0, self.0[0]));
            for (i, ms) in self.0.iter().enumerate().skip(1) {
                path.line_to(point(i, *ms));
            }
        });
        let area = Path::new(|path| {
            path.move_to(Point::new(4., bounds.height));
            for (i, ms) in self.0.iter().enumerate() {
                path.line_to(point(i, *ms));
            }
            path.line_to(Point::new(bounds.width - 4., bounds.height));
            path.close();
        });
        frame.fill(
            &area,
            canvas::gradient::Linear::new(Point::ORIGIN, Point::new(0., bounds.height))
                .add_stop(0., c.live.scale_alpha(0.24))
                .add_stop(1., c.live.scale_alpha(0.01)),
        );
        frame.stroke(&line, Stroke::default().with_width(2.).with_color(c.live));
        let last = self.0.len() - 1;
        frame.fill(&Path::circle(point(last, self.0[last]), 3.5), c.live);
        vec![frame.into_geometry()]
    }
}
