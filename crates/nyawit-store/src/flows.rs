use nyawit_core::domain::flow::Flow;
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::error::DbError;
use crate::rows::{decode, readable};

/// A collection's flows, oldest first.
pub(crate) fn in_collection(conn: &Connection, collection_id: &str) -> Result<Vec<Flow>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT data, id FROM flows WHERE collection_id=?1 ORDER BY created_at ASC, rowid ASC",
    )?;
    let rows = stmt.query_map(params![collection_id], flow_row)?;
    Ok(rows.filter_map(|row| readable(row, "flow")).collect())
}

/// Every flow, oldest first.
pub(crate) fn all(conn: &Connection) -> Result<Vec<Flow>, DbError> {
    let mut stmt = conn.prepare("SELECT data, id FROM flows ORDER BY created_at ASC, rowid ASC")?;
    let rows = stmt.query_map([], flow_row)?;
    Ok(rows.filter_map(|row| readable(row, "flow")).collect())
}

/// The flow with `id`, or `None` when there is none or its row doesn't decode.
pub(crate) fn get(conn: &Connection, id: &str) -> Result<Option<Flow>, DbError> {
    let row = conn
        .query_row(
            "SELECT data, id FROM flows WHERE id=?1",
            params![id],
            flow_row,
        )
        .optional()?;
    Ok(row.flatten())
}

fn flow_row(r: &Row<'_>) -> rusqlite::Result<Option<Flow>> {
    let id: String = r.get(1)?;
    Ok(decode::<Flow>(r.get_ref(0)?.as_str()?, "flow", &id))
}

/// Inserts `flow`, or replaces the flow with its id.
pub(crate) fn upsert(conn: &Connection, flow: &Flow) -> Result<(), DbError> {
    let data = serde_json::to_string(flow)?;
    conn.execute(
        "INSERT OR REPLACE INTO flows (id, collection_id, created_at, data) \
         VALUES (?1, ?2, ?3, ?4)",
        params![flow.id, flow.collection_id, flow.created_at, data],
    )?;
    Ok(())
}

pub(crate) fn delete(conn: &Connection, id: &str) -> Result<(), DbError> {
    conn.execute("DELETE FROM flows WHERE id=?1", params![id])?;
    Ok(())
}

pub(crate) fn delete_in_collection(conn: &Connection, collection_id: &str) -> Result<(), DbError> {
    conn.execute(
        "DELETE FROM flows WHERE collection_id=?1",
        params![collection_id],
    )?;
    Ok(())
}
