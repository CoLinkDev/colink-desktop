use super::*;
use crate::{models::{SavedLoginCredentials, TrustedPeerKeyRecord}, network::http::HttpClient, store::db::Database};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn auth_server(auth_path: &str, fail_at: Option<usize>) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let paths = [format!("POST {auth_path} "), "GET /api/v1/me ".into(), "POST /api/v1/devices ".into(), "GET /api/v1/devices ".into()];
    let responses = [
        serde_json::json!({"userId":"new-user","token":"test-token","refreshToken":"test-refresh","expiresIn":3600}),
        serde_json::json!({"userId":"new-user","username":"alice"}),
        serde_json::json!({"deviceId":"new-device"}),
        serde_json::json!({"devices":[]}),
    ];
    let task = tokio::spawn(async move {
        for index in 0..=fail_at.unwrap_or(3) {
            let (mut socket, _) = timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
            let mut request = Vec::new();
            loop {
                let mut buffer = [0u8; 4096];
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if request.windows(4).any(|part| part == b"\r\n\r\n") { break; }
            }
            let request = String::from_utf8_lossy(&request);
            assert!(request.starts_with(&paths[index]), "unexpected authentication step");
            let body = if fail_at == Some(index) {
                serde_json::json!({"code": if index == 2 {2001} else {1010}, "message":"test failure"})
            } else {
                serde_json::json!({"code":0,"message":"ok","data":responses[index]})
            }.to_string();
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (address, task)
}

fn fixture() -> (tempfile::TempDir, Database, AppSettings) {
    let root = tempfile::tempdir().unwrap();
    let database = Database::new(root.path().join("colink.db"));
    database.initialize().unwrap();
    let mut settings = AppSettings::new(root.path().to_string_lossy().into());
    settings.server_url = "http://127.0.0.1:1".into();
    database.save_settings(&settings).unwrap();
    (root, database, settings)
}

fn old_session() -> SessionRecord {
    SessionRecord { user_id: "old-user".into(), username: "old".into(), access_token: "old-token".into(), refresh_token: "old-refresh".into(), access_token_expires_at: i64::MAX, access_token_refresh_at: i64::MAX }
}

#[tokio::test]
async fn login_and_register_failures_at_every_network_step_preserve_settings_and_credentials() {
    for path in [AUTH_LOGIN_PATH, AUTH_REGISTER_PATH] {
        for fail_at in 0..4 {
            let (_root, database, settings) = fixture();
            let (target, server) = auth_server(path, Some(fail_at)).await;
            let saved = SavedLoginCredentials { identifier: "saved-account".into(), password: Some("saved-password".into()), remember_password: true };
            for url in [&settings.server_url, &target] { database.save_saved_login(url, &saved).unwrap(); }
            let payload = serde_json::json!({"identifier":"alice","email":"alice@example.test","username":"alice","password":"password"});
            let result = prepare_authentication(&database, &HttpClient::new().unwrap(), &target, path, &payload).await;
            assert!(result.is_err());
            if fail_at == 2 { assert!(matches!(result, Err(AppError::Protocol { code: 2001, .. }))); }
            server.await.unwrap();
            assert_eq!(database.load_settings().unwrap().unwrap().server_url, settings.server_url);
            assert!(database.load_session().unwrap().is_none());
            for url in [&settings.server_url, &target] {
                let actual = database.get_saved_login(url).unwrap().unwrap();
                assert_eq!(actual.identifier, saved.identifier);
                assert_eq!(actual.password, saved.password);
            }
            assert!(database.load_device_identity().unwrap().is_none_or(|identity| identity.user_id.is_none()));
        }
    }
}

#[tokio::test]
async fn authentication_preparation_uses_target_for_all_requests_without_early_persistence() {
    let (_root, database, settings) = fixture();
    let (target, server) = auth_server(AUTH_LOGIN_PATH, None).await;
    let payload = LoginPayload { server_url: target.clone(), identifier: "alice".into(), password: "password".into() };
    let (next, session, identity, devices) = prepare_authentication(&database, &HttpClient::new().unwrap(), &target, AUTH_LOGIN_PATH, &payload).await.unwrap();
    server.await.unwrap();
    assert_eq!(next.server_url, target);
    assert_eq!(session.user_id, "new-user");
    assert_eq!(identity.device_id, "new-device");
    assert!(devices.is_empty());
    assert_eq!(database.load_settings().unwrap().unwrap().server_url, settings.server_url);
    assert!(database.load_session().unwrap().is_none());
    assert!(serde_json::to_value(payload).unwrap().get("serverUrl").is_none());
}

#[test]
fn switching_server_stops_cloud_releases_scope_and_clears_auth_records_before_save() {
    let (_root, database, settings) = fixture();
    database.save_session(&old_session()).unwrap();
    let identity = local_device_identity(&database).unwrap();
    database.save_cached_devices(&[local_device_info(&identity)]).unwrap();
    for (device_id, lan) in [("cloud-only", false), ("paired", true)] {
        database.upsert_trusted_peer_key(TrustedPeerKeyRecord { device_id: device_id.into(), name: device_id.into(), public_key: "key".into(), key_updated_at: 1, trusted_by_cloud: true, trusted_by_lan: lan }).unwrap();
    }
    let mut target = settings.clone();
    assert!(!server_change_requires_logout(&database, &settings, &target).unwrap());
    target.server_url = "https://new.example".into();
    assert!(server_change_requires_logout(&database, &settings, &target).unwrap());
    let stopped = std::cell::Cell::new(false);
    let released = std::cell::Cell::new(false);
    clear_auth_records(&database, || stopped.set(true), || {
        assert!(stopped.get());
        assert!(database.load_session()?.is_some());
        assert_eq!(database.load_settings()?.unwrap().server_url, settings.server_url);
        released.set(true);
        Ok(())
    }).unwrap();
    assert!(stopped.get() && released.get());
    assert!(database.load_session().unwrap().is_none());
    assert!(database.load_cached_devices().unwrap().is_empty());
    let connection = database.open().unwrap();
    let cloud: i64 = connection.query_row("SELECT count(*) FROM trusted_peer_keys WHERE trusted_by_cloud != 0", [], |row| row.get(0)).unwrap();
    let lan: i64 = connection.query_row("SELECT count(*) FROM trusted_peer_keys WHERE trusted_by_lan = 1", [], |row| row.get(0)).unwrap();
    assert_eq!(cloud, 0);
    assert_eq!(lan, 1);
    database.save_settings(&target).unwrap();
    assert!(!server_change_requires_logout(&database, &settings, &target).unwrap());
}
