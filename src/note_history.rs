use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tokio_postgres::Client;

use crate::{
    cleanser, commit_manager, contribution_manager,
    structs::{
        CommitAuditEntry, CommitHistoryData, CommitHistoryEvent, CommitHistoryNote,
        CommitHistorySummary, NoteHistoryEvent, NoteHistoryGroup, NoteId, SnapshotField,
    },
    Return,
};

use crate::Error::NoteNotFound;
use crate::NoteNotFoundContext;

pub const MAX_COMMIT_HISTORY_EVENTS: i64 = 1000;
pub const MAX_COMMIT_AUDIT_ENTRIES: i64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventType {
    NoteCreated,
    FieldAdded,
    FieldUpdated,
    FieldRemoved,
    TagAdded,
    TagRemoved,
    TagHidden,
    TagUnhidden,
    NoteMoved,
    NoteDeleted,
    NoteDenied,
    CommitApprovedEffect,
    CommitDeniedEffect,
    SuggestionDenied,
    FieldChangeDenied,
    TagChangeDenied,
    SuggestionFieldEdited,
    SuggestionFieldAdded,
    SuggestionFieldReverted,
    SuggestionTagAdded,
}

impl EventType {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NoteCreated => "note_created",
            Self::FieldAdded => "field_added",
            Self::FieldUpdated => "field_updated",
            Self::FieldRemoved => "field_removed",
            Self::TagAdded => "tag_added",
            Self::TagRemoved => "tag_removed",
            Self::TagHidden => "tag_hidden",
            Self::TagUnhidden => "tag_unhidden",
            Self::NoteMoved => "note_moved",
            Self::NoteDeleted => "note_deleted",
            Self::NoteDenied => "note_denied",
            Self::CommitApprovedEffect => "commit_approved_effect",
            Self::CommitDeniedEffect => "commit_denied_effect",
            Self::SuggestionDenied => "suggestion_denied",
            Self::FieldChangeDenied => "field_change_denied",
            Self::TagChangeDenied => "tag_change_denied",
            Self::SuggestionFieldEdited => "suggestion_field_edited",
            Self::SuggestionFieldAdded => "suggestion_field_added",
            Self::SuggestionFieldReverted => "suggestion_field_reverted",
            Self::SuggestionTagAdded => "suggestion_tag_added",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitEventType {
    CommitApproved,
    CommitDenied,
    NotesApproved,
    NotesDenied,
    ItemApproved,
    ItemDenied,
    SuggestionEdited,
}

impl CommitEventType {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::CommitApproved => "commit_approved",
            Self::CommitDenied => "commit_denied",
            Self::NotesApproved => "notes_approved",
            Self::NotesDenied => "notes_denied",
            Self::ItemApproved => "item_approved",
            Self::ItemDenied => "item_denied",
            Self::SuggestionEdited => "suggestion_edited",
        }
    }
}

pub struct CommitEventInput<'a> {
    pub commit_id: i32,
    pub deck_id: i64,
    pub actor_user_id: Option<i32>,
    pub event_type: CommitEventType,
    pub reason: Option<&'a str>,
    pub silent: bool,
    pub affected_notes: i32,
    pub metadata: Option<&'a JsonValue>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DenialContext<'a> {
    pub reason: Option<&'a str>,
    pub silent: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct HistoryViewer {
    pub user_id: i32,
    pub is_maintainer: bool,
}

#[must_use]
pub fn sanitize_denial_reason(raw: Option<&str>) -> Option<String> {
    raw.map(ammonia::clean)
        .map(|r| r.trim().chars().take(2000).collect::<String>())
        .filter(|r| !r.is_empty())
}

#[must_use]
pub fn build_denial_metadata_json(denial: Option<&DenialContext<'_>>) -> Option<JsonValue> {
    let d = denial?;
    let mut map = serde_json::Map::new();
    if let Some(reason) = d.reason.filter(|r| !r.trim().is_empty()) {
        map.insert("reason".to_string(), JsonValue::String(reason.to_string()));
    }
    if d.silent {
        map.insert("silent".to_string(), JsonValue::Bool(true));
    }
    if map.is_empty() {
        None
    } else {
        Some(JsonValue::Object(map))
    }
}

#[must_use]
pub fn build_commit_denied_effect_json(denial: Option<&DenialContext<'_>>) -> JsonValue {
    let mut map = serde_json::Map::new();
    map.insert(
        "commit_state".to_string(),
        JsonValue::String("denied".to_string()),
    );
    if let Some(d) = denial {
        if let Some(reason) = d.reason.filter(|r| !r.trim().is_empty()) {
            map.insert("reason".to_string(), JsonValue::String(reason.to_string()));
        }
        if d.silent {
            map.insert("silent".to_string(), JsonValue::Bool(true));
        }
    }
    JsonValue::Object(map)
}

#[must_use]
pub fn normalize_event_type(
    event_type: &str,
    old_value: Option<&JsonValue>,
    new_value: Option<&JsonValue>,
) -> String {
    let flag = |v: Option<&JsonValue>, key: &str| -> bool {
        v.and_then(|j| j.get(key))
            .and_then(JsonValue::as_bool)
            .unwrap_or(false)
    };

    match event_type {
        "field_updated"
            if flag(old_value, "suggestion_update") || flag(new_value, "suggestion_update") =>
        {
            EventType::SuggestionFieldEdited.as_str().to_string()
        }
        "field_updated"
            if flag(old_value, "suggestion_created") || flag(new_value, "suggestion_created") =>
        {
            EventType::SuggestionFieldAdded.as_str().to_string()
        }
        "field_removed" if flag(old_value, "suggestion_removed") => {
            EventType::SuggestionFieldReverted.as_str().to_string()
        }
        "tag_added" | "tag_removed" if flag(new_value, "suggestion") => {
            EventType::SuggestionTagAdded.as_str().to_string()
        }
        other => other.to_string(),
    }
}

#[must_use]
pub fn is_maintainer_suggestion_edit(normalized_type: &str) -> bool {
    matches!(
        normalized_type,
        "suggestion_field_edited"
            | "suggestion_field_added"
            | "suggestion_field_reverted"
            | "suggestion_tag_added"
    )
}

#[must_use]
pub fn visible_denial_reason(
    reason: Option<&str>,
    silent: bool,
    viewer: HistoryViewer,
    is_commit_author: bool,
) -> (Option<String>, bool) {
    let cleaned = reason.map(str::trim).filter(|r| !r.is_empty());
    if viewer.is_maintainer {
        (cleaned.map(str::to_string), silent)
    } else if !silent && is_commit_author {
        (cleaned.map(str::to_string), false)
    } else {
        (None, false)
    }
}

#[must_use]
pub fn visible_actor_username(
    actor_username: Option<String>,
    raw_silent: bool,
    viewer: HistoryViewer,
    is_commit_author: bool,
) -> Option<String> {
    if viewer.is_maintainer || (is_commit_author && !raw_silent) {
        actor_username
    } else {
        None
    }
}

#[must_use]
pub fn scrub_denial_metadata(
    new_value: Option<JsonValue>,
    keep_reason: bool,
    keep_silent: bool,
) -> Option<JsonValue> {
    match new_value {
        Some(JsonValue::Object(mut map)) => {
            if !keep_reason {
                map.remove("reason");
            }
            if !keep_silent {
                map.remove("silent");
            }
            if map.is_empty() {
                None
            } else {
                Some(JsonValue::Object(map))
            }
        }
        other => other,
    }
}

/// Walk up the deck hierarchy to find the root deck's `human_hash`.
/// Returns `Ok(None)` if the deck or any ancestor has been soft-deleted.
pub async fn resolve_root_deck_hash(client: &Client, deck_id: i64) -> Return<Option<String>> {
    let row = client
        .query_opt(
            "WITH RECURSIVE up AS (
                 SELECT id, parent, human_hash
                   FROM anki.decks
                  WHERE id = $1 AND deleted_at IS NULL
                 UNION ALL
                 SELECT d.id, d.parent, d.human_hash
                   FROM anki.decks d
                   JOIN up ON d.id = up.parent
                  WHERE d.deleted_at IS NULL
             )
             SELECT COALESCE(human_hash, '')
               FROM up
              WHERE parent IS NULL
              LIMIT 1",
            &[&deck_id],
        )
        .await?;
    Ok(row.map(|r| r.get(0)))
}

