//! Ports `ClaimControllerTest.kt`.
use super::*;

async fn claim(server: &Server, email: &str, password: &str) -> Answer {
    let headers = [("X-Komga-Email", email), ("X-Komga-Password", password)];
    server.send(request(Method::POST, "/api/v1/claim", &headers, "")).await
}

#[tokio::test]
async fn given_unclaimed_server_when_claiming_with_invalid_email_address_then_returns_bad_request() {
    let server = Server::new(&[]).await;
    for (email, password, field) in [
        ("user", "password", "claimServer.email"),
        ("user@domain", "password", "claimServer.email"),
        ("user@example.org", " ", "claimServer.password"),
    ] {
        let answer = claim(&server, email, password).await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json()["violations"][0]["fieldName"], field);
    }
    let answer = server.send(request(Method::POST, "/api/v1/claim", &[], "")).await;
    assert_eq!(
        answer.json()["message"],
        "Required header 'X-Komga-Email' is not present."
    );
    assert_eq!(server.get("/api/v1/claim", &[]).await.body, r#"{"isClaimed":false}"#);
}

#[tokio::test]
async fn given_unclaimed_server_when_concurrently_claiming_then_only_one_succeeds() {
    let server = std::sync::Arc::new(Server::new(&[]).await);
    let requests: Vec<_> = (0..10)
        .map(|i| {
            let server = server.clone();
            tokio::spawn(async move { claim(&server, &format!("admin{i}@example.com"), PASSWORD).await })
        })
        .collect();
    let mut claimed = vec![];
    for request in requests {
        let answer = request.await.unwrap();
        match answer.status.as_u16() {
            200 => claimed.push(answer),
            status => assert_eq!(status, 400),
        }
    }
    let [answer] = &claimed[..] else {
        panic!("{} claims", claimed.len());
    };
    let roles = answer.json()["roles"].clone();
    let all = [
        "ADMIN",
        "FILE_DOWNLOAD",
        "KOBO_SYNC",
        "KOREADER_SYNC",
        "PAGE_STREAMING",
        "USER",
    ];
    assert_eq!(roles, serde_json::json!(all));
    assert_eq!(server.state.user_lifecycle.count_users().await.unwrap(), 1);
    assert_eq!(server.get("/api/v1/claim", &[]).await.body, r#"{"isClaimed":true}"#);
}
