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
    parse_champ_select_session, parse_gameflow_session, LcuLockfile, ReadOnlyLcuSource,
    DEFAULT_LOCKFILE_PATH,
};
pub use model::{
    parse_allgamedata, GameStateSource, LiveMatchContext, LolApiError,
};
