use iced::widget::column;
use relay_client_sdk::control::Method;

use crate::model::discovery::Event;

use super::*;

pub(super) fn page(app: &App) -> View<'_> {
    let state = &app.discovery;
    let ready = app.online() && !state.busy;
    let find_user =
        (ready && !state.username.trim().is_empty()).then_some(Message::Discovery(Event::FindUser));
    let mut people = column![
        heading("Friends", 19),
        row![
            field("Exact Relay username", &state.username)
                .on_input(|name| Message::Discovery(Event::Username(name)))
                .on_submit_maybe(find_user.clone()),
            primary("Find", find_user)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(9);
    if let Some(result) = &state.user_result {
        people = match result {
            Some(user) => {
                let known = state.friends.iter().any(|friend| friend.id == user.id);
                people.push(
                    row![
                        text(&user.username).width(Fill),
                        primary(
                            "Send friend request",
                            (ready && !known).then_some(Message::Discovery(Event::ChangeFriend(
                                user.id,
                                Method::POST
                            ))),
                        )
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
            }
            None => people.push(quiet("No user found with that username.")),
        };
    }
    for friend in &state.friends {
        let status = if friend.accepted {
            "Friend"
        } else if friend.incoming {
            "Incoming request"
        } else {
            "Request sent"
        };
        let mut line = row![column![text(&friend.username), quiet(status)].width(Fill)];
        if friend.accepted {
            line = line.push(
                primary(
                    "Message",
                    ready.then_some(Message::Discovery(Event::OpenDirect(friend.id))),
                )
                .style(paint(Tone::Subtle)),
            );
        }
        if friend.incoming && !friend.accepted {
            line = line.push(primary(
                "Accept",
                ready.then_some(Message::Discovery(Event::ChangeFriend(
                    friend.id,
                    Method::PUT,
                ))),
            ));
        }
        let remove_label = if friend.accepted {
            "Remove"
        } else if friend.incoming {
            "Decline"
        } else {
            "Cancel request"
        };
        people = people.push(
            line.push(primary(
                remove_label,
                ready.then_some(Message::Discovery(Event::ChangeFriend(
                    friend.id,
                    Method::DELETE,
                ))),
            ))
            .spacing(7)
            .align_y(Alignment::Center),
        );
    }
    people = people.push(primary(
        "Refresh friends",
        ready.then_some(Message::Discovery(Event::RefreshFriends)),
    ));

    let find_communities = (ready && !state.community_name.trim().is_empty())
        .then_some(Message::Discovery(Event::FindCommunities(None)));
    let mut communities = column![
        heading("Public communities", 19),
        row![
            field("Community name", &state.community_name)
                .on_input(|name| Message::Discovery(Event::CommunityName(name)))
                .on_submit_maybe(find_communities.clone()),
            primary("Search", find_communities)
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(9);
    if let Some(page) = &state.communities {
        if page.items.is_empty() {
            communities = communities.push(quiet("No public communities match your search."));
        }
        for community in &page.items {
            let open = app.account.as_ref().is_some_and(|account| {
                account
                    .catalog
                    .communities
                    .iter()
                    .any(|entry| entry.id == community.id)
            });
            let action = if community.joined {
                primary("Open", open.then_some(Message::Community(community.id)))
            } else {
                primary(
                    "Join",
                    ready.then_some(Message::Discovery(Event::Join(community.id))),
                )
            };
            communities = communities.push(
                row![
                    identity::community_icon(app, community.picture_id, 36.),
                    column![
                        text(&community.name),
                        community.description.as_ref().map(quiet)
                    ]
                    .spacing(4)
                    .width(Fill),
                    action
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        if let Some(next) = page.next {
            communities = communities.push(primary(
                "More results",
                ready.then_some(Message::Discovery(Event::FindCommunities(Some(next)))),
            ));
        }
    }
    let mut content = column![people, divider(), communities]
        .spacing(20)
        .padding(18);
    if state.busy {
        content = content.push(quiet("Working…"));
    }
    scrollable(content).width(Fill).into()
}
