use std::{path::PathBuf, sync::Arc, time::Instant};

use futures_util::{StreamExt, stream};
use iced::{Task, widget::image::Handle};
#[cfg(test)]
use image::RgbaImage;
use relay_client_sdk::control::{Community, Error, Method, Role, User};
use serde_json::{Value, json};

use super::{
    App, HashMap, HashSet, Message, Pane, ProfileSetup, Uuid, describe,
    thumbnail::{self, Crop, Motion, Source, Thumbnail},
};

#[derive(Default)]
pub struct Pictures {
    pub hovering: bool,
    pub profile: Editor,
    pub community: Editor,
    pub images: HashMap<Uuid, Handle>,
    pub animated: HashSet<Uuid>,
    pub paused: bool,
    pub loops: std::collections::VecDeque<(Uuid, Arc<[Handle]>)>,
    pending: HashSet<Uuid>,
    failed: HashMap<Uuid, Instant>,
    fetching: HashSet<Uuid>,
}

impl Pictures {
    pub fn can_request(&self, id: Uuid) -> bool {
        self.pending.len() < 2
            && !self.pending.contains(&id)
            && self
                .failed
                .get(&id)
                .is_none_or(|at| at.elapsed().as_secs() >= 30)
    }

    fn cache_motion(&mut self, id: Uuid, frames: Arc<[Handle]>) {
        self.loops.retain(|(key, _)| *key != id);
        self.loops.push_front((id, frames));
        self.loops.truncate(6);
    }
}

#[derive(Default, Clone)]
pub struct Editor {
    pub name: Option<String>,
    pub detail: Option<String>,
    pub portrait: Upload,
    pub banner: Upload,
    pub wide: bool,
    pub loading: bool,
    pub saving: bool,
    pub saved: bool,
    pub error: Option<String>,
    encoding: Option<Arc<()>>,
    rendering: bool,
    request: Option<Uuid>,
}

#[derive(Default, Clone)]
pub struct Upload {
    pub image: Option<Arc<Thumbnail>>,
    pub motion: Option<Arc<Motion>>,
    pub removed: bool,
    pub crop: Crop,
    pub arrival: Option<Instant>,
    source: Option<Arc<Source>>,
}

impl Upload {
    fn dirty(&self) -> bool {
        self.image.is_some() || self.removed
    }

    fn write(&self, body: &mut Value, key: &str) {
        if let Some(image) = &self.image {
            body[key] = json!(image.encoded);
            if let Some(motion) = &self.motion {
                body[format!("{key}_motion")] = json!(motion.encoded);
            }
        } else if self.removed {
            body[key] = json!("");
        }
    }

    fn pending(&self) -> bool {
        self.source.as_ref().is_some_and(|s| !s.frames.is_empty()) && self.motion.is_none()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Profile,
    Community(Uuid),
}

#[derive(Clone)]
pub enum Event {
    Name(String),
    Detail(String),
    Slot(bool),
    Select(Option<PathBuf>),
    Loaded(Uuid, Result<Option<Arc<Source>>, &'static str>),
    Adjust(Crop),
    Rendered(Uuid, Crop, Option<Arc<Thumbnail>>),
    Encode(Uuid),
    Encoded(Uuid, Option<Arc<Motion>>),
    Remove,
    Reset,
    Save,
    Saved(Uuid, Result<Saved, Error>),
}

#[derive(Clone)]
pub enum Saved {
    Profile(User),
    Community(Community),
}

impl Editor {
    pub fn active(&self) -> &Upload {
        if self.wide {
            &self.banner
        } else {
            &self.portrait
        }
    }
    fn active_mut(&mut self) -> &mut Upload {
        if self.wide {
            &mut self.banner
        } else {
            &mut self.portrait
        }
    }
    pub fn can_switch(&self) -> bool {
        !self.loading && !self.saving && !self.rendering && !self.processing()
    }
    pub fn processing(&self) -> bool {
        self.active().pending()
    }

    pub fn dirty(&self) -> bool {
        self.name.is_some() || self.detail.is_some() || self.portrait.dirty() || self.banner.dirty()
    }

