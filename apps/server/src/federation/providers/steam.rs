use std::collections::BTreeMap;

use reqwest::Url;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{Exchange, Failure, Federation, Verified, numeric_id};

const ENDPOINT: &str = "https://steamcommunity.com/openid/login";
const NAMESPACE: &str = "http://specs.openid.net/auth/2.0";
const SELECT: &str = "http://specs.openid.net/auth/2.0/identifier_select";

fn return_to(exchange: &Exchange<'_>) -> Url {
    let mut url = exchange.callback.clone();
    url.query_pairs_mut().append_pair("state", exchange.state);
    url
}

pub(super) fn authorization_url(exchange: Exchange<'_>) -> Result<Url, Failure> {
    let mut url = Url::parse(ENDPOINT).map_err(|_| Failure::Unavailable)?;
    let return_to = return_to(&exchange);
    url.query_pairs_mut().extend_pairs([
        ("openid.ns", NAMESPACE),
        ("openid.mode", "checkid_setup"),
        ("openid.claimed_id", SELECT),
        ("openid.identity", SELECT),
        ("openid.return_to", return_to.as_str()),
        (
            "openid.realm",
            &exchange.callback[..url::Position::BeforePath],
        ),
    ]);
    Ok(url)
}

pub(super) async fn verify(
    federation: &Federation,
    exchange: Exchange<'_>,
    query: &str,
) -> Result<Verified, Failure> {
    let mut fields = BTreeMap::new();
    for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if name.starts_with("openid.")
            && fields
                .insert(name.into_owned(), value.into_owned())
                .is_some()
        {
            return Err(Failure::Invalid);
        }
    }
    let (subject, nonce) = assertion(&fields, &return_to(&exchange), OffsetDateTime::now_utc())?;
    let mut verified = Verified::new(subject)?;
    verified.steam_nonce = Some(nonce.to_owned());
    if exchange.profile {
        verified.url = Some(format!("https://steamcommunity.com/profiles/{subject}/"));
    }
    // Steam is the pinned authority. Forward the assertion to that endpoint to verify its signature.
    fields.insert("openid.mode".into(), "check_authentication".into());
    let form = serde_urlencoded::to_string(fields).map_err(|_| Failure::Invalid)?;
    let request = axum::http::Request::post(ENDPOINT)
        .header(
            axum::http::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .body(form.into_bytes())
        .map_err(|_| Failure::Invalid)?;
    let response = federation.request(request).await?;
    if !response.status().is_success() {
        return Err(Failure::Unavailable);
    }
    let body = std::str::from_utf8(response.body()).map_err(|_| Failure::Invalid)?;
    let values = |wanted| {
        body.lines()
            .filter_map(|line| line.split_once(':'))
            .filter(move |(name, _)| *name == wanted)
            .map(|(_, value)| value)
    };
    if !values("is_valid").eq(["true"]) || !values("ns").eq([NAMESPACE]) {
        return Err(Failure::Invalid);
    }
    Ok(verified)
}

fn assertion<'a>(
    fields: &'a BTreeMap<String, String>,
    expected: &Url,
    now: OffsetDateTime,
) -> Result<(&'a str, &'a str), Failure> {
    let get = |key| fields.get(key).map(String::as_str).ok_or(Failure::Invalid);
    if get("openid.ns")? != NAMESPACE {
        return Err(Failure::Invalid);
    }
    if get("openid.mode")? == "cancel" {
        return Err(Failure::Denied);
    }
    if get("openid.mode")? != "id_res"
        || get("openid.op_endpoint")? != ENDPOINT
        || get("openid.return_to")? != expected.as_str()
        || get("openid.sig")?.is_empty()
        || get("openid.assoc_handle")?.is_empty()
    {
        return Err(Failure::Invalid);
    }
    let signed = get("openid.signed")?;
    if ![
        "op_endpoint",
        "claimed_id",
        "identity",
        "return_to",
        "response_nonce",
        "assoc_handle",
    ]
    .into_iter()
    .all(|field| signed.split(',').any(|entry| entry == field))
    {
        return Err(Failure::Invalid);
    }
    let claimed = get("openid.claimed_id")?;
    let subject = claimed
        .strip_prefix("https://steamcommunity.com/openid/id/")
        .or_else(|| claimed.strip_prefix("http://steamcommunity.com/openid/id/"))
        .filter(|value| numeric_id(value))
        .ok_or(Failure::Invalid)?;
    if get("openid.identity")? != claimed {
        return Err(Failure::Invalid);
    }
    let nonce = get("openid.response_nonce")?;
    let timestamp = nonce
        .get(..20)
        .and_then(|stamp| OffsetDateTime::parse(stamp, &Rfc3339).ok())
        .ok_or(Failure::Invalid)?;
    if nonce.len() > 255
        || !nonce.is_ascii()
        || nonce.chars().any(char::is_control)
        || !nonce.as_bytes()[..20].ends_with(b"Z")
        || (now - timestamp).whole_seconds().unsigned_abs() > 300
    {
        return Err(Failure::Invalid);
    }
    Ok((subject, nonce))
}