fn extract_denial_fields(value: Option<&JsonValue>) -> (Option<String>, bool) {
    let Some(v) = value else {
        return (None, false);
    };
    let reason = v
        .get("reason")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let silent = v
        .get("silent")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    (reason, silent)
}

fn commit_event_presentation(event_type: &str) -> (&'static str, &'static str) {
    match event_type {
        "commit_approved" => ("Commit Accepted", "approved"),
        "commit_denied" => ("Commit Declined", "denied"),
        "notes_approved" => ("Notes Accepted", "approved"),
        "notes_denied" => ("Notes Declined", "denied"),
        "item_approved" => ("Item Accepted", "approved"),
        "item_denied" => ("Item Declined", "denied"),
        "suggestion_edited" => ("Suggestion Edited", "edited"),
        _ => ("Review Action", "neutral"),
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct NoteEvent {
    pub id: i64,
    pub note_id: i64,
    pub version: i64,
    pub event_type: String,
    pub actor_user_id: Option<i32>,
    pub commit_id: Option<i32>,
    pub approved: Option<bool>,
    pub old_value: Option<JsonValue>,
    pub new_value: Option<JsonValue>,
    pub created_at: String,
}

pub struct NoteHistoryData {
    pub events: Vec<NoteHistoryEvent>,
    pub groups: Vec<NoteHistoryGroup>,
    pub actors: Vec<String>,
}

struct CommitGroupMeta {
    author_user_id: Option<i32>,
    author_username: Option<String>,
    rationale: Option<String>,
}

pub async fn fetch_note_history(
    client: &Client,
    note_id: NoteId,
    viewer: HistoryViewer,
) -> Return<NoteHistoryData> {
    let rows = client
        .query(
            "SELECT e.id,
                    e.version,
                    e.event_type,
                    e.actor_user_id,
                    u.username,
                    e.commit_id,
                    e.approved,
                    e.old_value,
                    e.new_value,
                    to_char(e.created_at,'YYYY-MM-DD HH24:MI:SS'),
                    c.user_id,
                    cu.username,
                    c.rationale
             FROM note_events e
             LEFT JOIN users u ON e.actor_user_id = u.id AND u.deleted_at IS NULL
             LEFT JOIN commits c ON e.commit_id = c.commit_id
             LEFT JOIN users cu ON c.user_id = cu.id AND cu.deleted_at IS NULL
             WHERE e.note_id = $1
             ORDER BY e.version DESC
             LIMIT 250",
            &[&note_id],
        )
        .await?;

    let notetype_row = client
        .query_opt("SELECT notetype FROM notes WHERE id = $1", &[&note_id])
        .await?;
    let mut field_map: HashMap<u32, String> = HashMap::new();

    if let Some(row) = notetype_row {
        let notetype_id: i64 = row.get(0);
        let fields = client
            .query(
                "SELECT position, name FROM notetype_field WHERE notetype = $1",
                &[&notetype_id],
            )
            .await?;
        for f in fields {
            let pos: u32 = f.get(0);
            let name: String = f.get(1);
            field_map.insert(pos, name);
        }
    }

    let mut commit_meta: HashMap<i32, CommitGroupMeta> = HashMap::new();
    let mut commit_ids_seen: BTreeSet<i32> = BTreeSet::new();
    let mut events: Vec<NoteHistoryEvent> = Vec::with_capacity(rows.len());

    for row in &rows {
        let raw_event_type: String = row.get(2);
        let old_value: Option<JsonValue> = row.get(7);
        let new_value: Option<JsonValue> = row.get(8);
        let event_type =
            normalize_event_type(&raw_event_type, old_value.as_ref(), new_value.as_ref());

        if !viewer.is_maintainer && is_maintainer_suggestion_edit(&event_type) {
            continue;
        }

        let commit_id: Option<i32> = row.get(5);
        let commit_author_id: Option<i32> = row.get(10);
        let commit_author_username: Option<String> = row.get(11);
        let commit_rationale: Option<i32> = row.get(12);
        if let Some(cid) = commit_id {
            commit_ids_seen.insert(cid);
            commit_meta.entry(cid).or_insert_with(|| CommitGroupMeta {
                author_user_id: commit_author_id,
                author_username: commit_author_username,
                rationale: commit_rationale
                    .map(|r| commit_manager::get_string_from_rationale(r).to_string()),
            });
        }

        let is_commit_author = commit_author_id == Some(viewer.user_id);

        let mut field_name = None;
        if event_type.contains("field") {
            let pos_val = new_value
                .as_ref()
                .and_then(|v| v.get("position"))
                .or_else(|| old_value.as_ref().and_then(|v| v.get("position")));

            if let Some(pos_v) = pos_val {
                if let Some(pos_u32) = pos_v.as_i64().and_then(|v| u32::try_from(v).ok()) {
                    field_name = field_map.get(&pos_u32).cloned();
                }
            }
        }

        let (raw_reason, raw_silent) = extract_denial_fields(new_value.as_ref());
        let (denial_reason, denial_silent) =
            visible_denial_reason(raw_reason.as_deref(), raw_silent, viewer, is_commit_author);

        let (snapshot_field_count, snapshot_tags) =
            snapshot_meta(&event_type, old_value.as_ref(), new_value.as_ref());
        let snapshot_fields =
            build_snapshot_fields(&event_type, old_value.as_ref(), new_value.as_ref(), |pos| {
                field_map.get(&pos).cloned()
            });
        let old_human = summarize_event(&event_type, old_value.as_ref(), "old");
        let new_side_value = if matches!(
            event_type.as_str(),
            "field_change_denied" | "tag_change_denied" | "suggestion_denied"
        ) && old_value.is_some()
        {
            &old_value
        } else {
            &new_value
        };
        let new_human = summarize_event(&event_type, new_side_value.as_ref(), "new");
        let diff_html = compute_diff_html(&event_type, old_value.as_ref(), new_value.as_ref());
        let raw_actor_username: Option<String> = row.get(4);
        let actor_username =
            visible_actor_username(raw_actor_username, raw_silent, viewer, is_commit_author);
        let actor_user_id = if actor_username.is_some() {
            row.get(3)
        } else {
            None
        };
        let actor_username_url = actor_username
            .as_deref()
            .map(contribution_manager::url_path_segment);
        let safe_new_value =
            scrub_denial_metadata(new_value, denial_reason.is_some(), viewer.is_maintainer);

        events.push(NoteHistoryEvent {
            id: row.get(0),
            version: row.get(1),
            event_type,
            actor_user_id,
            actor_username,
            actor_username_url,
            commit_id,
            approved: row.get(6),
            old_human,
            new_human,
            old_value,
            new_value: safe_new_value,
            created_at: row.get(9),
            snapshot_field_count,
            snapshot_tags,
            snapshot_fields,
            diff_html,
            field_name,
            denial_reason,
            denial_silent,
        });
    }

    let mut groups = group_note_history_events(&events);
    auto_approve_created_only_groups(&mut groups);

    // Attach commit author/rationale and backfill historical denial reasons from commit_events / notifications.
    let mut fallback_reasons: HashMap<i32, (Option<String>, bool, Option<String>)> = HashMap::new();
    if !commit_ids_seen.is_empty() {
        let cid_vec: Vec<i32> = commit_ids_seen.into_iter().collect();
        let ce_rows = client
            .query(
                "SELECT ce.commit_id, ce.reason, ce.silent, u.username
                 FROM anki.commit_events ce
                 LEFT JOIN public.users u ON u.id = ce.actor_user_id AND u.deleted_at IS NULL
                 WHERE ce.commit_id = ANY($1)
                   AND ce.event_type IN ('commit_denied', 'notes_denied', 'item_denied')
                 ORDER BY (ce.reason IS NOT NULL AND BTRIM(ce.reason) <> '') DESC,
                          ce.created_at DESC,
                          ce.id DESC",
                &[&cid_vec],
            )
            .await?;
        for r in ce_rows {
            let cid: i32 = r.get(0);
            fallback_reasons.entry(cid).or_insert_with(|| {
                (
                    r.get::<_, Option<String>>(1),
                    r.get::<_, bool>(2),
                    r.get::<_, Option<String>>(3),
                )
            });
        }

        let notif_rows = client
            .query(
                "SELECT n.commit_id, n.reason, u.username
                 FROM anki.notifications n
                 LEFT JOIN public.users u ON u.id = n.actor_user_id AND u.deleted_at IS NULL
                 WHERE n.commit_id = ANY($1)
                   AND n.status = 'denied'
                 ORDER BY (n.reason IS NOT NULL AND BTRIM(n.reason) <> '') DESC,
                          n.created_at DESC,
                          n.id DESC",
                &[&cid_vec],
            )
            .await?;
        for r in notif_rows {
            let cid: i32 = r.get(0);
            fallback_reasons.entry(cid).or_insert_with(|| {
                (
                    r.get::<_, Option<String>>(1),
                    false,
                    r.get::<_, Option<String>>(2),
                )
            });
        }
    }

    for group in &mut groups {
        if let Some(cid) = group.commit_id {
            let is_commit_author = commit_meta
                .get(&cid)
                .is_some_and(|m| m.author_user_id == Some(viewer.user_id));
            if let Some(meta) = commit_meta.get(&cid) {
                group.commit_author.clone_from(&meta.author_username);
                group.commit_rationale.clone_from(&meta.rationale);
            }
            if group.denied && group.denial_reason.is_none() {
                if let Some((raw_reason, raw_silent, reviewer)) = fallback_reasons.get(&cid) {
                    let (vis_reason, vis_silent) = visible_denial_reason(
                        raw_reason.as_deref(),
                        *raw_silent,
                        viewer,
                        is_commit_author,
                    );
                    group.denial_reason = vis_reason;
                    group.denial_silent = group.denial_silent || vis_silent;
                    if group.reviewer_username.is_none() {
                        group.reviewer_username = visible_actor_username(
                            reviewer.clone(),
                            *raw_silent,
                            viewer,
                            is_commit_author,
                        );
                    }
                }
            }
        }
    }

    let actors = collect_actors(&events);

    Ok(NoteHistoryData {
        events,
        groups,
        actors,
    })
}

// Inserts an event and returns its id. Increments note version atomically.
#[allow(clippy::too_many_arguments)]
pub async fn log_event(
    tx: &tokio_postgres::Transaction<'_>,
    note_id: i64,
    event_type: EventType,
    old_value: Option<&JsonValue>,
    new_value: Option<&JsonValue>,
    actor_user_id: Option<i32>,
    commit_id: Option<i32>,
    approved: Option<bool>,
) -> Return<i64> {
    let row = tx
        .query(
            "UPDATE notes SET version = version + 1 WHERE id = $1 RETURNING version",
            &[&note_id],
        )
        .await?;

    if row.is_empty() {
        return Err(NoteNotFound(NoteNotFoundContext::NoteLogEvent));
    }
    let new_version: i64 = row[0].get(0);

    let id_row = tx
        .query(
            "INSERT INTO note_events (note_id, version, event_type, actor_user_id, commit_id, approved, old_value, new_value) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) RETURNING id",
            &[
                &note_id,
                &new_version,
                &event_type.as_str(),
                &actor_user_id,
                &commit_id,
                &approved,
                &old_value,
                &new_value,
            ],
        )
        .await?;

    if id_row.is_empty() {
        return Err(NoteNotFound(NoteNotFoundContext::NoteLogEvent));
    }
    Ok(id_row[0].get(0))
}

// Inserts a note event not tied to a live note (note_id = NULL). Used for
// hard-deleted notes (e.g. denied new notes) whose audit record must survive
// the deletion. The original note id and content live in `old_value` JSON,
// while optional denial metadata (`reason`, `silent`) lives in `new_value`.
// `version` is fixed at 1: there is no live note history to sequence against.
#[allow(clippy::too_many_arguments)]
pub async fn log_orphan_event(
    tx: &tokio_postgres::Transaction<'_>,
    event_type: EventType,
    old_value: Option<&JsonValue>,
    new_value: Option<&JsonValue>,
    actor_user_id: Option<i32>,
    commit_id: Option<i32>,
    approved: Option<bool>,
) -> Return<i64> {
    let row = tx
        .query(
            "INSERT INTO note_events (note_id, version, event_type, actor_user_id, commit_id, approved, old_value, new_value)
             VALUES (NULL, 1, $1, $2, $3, $4, $5, $6) RETURNING id",
            &[
                &event_type.as_str(),
                &actor_user_id,
                &commit_id,
                &approved,
                &old_value,
                &new_value,
            ],
        )
        .await?;

    if row.is_empty() {
        return Err(NoteNotFound(NoteNotFoundContext::NoteLogEvent));
    }
    Ok(row[0].get(0))
}

/// Batch-inserts NULL-note tombstone events in a single round-trip using
/// `jsonb_array_elements` (avoiding N sequential inserts on large denied commits).
pub async fn log_orphan_events(
    tx: &tokio_postgres::Transaction<'_>,
    event_type: EventType,
    old_values: &[JsonValue],
    new_value: Option<&JsonValue>,
    actor_user_id: Option<i32>,
    commit_id: Option<i32>,
    approved: Option<bool>,
) -> Return<u64> {
    if old_values.is_empty() {
        return Ok(0);
    }
    let arr = JsonValue::Array(old_values.to_vec());
    let inserted = tx
        .execute(
            "INSERT INTO note_events
                (note_id, version, event_type, actor_user_id, commit_id, approved, old_value, new_value)
             SELECT NULL, 1, $1, $3, $4, $5, old_val, $6
               FROM jsonb_array_elements($2::jsonb) AS old_val",
            &[
                &event_type.as_str(),
                &arr,
                &actor_user_id,
                &commit_id,
                &approved,
                &new_value,
            ],
        )
        .await?;
    Ok(inserted)
}

pub async fn log_commit_event(
    tx: &tokio_postgres::Transaction<'_>,
    input: &CommitEventInput<'_>,
) -> Return<i64> {
    let row = tx
        .query_one(
            "INSERT INTO anki.commit_events
                (commit_id, deck_id, actor_user_id, event_type, reason, silent, affected_notes, metadata)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING id",
            &[
                &input.commit_id,
                &input.deck_id,
                &input.actor_user_id,
                &input.event_type.as_str(),
                &input.reason,
                &input.silent,
                &input.affected_notes.max(0),
                &input.metadata,
            ],
        )
        .await?;
    Ok(row.get(0))
}

pub async fn fetch_commit_history(
    client: &Client,
    commit_id: i32,
    viewer: HistoryViewer,
) -> Return<Option<CommitHistoryData>> {
    let summary_row = client
        .query_opt(
            "SELECT c.commit_id,
                    c.deck,
                    COALESCE(d.human_hash, ''),
                    COALESCE(NULLIF(BTRIM(d.full_path), ''), NULLIF(BTRIM(d.name), ''), '[Unnamed Deck]'),
                    c.user_id,
                    COALESCE(u.username, 'Anonymous'),
                    COALESCE(c.rationale, 0),
                    COALESCE(c.info, ''),
                    COALESCE(to_char(c.timestamp, 'YYYY-MM-DD HH24:MI'), ''),
                    (EXISTS (SELECT 1 FROM anki.fields f WHERE f.commit = c.commit_id AND f.reviewed = false)
                     OR EXISTS (SELECT 1 FROM anki.tags t WHERE t.commit = c.commit_id AND t.reviewed = false)
                     OR EXISTS (SELECT 1 FROM anki.card_deletion_suggestions cds WHERE cds.commit = c.commit_id)
                     OR EXISTS (SELECT 1 FROM anki.note_move_suggestions nms WHERE nms.commit = c.commit_id)) AS is_pending
             FROM anki.commits c
             JOIN anki.decks d ON d.id = c.deck AND d.deleted_at IS NULL
             LEFT JOIN public.users u ON u.id = c.user_id AND u.deleted_at IS NULL
             WHERE c.commit_id = $1",
            &[&commit_id],
        )
        .await?;

    let Some(srow) = summary_row else {
        return Ok(None);
    };

    let deck_id: i64 = srow.get(1);
    let Some(root_deck_hash) = resolve_root_deck_hash(client, deck_id).await? else {
        return Ok(None);
    };

    let author_user_id: Option<i32> = srow.get(4);
    let rationale_code: i32 = srow.get(6);
    let deck_path: String = srow.get(3);
    let summary = CommitHistorySummary {
        commit_id: srow.get(0),
        deck_id,
        deck_hash: root_deck_hash,
        deck_name: contribution_manager::deck_display_name_from_path(&deck_path),
        author_username: srow.get(5),
        author_user_id,
        rationale: commit_manager::get_string_from_rationale(rationale_code).to_string(),
        commit_info: srow.get(7),
        submitted_at: srow.get(8),
        is_pending: srow.get(9),
    };

    let is_commit_author = author_user_id == Some(viewer.user_id);

    // Fetch commit-level audit trail from commit_events, with fallback to historical notifications.
    let mut audit_entries: Vec<CommitAuditEntry> = Vec::new();
    if viewer.is_maintainer || is_commit_author {
        let ce_rows = client
            .query(
                "SELECT ce.id,
                        ce.event_type,
                        u.username,
                        ce.reason,
                        ce.silent,
                        ce.affected_notes,
                        to_char(ce.created_at, 'YYYY-MM-DD HH24:MI:SS')
                 FROM anki.commit_events ce
                 LEFT JOIN public.users u ON u.id = ce.actor_user_id AND u.deleted_at IS NULL
                 WHERE ce.commit_id = $1
                 ORDER BY ce.created_at DESC, ce.id DESC
                 LIMIT $2",
                &[&commit_id, &MAX_COMMIT_AUDIT_ENTRIES],
            )
            .await?;

        for row in ce_rows {
            let etype: String = row.get(1);
            let raw_reason: Option<String> = row.get(3);
            let raw_silent: bool = row.get(4);

            if !viewer.is_maintainer
                && (raw_silent
                    || !matches!(
                        etype.as_str(),
                        "commit_approved" | "commit_denied" | "notes_approved" | "notes_denied"
                    ))
            {
                continue;
            }

            let (vis_reason, vis_silent) =
                visible_denial_reason(raw_reason.as_deref(), raw_silent, viewer, is_commit_author);
            let (label, tone) = commit_event_presentation(&etype);
            let actor_username: Option<String> = row.get(2);
            let actor_username_url = actor_username
                .as_deref()
                .map(contribution_manager::url_path_segment);

            audit_entries.push(CommitAuditEntry {
                id: row.get(0),
                event_type: etype,
                label: label.to_string(),
                tone: tone.to_string(),
                actor_username,
                actor_username_url,
                reason: vis_reason,
                silent: vis_silent,
                affected_notes: row.get(5),
                created_at: row.get(6),
            });
        }

        if audit_entries.is_empty() {
            let notif_rows = client
                .query(
                    "SELECT n.id::bigint,
                            n.status,
                            u.username,
                            n.reason,
                            to_char(n.created_at, 'YYYY-MM-DD HH24:MI:SS')
                     FROM anki.notifications n
                     LEFT JOIN public.users u ON u.id = n.actor_user_id AND u.deleted_at IS NULL
                     WHERE n.commit_id = $1
                     ORDER BY n.created_at DESC, n.id DESC
                     LIMIT $2",
                    &[&commit_id, &MAX_COMMIT_AUDIT_ENTRIES],
                )
                .await?;

            for row in notif_rows {
                let status: String = row.get(1);
                let etype = if status == "approved" {
                    "commit_approved"
                } else {
                    "commit_denied"
                };
                let (label, tone) = commit_event_presentation(etype);
                let raw_reason: Option<String> = row.get(3);
                let (vis_reason, _) =
                    visible_denial_reason(raw_reason.as_deref(), false, viewer, is_commit_author);
                let actor_username: Option<String> = row.get(2);
                let actor_username_url = actor_username
                    .as_deref()
                    .map(contribution_manager::url_path_segment);

                audit_entries.push(CommitAuditEntry {
                    id: row.get(0),
                    event_type: etype.to_string(),
                    label: label.to_string(),
                    tone: tone.to_string(),
                    actor_username,
                    actor_username_url,
                    reason: vis_reason,
                    silent: false,
                    affected_notes: 0,
                    created_at: row.get(4),
                });
            }
        }
    }

    let event_probe_limit = MAX_COMMIT_HISTORY_EVENTS + 1;
    let mut rows = client
        .query(
            "SELECT e.note_id,
                    e.id,
                    e.version,
                    e.event_type,
                    e.old_value,
                    e.new_value,
                    e.actor_user_id,
                    u.username,
                    to_char(e.created_at,'YYYY-MM-DD HH24:MI:SS'),
                    n.notetype,
                    e.approved
             FROM note_events e
             LEFT JOIN users u ON e.actor_user_id = u.id AND u.deleted_at IS NULL
             LEFT JOIN notes n ON e.note_id = n.id
             WHERE e.commit_id = $1
             ORDER BY e.note_id NULLS LAST, e.version, e.id
             LIMIT $2",
            &[&commit_id, &event_probe_limit],
        )
        .await?;

    let max_events = usize::try_from(MAX_COMMIT_HISTORY_EVENTS).unwrap_or(1000);
    let events_truncated = rows.len() > max_events;
    if events_truncated {
        rows.truncate(max_events);
    }

    let mut notetypes = BTreeSet::new();
    for row in &rows {
        if let Some(nt) = row.get::<_, Option<i64>>(9) {
            notetypes.insert(nt);
        } else if let Some(old_val) = row.get::<_, Option<JsonValue>>(4) {
            if let Some(nt) = old_val.get("notetype").and_then(JsonValue::as_i64) {
                notetypes.insert(nt);
            }
        }
    }

    let mut field_map: HashMap<(i64, u32), String> = HashMap::new();
    if !notetypes.is_empty() {
        let nt_vec: Vec<i64> = notetypes.into_iter().collect();
        let fields = client
            .query(
                "SELECT notetype, position, name FROM notetype_field WHERE notetype = ANY($1)",
                &[&nt_vec],
            )
            .await?;
        for f in fields {
            let nt: i64 = f.get(0);
            let pos: u32 = f.get(1);
            let name: String = f.get(2);
            field_map.insert((nt, pos), name);
        }
    }

    let mut notes: BTreeMap<NoteId, CommitHistoryNote> = BTreeMap::new();
    for row in &rows {
        let raw_event_type: String = row.get(3);
        let old_value: Option<JsonValue> = row.get(4);
        let new_value: Option<JsonValue> = row.get(5);
        let event_type =
            normalize_event_type(&raw_event_type, old_value.as_ref(), new_value.as_ref());

        if !viewer.is_maintainer && is_maintainer_suggestion_edit(&event_type) {
            continue;
        }

        // Denied new notes have note_id = NULL; recover the original id from the JSON snapshot.
        let raw_note_id: Option<NoteId> = row.get(0);
        let note_exists = raw_note_id.is_some();
        let note_id: NoteId = match raw_note_id {
            Some(id) => id,
            None => old_value
                .as_ref()
                .and_then(|v| v.get("note_id").and_then(JsonValue::as_i64))
                .unwrap_or(0),
        };
        let version: i64 = row.get(2);
        let notetype_id: Option<i64> = row.get::<_, Option<i64>>(9).or_else(|| {
            old_value
                .as_ref()
                .and_then(|v| v.get("notetype").and_then(JsonValue::as_i64))
        });

        let mut field_name = None;
        if let Some(nt) = notetype_id {
            if event_type.contains("field") {
                let pos_val = new_value
                    .as_ref()
                    .and_then(|v| v.get("position"))
                    .or_else(|| old_value.as_ref().and_then(|v| v.get("position")));

                if let Some(pos_v) = pos_val {
                    if let Some(pos_u32) = pos_v.as_i64().and_then(|v| u32::try_from(v).ok()) {
                        field_name = field_map.get(&(nt, pos_u32)).cloned();
                    }
                }
            }
        }

        let (raw_reason, raw_silent) = extract_denial_fields(new_value.as_ref());
        let (denial_reason, denial_silent) =
            visible_denial_reason(raw_reason.as_deref(), raw_silent, viewer, is_commit_author);

        let (snapshot_field_count, snapshot_tags) =
            snapshot_meta(&event_type, old_value.as_ref(), new_value.as_ref());
        let snapshot_fields =
            build_snapshot_fields(&event_type, old_value.as_ref(), new_value.as_ref(), |pos| {
                notetype_id.and_then(|nt| field_map.get(&(nt, pos)).cloned())
            });
        let old_human = summarize_event(&event_type, old_value.as_ref(), "old");
        let new_side_value = if matches!(
            event_type.as_str(),
            "field_change_denied" | "tag_change_denied" | "suggestion_denied"
        ) && old_value.is_some()
        {
            &old_value
        } else {
            &new_value
        };
        let new_human = summarize_event(&event_type, new_side_value.as_ref(), "new");
        let diff_html = compute_diff_html(&event_type, old_value.as_ref(), new_value.as_ref());
        let raw_actor_username: Option<String> = row.get(7);
        let actor_username =
            visible_actor_username(raw_actor_username, raw_silent, viewer, is_commit_author);
        let actor_username_url = actor_username
            .as_deref()
            .map(contribution_manager::url_path_segment);
        let safe_new_value =
            scrub_denial_metadata(new_value, denial_reason.is_some(), viewer.is_maintainer);

        let event = CommitHistoryEvent {
            id: row.get(1),
            version,
            event_type: event_type.clone(),
            actor_username,
            actor_username_url,
            created_at: row.get(8),
            approved: row.get(10),
            old_value,
            new_value: safe_new_value,
            old_human,
            new_human,
            diff_html,
            field_name,
            denial_reason,
            denial_silent,
            snapshot_field_count,
            snapshot_tags,
            snapshot_fields,
        };

        let entry = notes.entry(note_id).or_insert_with(|| CommitHistoryNote {
            note_id,
            note_exists,
            min_version: version,
            max_version: version,
            event_types: vec![event_type.clone()],
            events: Vec::new(),
            field_added: 0,
            field_updated: 0,
            field_removed: 0,
            tag_added: 0,
            tag_removed: 0,
            suggestion_edited: 0,
            denied_count: 0,
            moved: false,
            deleted: false,
            denied: false,
        });

        entry.note_exists = entry.note_exists || note_exists;
        entry.min_version = entry.min_version.min(version);
        entry.max_version = entry.max_version.max(version);
        if !entry.event_types.contains(&event_type) {
            entry.event_types.push(event_type.clone());
        }
        apply_event_counters(entry, &event_type);
        entry.events.push(event);
    }

    Ok(Some(CommitHistoryData {
        summary,
        audit_entries,
        notes: notes.into_values().collect(),
        can_view_maintainer_audit: viewer.is_maintainer,
        events_truncated,
    }))
}

fn extract_field_text(value: &JsonValue) -> Option<&str> {
    value
        .get("content")
        .and_then(JsonValue::as_str)
        .or_else(|| value.get("reviewed_content").and_then(JsonValue::as_str))
        .or_else(|| value.get("value").and_then(JsonValue::as_str))
}

fn compute_diff_html(
    event_type: &str,
    old_value: Option<&JsonValue>,
    new_value: Option<&JsonValue>,
) -> Option<String> {
    if event_type == "field_change_denied" {
        let v = old_value?;
        let had_current = v
            .get("had_current")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        if !had_current {
            return None;
        }
        let old_content = v
            .get("current_content")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        let new_content = v
            .get("denied_content")
            .and_then(JsonValue::as_str)
            .unwrap_or("");
        if old_content.is_empty() && new_content.is_empty() {
            return None;
        }
        let clean_old = cleanser::clean(old_content);
        let clean_new = cleanser::clean(new_content);
        return Some(htmldiff::htmldiff(&clean_old, &clean_new));
    }

    if !matches!(
        event_type,
        "field_updated"
            | "suggestion_field_edited"
            | "suggestion_field_added"
            | "suggestion_field_reverted"
    ) {
        return None;
    }
    let old_content = old_value.and_then(extract_field_text).unwrap_or("");
    let new_content = new_value.and_then(extract_field_text).unwrap_or("");
    if old_content.is_empty() && new_content.is_empty() {
        return None;
    }
    let clean_old = cleanser::clean(old_content);
    let clean_new = cleanser::clean(new_content);
    Some(htmldiff::htmldiff(&clean_old, &clean_new))
}

fn build_snapshot_fields<F>(
    event_type: &str,
    old_value: Option<&JsonValue>,
    new_value: Option<&JsonValue>,
    resolve_name: F,
) -> Option<Vec<SnapshotField>>
where
    F: Fn(u32) -> Option<String>,
{
    let value = match event_type {
        "note_created" => new_value?,
        "note_denied" => old_value?,
        _ => return None,
    };
    let arr = value.get("fields")?.as_array()?;
    let fields: Vec<SnapshotField> = arr
        .iter()
        .map(|item| {
            let name = item
                .get("name")
                .and_then(JsonValue::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    item.get("position")
                        .and_then(JsonValue::as_i64)
                        .and_then(|p| u32::try_from(p).ok())
                        .and_then(&resolve_name)
                });
            let raw_content = item
                .get("content")
                .and_then(JsonValue::as_str)
                .unwrap_or("");
            SnapshotField {
                name,
                content_html: cleanser::clean(raw_content),
            }
        })
        .collect();
    if fields.is_empty() {
        None
    } else {
        Some(fields)
    }
}

fn snapshot_meta(
    event_type: &str,
    old_value: Option<&JsonValue>,
    new_value: Option<&JsonValue>,
) -> (Option<usize>, Option<Vec<String>>) {
    let value = match event_type {
        "note_created" => match new_value {
            Some(v) => v,
            None => return (None, None),
        },
        "note_denied" => match old_value {
            Some(v) => v,
            None => return (None, None),
        },
        _ => return (None, None),
    };

    let field_count = value
        .get("fields")
        .and_then(JsonValue::as_array)
        .map(std::vec::Vec::len);
    let tags = value.get("tags").and_then(JsonValue::as_array).map(|arr| {
        arr.iter()
            .filter_map(|e| e.as_str().map(std::string::ToString::to_string))
            .collect::<Vec<_>>()
    });
    (field_count, tags)
}

fn summarize_event(event_type: &str, json: Option<&JsonValue>, side: &str) -> Option<String> {
    let v = json?;
    match event_type {
        "field_added"
        | "field_removed"
        | "field_updated"
        | "suggestion_field_edited"
        | "suggestion_field_added"
        | "suggestion_field_reverted" => extract_field_text(v).map(cleanser::clean),
        "tag_added" | "tag_removed" => v
            .get("content")
            .and_then(JsonValue::as_str)
            .map(|s| format!("#{s}")),
        "suggestion_tag_added" => {
            let content = v.get("content").and_then(JsonValue::as_str).unwrap_or("");
            let action = v.get("action").and_then(JsonValue::as_bool).unwrap_or(true);
            if content.is_empty() {
                None
            } else if action {
                Some(format!("Suggested adding #{content}"))
            } else {
                Some(format!("Suggested removing #{content}"))
            }
        }
        "note_moved" => {
            let to = v.get("to").and_then(JsonValue::as_str).unwrap_or("");
            let from = v.get("from").and_then(JsonValue::as_str).unwrap_or("");
            if side == "new" && !to.is_empty() {
                Some(format!("to deck {to}"))
            } else if side == "old" && !from.is_empty() {
                Some(format!("from deck {from}"))
            } else {
                Some("moved".to_string())
            }
        }
        "note_deleted" => Some("note deleted".to_string()),
        "note_denied" => Some("Denied new note".to_string()),
        "commit_approved_effect" => Some("commit approved".to_string()),
        "commit_denied_effect" => Some("commit denied".to_string()),
        "suggestion_denied" => match v.get("type").and_then(JsonValue::as_str) {
            Some("move") => {
                if side == "old" {
                    v.get("from")
                        .and_then(JsonValue::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|from| format!("from deck {from}"))
                } else {
                    v.get("to")
                        .and_then(JsonValue::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|to| format!("to deck {to}"))
                        .or_else(|| {
                            v.get("target_deck")
                                .and_then(JsonValue::as_i64)
                                .map(|id| format!("to deck #{id}"))
                        })
                }
            }
            Some("deletion") => Some("Denied deletion request".to_string()),
            _ => Some("Suggestion denied".to_string()),
        },
        "field_change_denied" => {
            if side == "old" {
                v.get("current_content")
                    .and_then(JsonValue::as_str)
                    .map(cleanser::clean)
            } else {
                v.get("denied_content")
                    .and_then(JsonValue::as_str)
                    .map(cleanser::clean)
            }
        }
        "tag_change_denied" => {
            let content = v.get("content").and_then(JsonValue::as_str).unwrap_or("");
            let action = v.get("action").and_then(JsonValue::as_bool).unwrap_or(true);
            if action {
                Some(format!("denied addition: #{content}"))
            } else {
                Some(format!("denied removal: #{content}"))
            }
        }
        _ => None,
    }
}

fn apply_event_status_to_group(group: &mut NoteHistoryGroup, event: &NoteHistoryEvent) {
    match event.event_type.as_str() {
        "commit_approved_effect"
        | "note_created"
        | "field_added"
        | "field_updated"
        | "field_removed"
        | "tag_added"
        | "tag_removed"
        | "note_moved"
        | "note_deleted" => {
            group.approved = true;
            if group.reviewer_username.is_none() {
                group.reviewer_username.clone_from(&event.actor_username);
            }
        }
        "commit_denied_effect"
        | "note_denied"
        | "field_change_denied"
        | "tag_change_denied"
        | "suggestion_denied" => {
            group.denied = true;
            if group.reviewer_username.is_none() {
                group.reviewer_username.clone_from(&event.actor_username);
            }
            if group.denial_reason.is_none() && event.denial_reason.is_some() {
                group.denial_reason.clone_from(&event.denial_reason);
            }
            if event.denial_silent {
                group.denial_silent = true;
            }
        }
        _ => {}
    }
}

fn group_note_history_events(events: &[NoteHistoryEvent]) -> Vec<NoteHistoryGroup> {
    let mut ordered: Vec<NoteHistoryGroup> = Vec::new();
    let mut by_commit: BTreeMap<i32, usize> = BTreeMap::new();

    for event in events {
        if let Some(commit_id) = event.commit_id {
            let is_commit_effect = event.event_type == "commit_approved_effect"
                || event.event_type == "commit_denied_effect";
            if let Some(&idx) = by_commit.get(&commit_id) {
                apply_event_status_to_group(&mut ordered[idx], event);
                if !is_commit_effect {
                    ordered[idx].events.push(event.clone());
                }
            } else {
                let mut group = NoteHistoryGroup {
                    commit_id: Some(commit_id),
                    ..Default::default()
                };
                apply_event_status_to_group(&mut group, event);
                if !is_commit_effect {
                    group.events.push(event.clone());
                }
                by_commit.insert(commit_id, ordered.len());
                ordered.push(group);
            }
        } else {
            let mut group = NoteHistoryGroup::default();
            group.events.push(event.clone());
            ordered.push(group);
        }
    }

    ordered
}

fn auto_approve_created_only_groups(groups: &mut [NoteHistoryGroup]) {
    for group in groups.iter_mut() {
        if group.commit_id.is_some() && !group.approved && !group.denied {
            let all_note_created = group
                .events
                .iter()
                .all(|event| event.event_type == "note_created");
            if all_note_created && !group.events.is_empty() {
                group.approved = true;
            }
        }
    }
}

fn collect_actors(events: &[NoteHistoryEvent]) -> Vec<String> {
    let mut actors = BTreeSet::new();
    for event in events {
        actors.insert(
            event
                .actor_username
                .clone()
                .unwrap_or_else(|| "Anonymous".to_string()),
        );
    }
    actors.into_iter().collect()
}

fn apply_event_counters(note: &mut CommitHistoryNote, event_type: &str) {
    match event_type {
        "field_added" => note.field_added += 1,
        "field_updated" => note.field_updated += 1,
        "field_removed" => note.field_removed += 1,
        "tag_added" => note.tag_added += 1,
        "tag_removed" => note.tag_removed += 1,
        "suggestion_field_edited"
        | "suggestion_field_added"
        | "suggestion_field_reverted"
        | "suggestion_tag_added" => note.suggestion_edited += 1,
        "note_denied" => {
            note.denied = true;
            note.denied_count += 1;
        }
        "field_change_denied" | "tag_change_denied" | "suggestion_denied" => {
            note.denied_count += 1;
        }
        "note_moved" => note.moved = true,
        "note_deleted" => note.deleted = true,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_type_strings_preserve_legacy_and_add_suggestion_edit_types() {
        assert_eq!(EventType::NoteCreated.as_str(), "note_created");
        assert_eq!(EventType::NoteDenied.as_str(), "note_denied");
        assert_eq!(EventType::SuggestionDenied.as_str(), "suggestion_denied");
        assert_eq!(
            EventType::SuggestionFieldEdited.as_str(),
            "suggestion_field_edited"
        );
        assert_eq!(
            EventType::SuggestionFieldAdded.as_str(),
            "suggestion_field_added"
        );
        assert_eq!(
            EventType::SuggestionFieldReverted.as_str(),
            "suggestion_field_reverted"
        );
        assert_eq!(
            EventType::SuggestionTagAdded.as_str(),
            "suggestion_tag_added"
        );
    }

    #[test]
    fn commit_event_type_strings_match_schema_check_constraint() {
        assert_eq!(CommitEventType::CommitApproved.as_str(), "commit_approved");
        assert_eq!(CommitEventType::CommitDenied.as_str(), "commit_denied");
        assert_eq!(CommitEventType::NotesApproved.as_str(), "notes_approved");
        assert_eq!(CommitEventType::NotesDenied.as_str(), "notes_denied");
        assert_eq!(CommitEventType::ItemApproved.as_str(), "item_approved");
        assert_eq!(CommitEventType::ItemDenied.as_str(), "item_denied");
        assert_eq!(
            CommitEventType::SuggestionEdited.as_str(),
            "suggestion_edited"
        );
    }

    #[test]
    fn sanitize_denial_reason_strips_html_trims_and_caps_length() {
        assert_eq!(sanitize_denial_reason(None), None);
        assert_eq!(sanitize_denial_reason(Some("   \n\t  ")), None);
        assert_eq!(
            sanitize_denial_reason(Some("  <script>alert(1)</script>Needs source  ")),
            Some("Needs source".to_string())
        );

        let long = "a".repeat(2500);
        let sanitized = sanitize_denial_reason(Some(&long)).unwrap();
        assert_eq!(sanitized.chars().count(), 2000);
    }

    #[test]
    fn build_denial_metadata_and_commit_effect_json() {
        assert_eq!(build_denial_metadata_json(None), None);
        assert_eq!(
            build_denial_metadata_json(Some(&DenialContext {
                reason: None,
                silent: false
            })),
            None
        );

        let meta = build_denial_metadata_json(Some(&DenialContext {
            reason: Some("Duplicate"),
            silent: true,
        }))
        .unwrap();
        assert_eq!(meta["reason"], "Duplicate");
        assert_eq!(meta["silent"], true);

        let effect = build_commit_denied_effect_json(Some(&DenialContext {
            reason: Some("Out of scope"),
            silent: false,
        }));
        assert_eq!(effect["commit_state"], "denied");
        assert_eq!(effect["reason"], "Out of scope");
        assert!(effect.get("silent").is_none());
    }

    #[test]
    fn normalize_event_type_recognizes_legacy_and_new_suggestion_edits() {
        let upd_old = json!({"position": 0, "content": "a", "suggestion_update": true});
        assert_eq!(
            normalize_event_type("field_updated", Some(&upd_old), None),
            "suggestion_field_edited"
        );

        let created_old =
            json!({"position": 1, "reviewed_content": "x", "suggestion_created": true});
        assert_eq!(
            normalize_event_type("field_updated", Some(&created_old), None),
            "suggestion_field_added"
        );

        let removed_old = json!({"position": 2, "content": "y", "suggestion_removed": true});
        assert_eq!(
            normalize_event_type("field_removed", Some(&removed_old), None),
            "suggestion_field_reverted"
        );

        let tag_new = json!({"content": "anatomy", "action": true, "suggestion": true});
        assert_eq!(
            normalize_event_type("tag_added", None, Some(&tag_new)),
            "suggestion_tag_added"
        );

        // Regular live field_updated remains field_updated
        let live_old = json!({"position": 0, "content": "old", "reviewed": true});
        let live_new = json!({"position": 0, "content": "new", "reviewed": true});
        assert_eq!(
            normalize_event_type("field_updated", Some(&live_old), Some(&live_new)),
            "field_updated"
        );

        assert!(is_maintainer_suggestion_edit("suggestion_field_edited"));
        assert!(is_maintainer_suggestion_edit("suggestion_tag_added"));
        assert!(!is_maintainer_suggestion_edit("field_updated"));
    }

    #[test]
    fn visible_denial_reason_enforces_maintainer_and_silent_privacy() {
        let maintainer = HistoryViewer {
            user_id: 1,
            is_maintainer: true,
        };
        let other = HistoryViewer {
            user_id: 2,
            is_maintainer: false,
        };

        // Maintainer sees both silent and non-silent reasons
        assert_eq!(
            visible_denial_reason(Some("Internal note"), true, maintainer, false),
            (Some("Internal note".to_string()), true)
        );
        assert_eq!(
            visible_denial_reason(Some("Public reason"), false, maintainer, false),
            (Some("Public reason".to_string()), false)
        );

        // Commit author sees non-silent reason, NEVER silent reason
        assert_eq!(
            visible_denial_reason(Some("Public reason"), false, other, true),
            (Some("Public reason".to_string()), false)
        );
        assert_eq!(
            visible_denial_reason(Some("Internal note"), true, other, true),
            (None, false)
        );

        // Third party sees neither
        assert_eq!(
            visible_denial_reason(Some("Public reason"), false, other, false),
            (None, false)
        );
        assert_eq!(
            visible_denial_reason(Some("Internal note"), true, other, false),
            (None, false)
        );
    }

    #[test]
    fn summarize_and_diff_handle_suggestion_edits_and_denials() {
        let old_legacy =
            json!({"position": 0, "reviewed_content": "Hello", "suggestion_created": true});
        let new_val = json!({"position": 0, "content": "Hello world"});
        assert_eq!(
            summarize_event("suggestion_field_added", Some(&old_legacy), "old").as_deref(),
            Some("Hello")
        );
        assert_eq!(
            summarize_event("suggestion_field_added", Some(&new_val), "new").as_deref(),
            Some("Hello world")
        );
        let diff = compute_diff_html("suggestion_field_added", Some(&old_legacy), Some(&new_val));
        assert!(diff.is_some());

        let move_denied =
            json!({"type": "move", "from": "Deck A", "to": "Deck B", "target_deck": 42});
        assert_eq!(
            summarize_event("suggestion_denied", Some(&move_denied), "old").as_deref(),
            Some("from deck Deck A")
        );
        assert_eq!(
            summarize_event("suggestion_denied", Some(&move_denied), "new").as_deref(),
            Some("to deck Deck B")
        );

        let legacy_move_denied = json!({"type": "move", "target_deck": 42});
        assert_eq!(
            summarize_event("suggestion_denied", Some(&legacy_move_denied), "new").as_deref(),
            Some("to deck #42")
        );

        let del_denied = json!({"type": "deletion"});
        assert_eq!(
            summarize_event("suggestion_denied", Some(&del_denied), "old").as_deref(),
            Some("Denied deletion request")
        );

        let tag_sugg = json!({"content": "cardio", "action": false});
        assert_eq!(
            summarize_event("suggestion_tag_added", Some(&tag_sugg), "new").as_deref(),
            Some("Suggested removing #cardio")
        );
    }

    #[test]
    fn apply_event_counters_separates_suggestion_edits_from_live_changes() {
        let mut note = CommitHistoryNote {
            note_id: 1,
            note_exists: true,
            min_version: 1,
            max_version: 1,
            event_types: vec![],
            events: vec![],
            field_added: 0,
            field_updated: 0,
            field_removed: 0,
            tag_added: 0,
            tag_removed: 0,
            suggestion_edited: 0,
            denied_count: 0,
            moved: false,
            deleted: false,
            denied: false,
        };

        apply_event_counters(&mut note, "suggestion_field_edited");
        apply_event_counters(&mut note, "suggestion_field_added");
        apply_event_counters(&mut note, "suggestion_field_reverted");
        apply_event_counters(&mut note, "suggestion_tag_added");
        assert_eq!(note.suggestion_edited, 4);
        assert_eq!(note.field_updated, 0);
        assert_eq!(note.field_removed, 0);
        assert_eq!(note.tag_added, 0);
        assert_eq!(note.tag_removed, 0);

        apply_event_counters(&mut note, "note_denied");
        apply_event_counters(&mut note, "suggestion_denied");
        assert!(note.denied);
        assert_eq!(note.denied_count, 2);
    }

    #[test]
    fn group_note_history_events_propagates_denial_reason_and_reviewer() {
        let events = vec![
            NoteHistoryEvent {
                id: 2,
                version: 2,
                event_type: "commit_denied_effect".to_string(),
                actor_user_id: Some(7),
                actor_username: Some("mod_alice".to_string()),
                actor_username_url: Some("mod_alice".to_string()),
                commit_id: Some(99),
                approved: Some(false),
                old_value: None,
                new_value: None,
                created_at: "2026-12-16 20:00:00".to_string(),
                old_human: None,
                new_human: None,
                snapshot_field_count: None,
                snapshot_tags: None,
                snapshot_fields: None,
                diff_html: None,
                field_name: None,
                denial_reason: Some("Missing citation".to_string()),
                denial_silent: true,
            },
            NoteHistoryEvent {
                id: 1,
                version: 1,
                event_type: "field_change_denied".to_string(),
                actor_user_id: Some(7),
                actor_username: Some("mod_alice".to_string()),
                actor_username_url: Some("mod_alice".to_string()),
                commit_id: Some(99),
                approved: Some(false),
                old_value: None,
                new_value: None,
                created_at: "2026-12-16 20:00:00".to_string(),
                old_human: None,
                new_human: None,
                snapshot_field_count: None,
                snapshot_tags: None,
                snapshot_fields: None,
                diff_html: None,
                field_name: Some("Front".to_string()),
                denial_reason: None,
                denial_silent: false,
            },
        ];

        let groups = group_note_history_events(&events);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].denied);
        assert_eq!(groups[0].reviewer_username.as_deref(), Some("mod_alice"));
        assert_eq!(groups[0].denial_reason.as_deref(), Some("Missing citation"));
        assert!(groups[0].denial_silent);
        assert_eq!(groups[0].events.len(), 1);
    }

    #[test]
    fn summarize_event_sanitizes_html_and_preserves_safe_formatting() {
        let dirty = json!({
            "content": "<b>Bold</b><script>alert(1)</script><img src=\"pic.jpg\" onerror=\"evil()\">"
        });
        let cleaned = summarize_event("field_updated", Some(&dirty), "new").unwrap();
        assert!(cleaned.contains("<b>Bold</b>"));
        assert!(!cleaned.contains("<script"));
        assert!(!cleaned.contains("onerror"));
        assert!(cleaned.contains("pic.jpg"));

        let denied_dirty = json!({
            "had_current": true,
            "current_content": "<i>Old</i><script>x()</script>",
            "denied_content": "<b>Proposed</b><img src=\"a.png\" onerror=\"y()\">"
        });
        let old_clean = summarize_event("field_change_denied", Some(&denied_dirty), "old").unwrap();
        let new_clean = summarize_event("field_change_denied", Some(&denied_dirty), "new").unwrap();
        assert_eq!(old_clean, "<i>Old</i>");
        assert!(new_clean.contains("<b>Proposed</b>"));
        assert!(!new_clean.contains("onerror"));
    }

    #[test]
    fn compute_diff_html_supports_field_change_denied_only_when_had_current() {
        let with_current = json!({
            "had_current": true,
            "current_content": "<b>Alpha</b> beta",
            "denied_content": "<b>Alpha</b> gamma<script>evil()</script>"
        });
        let diff = compute_diff_html("field_change_denied", Some(&with_current), None).unwrap();
        assert!(diff.contains("<del") || diff.contains("<ins"));
        assert!(!diff.contains("<script"));

        let without_current = json!({
            "had_current": false,
            "denied_content": "New field content"
        });
        assert!(compute_diff_html("field_change_denied", Some(&without_current), None).is_none());
    }

    #[test]
    fn build_snapshot_fields_resolves_names_and_sanitizes_content() {
        let snapshot = json!({
            "fields": [
                {"position": 0, "content": "<b>Front</b><script>boom()</script>"},
                {"position": 1, "name": "Custom Back", "content": "<img src=\"img.png\" onerror=\"x\">"}
            ]
        });
        let mut field_map = HashMap::new();
        field_map.insert(0_u32, "Front".to_string());
        field_map.insert(1_u32, "Back".to_string());

        let created = build_snapshot_fields("note_created", None, Some(&snapshot), |p| {
            field_map.get(&p).cloned()
        })
        .unwrap();
        assert_eq!(created.len(), 2);
        assert_eq!(created[0].name.as_deref(), Some("Front"));
        assert_eq!(created[0].content_html, "<b>Front</b>");
        assert_eq!(created[1].name.as_deref(), Some("Custom Back"));
        assert!(!created[1].content_html.contains("onerror"));
        assert!(created[1].content_html.contains("img.png"));

        let denied = build_snapshot_fields("note_denied", Some(&snapshot), None, |p| {
            field_map.get(&p).cloned()
        })
        .unwrap();
        assert_eq!(denied.len(), 2);
        assert_eq!(denied[0].name.as_deref(), Some("Front"));
    }

    #[test]
    fn visible_actor_username_redacts_third_party_and_silent_reviewers() {
        let maintainer = HistoryViewer {
            user_id: 1,
            is_maintainer: true,
        };
        let other = HistoryViewer {
            user_id: 2,
            is_maintainer: false,
        };

        assert_eq!(
            visible_actor_username(Some("mod_alice".to_string()), true, maintainer, false)
                .as_deref(),
            Some("mod_alice")
        );
        assert_eq!(
            visible_actor_username(Some("mod_alice".to_string()), false, other, true).as_deref(),
            Some("mod_alice")
        );
        assert_eq!(
            visible_actor_username(Some("mod_alice".to_string()), true, other, true),
            None
        );
        assert_eq!(
            visible_actor_username(Some("mod_alice".to_string()), false, other, false),
            None
        );
    }

    #[test]
    fn scrub_denial_metadata_strips_hidden_reason_and_silent_fields() {
        let raw = json!({"commit_state": "denied", "reason": "Internal", "silent": true});
        let scrubbed_all = scrub_denial_metadata(Some(raw.clone()), false, false).unwrap();
        assert_eq!(scrubbed_all, json!({"commit_state": "denied"}));

        let only_meta = json!({"reason": "Internal", "silent": true});
        assert_eq!(scrub_denial_metadata(Some(only_meta), false, false), None);

        let keep_reason = scrub_denial_metadata(Some(raw), true, false).unwrap();
        assert_eq!(
            keep_reason,
            json!({"commit_state": "denied", "reason": "Internal"})
        );
    }

    #[test]
    fn group_note_history_events_propagates_item_level_approval_and_denial() {
        let events = vec![
            NoteHistoryEvent {
                id: 2,
                version: 2,
                event_type: "field_change_denied".to_string(),
                actor_user_id: Some(7),
                actor_username: Some("mod_alice".to_string()),
                actor_username_url: Some("mod_alice".to_string()),
                commit_id: Some(50),
                approved: Some(false),
                old_value: None,
                new_value: None,
                created_at: "2026-12-16 20:00:00".to_string(),
                old_human: None,
                new_human: None,
                snapshot_field_count: None,
                snapshot_tags: None,
                snapshot_fields: None,
                diff_html: None,
                field_name: Some("Front".to_string()),
                denial_reason: Some("Out of scope".to_string()),
                denial_silent: false,
            },
            NoteHistoryEvent {
                id: 1,
                version: 1,
                event_type: "tag_added".to_string(),
                actor_user_id: Some(7),
                actor_username: Some("mod_alice".to_string()),
                actor_username_url: Some("mod_alice".to_string()),
                commit_id: Some(50),
                approved: Some(true),
                old_value: None,
                new_value: None,
                created_at: "2026-12-16 19:59:00".to_string(),
                old_human: None,
                new_human: Some("#anatomy".to_string()),
                snapshot_field_count: None,
                snapshot_tags: None,
                snapshot_fields: None,
                diff_html: None,
                field_name: None,
                denial_reason: None,
                denial_silent: false,
            },
        ];

        let groups = group_note_history_events(&events);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].approved);
        assert!(groups[0].denied);
        assert_eq!(groups[0].reviewer_username.as_deref(), Some("mod_alice"));
        assert_eq!(groups[0].denial_reason.as_deref(), Some("Out of scope"));
    }
}