    pub fn preparing(&self) -> bool {
        self.loading || (self.rendering && self.active().image.is_none())
    }

    pub fn crop_dimensions(&self) -> Option<(u32, u32)> {
        self.active()
            .source
            .as_ref()
            .map(|image| image.poster.dimensions())
    }

    pub fn pan_axes(&self) -> (bool, bool) {
        self.crop_dimensions()
            .map_or((false, false), |(width, height)| {
                let (w, h) = self.active().crop.region((width, height));
                (width > w, height > h)
            })
    }

    pub fn ready(&self) -> bool {
        self.dirty() && !self.saving && !self.loading && !self.rendering && !self.processing()
    }

    pub fn can_save(&self, target: Target, setup: Option<ProfileSetup>) -> bool {
        (self.ready() || setup == Some(ProfileSetup::Customize) && self.can_switch())
            && self.validation(target).is_none()
            && (setup != Some(ProfileSetup::ChooseUsername)
                || self
                    .name
                    .as_deref()
                    .is_some_and(|name| !ProfileSetup::provisional_username(name.trim())))
    }

    pub fn validation(&self, target: Target) -> Option<&'static str> {
        if let Some(name) = &self.name {
            let name = name.trim();
            if target == Target::Profile {
                if !(3..=32).contains(&name.len())
                    || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    return Some("Use 3–32 letters (A–Z), numbers or underscores.");
                }
            } else if name.is_empty()
                || name.chars().count() > 80
                || name.chars().any(char::is_control)
            {
                return Some("Use 1–80 characters for the community name.");
            }
        }
        if let Some(detail) = &self.detail {
            let limit = if target == Target::Profile { 100 } else { 160 };
            if detail.trim().chars().count() > limit || detail.chars().any(char::is_control) {
                return Some("Shorten the text and remove any line breaks.");
            }
        }
        None
    }

    fn body(&self, target: Target) -> Value {
        let mut body = json!({});
        let (name, detail) = match target {
            Target::Profile => ("username", "display_name"),
            Target::Community(_) => ("name", "description"),
        };
        if let Some(value) = &self.name {
            body[name] = json!(value.trim());
        }
        if let Some(value) = &self.detail {
            body[detail] = json!(value.trim());
        }
        self.portrait.write(&mut body, "picture");
        self.banner.write(&mut body, "banner");
        body
    }

    fn select(&mut self, path: Option<PathBuf>, target: Target) -> Task<Message> {
        let id = Uuid::new_v4();
        self.loading = true;
        self.rendering = false;
        self.request = Some(id);
        Task::perform(
            async move {
                static IMPORTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
                let permit = IMPORTS
                    .try_acquire()
                    .map_err(|_| "Wait for the previous media import to finish.")?;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let selected = path.or_else(|| {
                        rfd::FileDialog::new()
                            .set_title("Choose an image or video")
                            .add_filter(
                                "Images and video",
                                &[
                                    "png", "apng", "jpg", "jpeg", "gif", "webp", "mp4", "mov",
                                    "m4v", "webm", "mkv",
                                ],
                            )
                            .pick_file()
                    });
                    selected.as_deref().map(thumbnail::load).transpose()
                })
                .await
                .unwrap_or(Err("Could not open the image."))
            },
            move |result| Message::Identity(target, Event::Loaded(id, result)),
        )
    }

    fn render(&mut self, target: Target) -> Task<Message> {
        self.encoding = None;
        let Some(source) = self.active().source.clone().filter(|_| !self.rendering) else {
            return Task::none();
        };
        let id = Uuid::new_v4();
        self.request = Some(id);
        self.rendering = true;
        let crop = self.active().crop;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    Arc::new(thumbnail::render(
                        &source.poster,
                        crop,
                        target == Target::Profile,
                    ))
                })
                .await
                .ok()
            },
            move |result| Message::Identity(target, Event::Rendered(id, crop, result)),
        )
    }
}

