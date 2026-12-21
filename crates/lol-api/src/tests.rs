use std::path::PathBuf;

use serde_json::json;

use crate::test_support::{start_mock, MockResponse};
use crate::{
    extract_game_mode, is_aram_mayhem, is_loopback_url, parse_champ_select_session,
    parse_champ_select_snapshot, parse_gameflow_session, FixtureGameStateSource, GameStateSource,
    LiveClientApiSource, LolApiError, LcuLockfile, ReadOnlyLcuSource,
};

const SAMPLE_ALLGAMEDATA: &str = r#"{
    "activePlayer": {
        "currentGold": 1500.0,
        "level": 11,
        "riotId": "HexTester#6886",
        "summonerName": "HexTester"
    },
    "allPlayers": [
        {"championName": "拉克丝", "isBot": false, "isDead": true, "riotId": "HexTester#6886", "summonerName": "HexTester", "team": "ORDER"},
        {"championName": "盖伦", "isBot": false, "riotId": "P2#0001", "summonerName": "P2", "team": "ORDER"},
        {"championName": "艾希", "isBot": false, "riotId": "P3#0001", "summonerName": "P3", "team": "ORDER"},
        {"championName": "布隆", "isBot": false, "riotId": "P4#0001", "summonerName": "P4", "team": "ORDER"},
        {"championName": "瑞兹", "isBot": false, "riotId": "P5#0001", "summonerName": "P5", "team": "ORDER"},
        {"championName": "赛恩", "isBot": false, "riotId": "E1#0001", "summonerName": "E1", "team": "CHAOS"},
        {"championName": "奥恩", "isBot": false, "riotId": "E2#0001", "summonerName": "E2", "team": "CHAOS"},
        {"championName": "蒙多医生", "isBot": false, "riotId": "E3#0001", "summonerName": "E3", "team": "CHAOS"},
        {"championName": "克格莫", "isBot": false, "riotId": "E4#0001", "summonerName": "E4", "team": "CHAOS"},
        {"championName": "璐璐", "isBot": false, "riotId": "E5#0001", "summonerName": "E5", "team": "CHAOS"}
    ],
    "events": {"Events": []},
    "gameData": {"gameMode": "ARAM", "gameTime": 420.5}
}"#;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/allgamedata_sample.json")
}

#[tokio::test]
async fn live_client_gets_allgamedata_and_parses_context() {
    let mock = start_mock(|request| {
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/liveclientdata/allgamedata");
        MockResponse::json(SAMPLE_ALLGAMEDATA)
    })
    .await;
    let source = LiveClientApiSource::with_base_url(mock.base_url.clone()).unwrap();
    let context = source.fetch_state().await.expect("fetch live state");
    assert_eq!(context.source, "live_client");
    assert_eq!(context.phase, "InProgress");
    assert_eq!(context.level, 11);
    assert!(context.is_dead);
    assert_eq!(context.hero.as_deref(), Some("拉克丝"));
    assert_eq!(
        context.enemies,
        vec!["赛恩", "奥恩", "蒙多医生", "克格莫", "璐璐"]
    );
    let requests = mock.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
}

#[tokio::test]
async fn live_client_reports_not_in_game_gracefully_when_connection_refused() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let source =
        LiveClientApiSource::with_base_url(format!("http://127.0.0.1:{port}")).unwrap();
    let error = source
        .fetch_state()
        .await
        .expect_err("connection refused should be graceful");
    assert!(matches!(error, LolApiError::NotInGame(_)), "unexpected: {error:?}");
    assert!(error.to_string().contains("未检测到进行中的对局"));
}

#[tokio::test]
async fn live_client_maps_404_to_not_in_game() {
    let mock = start_mock(|_| MockResponse::status(404, "not found")).await;
    let source = LiveClientApiSource::with_base_url(mock.base_url.clone()).unwrap();
    let error = source.fetch_state().await.expect_err("404 should be NotInGame");
    assert!(matches!(error, LolApiError::NotInGame(_)), "unexpected: {error:?}");
}

#[test]
fn loopback_detection_only_allows_local_hosts() {
    assert!(is_loopback_url("https://127.0.0.1:2999").unwrap());
    assert!(is_loopback_url("https://localhost:2999").unwrap());
    assert!(is_loopback_url("https://[::1]:2999").unwrap());
    assert!(!is_loopback_url("https://192.168.1.10:2999").unwrap());
    assert!(!is_loopback_url("https://example.com").unwrap());
    assert!(is_loopback_url("not a url").is_err());
}

