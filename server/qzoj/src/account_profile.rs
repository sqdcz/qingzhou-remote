//! Account-scoped storage for the portable node profile.
use super::{authenticated, error, internal, Reply};
use qzoj_proto::profile::NodeProfile;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::json;

pub(super) const PATH: &str = "/account/profile";
pub(super) const MAX_REQUEST_BYTES: usize = qzoj_proto::profile::MAX_JSON_BYTES;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    base_revision: i64,
    profile: NodeProfile,
}

pub(super) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS qz_account_profiles (
            owner TEXT PRIMARY KEY REFERENCES qz_accounts(name) ON DELETE CASCADE,
            revision INTEGER NOT NULL CHECK(revision > 0), profile TEXT NOT NULL);",
    )
}

pub(super) fn route(
    conn: &mut Connection,
    method: &str,
    auth: &str,
    body: &[u8],
) -> Result<Reply, Reply> {
    let behavior = if method == "POST" {
        TransactionBehavior::Immediate
    } else {
        TransactionBehavior::Deferred
    };
    let tx = conn.transaction_with_behavior(behavior).map_err(internal)?;
    let session = authenticated(&tx, auth)?;
    session.require_sync()?;
    let current: Option<(i64, String)> = tx
        .query_row(
            "SELECT revision,profile FROM qz_account_profiles WHERE owner=?1",
            [&session.owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(internal)?;
    if method == "GET" {
        let Some((revision, profile)) = current else {
            return Ok((200, json!({"revision":0,"profile":null})));
        };
        let profile: NodeProfile = serde_json::from_str(&profile).map_err(internal)?;
        return Ok((200, json!({"revision":revision,"profile":profile})));
    }
    if body.len() > MAX_REQUEST_BYTES {
        return Err(error(400, "invalid_request"));
    }
    let update: Update = serde_json::from_slice(body).map_err(|_| error(400, "invalid_profile"))?;
    if update.base_revision < 0 {
        return Err(error(400, "invalid_request"));
    }
    let profile = update
        .profile
        .validated()
        .map_err(|_| error(400, "invalid_profile"))?;
    let revision = current.map_or(0, |(revision, _)| revision);
    if revision != update.base_revision {
        return Err((
            409,
            json!({"error":"revision_conflict","revision":revision}),
        ));
    }
    let next = revision
        .checked_add(1)
        .ok_or_else(|| internal("revision overflow"))?;
    tx.execute(
        "INSERT INTO qz_account_profiles(owner,revision,profile) VALUES(?1,?2,?3)
         ON CONFLICT(owner) DO UPDATE SET revision=excluded.revision,profile=excluded.profile",
        params![
            session.owner,
            next,
            serde_json::to_string(&profile).map_err(internal)?
        ],
    )
    .map_err(internal)?;
    tx.commit().map_err(internal)?;
    Ok((200, json!({"revision":next,"profile":profile})))
}