impl App {
    pub fn profile_setup(&self) -> Option<ProfileSetup> {
        self.account.as_ref()?.profile.setup
    }

    pub fn selected_community(&self) -> Option<&Community> {
        self.account
            .as_ref()?
            .catalog
            .communities
            .iter()
            .find(|entry| Some(entry.id) == self.community)
    }

    pub(super) fn replace_members(&mut self, mut members: Vec<super::Member>) {
        members.sort_unstable_by_key(|member| member.user_id);
        self.members = members;
    }

    pub fn member(&self, id: &str) -> Option<&super::Member> {
        self.member_by_id(Uuid::parse_str(id).ok()?)
    }

    pub fn member_by_id(&self, id: Uuid) -> Option<&super::Member> {
        let index = self
            .members
            .binary_search_by_key(&id, |member| member.user_id)
            .ok()?;
        self.members.get(index)
    }

    pub(super) fn dropped(&mut self, path: PathBuf) -> Task<Message> {
        let target = match (self.profile_setup(), self.pane, self.community) {
            (Some(_), _, _) | (_, Pane::Profile, _) => Target::Profile,
            (_, Pane::Manage, Some(id)) => Target::Community(id),
            _ => return Task::none(),
        };
        self.edit_identity(target, Event::Select(Some(path)))
    }