#[test]
fn lockfile_parse_validates_fields() {
    let lockfile =
        LcuLockfile::parse("LeagueClient:12345:54321:secret-token:https\n").unwrap();
    assert_eq!(lockfile.process_name, "LeagueClient");
    assert_eq!(lockfile.pid, 12345);
    assert_eq!(lockfile.port, 54321);
    assert_eq!(lockfile.password, "secret-token");
    assert_eq!(lockfile.base_url(), "https://127.0.0.1:54321");
    assert!(LcuLockfile::parse("LeagueClient:bad").is_err());
    assert!(LcuLockfile::parse("LeagueClient:1:2::https").is_err());
    assert!(LcuLockfile::parse("LeagueClient:1:2:p:ftp").is_err());
}

fn parse_basic_auth(header: Option<&String>) -> Option<String> {
    let raw = header?;
    let encoded = raw.strip_prefix("Basic ")?;
    use base64::Engine as _;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()?;
    String::from_utf8(decoded).ok()
}

#[tokio::test]
async fn lcu_reads_champ_select_using_only_get_and_lockfile_auth() {
    let mock = start_mock(|request| {
        assert_eq!(request.method, "GET", "LCU 只允许 GET 请求");
        assert_eq!(
            parse_basic_auth(request.headers.get("authorization")).as_deref(),
            Some("riot:secret-token")
        );
        match request.path.as_str() {
            "/lol-gameflow/v1/gameflow-phase" => {
                MockResponse::json(serde_json::to_string("ChampSelect").unwrap())
            }
            "/lol-champ-select/v1/session" => MockResponse::json(
                json!({
                    "localPlayerCellId": 1,
                    "myTeam": [
                        {"cellId": 0, "championId": 14, "summonerId": 100},
                        {"cellId": 1, "championId": 99, "summonerId": 101},
                        {"cellId": 2, "championId": 0, "summonerId": 102}
                    ],
                    "theirTeam": [
                        {"cellId": 3, "championId": 516},
                        {"cellId": 4, "championId": 0}
                    ]
                })
                .to_string(),
            ),
            other => MockResponse::status(404, format!("unexpected path {other}")),
        }
    })
    .await;

    let dir = std::env::temp_dir().join(format!(
        "hexhelper-lcu-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let lockfile_path = dir.join("lockfile");
    let port = mock.base_url.rsplit(':').next().unwrap();
    std::fs::write(
        &lockfile_path,
        format!("LeagueClient:4242:{port}:secret-token:http"),
    )
    .unwrap();

    let source = ReadOnlyLcuSource::new(&lockfile_path).with_lockfile_only();
    let context = source.fetch_state().await.expect("fetch lcu state");
    assert_eq!(context.source, "lcu");
    assert_eq!(context.phase, "ChampSelect");
    assert_eq!(context.hero.as_deref(), Some("99"));
    assert_eq!(context.enemies, vec!["516"]);

    let requests = mock.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| request.method == "GET"));
    drop(requests);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn lcu_reports_missing_lockfile_and_idle_phase_gracefully() {
    let missing = std::env::temp_dir().join(format!(
        "hexhelper-missing-lockfile-{}/lockfile",
        std::process::id()
    ));
    let source = ReadOnlyLcuSource::new(&missing).with_lockfile_only();
    let error = source.fetch_state().await.expect_err("missing lockfile");
    assert!(matches!(error, LolApiError::LcuUnavailable(_)), "unexpected: {error:?}");
    assert!(error.to_string().contains("未找到 LCU lockfile"));

    let mock = start_mock(|request| {
        assert_eq!(request.path, "/lol-gameflow/v1/gameflow-phase");
        MockResponse::json(serde_json::to_string("Lobby").unwrap())
    })
    .await;
    let dir = std::env::temp_dir().join(format!(
        "hexhelper-lobby-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let lockfile_path = dir.join("lockfile");
    let port = mock.base_url.rsplit(':').next().unwrap();
    std::fs::write(
        &lockfile_path,
        format!("LeagueClient:4242:{port}:secret-token:http"),
    )
    .unwrap();
    let source = ReadOnlyLcuSource::new(&lockfile_path).with_lockfile_only();
    let error = source.fetch_state().await.expect_err("idle phase");
    assert!(matches!(error, LolApiError::NotInGame(_)), "unexpected: {error:?}");
    assert!(error.to_string().contains("Lobby"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn lcu_reads_loading_phase_lineup_from_gameflow_session() {
    let mock = start_mock(|request| {
        assert_eq!(request.method, "GET");
        match request.path.as_str() {
            "/lol-gameflow/v1/gameflow-phase" => {
                MockResponse::json(serde_json::to_string("GameStart").unwrap())
            }
            "/lol-gameflow/v1/session" => MockResponse::json(
                json!({
                    "gameData": {
                        "teamOne": [
                            {"summonerId": 501, "championId": 99},
                            {"summonerId": 502, "championId": 14}
                        ],
                        "teamTwo": [
                            {"summonerId": 601, "championId": 516},
                            {"summonerId": 602, "championId": 36}
                        ]
                    }
                })
                .to_string(),
            ),
            "/lol-summoner/v1/current-summoner" => {
                MockResponse::json(json!({"summonerId": 501, "displayName": "HexTester"}).to_string())
            }
            other => MockResponse::status(404, format!("unexpected path {other}")),
        }
    })
    .await;
    let dir = std::env::temp_dir().join(format!(
        "hexhelper-gamestart-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let lockfile_path = dir.join("lockfile");
    let port = mock.base_url.rsplit(':').next().unwrap();
    std::fs::write(
        &lockfile_path,
        format!("LeagueClient:4242:{port}:secret-token:http"),
    )
    .unwrap();
    let source = ReadOnlyLcuSource::new(&lockfile_path).with_lockfile_only();
    let context = source.fetch_state().await.expect("fetch loading state");
    assert_eq!(context.phase, "GameStart");
    assert_eq!(context.hero.as_deref(), Some("99"));
    assert_eq!(context.enemies, vec!["516", "36"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parse_champ_select_session_ignores_unpicked_champions() {
    let session = json!({
        "localPlayerCellId": 2,
        "myTeam": [{"cellId": 2, "championId": 0}],
        "theirTeam": [{"championId": 0}, {"championId": 117}]
    });
    let context = parse_champ_select_session(&session, "ChampSelect");
    assert_eq!(context.hero, None);
    assert_eq!(context.enemies, vec!["117"]);
}

#[test]
fn parse_gameflow_session_without_current_summoner_is_empty_but_valid() {
    let session = json!({
        "gameData": {
            "teamOne": [{"summonerId": 1, "championId": 99}],
            "teamTwo": [{"summonerId": 2, "championId": 14}]
        }
    });
    let context = parse_gameflow_session(&session, None, "GameStart");
    assert_eq!(context.hero, None);
    assert!(context.enemies.is_empty());
}

#[tokio::test]
async fn fixture_source_loads_standard_sample_offline() {
    let source = FixtureGameStateSource::new(fixture_path());
    let context = source.fetch_state().await.expect("load fixture");
    assert_eq!(context.source, "fixture");
    assert_eq!(context.phase, "InProgress");
    assert_eq!(context.level, 11);
    assert_eq!(context.hero.as_deref(), Some("拉克丝"));
    assert_eq!(
        context.enemies,
        vec!["赛恩", "奥恩", "蒙多医生", "克格莫", "璐璐"]
    );
}

#[test]
fn parse_champ_select_snapshot_extracts_queue_teams_and_bench() {
    let session = json!({
        "queueId": 2400,
        "localPlayerCellId": 2,
        "myTeam": [
            {"cellId": 1, "championId": 14},
            {"cellId": 2, "championId": 157},
            {"cellId": 3, "championId": 0}
        ],
        "benchChampions": [
            {"championId": 10, "isPriority": true},
            {"championId": 0},
            {"championId": 22},
            {"championId": 10},
            "33"
        ],
        "theirTeam": [
            {"championId": 516},
            {"championId": 0},
            {"championId": 36}
        ]
    });
    let snapshot = parse_champ_select_snapshot(&session);
    assert_eq!(snapshot.queue_id, 2400);
    assert_eq!(snapshot.local_champion_id.as_deref(), Some("157"));
    assert_eq!(snapshot.my_team, vec!["14", "157"]);
    assert_eq!(snapshot.bench_champions, vec!["10", "22", "33"]);
    assert_eq!(snapshot.their_team, vec!["516", "36"]);
    let json = serde_json::to_string(&snapshot).unwrap();
    assert!(!json.contains("reroll"));
    assert!(!json.contains("dice"));
}

#[test]
fn parse_champ_select_snapshot_defaults_missing_fields() {
    let snapshot = parse_champ_select_snapshot(&json!({}));
    assert_eq!(snapshot.queue_id, 0);
    assert_eq!(snapshot.local_champion_id, None);
    assert!(snapshot.my_team.is_empty());
    assert!(snapshot.bench_champions.is_empty());
    assert!(snapshot.their_team.is_empty());

    let string_queue = parse_champ_select_snapshot(&json!({
        "queueId": "2400",
        "localPlayerCellId": 0,
        "myTeam": [{"cellId": 0, "championId": "99"}]
    }));
    assert_eq!(string_queue.queue_id, 2400);
    assert_eq!(string_queue.local_champion_id.as_deref(), Some("99"));
}

#[test]
fn is_aram_mayhem_matches_queue_2400_or_kiwi_mode() {
    assert!(is_aram_mayhem(2400, ""));
    assert!(is_aram_mayhem(2400, "CLASSIC"));
    assert!(is_aram_mayhem(0, "KIWI"));
    assert!(is_aram_mayhem(450, " kiwi "));
    assert!(!is_aram_mayhem(450, "ARAM"));
    assert!(!is_aram_mayhem(0, ""));
}

#[test]
fn extracts_game_mode_from_session_variants() {
    assert_eq!(extract_game_mode(&json!({"gameMode": "KIWI"})), "KIWI");
    assert_eq!(
        extract_game_mode(&json!({"gameData": {"gameMode": "KIWI"}})),
        "KIWI"
    );
    assert_eq!(
        extract_game_mode(&json!({"gameData": {"queue": {"gameMode": "KIWI"}}})),
        "KIWI"
    );
    assert_eq!(extract_game_mode(&json!({"gameData": {}})), "");
    assert_eq!(extract_game_mode(&json!({})), "");
}

#[tokio::test]
async fn lcu_reads_champ_select_snapshot_with_get_only() {
    let mock = start_mock(|request| {
        assert_eq!(request.method, "GET", "LCU 只允许 GET 请求");
        assert_eq!(
            parse_basic_auth(request.headers.get("authorization")).as_deref(),
            Some("riot:secret-token")
        );
        match request.path.as_str() {
            "/lol-champ-select/v1/session" => MockResponse::json(
                json!({
                    "queueId": 2400,
                    "localPlayerCellId": 0,
                    "myTeam": [{"cellId": 0, "championId": 157}],
                    "benchChampions": [{"championId": 10}, {"championId": 22}],
                    "theirTeam": [{"championId": 516}]
                })
                .to_string(),
            ),
            other => MockResponse::status(404, format!("unexpected path {other}")),
        }
    })
    .await;
    let dir = std::env::temp_dir().join(format!(
        "hexhelper-lcu-snapshot-test-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let lockfile_path = dir.join("lockfile");
    let port = mock.base_url.rsplit(':').next().unwrap();
    std::fs::write(
        &lockfile_path,
        format!("LeagueClient:4242:{port}:secret-token:http"),
    )
    .unwrap();

    let source = ReadOnlyLcuSource::new(&lockfile_path).with_lockfile_only();
    let snapshot = source
        .get_champ_select_snapshot()
        .await
        .expect("fetch snapshot");
    assert_eq!(snapshot.queue_id, 2400);
    assert_eq!(snapshot.local_champion_id.as_deref(), Some("157"));
    assert_eq!(snapshot.my_team, vec!["157"]);
    assert_eq!(snapshot.bench_champions, vec!["10", "22"]);
    assert_eq!(snapshot.their_team, vec!["516"]);

    let requests = mock.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests.iter().all(|request| request.method == "GET"));
    assert!(requests.iter().all(|request| request.body.is_empty()));
    drop(requests);
    let _ = std::fs::remove_dir_all(&dir);
}
