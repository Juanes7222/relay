use super::*;

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn discovery_preserves_private_communities_and_requires_friend_consent() {
    let fixture = Fixture::new().await;
    let alice_name = username();
    let bob_name = username();
    let alice = fixture
        .register(
            &alice_name,
            value(&fixture.site_invite().await, "token"),
            201,
        )
        .await;
    let bob = fixture
        .register(&bob_name, value(&fixture.site_invite().await, "token"), 201)
        .await;
    let alice_token = Some(value(&alice, "token"));
    let bob_token = Some(value(&bob, "token"));
    let find = format!("/directory/users?q={}", bob_name.to_ascii_uppercase());
    fixture.api("GET", &find, None, Value::Null, 401).await;
    let result = fixture
        .api("GET", &find, alice_token, Value::Null, 200)
        .await;
    assert_eq!(result, bob["user"]);

    let to_bob = format!("/friends/{}", value(&bob["user"], "id"));
    let to_alice = format!("/friends/{}", value(&alice["user"], "id"));
    fixture
        .api("POST", &to_bob, alice_token, Value::Null, 204)
        .await;
    fixture
        .api("POST", &to_bob, alice_token, Value::Null, 204)
        .await;
    fixture
        .api("PUT", &to_bob, alice_token, Value::Null, 404)
        .await;
    let pending = fixture
        .api("GET", "/friends", bob_token, Value::Null, 200)
        .await;
    assert_eq!(
        pending["items"],
        json!([{ "id": alice["user"]["id"], "username": alice_name, "accepted": false, "incoming": true }])
    );
    fixture
        .api("PUT", &to_alice, bob_token, Value::Null, 204)
        .await;
    let accepted = fixture
        .api("GET", "/friends", alice_token, Value::Null, 200)
        .await;
    assert_eq!(accepted["items"][0]["accepted"], true);
    fixture
        .api("DELETE", &to_alice, bob_token, Value::Null, 204)
        .await;
    assert_eq!(
        fixture
            .api("GET", "/friends", alice_token, Value::Null, 200)
            .await["items"],
        json!([])
    );

    let name = username();
    let result = fixture
        .api(
            "POST",
            "/communities",
            alice_token,
            json!({"name":name}),
            201,
        )
        .await;
    assert_eq!(result["is_public"], false);
    let root = format!("/communities/{}", value(&result, "id"));
    let search = format!("/directory/communities?q={name}");
    let visibility = format!("{root}/visibility");
    let join = format!("{root}/join");
    let invites = format!("{root}/invitations");
    assert_eq!(
        fixture
            .api("GET", &search, bob_token, Value::Null, 200)
            .await["items"],
        json!([])
    );
    fixture
        .api("POST", &join, bob_token, Value::Null, 404)
        .await;
    let invitation = fixture
        .api("POST", &invites, alice_token, Value::Null, 201)
        .await;
    fixture
        .api(
            "PUT",
            &visibility,
            alice_token,
            json!({"is_public":true}),
            204,
        )
        .await;
    let result = fixture
        .api("GET", &search, bob_token, Value::Null, 200)
        .await;
    assert_eq!(
        result["items"][0],
        json!({"id":root.rsplit('/').next().unwrap(),"name":name,"joined":false})
    );
    fixture.api("GET", &root, bob_token, Value::Null, 404).await;
    fixture
        .api("POST", &invites, alice_token, Value::Null, 409)
        .await;
    fixture
        .api(
            "POST",
            "/invitations/redeem",
            bob_token,
            json!({"token": invitation["token"]}),
            400,
        )
        .await;
    fixture
        .api("POST", &join, bob_token, Value::Null, 204)
        .await;
    fixture
        .api("POST", &join, bob_token, Value::Null, 204)
        .await;
    assert_eq!(
        fixture.api("GET", &root, bob_token, Value::Null, 200).await["role"],
        "member"
    );
    fixture
        .api(
            "PUT",
            &visibility,
            bob_token,
            json!({"is_public":false}),
            403,
        )
        .await;
    fixture
        .api(
            "PUT",
            &visibility,
            alice_token,
            json!({"is_public":false}),
            204,
        )
        .await;
    assert_eq!(
        fixture
            .api("GET", &search, bob_token, Value::Null, 200)
            .await["items"],
        json!([])
    );
    assert_eq!(
        fixture.api("GET", &root, bob_token, Value::Null, 200).await["role"],
        "member"
    );
}