    pub(super) fn edit_identity(&mut self, target: Target, event: Event) -> Task<Message> {
        let Some(account) = &mut self.account else {
            return Task::none();
        };
        let verified = account.verified;
        let setup = account.profile.setup.filter(|_| target == Target::Profile);
        let (draft, name, detail, keys) =
            match target {
                Target::Profile => {
                    let user = &account.profile.user;
                    (
                        &mut self.pictures.profile,
                        &user.username,
                        &user.display_name,
                        (user.picture_id, user.banner_id),
                    )
                }
                Target::Community(id) => {
                    let Some(c) = account.catalog.communities.iter().find(|c| {
                        c.id == id && Some(id) == self.community && c.role >= Role::Admin
                    }) else {
                        return Task::none();
                    };
                    (
                        &mut self.pictures.community,
                        &c.name,
                        &c.description,
                        (c.picture_id, c.banner_id),
                    )
                }
            };
        if draft.saving && !matches!(event, Event::Saved(..)) {
            return Task::none();
        }
        if draft.loading && !matches!(event, Event::Loaded(..) | Event::Reset) {
            return Task::none();
        }
        if !matches!(
            event,
            Event::Loaded(..)
                | Event::Rendered(..)
                | Event::Saved(..)
                | Event::Encode(_)
                | Event::Encoded(..)
                | Event::Slot(_)
        ) {
            draft.error = None;
            draft.saved = false;
        }
        match event {
            Event::Name(value) => draft.name = (value != *name).then_some(value),
            Event::Detail(value) => {
                draft.detail = (value != detail.as_deref().unwrap_or("")).then_some(value)
            }
            Event::Slot(wide) if !draft.rendering && !draft.processing() => {
                draft.wide = wide;
            }
            Event::Select(path) if draft.can_switch() => return draft.select(path, target),
            Event::Loaded(id, result) if draft.request == Some(id) => {
                draft.loading = false;
                match result {
                    Ok(Some(source)) => {
                        *draft.active_mut() = Upload {
                            source: Some(source),
                            crop: Crop {
                                banner: draft.wide,
                                ..Crop::default()
                            },
                            ..Upload::default()
                        };
                        return draft.render(target);
                    }
                    Ok(None) => {}
                    Err(message) => draft.error = Some(message.into()),
                }
            }
            Event::Adjust(crop)
                if crop.banner == draft.wide
                    && draft.active().source.is_some()
                    && draft.active().crop != crop =>
            {
                draft.active_mut().crop = crop;
                draft.active_mut().motion = None;
                return draft.render(target);
            }
            Event::Rendered(id, crop, result) if draft.request == Some(id) && draft.rendering => {
                draft.rendering = false;
                let slot = draft.active_mut();
                if let Some(image) = result {
                    slot.image = Some(image);
                    slot.arrival.get_or_insert_with(Instant::now);
                } else if crop == slot.crop {
                    *slot = Upload::default();
                    draft.error = Some("Could not crop the image. Choose another file.".into());
                    return Task::none();
                }
                if crop != slot.crop {
                    return draft.render(target);
                }
                if slot.pending() {
                    // Debounce the expensive multi-frame pass until the crop settles.
                    return Task::perform(
                        async { tokio::time::sleep(std::time::Duration::from_millis(160)).await },
                        move |_| Message::Identity(target, Event::Encode(id)),
                    );
                }
            }
            Event::Encode(id) if draft.request == Some(id) && draft.processing() => {
                let Some(source) = draft.active().source.clone() else {
                    return Task::none();
                };
                let crop = draft.active().crop;
                let current = Arc::downgrade(draft.encoding.insert(Arc::new(())));
                let source = Arc::downgrade(&source);
                return Task::perform(
                    async move {
                        static ENCODERS: tokio::sync::Semaphore =
                            tokio::sync::Semaphore::const_new(1);
                        let permit = ENCODERS.acquire().await.ok()?;
                        tokio::task::spawn_blocking(move || {
                            let _permit = permit;
                            let source = source.upgrade()?;
                            thumbnail::encode_motion(
                                &source,
                                crop,
                                target == Target::Profile,
                                || current.strong_count() > 0,
                            )
                            .map(Arc::new)
                        })
                        .await
                        .ok()
                        .flatten()
                    },
                    move |result| Message::Identity(target, Event::Encoded(id, result)),
                );
            }
            Event::Encoded(id, result) if draft.request == Some(id) => {
                draft.encoding = None;
                draft.active_mut().motion = result;
                if draft.processing() {
                    *draft.active_mut() = Upload::default();
                    draft.error = Some("Could not prepare the loop. Choose another file.".into());
                }
            }
            Event::Remove => {
                draft.encoding = None;
                draft.request = None;
                draft.rendering = false;
                *draft.active_mut() = Upload {
                    removed: if draft.wide {
                        keys.1.is_some()
                    } else {
                        keys.0.is_some()
                    },
                    arrival: Some(Instant::now()),
                    ..Upload::default()
                };
            }
            Event::Reset => *draft = Editor::default(),
            Event::Save if verified && draft.can_save(target, setup) => {
                if !draft.dirty() {
                    account.profile.setup = None;
                    let profile = account.profile.clone();
                    return self.write(move |store, _| async move {
                        store.update_profile(&profile).await
                    });
                }
                let id = Uuid::new_v4();
                draft.saving = true;
                draft.request = Some(id);
                let api = account.api.clone();
                let token = account.secret.clone();
                let snapshot = draft.clone();
                return Task::perform(
                    async move {
                        let body = Some(snapshot.body(target));
                        match target {
                            Target::Profile => api
                                .send(Method::PATCH, "me/identity", Some(&token), body)
                                .await
                                .map(Saved::Profile),
                            Target::Community(id) => api
                                .send(
                                    Method::PATCH,
                                    &format!("communities/{id}/identity"),
                                    Some(&token),
                                    body,
                                )
                                .await
                                .map(Saved::Community),
                        }
                    },
                    move |result| Message::Identity(target, Event::Saved(id, result)),
                );
            }
            Event::Saved(id, result) if draft.saving && draft.request == Some(id) => {
                draft.saving = false;
                draft.request = None;
                let result = result.and_then(|saved| match (&saved, target) {
                    (Saved::Profile(user), Target::Profile)
                        if user.id == account.profile.user.id
                            && (setup != Some(ProfileSetup::ChooseUsername)
                                || !ProfileSetup::provisional_username(&user.username)) =>
                    {
                        Ok(saved)
                    }
                    (Saved::Community(community), Target::Community(id)) if community.id == id => {
                        Ok(saved)
                    }
                    _ => Err(Error::Response),
                });
                let value = match result {
                    Err(e) if e.unauthorized() => return self.expired(),
                    Err(e) => {
                        draft.error = Some(match e {
                            Error::Rejected { code, .. } if code == "already_exists" => {
                                "That username is taken. Try another.".into()
                            }
                            Error::Rejected {
                                status: 404 | 405, ..
                            } => {
                                "The server does not support this change or access was lost.".into()
                            }
                            Error::Rejected { status: 413, .. } => {
                                "The server upload limit is too low for this picture.".into()
                            }
                            e => describe(e),
                        });
                        return Task::none();
                    }
                    Ok(value) => value,
                };
                let portrait = std::mem::take(&mut draft.portrait);
                let banner = std::mem::take(&mut draft.banner);
                *draft = Editor {
                    saved: true,
                    wide: draft.wide,
                    ..Editor::default()
                };
                return self.apply_identity(value, portrait, banner);
            }
            _ => {}
        }
        Task::none()
    }

