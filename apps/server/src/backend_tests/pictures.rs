use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database via RELAY_DATABASE_URL"]
async fn identity_changes_preserve_ownership_and_restrict_picture_reads() {
    let f = Fixture::new().await;
    let original = username();
    let owner = f
        .register(&original, value(&f.site_invite().await, "token"), 201)
        .await;
    let other_name = username();
    let other = f
        .register(&other_name, value(&f.site_invite().await, "token"), 201)
        .await;
    let a = Some(value(&owner, "token"));
    let b = Some(value(&other, "token"));
    let profile = "/me/identity";
    let picture = STANDARD.encode(vec![123; relay_protocol::control::PICTURE_BYTES]);
    let banner = STANDARD.encode(vec![47; relay_protocol::control::BANNER_BYTES]);
    let motion = |width, height| {
        use std::io::Write;
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder
            .write_all(&vec![12u8; width * height * 4 * 2])
            .unwrap();
        STANDARD.encode(encoder.finish().unwrap())
    };
    let square = motion(96usize, 96usize);
    let wide = motion(240usize, 80usize);
    f.api("PATCH", profile, a, json!({"banner_motion":wide}), 400)
        .await;
    f.api(
        "PATCH",
        profile,
        a,
        json!({"banner":banner,"banner_motion":"eAABAAAAAAE="}),
        400,
    )
    .await;
    f.api("PATCH", profile, a, json!({"banner":"AAAA"}), 400)
        .await;
    let new_name = username();
    f.api("PATCH", profile, None, json!({"username":new_name}), 401)
        .await;
    f.api("PATCH", profile, a, json!({"username":"@wrong"}), 400)
        .await;
    f.api(
        "PATCH",
        profile,
        a,
        json!({"username":new_name,"picture":"bad!"}),
        400,
    )
    .await;
    f.api(
        "PATCH",
        profile,
        a,
        json!({"picture":"a".repeat(100_000)}),
        413,
    )
    .await;
    f.api(
        "PATCH",
        profile,
        a,
        json!({"username":other_name,"display_name":"Partial"}),
        409,
    )
    .await;
    assert_eq!(
        f.api("GET", "/me", a, Value::Null, 200).await,
        owner["user"]
    );
    let user = f
        .api(
            "PATCH",
            profile,
            a,
            json!({"username":new_name.to_uppercase(),"display_name":"  Azul  ","picture":picture,"picture_motion":square,"banner":banner,"banner_motion":wide}),
            200,
        )
        .await;
    assert_eq!(user["username"], new_name);
    assert_eq!(user["display_name"], "Azul");
    assert_eq!(user["id"], owner["user"]["id"]);
    let cover = format!("/pictures/{}", value(&user, "banner_id"));
    let avatar = format!("/pictures/{}", value(&user, "picture_id"));
    assert_eq!(f.api("GET", &avatar, a, Value::Null, 200).await, picture);
    f.api("GET", &avatar, b, Value::Null, 404).await;
    for path in [&cover, &avatar] {
        for suffix in ["/motion", "/preview"] {
            f.api("GET", &format!("{path}{suffix}"), b, Value::Null, 404)
                .await;
        }
    }
    assert_eq!(
        f.api("GET", &format!("{cover}/preview"), a, Value::Null, 200)
            .await,
        json!([banner, true])
    );
    assert_eq!(
        f.api("GET", &format!("{avatar}/motion"), a, Value::Null, 200)
            .await,
        square
    );
    f.api(
        "POST",
        "/auth/login",
        None,
        json!({"username":original,"password":PASSWORD}),
        401,
    )
    .await;
    let login = f
        .api(
            "POST",
            "/auth/login",
            None,
            json!({"username":new_name,"password":PASSWORD}),
            200,
        )
        .await;
    assert_eq!(login["user"], user);
    let directory = f
        .api(
            "GET",
            &format!("/directory/users?q={new_name}"),
            b,
            Value::Null,
            200,
        )
        .await;
    assert!(directory.get("picture_id").is_none());
    let community = f
        .api("POST", "/communities", a, json!({"name":"Initial"}), 201)
        .await;
    let root = format!("/communities/{}", value(&community, "id"));
    let edit = format!("{root}/identity");
    let settings = json!({"name":"Test club", "description":"Meet on Sundays", "picture":picture,"banner":banner,"banner_motion":wide});
    f.api("PATCH", &edit, b, settings.clone(), 404).await;
    let saved = f.api("PATCH", &edit, a, settings.clone(), 200).await;
    assert_eq!(saved["role"], "owner");
    assert_eq!(saved["description"], settings["description"]);
    let icon = format!("/pictures/{}", value(&saved, "picture_id"));
    f.api("GET", &icon, b, Value::Null, 404).await;
    let club_banner = format!("/pictures/{}", value(&saved, "banner_id"));
    f.api("GET", &format!("{club_banner}/motion"), b, Value::Null, 404)
        .await;
    f.api(
        "PUT",
        &format!("{root}/visibility"),
        a,
        json!({"is_public":true}),
        204,
    )
    .await;
    assert_eq!(f.api("GET", &icon, b, Value::Null, 200).await, picture);
    assert_eq!(
        f.api("GET", &format!("{club_banner}/motion"), b, Value::Null, 200)
            .await,
        wide
    );
    f.api("POST", &format!("{root}/join"), b, Value::Null, 204)
        .await;
    f.api("PATCH", &edit, b, settings, 403).await;
    assert_eq!(f.api("GET", &avatar, b, Value::Null, 200).await, picture);
    let peer = f
        .api(
            "GET",
            &format!("/users/{}/profile", value(&user, "id")),
            b,
            Value::Null,
            200,
        )
        .await;
    assert_eq!(peer["banner_id"], user["banner_id"]);
    assert_eq!(peer["picture_id"], user["picture_id"]);
    assert_eq!(
        f.api("GET", &format!("{cover}/motion"), b, Value::Null, 200)
            .await,
        wide
    );
    let renamed = f
        .api("PUT", &root, a, json!({"name":"Legacy rename"}), 200)
        .await;
    assert_eq!(renamed["picture_id"], saved["picture_id"]);
    let changed = f
        .api("PATCH", profile, a, json!({"display_name":""}), 200)
        .await;
    assert_eq!(changed["picture_id"], user["picture_id"]);
    assert!(changed.get("display_name").is_none());
    assert_eq!(changed["banner_id"], user["banner_id"]);
    f.api("PATCH", profile, a, json!({"picture":"","banner":""}), 200)
        .await;
    f.api(
        "PATCH",
        &edit,
        a,
        json!({"picture":"","description":"","banner":""}),
        200,
    )
    .await;
    for path in [avatar, icon, cover, club_banner] {
        f.api("GET", &format!("{path}/motion"), a, Value::Null, 404)
            .await;
        f.api("GET", &path, a, Value::Null, 404).await;
    }
}
