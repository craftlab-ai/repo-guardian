use guardian_core::Repository;
use guardian_poller::{GitHubPrClient, MergeMethod, SmartPoller};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

type RouteHandler =
    Arc<dyn Fn(&str, &str, &str) -> (u16, Vec<(String, String)>, String) + Send + Sync>;

async fn spawn_mock_http_server(handler: RouteHandler) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let h = handler.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16384];
                let Ok(n) = stream.read(&mut buf).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let mut lines = raw.lines();
                let req_line = lines.next().unwrap_or("");
                let mut parts = req_line.split_whitespace();
                let method = parts.next().unwrap_or("GET");
                let path = parts.next().unwrap_or("/");

                let (status, headers, body) = h(method, path, &raw);
                let reason = match status {
                    200 => "OK",
                    201 => "Created",
                    304 => "Not Modified",
                    404 => "Not Found",
                    _ => "Error",
                };

                let mut resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    body.len()
                );
                for (k, v) in headers {
                    resp.push_str(&format!("{k}: {v}\r\n"));
                }
                resp.push_str("\r\n");
                resp.push_str(&body);
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    format!("http://{addr}")
}

#[tokio::test]
async fn e2e_smart_poller_handles_200_then_304_etag_backoff() {
    let seen_etags: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen_etags.clone();

    let base = spawn_mock_http_server(Arc::new(move |_method, path, raw| {
        assert!(path.contains("/repos/acme/payments-api/actions/runs"));
        let if_none_match = raw
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("if-none-match:"))
            .and_then(|l| l.split_once(':'))
            .map(|(_, v)| v.trim().to_owned());

        if let Ok(mut guard) = seen_clone.try_lock() {
            guard.push(if_none_match.clone());
        }

        if if_none_match.as_deref() == Some("W/\"etag-1\"") {
            (
                304,
                vec![
                    ("ETag".into(), "W/\"etag-1\"".into()),
                    ("x-ratelimit-remaining".into(), "4999".into()),
                ],
                String::new(),
            )
        } else {
            let body = r#"{
                "workflow_runs": [
                    { "name": "CI Build", "head_branch": "main", "conclusion": "failure" },
                    { "name": "Lint", "head_branch": "main", "conclusion": "success" }
                ]
            }"#;
            (
                200,
                vec![
                    ("ETag".into(), "W/\"etag-1\"".into()),
                    ("x-ratelimit-remaining".into(), "4998".into()),
                ],
                body.into(),
            )
        }
    }))
    .await;

    let poller = SmartPoller::with_api_base(10, 120, base).unwrap();
    let mut repo = Repository {
        id: "r1".into(),
        provider: "github".into(),
        full_name: "acme/payments-api".into(),
        default_branch: "main".into(),
        etag: None,
        poll_interval_secs: 20,
        last_status_code: None,
        last_polled_at: None,
        require_review_before_merge: true,
    };

    // 1a chamada: 200 OK com 1 incidente de CI falhando (ignora o que deu success)
    let first = poller.poll_github_ci(&repo, Some("tok-test")).await.unwrap();
    assert_eq!(first.status_code, 200);
    assert!(!first.not_modified);
    assert_eq!(first.new_etag.as_deref(), Some("W/\"etag-1\""));
    assert_eq!(first.detected_incidents.len(), 1);
    assert_eq!(first.rate_limit_remaining, Some(4998));
    assert_eq!(first.next_interval_secs, 10);

    // 2a chamada com ETag salvo: deve receber 304 e aplicar backoff (10 -> 13)
    repo.etag = first.new_etag;
    repo.poll_interval_secs = first.next_interval_secs;
    let second = poller.poll_github_ci(&repo, Some("tok-test")).await.unwrap();
    assert_eq!(second.status_code, 304);
    assert!(second.not_modified);
    assert!(second.detected_incidents.is_empty());
    assert!(second.next_interval_secs > 10);
}

#[tokio::test]
async fn e2e_github_pr_client_full_lifecycle_open_check_merge_close() {
    let base = spawn_mock_http_server(Arc::new(|method, path, raw| {
        assert!(
            raw.contains("Authorization: Bearer secret-gh-token")
                || raw.contains("authorization: Bearer secret-gh-token")
        );

        match (method, path) {
            ("POST", "/repos/acme/app/pulls") => (
                201,
                vec![],
                r#"{"number": 42, "html_url": "https://github.com/acme/app/pull/42"}"#.into(),
            ),
            ("GET", "/repos/acme/app/pulls/42") => (
                200,
                vec![],
                r#"{"state":"open","mergeable":true,"mergeable_state":"clean","head":{"sha":"deadbeef"}}"#
                    .into(),
            ),
            ("GET", "/repos/acme/app/commits/deadbeef/check-runs") => (
                200,
                vec![],
                r#"{"check_runs":[{"status":"completed","conclusion":"success"}]}"#.into(),
            ),
            ("GET", "/repos/acme/app/commits/deadbeef/status") => (
                200,
                vec![],
                r#"{"state":"pending","total_count":0}"#.into(),
            ),
            ("PUT", "/repos/acme/app/pulls/42/merge") => {
                assert!(raw.contains("\"merge_method\":\"squash\""));
                (200, vec![], r#"{"merged":true}"#.into())
            }
            ("PATCH", "/repos/acme/app/pulls/42") => {
                assert!(raw.contains("\"state\":\"closed\""));
                (200, vec![], r#"{"state":"closed"}"#.into())
            }
            _ => (404, vec![], r#"{"message":"not found"}"#.into()),
        }
    }))
    .await;

    let client = GitHubPrClient::with_api_base(base).unwrap();

    let created = client
        .open_pull_request(
            "acme/app",
            "secret-gh-token",
            "fix/1042",
            "main",
            "fix(#1042): saturate backoff",
            "corpo do PR",
        )
        .await
        .unwrap();
    assert_eq!(created.number, 42);

    let health = client
        .check_pr_health("acme/app", "secret-gh-token", 42)
        .await
        .unwrap();
    assert_eq!(health.state, "open");
    assert_eq!(health.mergeable, Some(true));
    assert!(health.checks_green);

    client
        .merge_pull_request(
            "acme/app",
            "secret-gh-token",
            42,
            "fix(#1042)",
            MergeMethod::Squash,
        )
        .await
        .unwrap();

    client
        .close_pull_request("acme/app", "secret-gh-token", 42)
        .await
        .unwrap();
}
