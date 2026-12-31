use relay_protocol::{
    control::{MAX_TEXT_REVISIONS, MAX_TEXT_SEARCH_BYTES, TextEdit, TextPage, TextSearch},
    v1::{TextMessage, TextReply},
};
use serde_json::json;

use super::*;

#[derive(Default)]
pub struct State {
    pub reply: Option<TextReply>,
    pub editing: Option<Editing>,
    pub context: Option<(u64, Vec<Line>)>,
    pub results: Vec<Line>,
    pub before: Option<u64>,
    pub searched: bool,
    pub loading: bool,
    pub error: Option<String>,
    request: u64,
    revisions_in_flight: bool,
    next_revisions: Option<Instant>,
}

pub struct Editing {
    id: Uuid,
    sequence: u64,
    revision: u64,
    draft: String,
    pub saving: bool,
}

impl State {
    pub(super) fn clear_search(&mut self) {
        self.request += 1;
        self.results.clear();
        self.before = None;
        self.searched = false;
        self.loading = false;
        self.error = None;
    }
}

impl App {
    pub fn text_lines(&self) -> Box<dyn Iterator<Item = &Line> + '_> {
        if self
            .search
            .as_ref()
            .is_some_and(|query| !query.trim().is_empty())
            && self.online()
        {
            Box::new(self.chat.tools.results.iter())
        } else if let Some((_, lines)) = &self.chat.tools.context {
            Box::new(lines.iter())
        } else {
            Box::new(self.chat.lines.values())
        }
    }

    pub fn text_line(&self, sequence: u64) -> Option<&Line> {
        self.text_lines()
            .find(|line| line.sequence == sequence)
            .or_else(|| self.chat.lines.get(&sequence))
    }

    pub(super) fn set_text_query(&mut self, query: String) {
        if query.len() <= MAX_TEXT_SEARCH_BYTES {
            self.search = Some(query);
            self.chat.tools.clear_search();
        }
    }

    pub(super) fn search_history(&mut self, more: bool) -> Task<Message> {
        let Some((account, channel)) = self.account.as_ref().zip(self.channel) else {
            return Task::none();
        };
        let Some(query) = self
            .search
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
        else {
            return Task::none();
        };
        if !self.online() || self.chat.tools.loading || (more && self.chat.tools.before.is_none()) {
            return Task::none();
        }
        let (author, query) = parse_search(query);
        let request = TextSearch {
            query: query.into(),
            author: author.map(str::to_owned),
            before: more.then_some(self.chat.tools.before).flatten(),
        };
        let (api, token) = (account.api.clone(), account.secret.clone());
        if !more {
            self.chat.tools.clear_search();
        }
        self.chat.tools.loading = true;
        self.chat.tools.error = None;
        let id = self.chat.tools.request;
        let generation = self.generation;
        Task::perform(
            async move {
                api.send(
                    Method::POST,
                    &format!("text/{channel}/search"),
                    Some(&token),
                    Some(json!(request)),
                )
                .await
            },
            move |result| Message::SearchResults(generation, id, result),
        )
    }

    pub(super) fn finish_search(&mut self, request: u64, result: Result<TextPage, Error>) {
        if request != self.chat.tools.request || self.search.is_none() {
            return;
        }
        let tools = &mut self.chat.tools;
        tools.loading = false;
        tools.searched = true;
        match result {
            Ok(page) => {
                tools.before = page.next_before;
                tools
                    .results
                    .extend(page.messages.into_iter().map(Line::from));
                if tools.results.len() > MAX_VISIBLE {
                    tools.results.drain(..tools.results.len() - MAX_VISIBLE);
                }
            }
            Err(error) => tools.error = Some(describe(error)),
        }
    }

    pub(super) fn reply_to(&mut self, sequence: u64) -> Task<Message> {
        if self
            .chat
            .tools
            .editing
            .as_ref()
            .is_some_and(|edit| edit.saving)
        {
            return Task::none();
        }
        let Some(line) = self.text_line(sequence) else {
            return Task::none();
        };
        let reply = TextReply {
            sequence,
            author_username: line.author.clone(),
            excerpt: line.body.chars().take(160).collect(),
        };
        self.cancel_composer_action();
        self.chat.files.draft = None;
        self.chat.tools.reply = Some(reply);
        iced::widget::operation::focus(iced::widget::Id::new("composer"))
    }

    pub fn can_edit_text(&self, line: &Line) -> bool {
        self.online()
            && !line.command_result
            && line.attachment.is_none()
            && line.author_id.parse::<Uuid>().ok()
                == self.account.as_ref().map(|a| a.profile.user.id)
    }

    pub(super) fn start_text_edit(&mut self, sequence: u64) -> Task<Message> {
        if self
            .chat
            .tools
            .editing
            .as_ref()
            .is_some_and(|edit| edit.saving)
        {
            return Task::none();
        }
        let Some(line) = self
            .text_line(sequence)
            .filter(|line| self.can_edit_text(line))
        else {
            return Task::none();
        };
        let (body, revision) = (line.body.clone(), line.revision);
        self.cancel_composer_action();
        self.chat.files.draft = None;
        let draft = std::mem::replace(&mut self.chat.compose, body);
        self.chat.tools.editing = Some(Editing {
            id: Uuid::new_v4(),
            sequence,
            revision,
            draft,
            saving: false,
        });
        let composer = iced::widget::Id::new("composer");
        iced::widget::operation::focus(composer.clone())
            .chain(iced::widget::operation::move_cursor_to_end(composer))
    }

    pub(super) fn cancel_composer_action(&mut self) {
        if let Some(editing) = self.chat.tools.editing.take() {
            self.chat.compose = editing.draft;
        }
        self.chat.tools.reply = None;
    }

    pub(super) fn save_text_edit(&mut self) -> Task<Message> {
        let Some((account, channel)) = self
            .account
            .as_ref()
            .zip(self.channel)
            .filter(|_| self.online())
        else {
            return Task::none();
        };
        let Some(editing) = self.chat.tools.editing.as_mut().filter(|edit| !edit.saving) else {
            return Task::none();
        };
        if self.chat.compose.trim().is_empty() {
            return Task::none();
        }
        editing.saving = true;
        let id = editing.id;
        let sequence = editing.sequence;
        let request = TextEdit {
            text: self.chat.compose.clone(),
            revision: editing.revision,
        };
        let (api, token) = (account.api.clone(), account.secret.clone());
        let generation = self.generation;
        Task::perform(
            async move {
                api.send(
                    Method::PUT,
                    &format!("text/{channel}/messages/{sequence}"),
                    Some(&token),
                    Some(json!(request)),
                )
                .await
            },
            move |result| Message::FinishTextEdit(generation, channel, id, result),
        )
    }

    pub(super) fn finish_text_edit(
        &mut self,
        channel: Uuid,
        id: Uuid,
        result: Result<TextMessage, Error>,
    ) -> Task<Message> {
        if !self.has_channel(channel) {
            return Task::none();
        }
        let editing = self.channel == Some(channel)
            && self
                .chat
                .tools
                .editing
                .as_ref()
                .is_some_and(|edit| edit.id == id && edit.saving);
        match result {
            Ok(message) => {
                if editing {
                    self.cancel_composer_action();
                }
                self.apply_message_revisions(channel, vec![message])
            }
            Err(error) if error.unauthorized() => self.expired(),
            Err(error) => {
                if editing {
                    let conflict = matches!(error, Error::Rejected { status: 409, .. });
                    if conflict {
                        // Keep the draft available to copy. Reopening the editor
                        // from an updated message provides a new comparison revision.
                        if let Some(edit) = &mut self.chat.tools.editing {
                            edit.saving = false;
                        }
                        self.error = Some("This message changed on another device. Copy your edit and reopen the message to review the latest version.".into());
                        self.chat.tools.next_revisions = None;
                        return self.poll_message_revisions();
                    }
                    if let Some(edit) = &mut self.chat.tools.editing {
                        edit.saving = false;
                    }
                }
                self.error = Some(describe(error));
                Task::none()
            }
        }
    }

    pub(super) fn open_message_context(&mut self, sequence: u64) -> Task<Message> {
        let Some((account, channel)) = self
            .account
            .as_ref()
            .zip(self.channel)
            .filter(|_| self.online())
        else {
            return Task::none();
        };
        self.chat.tools.request += 1;
        self.chat.tools.loading = false;
        let id = self.chat.tools.request;
        let generation = self.generation;
        let (api, token) = (account.api.clone(), account.secret.clone());
        Task::perform(
            async move {
                api.send(
                    Method::GET,
                    &format!("text/{channel}/context/{sequence}"),
                    Some(&token),
                    None,
                )
                .await
            },
            move |result| Message::TextContextLoaded(generation, id, sequence, result),
        )
    }

    pub(super) fn finish_context(
        &mut self,
        request: u64,
        sequence: u64,
        result: Result<TextPage, Error>,
    ) -> Task<Message> {
        if request != self.chat.tools.request || self.pane != Pane::Chat {
            return Task::none();
        }
        match result {
            Ok(page) => {
                self.search = None;
                self.chat.tools.clear_search();
                self.chat.tools.context = Some((
                    sequence,
                    page.messages.into_iter().rev().map(Line::from).collect(),
                ));
                self.chat.follows_live = false;
                scroll_bottom()
            }
            Err(error) if error.unauthorized() => self.expired(),
            Err(error) => {
                self.error = Some(describe(error));
                Task::none()
            }
        }
    }

    pub(super) fn poll_message_revisions(&mut self) -> Task<Message> {
        let Some((account, channel)) = self.account.as_ref().zip(self.channel) else {
            return Task::none();
        };
        if self.pane != Pane::Chat
            || !self.online()
            || self.chat.tools.revisions_in_flight
            || self
                .chat
                .tools
                .next_revisions
                .is_some_and(|at| Instant::now() < at)
        {
            return Task::none();
        }
        let known: Vec<_> = self
            .text_lines()
            .take(MAX_TEXT_REVISIONS)
            .map(|line| (line.sequence, line.revision))
            .collect();
        if known.is_empty() {
            return Task::none();
        }
        self.chat.tools.revisions_in_flight = true;
        self.chat.tools.next_revisions = Some(Instant::now() + Duration::from_secs(3));
        let (api, token) = (account.api.clone(), account.secret.clone());
        let generation = self.generation;
        Task::perform(
            async move {
                api.send(
                    Method::POST,
                    &format!("text/{channel}/revisions"),
                    Some(&token),
                    Some(json!(known)),
                )
                .await
            },
            move |result| Message::TextRevisionsLoaded(generation, channel, result),
        )
    }

    pub(super) fn finish_message_revisions(
        &mut self,
        channel: Uuid,
        result: Result<Vec<TextMessage>, Error>,
    ) -> Task<Message> {
        self.chat.tools.revisions_in_flight = false;
        match result {
            Ok(messages) => self.apply_message_revisions(channel, messages),
            Err(error) if error.unauthorized() => self.expired(),
            Err(_) => {
                self.chat.tools.next_revisions = Some(Instant::now() + Duration::from_secs(15));
                Task::none()
            }
        }
    }

    fn apply_message_revisions(
        &mut self,
        channel: Uuid,
        messages: Vec<TextMessage>,
    ) -> Task<Message> {
        if !self.has_channel(channel) {
            return Task::none();
        }
        let lines = messages.into_iter().map(Line::from).collect::<Vec<_>>();
        if self.channel == Some(channel) {
            for line in &lines {
                if let Some(current) = self.chat.lines.get_mut(&line.sequence)
                    && current.revision < line.revision
                {
                    *current = line.clone();
                }
                for current in self
                    .chat
                    .tools
                    .results
                    .iter_mut()
                    .chain(
                        self.chat
                            .tools
                            .context
                            .iter_mut()
                            .flat_map(|(_, lines)| lines),
                    )
                    .filter(|current| {
                        current.sequence == line.sequence && current.revision < line.revision
                    })
                {
                    *current = line.clone();
                }
            }
        }
        if lines.is_empty() {
            Task::none()
        } else {
            self.record(channel, lines, None, None)
        }
    }
}

fn parse_search(query: &str) -> (Option<&str>, &str) {
    if let Some(rest) = query.strip_prefix("from:") {
        let (name, text) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        (Some(name), text.trim())
    } else {
        (None, query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_search_response_cannot_replace_the_current_query() {
        let mut app = App::new(None);
        app.set_text_query("from:mira old".into());
        let old_request = app.chat.tools.request;
        app.set_text_query("new".into());
        let new_request = app.chat.tools.request;
        let page = |sequence| TextPage {
            messages: vec![TextMessage {
                sequence,
                ..TextMessage::default()
            }],
            next_before: None,
        };
        app.finish_search(new_request, Ok(page(2)));
        app.finish_search(old_request, Ok(page(1)));
        assert_eq!(app.chat.tools.results[0].sequence, 2);
        assert_eq!(
            parse_search("from:mira meeting minutes"),
            (Some("mira"), "meeting minutes")
        );
        assert_eq!(parse_search("from:mira"), (Some("mira"), ""));
    }
}
