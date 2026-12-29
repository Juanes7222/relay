use std::collections::HashMap;

use iced::{
    Font, Rectangle, Renderer, Size,
    advanced::{
        Layout, Shell, clipboard,
        layout::Limits,
        widget::{Id, Operation, Tree},
    },
    mouse,
};
use relay_client_sdk::federation::{Directory, Provider};

use super::App;

#[test]
fn hidden_minimized_and_reduced_motion_windows_disable_effects() {
    let mut app = login(false);
    assert!(app.motion_enabled());
    app.hidden = true;
    assert!(!app.motion_enabled());
    app.hidden = false;
    drop(app.update(super::Message::Minimized(true)));
    assert!(!app.motion_enabled());
    drop(app.update(super::Message::Minimized(false)));
    assert!(app.motion_enabled());
    app.prefs.reduce_motion = true;
    assert!(!app.motion_enabled());
}

#[derive(Default)]
pub(super) struct Labels(HashMap<String, Rectangle>);

impl Operation for Labels {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        visit(self);
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, label: &str) {
        self.0.insert(label.to_owned(), bounds);
    }
}

fn login(open: bool) -> App {
    let mut app = App::new(None);
    app.initializing = false;
    app.width = 760.;
    app.prefs.scale = 100;
    app.form.managed_server = true;
    app.federation.directory = Some(Directory {
        providers: vec![
            Provider {
                id: "google".into(),
                label: "Google".into(),
            },
            Provider {
                id: "work".into(),
                label: "Community".into(),
            },
        ],
        legacy_registration: false,
        open_federated_registration: open,
    });
    app
}

// Locate controls by their visible text so these checks survive layout changes.
fn click(app: &mut App, label: &str) -> Labels {
    click_in_window(app, label, 540.)
}

pub(super) fn click_in_window(app: &mut App, label: &str, height: f32) -> Labels {
    let renderer = Renderer::new(Font::DEFAULT, 16.into());
    let size = Size::new(app.width, height);
    let mut view = crate::view::view(app);
    let widget = view.as_widget_mut();
    let mut tree = Tree::new(&*widget);
    let node = widget.layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
    let layout = Layout::new(&node);
    let mut labels = Labels::default();
    widget.operate(&mut tree, layout, &renderer, &mut labels);
    let cursor = mouse::Cursor::Available(labels.0[label].center());
    let mut messages = Vec::new();
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        widget.update(
            &mut tree,
            &iced::Event::Mouse(event),
            layout,
            cursor,
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
            &Rectangle::with_size(size),
        );
    }
    drop(view);
    assert_eq!(messages.len(), 1, "clicking {label}");
    drop(app.update(messages.remove(0)));
    labels
}

#[test]
fn invitation_form_can_return_to_provider_login_in_a_compact_window() {
    let mut app = login(false);
    click(&mut app, "Register with invite");
    assert!(app.form.register);
    let labels = click(&mut app, "Sign in");
    assert!(labels.0.contains_key("Invitation code"));
    assert!(labels.0.contains_key("Continue with Community"));
    assert!(!labels.0.contains_key("Use password registration"));
    assert!(!app.form.register);
}

#[test]
fn open_registration_omits_invitation_even_after_password_login() {
    let mut app = login(true);
    click(&mut app, "Use an existing password");
    let login = click(&mut app, "Create an account");
    assert!(login.0.contains_key("Password"));
    let registration = click(&mut app, "Sign in");
    assert!(!registration.0.contains_key("Username"));
    assert!(!registration.0.contains_key("Invitation code"));
    assert!(!registration.0.contains_key("Password"));
}

#[test]
fn password_only_server_does_not_offer_an_empty_provider_list() {
    let mut app = login(false);
    let directory = app.federation.directory.as_mut().unwrap();
    directory.providers.clear();
    directory.legacy_registration = true;
    click(&mut app, "Use an existing password");
    let labels = click(&mut app, "Register with invite");
    assert!(!labels.0.contains_key("Use a provider"));
    assert!(!labels.0.contains_key("or"));
}

#[test]
fn first_run_profile_exposes_the_identity_editor_before_the_workspace() {
    use super::{Message, ProfileSetup, identity};

    let mut app = super::tests::voice_room();
    app.initializing = false;
    app.width = 1160.;
    let profile = &mut app.account.as_mut().unwrap().profile;
    profile.user.username = "relay_0123456789abcdef01234567".into();
    profile.setup = Some(ProfileSetup::ChooseUsername);
    drop(app.update(Message::Identity(
        identity::Target::Profile,
        identity::Event::Name("mira_blue".into()),
    )));

    let labels = click_in_window(&mut app, "Save and continue", 780.);
    for label in [
        "Set up your profile",
        "Username",
        "Display name",
        "Photo",
        "Banner",
    ] {
        assert!(labels.0.contains_key(label), "missing {label}");
    }
    assert!(!labels.0.contains_key("Communities"));
    assert!(app.pictures.profile.saving);
}