    fn apply_identity(&mut self, value: Saved, portrait: Upload, banner: Upload) -> Task<Message> {
        let Some(account) = &mut self.account else {
            return Task::none();
        };
        self.catalog_revision += 1;
        let banner_id = match &value {
            Saved::Profile(u) => u.banner_id,
            Saved::Community(c) => c.banner_id,
        };
        let (picture, save) = match value {
            Saved::Profile(user) => {
                let key = user.picture_id;
                if let Some(member) = self.members.iter_mut().find(|m| m.user_id == user.id) {
                    member.username.clone_from(&user.username);
                    member.display_name.clone_from(&user.display_name);
                    member.picture_id = key;
                }
                account.profile.user = user;
                account.profile.setup = None;
                let profile = account.profile.clone();
                let write =
                    self.write(move |store, _| async move { store.update_profile(&profile).await });
                (key, Task::batch([write, self.load_external_accounts()]))
            }
            Saved::Community(updated) => {
                let key = updated.picture_id;
                if let Some(c) = account
                    .catalog
                    .communities
                    .iter_mut()
                    .find(|c| c.id == updated.id)
                {
                    *c = updated;
                }
                self.discovery.communities = None;
                let catalog = account.catalog.clone();
                (
                    key,
                    self.write(move |store, scope| async move {
                        store.save_catalog(&scope, &catalog).await
                    }),
                )
            }
        };
        for (key, upload) in [(picture, portrait), (banner_id, banner)] {
            if let Some((id, image)) = key.zip(upload.image) {
                self.pictures.images.insert(id, image.preview.clone());
                if let Some(motion) = upload.motion {
                    self.pictures.animated.insert(id);
                    self.pictures.cache_motion(id, motion.frames.clone());
                }
            }
        }
        Task::batch([save, self.fetch_pictures()])
    }

