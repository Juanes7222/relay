use std::{
    io::{Cursor, Write},
    path::{Path, PathBuf},
};

use iced::widget::image::Handle;
use image::{ImageDecoder, ImageReader, Limits};
use relay_protocol::{
    control::{MAX_CHAT_ATTACHMENT_BYTES, MAX_CHAT_FILENAME_BYTES},
    v1::{TextAttachment, TextMessage},
};
use tokio::io::AsyncReadExt;

use super::*;

#[derive(Default)]
pub struct State {
    pub draft: Option<Draft>,
    pub uploading: bool,
    pub preview: Option<(u64, Handle)>,
    pub downloading: bool,
    picking: bool,
}

impl State {
    pub(super) fn reset_channel(&mut self) {
        self.draft = None;
        self.preview = None;
    }
}

#[derive(Clone)]
pub struct Draft {
    channel: Uuid,
    key: Uuid,
    path: PathBuf,
    pub name: String,
}

#[derive(Clone)]
pub enum Event {
    Pick,
    Picked(u64, Uuid, Option<PathBuf>),
    Cancel,
    UploadFinished(u64, Draft, Result<Box<TextMessage>, Failure>),
    Preview(u64),
    Save(u64),
    Received(u64, Uuid, u64, Result<Option<Handle>, Failure>),
}

#[derive(Clone)]
pub enum Failure {
    Local(String),
    Remote(Error),
}

impl Failure {
    fn description(self) -> String {
        match self {
            Self::Local(message) => message,
            Self::Remote(Error::Rejected { code, .. }) if code == "attachment_quota" => {
                "Your attachment storage limit has been reached.".into()
            }
            Self::Remote(error) => describe(error),
        }
    }
}

impl App {
    pub(super) fn file_event(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Pick => self.pick_chat_file(),
            Event::Cancel => {
                self.chat.files.draft = None;
                Task::none()
            }
            Event::Picked(generation, channel, path) if generation == self.generation => {
                self.chat.files.picking = false;
                if Some(channel) == self.channel
                    && let Some(path) = path
                {
                    if let Some(name) = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .filter(|name| name.len() <= MAX_CHAT_FILENAME_BYTES)
                    {
                        let name = name.to_owned();
                        self.cancel_composer_action();
                        self.chat.files.draft = Some(Draft {
                            channel,
                            key: Uuid::new_v4(),
                            path,
                            name,
                        });
                    } else {
                        self.error = Some("Choose a file with a valid, shorter name.".into());
                    }
                }
                Task::none()
            }
            Event::UploadFinished(generation, draft, result) if generation == self.generation => {
                self.chat.files.uploading = false;
                let same_draft = self
                    .chat
                    .files
                    .draft
                    .as_ref()
                    .is_some_and(|selected| selected.key == draft.key);
                match result {
                    Ok(message) if self.has_channel(draft.channel) => {
                        if same_draft {
                            self.chat.files.draft = None;
                        }
                        let line = Line::from(*message);
                        if self.channel == Some(draft.channel) {
                            self.insert(line.clone(), false);
                        }
                        self.record(draft.channel, vec![line], None, None)
                    }
                    Err(Failure::Remote(error)) if error.unauthorized() => self.expired(),
                    Err(error) => {
                        self.error = Some(error.description());
                        Task::none()
                    }
                    Ok(_) => Task::none(),
                }
            }
            Event::Preview(sequence) => self.retrieve_chat_file(sequence, true),
            Event::Save(sequence) => self.retrieve_chat_file(sequence, false),
            Event::Received(generation, channel, sequence, result)
                if generation == self.generation =>
            {
                self.chat.files.downloading = false;
                match result {
                    Ok(Some(handle))
                        if self.channel == Some(channel) && self.has_channel(channel) =>
                    {
                        self.chat.files.preview = Some((sequence, handle));
                        Task::none()
                    }
                    Err(Failure::Remote(error)) if error.unauthorized() => self.expired(),
                    Err(error) => {
                        self.error = Some(error.description());
                        Task::none()
                    }
                    Ok(_) => Task::none(),
                }
            }
            _ => Task::none(),
        }
    }

    fn pick_chat_file(&mut self) -> Task<Message> {
        let Some(channel) = self.channel.filter(|_| self.online()) else {
            return Task::none();
        };
        if self.chat.files.picking || self.chat.files.uploading {
            return Task::none();
        }
        self.chat.files.picking = true;
        let generation = self.generation;
        Task::perform(
            async {
                tokio::task::spawn_blocking(|| rfd::FileDialog::new().pick_file())
                    .await
                    .ok()
                    .flatten()
            },
            move |path| Message::Files(Event::Picked(generation, channel, path)),
        )
    }

    pub(super) fn upload_chat_file(&mut self) -> Task<Message> {
        let Some((account, draft)) = self
            .account
            .as_ref()
            .zip(self.chat.files.draft.clone())
            .filter(|_| self.online() && !self.chat.files.uploading)
        else {
            return Task::none();
        };
        self.chat.files.uploading = true;
        let (api, token) = (account.api.clone(), account.secret.clone());
        let generation = self.generation;
        let selected = draft.clone();
        Task::perform(
            async move {
                let data = read_local_file(&selected.path).await?;
                api.upload_chat_file(&token, selected.channel, selected.key, &selected.name, data)
                    .await
                    .map(Box::new)
                    .map_err(Failure::Remote)
            },
            move |result| Message::Files(Event::UploadFinished(generation, draft.clone(), result)),
        )
    }

    fn retrieve_chat_file(&mut self, sequence: u64, preview: bool) -> Task<Message> {
        let Some((account, channel)) = self
            .account
            .as_ref()
            .zip(self.channel)
            .filter(|_| self.online() && !self.chat.files.downloading)
        else {
            return Task::none();
        };
        let Some(metadata) = self
            .text_line(sequence)
            .and_then(|line| line.attachment.as_ref())
            .cloned()
        else {
            return Task::none();
        };
        if preview
            && self
                .chat
                .files
                .preview
                .as_ref()
                .is_some_and(|(previous, _)| *previous == sequence)
        {
            self.chat.files.preview = None;
            return Task::none();
        }
        self.chat.files.downloading = true;
        let (api, token) = (account.api.clone(), account.secret.clone());
        let generation = self.generation;
        Task::perform(
            async move { receive_file(api, token, channel, sequence, metadata, preview).await },
            move |result| Message::Files(Event::Received(generation, channel, sequence, result)),
        )
    }
}

