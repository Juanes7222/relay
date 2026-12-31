use iced::Task;
use relay_client_sdk::control::{Friend, Method, Page, PublicCommunity};

use super::{App, Error, Message, User, Uuid, describe};

#[derive(Default)]
pub struct Discovery {
    pub username: String,
    pub community_name: String,
    pub user_result: Option<Option<User>>,
    pub communities: Option<Page<PublicCommunity>>,
    pub friends: Vec<Friend>,
    pub busy: bool,
}

#[derive(Clone)]
pub enum Event {
    Username(String),
    CommunityName(String),
    FindUser,
    FindCommunities(Option<Uuid>),
    RefreshFriends,
    ChangeFriend(Uuid, Method),
    OpenDirect(Uuid),
    Join(Uuid),
    Finished(u64, Result<Output, Error>),
}

#[derive(Clone)]
pub enum Output {
    User(Option<User>),
    Communities(Page<PublicCommunity>),
    Friends(Vec<Friend>),
    DirectOpened(relay_protocol::control::DirectThread),
    Joined(Uuid),
}

impl App {
    pub(super) fn discover(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Username(value) => {
                if !self.discovery.busy {
                    self.discovery.username = value;
                    self.discovery.user_result = None;
                }
                return Task::none();
            }
            Event::CommunityName(value) => {
                if !self.discovery.busy {
                    self.discovery.community_name = value;
                    self.discovery.communities = None;
                }
                return Task::none();
            }
            Event::Finished(generation, result) => {
                if generation != self.generation {
                    return Task::none();
                }
                self.discovery.busy = false;
                match result {
                    Ok(Output::User(user)) => self.discovery.user_result = Some(user),
                    Ok(Output::Communities(page)) => {
                        self.discovery.communities = Some(page);
                        return self.fetch_pictures();
                    }
                    Ok(Output::Friends(friends)) => self.discovery.friends = friends,
                    Ok(Output::DirectOpened(thread)) => {
                        let channel = thread.id;
                        let Some(account) = self.account.as_mut() else {
                            return Task::none();
                        };
                        account.catalog.insert_direct_thread(thread);
                        let catalog = account.catalog.clone();
                        self.catalog_revision += 1;
                        return Task::batch([
                            self.open_channel(Some(channel)),
                            self.write(move |store, scope| async move {
                                store.save_catalog(&scope, &catalog).await
                            }),
                        ]);
                    }
                    Ok(Output::Joined(id)) => {
                        if let Some(entry) = self
                            .discovery
                            .communities
                            .as_mut()
                            .and_then(|page| page.items.iter_mut().find(|entry| entry.id == id))
                        {
                            entry.joined = true;
                        }
                        return self.refresh_catalog();
                    }
                    Err(error) if error.unauthorized() => return self.expired(),
                    Err(error) => self.error = Some(describe(error)),
                }
                return Task::none();
            }
            _ => {}
        }
        let Some(account) = self.account.as_ref().filter(|account| account.verified) else {
            return Task::none();
        };
        if self.discovery.busy {
            return Task::none();
        }
        self.discovery.busy = true;
        self.error = None;
        let api = account.api.clone();
        let token = account.secret.clone();
        let generation = self.generation;
        let username = self.discovery.username.trim().to_owned();
        let name = self.discovery.community_name.trim().to_owned();
        Task::perform(
            async move {
                match event {
                    Event::FindUser => api.find_user(&token, &username).await.map(Output::User),
                    Event::FindCommunities(after) => api
                        .find_communities(&token, &name, after)
                        .await
                        .map(Output::Communities),
                    Event::RefreshFriends => {
                        api.pages("friends", &token).await.map(Output::Friends)
                    }
                    Event::ChangeFriend(id, method) => {
                        api.send::<()>(method, &format!("friends/{id}"), Some(&token), None)
                            .await?;
                        api.pages("friends", &token).await.map(Output::Friends)
                    }
                    Event::OpenDirect(id) => api
                        .send(
                            Method::POST,
                            &format!("direct-threads/{id}"),
                            Some(&token),
                            None,
                        )
                        .await
                        .map(Output::DirectOpened),
                    Event::Join(id) => {
                        api.send::<()>(
                            Method::POST,
                            &format!("communities/{id}/join"),
                            Some(&token),
                            None,
                        )
                        .await?;
                        Ok(Output::Joined(id))
                    }
                    _ => unreachable!("non-request discovery event was handled before scheduling"),
                }
            },
            move |result| Message::Discovery(Event::Finished(generation, result)),
        )
    }
}