    pub(super) fn fetch_pictures(&mut self) -> Task<Message> {
        let Some(account) = self.account.as_ref().filter(|a| a.verified) else {
            return Task::none();
        };
        let community_banner = self.selected_community().and_then(|c| c.banner_id);
        let peer = self.federation.peer.as_ref().and_then(|(_, p)| p.as_ref());
        let pictures = &mut self.pictures;
        let user = &account.profile.user;
        let priority = [
            (user.picture_id, true, false),
            (user.banner_id, false, true),
            (community_banner, false, true),
            (peer.and_then(|p| p.picture_id), true, false),
            (peer.and_then(|p| p.banner_id), false, true),
        ];
        let ids = priority
            .into_iter()
            .filter_map(|(id, round, banner)| Some((id?, (round, banner))))
            .chain(
                account
                    .catalog
                    .communities
                    .iter()
                    .filter_map(|c| c.picture_id)
                    .map(|id| (id, (false, false))),
            )
            .chain(
                self.discovery
                    .communities
                    .iter()
                    .flat_map(|page| &page.items)
                    .filter_map(|c| c.picture_id)
                    .map(|id| (id, (false, false))),
            )
            .chain(
                self.members
                    .iter()
                    .filter_map(|m| m.picture_id)
                    .map(|id| (id, (true, false))),
            )
            .take(256)
            .collect::<HashMap<_, _>>();
        pictures.loops.retain(|(key, _)| ids.contains_key(key));
        pictures.animated.retain(|key| ids.contains_key(key));
        pictures.failed.retain(|key, _| ids.contains_key(key));
        pictures.images.retain(|key, _| ids.contains_key(key));
        pictures.fetching.retain(|key| ids.contains_key(key));
        let mut queue = ids
            .into_iter()
            .filter(|(id, _)| {
                Some(*id) != user.banner_id
                    || self.pane == Pane::Profile
                    || account.profile.setup.is_some()
            })
            .filter(|(id, _)| !pictures.images.contains_key(id) && pictures.fetching.insert(*id))
            .collect::<Vec<_>>();
        queue.sort_unstable_by_key(|(key, _)| !priority.iter().any(|(id, _, _)| *id == Some(*key)));
        if queue.is_empty() {
            return Task::none();
        }
        let api = account.api.clone();
        let token = account.secret.clone();
        let generation = self.generation;
        let stream = stream::iter(queue)
            .map(move |(id, (round, banner))| {
                let api = api.clone();
                let token = token.clone();
                async move {
                    let value = match api
                        .send::<(String, bool)>(
                            Method::GET,
                            &format!("pictures/{id}/preview"),
                            Some(&token),
                            None,
                        )
                        .await
                    {
                        Ok(value) => Some(value),
                        Err(Error::Rejected { status: 404, .. }) if !banner => api
                            .send::<String>(
                                Method::GET,
                                &format!("pictures/{id}"),
                                Some(&token),
                                None,
                            )
                            .await
                            .ok()
                            .map(|s| (s, false)),
                        Err(_) => None,
                    };
                    (
                        id,
                        value.and_then(|(s, animated)| {
                            Some((thumbnail::decode(&s, round, banner)?, animated))
                        }),
                    )
                }
            })
            .buffer_unordered(4);
        Task::run(stream, move |(id, image)| {
            Message::Picture(generation, id, image)
        })
    }

    pub(super) fn fetch_motion(&mut self, id: Uuid, round: bool, banner: bool) -> Task<Message> {
        let Some(account) = self.account.as_ref().filter(|a| a.verified) else {
            return Task::none();
        };
        if !self.motion_enabled() || self.pictures.paused {
            return Task::none();
        }
        let pictures = &mut self.pictures;
        if !pictures.animated.contains(&id)
            || !pictures.can_request(id)
            || pictures.loops.iter().any(|(key, _)| *key == id)
            || !pictures.pending.insert(id)
        {
            return Task::none();
        }
        let api = account.api.clone();
        let token = account.secret.clone();
        let generation = self.generation;
        Task::perform(
            async move {
                let encoded = api
                    .send::<String>(
                        Method::GET,
                        &format!("pictures/{id}/motion"),
                        Some(&token),
                        None,
                    )
                    .await
                    .ok()?;
                tokio::task::spawn_blocking(move || {
                    thumbnail::decode_motion(&encoded, round, banner)
                })
                .await
                .ok()
                .flatten()
            },
            move |frames| Message::MotionLoaded(generation, id, frames),
        )
    }

    pub(super) fn motion_received(&mut self, id: Uuid, frames: Option<Arc<[Handle]>>) {
        let pictures = &mut self.pictures;
        if pictures.pending.remove(&id) && pictures.animated.contains(&id) {
            if let Some(frames) = frames {
                pictures.cache_motion(id, frames);
            } else {
                pictures.failed.insert(id, Instant::now());
            }
        }
    }

    pub(super) fn picture_received(&mut self, id: Uuid, image: Option<(Handle, bool)>) {
        if self.pictures.fetching.remove(&id)
            && let Some((image, animated)) = image
        {
            if animated {
                self.pictures.animated.insert(id);
            }
            self.pictures.images.insert(id, image);
        }
    }
}