async fn read_local_file(path: &Path) -> Result<Vec<u8>, Failure> {
    let failure = |_| Failure::Local("Relay could not read the selected file.".into());
    let file = tokio::fs::File::open(path).await.map_err(failure)?;
    let info = file.metadata().await.map_err(failure)?;
    if !info.is_file() || !(1..=MAX_CHAT_ATTACHMENT_BYTES as u64).contains(&info.len()) {
        return Err(Failure::Local(
            "Choose a nonempty file of up to 16 MB.".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_CHAT_ATTACHMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(failure)?;
    if bytes.is_empty() || bytes.len() > MAX_CHAT_ATTACHMENT_BYTES {
        return Err(Failure::Local(
            "The file size changed. Choose a file of up to 16 MB.".into(),
        ));
    }
    Ok(bytes)
}

async fn receive_file(
    api: Control,
    token: String,
    channel: Uuid,
    sequence: u64,
    file: TextAttachment,
    preview: bool,
) -> Result<Option<Handle>, Failure> {
    if preview {
        let bytes = api
            .download_chat_file(&token, channel, sequence, &file)
            .await
            .map_err(Failure::Remote)?;
        return tokio::task::spawn_blocking(move || preview_image(&bytes).map(Some))
            .await
            .map_err(|_| Failure::Local("Image preview failed.".into()))?;
    }
    let name = Path::new(&file.name)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("attachment")
        .to_owned();
    let path =
        tokio::task::spawn_blocking(move || rfd::FileDialog::new().set_file_name(name).save_file())
            .await
            .map_err(|_| Failure::Local("Could not open the save dialog.".into()))?;
    let Some(path) = path else { return Ok(None) };
    let bytes = api
        .download_chat_file(&token, channel, sequence, &file)
        .await
        .map_err(Failure::Remote)?;
    tokio::task::spawn_blocking(move || save_file(&path, &bytes))
        .await
        .map_err(|_| Failure::Local("Could not save the download.".into()))??;
    Ok(None)
}

fn save_file(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    let error = || {
        Failure::Local("Could not save the file. Choose a new name and a writable folder.".into())
    };
    let folder = path.parent().ok_or_else(error)?;
    let mut temporary = tempfile::NamedTempFile::new_in(folder).map_err(|_| error())?;
    temporary.write_all(bytes).map_err(|_| error())?;
    temporary.persist_noclobber(path).map_err(|_| error())?;
    Ok(())
}

fn preview_image(bytes: &[u8]) -> Result<Handle, Failure> {
    let error = || {
        Failure::Local("Relay could not preview this image. You can still save the file.".into())
    };
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| error())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|_| error())?;
    decoder.set_limits(limits).map_err(|_| error())?;
    if decoder.total_bytes() > 64 * 1024 * 1024 {
        return Err(error());
    }
    let image = image::DynamicImage::from_decoder(decoder).map_err(|_| error())?;
    let thumbnail = if image.width() > 560 || image.height() > 360 {
        image.thumbnail(560, 360).into_rgba8()
    } else {
        image.into_rgba8()
    };
    Ok(Handle::from_rgba(
        thumbnail.width(),
        thumbnail.height(),
        thumbnail.into_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_accept_images_and_reject_other_files() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::new(16, 8));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        assert!(matches!(
            preview_image(bytes.get_ref()),
            Ok(Handle::Rgba {
                width: 16,
                height: 8,
                ..
            })
        ));
        assert!(preview_image(b"plain text").is_err());
    }

    #[test]
    fn download_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("document.txt");
        assert!(save_file(&output, b"first").is_ok());
        assert!(save_file(&output, b"second").is_err());
        assert_eq!(std::fs::read(output).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
