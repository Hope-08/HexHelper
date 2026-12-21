pub mod fixture;
pub mod live;
pub mod lcu;
pub mod model;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub use fixture::FixtureGameStateSource;
pub use live::{is_loopback_url, LiveClientApiSource, LIVE_CLIENT_BASE_URL};
pub use lcu::{
    discover_lcu_credentials_from_log_dir, discover_lcu_credentials_from_process,
    latest_lcu_ux_log, parse_champ_select_session, parse_champ_select_snapshot,
    parse_gameflow_session, parse_lcu_command_line, parse_lcu_log, LcuCredentials, LcuLockfile,
    ReadOnlyLcuSource, DEFAULT_LOCKFILE_PATH,
};
pub use model::{
    extract_game_mode, is_aram_mayhem, parse_allgamedata, ChampSelectSnapshot, GameStateSource,
    LiveMatchContext, LolApiError,
};
