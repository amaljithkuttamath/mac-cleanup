//! Bounded inspection history; execution and recovery records are never prunable.
use crate::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryCursor {
    version: u8,
    store: String,
    max_seq: i64,
    before_seq: i64,
}
impl Store {
    /// Newest-first summaries, excluding inserts after the first page's snapshot.
    /// Pruning can remove rows from an active snapshot but cannot shift its cursor.
    pub fn list_scans(
        &self,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<(Vec<ScanSummary>, Option<String>)> {
        if !(1..=1000).contains(&limit) {
            return Err(ApiError::invalid("limit must be 1..=1000"));
        }
        let parsed = cursor
            .map(|text| {
                if text.is_empty() || text.len() > 1024 {
                    return Err(ApiError::invalid("Invalid scan-history cursor length"));
                }
                let bytes = URL_SAFE_NO_PAD
                    .decode(text)
                    .map_err(|_| ApiError::invalid("Invalid scan-history cursor encoding"))?;
                serde_json::from_slice::<HistoryCursor>(&bytes)
                    .map_err(|_| ApiError::invalid("Invalid scan-history cursor"))
            })
            .transpose()?;
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        let high_water: i64 = tx
            .query_row(
                "SELECT COALESCE((SELECT seq FROM sqlite_sequence WHERE name='scans'),0)",
                [],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        let (max_seq, before_seq) = if let Some(cursor) = parsed {
            if cursor.version != 1
                || cursor.store != self.history_identity
                || cursor.max_seq <= 0
                || cursor.max_seq > high_water
                || cursor.before_seq <= 0
                || cursor.before_seq > cursor.max_seq
            {
                return Err(ApiError::invalid(
                    "Scan-history cursor belongs to another store or has invalid snapshot bounds",
                ));
            }
            (cursor.max_seq, Some(cursor.before_seq))
        } else {
            let snapshot: i64 = tx
                .query_row("SELECT COALESCE(MAX(seq),0) FROM scans", [], |r| r.get(0))
                .map_err(db_error)?;
            (snapshot, None)
        };
        let rows = {
            let mut statement=tx.prepare("SELECT seq,summary FROM scans WHERE seq<=?1 AND (?2 IS NULL OR seq<?2) ORDER BY seq DESC LIMIT ?3").map_err(db_error)?;
            statement
                .query_map(params![max_seq, before_seq, (limit + 1) as i64], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(db_error)?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(db_error)?
        };
        let has_more = rows.len() > limit;
        let mut items = Vec::with_capacity(rows.len().min(limit));
        let mut last_seq = None;
        for (seq, summary) in rows.into_iter().take(limit) {
            items.push(serde_json::from_str(&summary).map_err(corrupt)?);
            last_seq = Some(seq);
        }
        let next = if has_more {
            Some(
                URL_SAFE_NO_PAD.encode(
                    serde_json::to_vec(&HistoryCursor {
                        version: 1,
                        store: self.history_identity.clone(),
                        max_seq,
                        before_seq: last_seq.expect("nonempty page"),
                    })
                    .map_err(corrupt)?,
                ),
            )
        } else {
            None
        };
        tx.commit().map_err(db_error)?;
        Ok((items, next))
    }

    /// Delete only the exact selected inspection records. All selections are
    /// validated before any DELETE; the same transaction excludes concurrent edits.
    pub fn prune_history(
        &self,
        scan_ids: &[String],
        resource_ids: &[(String, String)],
    ) -> Result<Value> {
        let count = scan_ids.len().saturating_add(resource_ids.len());
        if !(1..=1000).contains(&count) {
            return Err(ApiError::invalid(
                "Select between 1 and 1000 inspection history records",
            ));
        }
        let valid_id =
            |id: &str| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control);
        let mut selected_scans = HashSet::new();
        let mut selected_resources = HashSet::new();
        for id in scan_ids {
            if !valid_id(id) || !selected_scans.insert(id) {
                return Err(ApiError::invalid(
                    "Scan IDs must be nonempty, bounded and unique",
                ));
            }
        }
        for (kind, id) in resource_ids {
            if !["duplicates", "security", "diagnostics"].contains(&kind.as_str()) {
                return Err(ApiError::new(
                    "PROTECTED_RESOURCE",
                    "Only duplicates, security, and diagnostics inspection results may be pruned",
                    4,
                ));
            }
            if !valid_id(id) || !selected_resources.insert((kind, id)) {
                return Err(ApiError::invalid(
                    "Inspection resource IDs must be nonempty, bounded and unique within each kind",
                ));
            }
        }
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(db_error)?;
        for id in scan_ids {
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM scans WHERE id=?1)",
                    [id],
                    |r| r.get(0),
                )
                .map_err(db_error)?;
            if !exists {
                return Err(ApiError::new(
                    "NOT_FOUND",
                    format!("Selected scan {id} does not exist"),
                    2,
                ));
            }
        }
        for (kind, id) in resource_ids {
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM resources WHERE kind=?1 AND id=?2)",
                    params![kind, id],
                    |r| r.get(0),
                )
                .map_err(db_error)?;
            if !exists {
                return Err(ApiError::new(
                    "NOT_FOUND",
                    format!("Selected {kind} result {id} does not exist"),
                    2,
                ));
            }
        }
        let mut deleted_candidates = 0;
        for id in scan_ids {
            deleted_candidates += tx
                .execute("DELETE FROM candidates WHERE scan_id=?1", [id])
                .map_err(db_error)?;
            tx.execute("DELETE FROM scans WHERE id=?1", [id])
                .map_err(db_error)?;
        }
        for (kind, id) in resource_ids {
            tx.execute(
                "DELETE FROM resources WHERE kind=?1 AND id=?2",
                params![kind, id],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        Ok(
            json!({"deleted_scans":scan_ids.len(),"deleted_candidates":deleted_candidates,"deleted_resources":resource_ids.len(),"scan_ids":scan_ids,"resources":resource_ids.iter().map(|(kind,id)|json!({"kind":kind,"id":id})).collect::<Vec<_>>(),"scope":"inspection_history_only"}),
        )
    }
}
