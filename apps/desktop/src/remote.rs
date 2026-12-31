use futures_util::{StreamExt, TryStreamExt, stream};
use relay_client_sdk::control::Method;
use relay_client_sdk::control::{
    Channel, Community, Control, Error, Invitation, Kind, Member, Role, Sessions,
};
use relay_protocol::control::{MAX_ACTIVITY_CHANNELS, TextActivity, TextActivityRequest};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::cache::Catalog;

pub async fn text_activity(
    api: Control,
    token: String,
    channels: Vec<TextActivityRequest>,
) -> Result<Vec<TextActivity>, Error> {
    let mut activity = Vec::with_capacity(channels.len());
    for batch in channels.chunks(MAX_ACTIVITY_CHANNELS) {
        let mut rows = api
            .send(
                Method::POST,
                "text/activity",
                Some(&token),
                Some(json!(batch)),
            )
            .await?;
        activity.append(&mut rows);
    }
    Ok(activity)
}

pub async fn catalog(api: Control, token: String) -> Result<Catalog, Error> {
    let direct = async {
        match api.pages("direct-threads", &token).await {
            Err(Error::Rejected { status: 404, .. }) => Ok(Vec::new()),
            other => other,
        }
    };
    let (communities, direct_threads): (
        Vec<Community>,
        Vec<relay_protocol::control::DirectThread>,
    ) = tokio::try_join!(api.pages("communities", &token), direct)?;
    let community_ids: Vec<_> = communities.iter().map(|community| community.id).collect();
    let channels = stream::iter(community_ids)
        .map(|id| {
            let api = &api;
            let secret = &token;
            async move {
                let collection: Vec<Channel> = api
                    .pages(&format!("communities/{id}/channels"), secret)
                    .await?;
                Ok((id, collection))
            }
        })
        .buffer_unordered(4)
        .try_collect()
        .await?;
    let mut catalog = Catalog {
        communities,
        channels,
        direct_threads: Vec::new(),
    };
    for thread in direct_threads {
        catalog.insert_direct_thread(thread);
    }
    Ok(catalog)
}

#[derive(Clone)]
pub enum ViewData {
    Manage(Uuid, Vec<Member>, Vec<Invitation>),
    Sessions(Sessions),
    Updated,
    Invitation(Uuid, Invitation),
    Entered(Uuid),
    ChannelSaved(Uuid),
}

#[derive(Clone, Debug)]
pub enum Change {
    CreateCommunity(String),
    Redeem(String),
    CommunityVisibility(Uuid, bool),
    SaveChannel(Uuid, Option<Uuid>, String, Kind, Role),
    DeleteChannel(Uuid, Uuid),
    Role(Uuid, Uuid, Role),
    RemoveMember(Uuid, Uuid),
    IssueInvitation(Uuid),
    RevokeInvitation(Uuid, Uuid),
    RevokeSession(Uuid),
}

pub async fn manage(
    api: Control,
    token: String,
    id: Uuid,
    manager: bool,
) -> Result<ViewData, Error> {
    let route = format!("communities/{id}");
    let members_path = format!("{route}/members");
    let (members, invitations) = tokio::try_join!(api.pages(&members_path, &token), async {
        if manager {
            api.pages(&format!("{route}/invitations"), &token).await
        } else {
            Ok(Vec::new())
        }
    })?;
    Ok(ViewData::Manage(id, members, invitations))
}

pub async fn sessions(api: Control, token: String) -> Result<ViewData, Error> {
    Ok(ViewData::Sessions(
        api.send(Method::GET, "sessions", Some(&token), None)
            .await?,
    ))
}

pub async fn change(api: Control, token: String, change: Change) -> Result<ViewData, Error> {
    use Method as M;
    let result = match &change {
        Change::SaveChannel(id, ..) => ViewData::ChannelSaved(*id),
        _ => ViewData::Updated,
    };
    let (method, path, body) = match change {
        Change::CreateCommunity(name) => {
            let community: Community = api
                .send(
                    M::POST,
                    "communities",
                    Some(&token),
                    Some(json!({"name": name})),
                )
                .await?;
            return Ok(ViewData::Entered(community.id));
        }
        Change::Redeem(code) => {
            #[derive(serde::Deserialize)]
            struct Membership {
                community_id: Uuid,
            }
            let membership: Membership = api
                .send(
                    M::POST,
                    "invitations/redeem",
                    Some(&token),
                    Some(json!({"token": code})),
                )
                .await?;
            return Ok(ViewData::Entered(membership.community_id));
        }
        Change::CommunityVisibility(id, is_public) => (
            M::PUT,
            format!("communities/{id}/visibility"),
            Some(json!({"is_public": is_public})),
        ),
        Change::SaveChannel(community, Some(channel), name, _, role) => (
            M::PUT,
            format!("communities/{community}/channels/{channel}"),
            Some(json!({"name": name, "minimum_role": role})),
        ),
        Change::SaveChannel(community, None, name, kind, role) => (
            M::POST,
            format!("communities/{community}/channels"),
            Some(json!({"name": name, "kind": kind, "minimum_role": role})),
        ),
        Change::DeleteChannel(community, channel) => (
            M::DELETE,
            format!("communities/{community}/channels/{channel}"),
            None,
        ),
        Change::Role(community, user, role) => (
            M::PUT,
            format!("communities/{community}/members/{user}"),
            Some(json!({"role": role})),
        ),
        Change::RemoveMember(community, user) => (
            M::DELETE,
            format!("communities/{community}/members/{user}"),
            None,
        ),
        Change::IssueInvitation(community) => {
            let invitation = api
                .send(
                    M::POST,
                    &format!("communities/{community}/invitations"),
                    Some(&token),
                    None,
                )
                .await?;
            return Ok(ViewData::Invitation(community, invitation));
        }
        Change::RevokeInvitation(community, invitation) => (
            M::DELETE,
            format!("communities/{community}/invitations/{invitation}"),
            None,
        ),
        Change::RevokeSession(session) => (M::DELETE, format!("sessions/{session}"), None),
    };
    api.send::<Value>(method, &path, Some(&token), body).await?;
    Ok(result)
}