#[cfg(test)]
mod benchmark;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::voice_room;

    #[test]
    fn federated_setup_keeps_edits_until_a_custom_username_is_saved() {
        let mut app = voice_room();
        let profile = &mut app.account.as_mut().unwrap().profile;
        profile.user.username = "relay_0123456789abcdef01234567".into();
        assert!(ProfileSetup::provisional_username(&profile.user.username));
        assert!(ProfileSetup::provisional_username(
            "RELAY_0123456789ABCDEF01234567"
        ));
        assert!(!ProfileSetup::provisional_username("relay_friend"));
        profile.setup = Some(ProfileSetup::ChooseUsername);
        let edit = |event| Message::Identity(Target::Profile, event);
        drop(app.update(edit(Event::Detail("Mira Blue".into()))));
        drop(app.update(edit(Event::Save)));
        assert!(!app.pictures.profile.saving);

        drop(app.update(edit(Event::Name("mira".into()))));
        drop(app.update(edit(Event::Save)));
        let request = app.pictures.profile.request.unwrap();
        let conflict = Error::Rejected {
            status: 409,
            code: "already_exists".into(),
        };
        drop(app.update(edit(Event::Saved(request, Err(conflict)))));
        assert_eq!(app.profile_setup(), Some(ProfileSetup::ChooseUsername));
        assert_eq!(app.pictures.profile.detail.as_deref(), Some("Mira Blue"));

        drop(app.update(edit(Event::Name("mira_blue".into()))));
        drop(app.update(edit(Event::Save)));
        let request = app.pictures.profile.request.unwrap();
        let mut user = app.account.as_ref().unwrap().profile.user.clone();
        user.username = "mira_blue".into();
        user.display_name = Some("Mira Blue".into());
        drop(app.update(edit(Event::Saved(request, Ok(Saved::Profile(user))))));
        assert_eq!(app.profile_setup(), None);
        assert_eq!(
            app.account.as_ref().unwrap().profile.user.username,
            "mira_blue"
        );
    }

    #[test]
    fn password_registration_can_continue_without_optional_profile_edits() {
        let mut app = voice_room();
        app.account.as_mut().unwrap().profile.setup = Some(ProfileSetup::Customize);
        drop(app.update(Message::Identity(Target::Profile, Event::Save)));
        assert_eq!(app.profile_setup(), None);
        assert!(!app.pictures.profile.saving);
    }

    #[test]
    fn a_failed_save_preserves_the_crop_and_a_retry_ignores_stale_responses() {
        let mut app = voice_room();
        let profile = |event| Message::Identity(Target::Profile, event);
        let mut user = app.account.as_ref().unwrap().profile.user.clone();
        let source = Arc::new(RgbaImage::new(128, 128));
        app.pictures.profile.portrait.source = Some(Arc::new(Source::from((*source).clone())));
        assert_eq!(app.pictures.profile.pan_axes(), (false, false));
        let crop = Crop {
            zoom: 150,
            ..Crop::default()
        };
        drop(app.update(profile(Event::Adjust(crop))));
        let render = app.pictures.profile.request.unwrap();
        let thumb = Arc::new(thumbnail::render(&source, crop, true));
        drop(app.update(profile(Event::Rendered(render, crop, Some(thumb)))));
        assert_eq!(app.pictures.profile.pan_axes(), (true, true));
        drop(app.update(profile(Event::Name("mira_new".into()))));
        assert!(
            app.pictures
                .profile
                .body(Target::Profile)
                .get("display_name")
                .is_none()
        );
        drop(app.update(profile(Event::Save)));
        let first = app.pictures.profile.request.unwrap();
        let conflict = Error::Rejected {
            status: 409,
            code: "already_exists".into(),
        };
        drop(app.update(profile(Event::Saved(first, Err(conflict)))));
        assert!(app.pictures.profile.portrait.image.is_some());
        assert!(app.pictures.profile.error.is_some());
        drop(app.update(profile(Event::Name("mira_next".into()))));
        drop(app.update(profile(Event::Save)));
        let retry = app.pictures.profile.request.unwrap();
        drop(app.update(profile(Event::Saved(first, Err(Error::Network)))));
        assert!(app.pictures.profile.saving);
        let key = Uuid::new_v4();
        user.picture_id = Some(key);
        user.username = "mira_next".into();
        drop(app.update(profile(Event::Saved(retry, Ok(Saved::Profile(user))))));
        assert_eq!(
            app.account.as_ref().unwrap().profile.user.username,
            "mira_next"
        );
        assert!(app.pictures.images.contains_key(&key));
        assert!(!app.pictures.profile.dirty());
        drop(app.update(profile(Event::Remove)));
        assert_eq!(
            app.pictures.profile.body(Target::Profile),
            json!({"picture":""})
        );
    }
    #[test]
    fn dragging_shows_intermediate_frames_but_only_saves_the_final_crop() {
        let mut app = voice_room();
        let profile = |event| Message::Identity(Target::Profile, event);
        let source = Arc::new(RgbaImage::new(160, 120));
        app.pictures.profile.portrait.source = Some(Arc::new(Source::from((*source).clone())));
        let first = Crop {
            x: 30,
            ..Crop::default()
        };
        let last = Crop { x: 10, ..first };
        drop(app.update(profile(Event::Adjust(first))));
        let request = app.pictures.profile.request.unwrap();
        drop(app.update(profile(Event::Adjust(last))));
        let frame = Arc::new(thumbnail::render(&source, first, true));
        drop(app.update(profile(Event::Rendered(
            request,
            first,
            Some(frame.clone()),
        ))));
        let draft = &app.pictures.profile;
        assert!(Arc::ptr_eq(draft.portrait.image.as_ref().unwrap(), &frame));
        assert!(!draft.ready());
        let next = draft.request.unwrap();
        assert_ne!(request, next);
        let final_frame = Arc::new(thumbnail::render(&source, last, true));
        drop(app.update(profile(Event::Rendered(
            next,
            last,
            Some(final_frame.clone()),
        ))));
        let draft = &app.pictures.profile;
        assert!(Arc::ptr_eq(
            draft.portrait.image.as_ref().unwrap(),
            &final_frame
        ));
        assert!(draft.ready());
    }

    #[test]
    fn banner_and_portrait_changes_are_independent_and_reset_together() {
        let mut app = voice_room();
        let profile = |e| Message::Identity(Target::Profile, e);
        let user = &mut app.account.as_mut().unwrap().profile.user;
        user.picture_id = Some(Uuid::new_v4());
        user.banner_id = Some(Uuid::new_v4());
        drop(app.update(profile(Event::Slot(true))));
        drop(app.update(profile(Event::Remove)));
        assert_eq!(
            app.pictures.profile.body(Target::Profile),
            json!({"banner":""})
        );
        drop(app.update(profile(Event::Slot(false))));
        drop(app.update(profile(Event::Remove)));
        assert_eq!(
            app.pictures.profile.body(Target::Profile),
            json!({"banner":"","picture":""})
        );
        drop(app.update(profile(Event::Reset)));
        assert!(!app.pictures.profile.dirty());
    }

    #[test]
    fn motion_requests_are_bounded_and_disabled_when_hidden_or_reduced() {
        let mut app = voice_room();
        let ids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        app.pictures.animated.extend(ids);
        app.prefs.reduce_motion = true;
        drop(app.fetch_motion(ids[0], true, false));
        assert!(app.pictures.pending.is_empty());
        app.prefs.reduce_motion = false;
        app.hidden = true;
        drop(app.fetch_motion(ids[0], true, false));
        assert!(app.pictures.pending.is_empty());
        app.hidden = false;
        for id in [ids[0], ids[0], ids[1], ids[2]] {
            drop(app.fetch_motion(id, true, false));
        }
        assert_eq!(app.pictures.pending.len(), 2);
        app.motion_received(ids[0], None);
        assert!(!app.pictures.can_request(ids[0]));
        assert!(app.pictures.can_request(ids[2]));
        for _ in 0..9 {
            app.pictures.cache_motion(Uuid::new_v4(), Arc::from([]));
        }
        assert_eq!(app.pictures.loops.len(), 6);
    }
}
