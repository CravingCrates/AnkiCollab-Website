use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub type Return<T> = Result<T, crate::error::Error>;
pub type DeckHash = String;
pub type UserId = i32;
pub type DeckId = i64;
pub type NoteId = i64;
pub type FieldId = i64;

/* Notes */
#[derive(Serialize)]
pub struct Note {
    pub id: i64,
    pub guid: String,
    pub status: i32,
    pub last_update: String,
    pub fields: String,
}

#[derive(Serialize)]
pub struct ReviewOverview {
    pub id: i64,
    pub guid: String,
    pub full_path: String,
    pub status: i32, // 0 = new card, 1 = published, but suggestions
    pub last_update: String,
    pub fields: String,
}

#[derive(Clone, Serialize)]
pub struct SnapshotField {
    pub name: Option<String>,
    pub content_html: String,
}

#[derive(Clone, Serialize)]
pub struct NoteHistoryEvent {
    pub id: i64,
    pub version: i64,
    pub event_type: String,
    pub actor_user_id: Option<i32>,
    pub actor_username: Option<String>,
    pub actor_username_url: Option<String>,
    pub commit_id: Option<i32>,
    pub approved: Option<bool>,
    pub old_value: Option<serde_json::Value>,
    pub new_value: Option<serde_json::Value>,
    pub created_at: String,
    pub old_human: Option<String>,
    pub new_human: Option<String>,
    pub snapshot_field_count: Option<usize>,
    pub snapshot_tags: Option<Vec<String>>,
    pub snapshot_fields: Option<Vec<SnapshotField>>,
    pub diff_html: Option<String>,
    pub field_name: Option<String>,
    pub denial_reason: Option<String>,
    pub denial_silent: bool,
}

#[derive(Clone, Serialize, Default)]
pub struct NoteHistoryGroup {
    pub commit_id: Option<i32>,
    pub approved: bool,
    pub denied: bool,
    pub reviewer_username: Option<String>,
    pub commit_author: Option<String>,
    pub commit_rationale: Option<String>,
    pub denial_reason: Option<String>,
    pub denial_silent: bool,
    pub events: Vec<NoteHistoryEvent>,
}

#[derive(Serialize)]
pub struct CommitsOverview {
    pub id: i32,
    pub rationale: String,
    pub commit_info: String,
    pub timestamp: String,
    pub deck: String,
    pub user: String,
}

#[derive(Serialize)]
pub struct FieldsReviewInfo {
    pub id: i64,
    pub position: u32,
    pub content: String,
    pub reviewed_content: String,
    pub diff: String,
}

#[derive(Serialize)]
pub struct CommitData {
    pub commit_id: i32,
    // all these fields are note_x fields.
    pub id: i64,
    pub guid: String,
    pub deck: String,
    pub owner: i32,
    pub note_model: i64,
    pub last_update: String,
    pub reviewed: bool,
    pub delete_req: bool,
    pub move_req: Option<NoteMoveReq>,
    pub fields: Vec<FieldsReviewInfo>,
    pub new_tags: Vec<TagsInfo>,
    pub removed_tags: Vec<TagsInfo>,
    pub reviewed_fields: Vec<FieldsInfo>,
    pub reviewed_tags: Vec<TagsInfo>,
}

#[derive(Serialize)]
pub struct CommitNotesPage {
    pub total: i64,
    pub offset: i64,
    pub limit: i64,
    pub next_offset: Option<i64>,
    pub notes: Vec<CommitData>,
}

#[derive(Serialize)]
pub struct FieldsInfo {
    pub id: i64,
    pub position: u32,
    pub content: String,
    pub inherited: bool,
}

#[derive(Serialize)]
pub struct TagsInfo {
    pub id: i64,
    pub content: String,
    pub inherited: bool,
    pub commit_id: i32,
}

#[derive(Serialize)]
pub struct NoteData {
    pub id: i64,
    pub guid: String,
    pub owner: i32,
    pub deck: String,
    pub last_update: String,
    pub reviewed: bool,
    pub delete_req: bool,
    pub is_inherited: bool,
    pub reviewed_fields: Vec<FieldsInfo>,
    pub reviewed_tags: Vec<TagsInfo>,
    pub unconfirmed_fields: Vec<FieldSuggestionInfo>,
    pub new_tags: Vec<TagsInfo>,
    pub removed_tags: Vec<TagsInfo>,
    pub note_model_fields: Vec<String>,
    pub note_move_decks: Vec<NoteMoveReq>,
}

#[derive(Clone, Serialize)]
pub struct CommitHistoryEvent {
    pub id: i64,
    pub version: i64,
    pub event_type: String,
    pub actor_username: Option<String>,
    pub actor_username_url: Option<String>,
    pub created_at: String,
    pub approved: Option<bool>,
    pub old_value: Option<serde_json::Value>,
    pub new_value: Option<serde_json::Value>,
    pub old_human: Option<String>,
    pub new_human: Option<String>,
    pub diff_html: Option<String>,
    pub field_name: Option<String>,
    pub denial_reason: Option<String>,
    pub denial_silent: bool,
    pub snapshot_field_count: Option<usize>,
    pub snapshot_tags: Option<Vec<String>>,
    pub snapshot_fields: Option<Vec<SnapshotField>>,
}

#[derive(Clone, Serialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct CommitHistoryNote {
    pub note_id: i64,
    pub note_exists: bool,
    pub min_version: i64,
    pub max_version: i64,
    pub event_types: Vec<String>,
    pub events: Vec<CommitHistoryEvent>,
    pub field_added: usize,
    pub field_updated: usize,
    pub field_removed: usize,
    pub tag_added: usize,
    pub tag_removed: usize,
    pub suggestion_edited: usize,
    pub denied_count: usize,
    pub moved: bool,
    pub deleted: bool,
    pub denied: bool,
}

#[derive(Clone, Serialize)]
pub struct CommitAuditEntry {
    pub id: i64,
    pub event_type: String,
    pub label: String,
    pub tone: String,
    pub actor_username: Option<String>,
    pub actor_username_url: Option<String>,
    pub reason: Option<String>,
    pub silent: bool,
    pub affected_notes: i32,
    pub created_at: String,
}

#[derive(Clone, Serialize)]
pub struct CommitHistorySummary {
    pub commit_id: i32,
    pub deck_id: i64,
    pub deck_hash: String,
    pub deck_name: String,
    pub author_username: String,
    pub author_user_id: Option<i32>,
    pub rationale: String,
    pub commit_info: String,
    pub submitted_at: String,
    pub is_pending: bool,
}

#[derive(Clone, Serialize)]
pub struct CommitHistoryData {
    pub summary: CommitHistorySummary,
    pub audit_entries: Vec<CommitAuditEntry>,
    pub notes: Vec<CommitHistoryNote>,
    pub can_view_maintainer_audit: bool,
    pub events_truncated: bool,
}

#[derive(Serialize)]
pub struct FieldSuggestionInfo {
    pub id: i64,
    pub position: u32,
    pub commit_id: i32,
    pub content: String,
    pub diff: String,
}

#[derive(Serialize)]
pub struct NoteMoveReq {
    pub id: i32,
    pub path: String,
}

/* Decks */
#[derive(Serialize)]
pub struct BasicDeckInfo {
    pub name: String,
    pub human_hash: String,
}

#[derive(Serialize)]
pub struct DeckOverview {
    pub owner: i32,
    pub desc: String,
    pub name: String,
    pub hash: String,
    pub last_update: String,
    pub id: i64,
    pub notes: String,
    pub children: Vec<BasicDeckInfo>,
    pub subscriptions: i64,
    pub stats_enabled: bool,
}

#[derive(Serialize)]
pub struct NoteModelFieldInfo {
    pub id: i64,
    pub name: String,
    pub protected: bool,
}

#[derive(Deserialize, Serialize)]
pub struct ErrorPayload {
    pub status: String,
    pub message: String,
}

#[derive(Serialize)]
pub struct NoteModel {
    pub id: i64,
    pub fields: Vec<NoteModelFieldInfo>,
    pub name: String,
}

#[derive(Deserialize, Serialize)]
pub struct EditDecksData {
    pub description: String,
    #[serde(default)]
    pub custom_css: Option<String>,
    pub hash: String,
    pub is_private: bool,
    pub prevent_subdecks: bool,
    pub restrict_notetypes: bool,
    pub changelog: String,
}

#[derive(Deserialize, Serialize)]
pub struct ChangelogInfo {
    pub id: i64,
    pub message: String,
    pub timestamp: String,
}

#[derive(Deserialize, Serialize)]
pub struct UpdateMaintainer {
    pub deck: String,
    pub username: String,
    pub action: i32, // 1 = add, 0 = remove
}

#[derive(Deserialize, Serialize)]
pub struct UpdateOptionalTag {
    pub deck: String,
    pub taggroup: String,
    pub action: i32, // 1 = add, 0 = remove
}

/// Request payload for adding a tag suggestion to a note within a commit
#[derive(Deserialize)]
pub struct AddTagSuggestionRequest {
    pub note_id: i64,
    pub commit_id: i32,
    pub content: String,
    pub action: bool, // true = add, false = remove
}

/// Response for add tag suggestion
#[derive(Serialize)]
pub struct AddTagSuggestionResponse {
    pub success: bool,
    pub tag_id: Option<i64>,
}

#[derive(Deserialize, Serialize)]
pub struct UpdateFieldSuggestion {
    pub field_id: i64,
    pub content: String,
}

/// Request payload for batch creating/updating field suggestions
#[derive(Deserialize, Serialize)]
pub struct BatchFieldSuggestionRequest {
    pub note_id: i64,
    pub commit_id: i32,
    pub fields: Vec<FieldSuggestionUpdate>,
}

/// A single field update within a batch request
#[derive(Deserialize, Serialize)]
pub struct FieldSuggestionUpdate {
    pub position: u32,
    pub content: String,
}

/// Response for batch field suggestion updates
#[derive(Serialize)]
pub struct BatchFieldSuggestionResponse {
    pub success: bool,
    pub updated_count: usize,
    pub created_count: usize,
    pub fields: Vec<FieldUpdateResult>,
}

/// Result for each field in the batch response
#[derive(Serialize)]
pub struct FieldUpdateResult {
    pub position: u32,
    pub field_id: i64,
    pub action: String, // "created", "updated", "unchanged"
    pub diff_html: String,
}

/// Response for getting all fields of a note for editing
#[derive(Serialize)]
pub struct AllFieldsForEditResponse {
    pub note_id: i64,
    pub commit_id: i32,
    pub note_reviewed: bool,
    pub fields: Vec<EditableFieldInfo>,
}

/// Information about a single editable field
#[derive(Serialize)]
pub struct EditableFieldInfo {
    pub position: u32,
    pub name: String,
    pub reviewed_content: String,
    pub suggestion_content: Option<String>,
    pub suggestion_id: Option<i64>,
    pub inherited: bool,
    pub has_other_suggestions: bool,
}

#[derive(Deserialize, Serialize)]
pub struct UpdateNotetype {
    pub items: HashMap<i64, bool>,
    pub styling: String,
    pub notetype_id: i64,
    pub templates: Vec<UpdateNotetypeTemplate>,
}

#[derive(Deserialize, Serialize)]
pub struct UpdateNotetypeTemplate {
    pub front: String,
    pub back: String,
    pub template_id: i64,
    pub name: String,
}

#[derive(Deserialize, Serialize)]
pub struct NotetypeOverview {
    pub id: i64,
    pub name: String,
    pub notecount: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeckStatsInfo {
    pub hash: String,
    pub path: String,
    pub prefix_path: String,
    pub leaf_name: String,
    pub depth: usize,
    pub retention: Option<f32>,
    pub tracked_notes: i64,
    pub total_notes: i64,
    pub coverage_pct: f64,
    pub lapses_avg: Option<f64>,
    pub reps_avg: Option<f64>,
    pub leech_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteStatsInfo {
    pub id: i64,
    pub fields: String,
    pub lapses: f32,
    pub reps: f32,
    pub retention: f32,
    pub sample_size: i32,
    pub retention_stddev: Option<f32>,
    pub subdeck_path: String,
    pub subdeck_prefix: String,
    pub subdeck_leaf: String,
    pub has_pending_suggestion: bool,
    pub last_updated: Option<String>,
    pub days_since_update: Option<i64>,
    pub revised_recently: bool,
    pub is_leech: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeckBaseStatsInfo {
    pub note_count: i32,
    pub total_reviewed_notes: i64,
    pub coverage_pct: f64,
    pub lapses_avg: f64,
    pub reps_avg: f64,
    pub retention_avg: f32,
    pub contributor_count: i64,
    pub median_sample_size: f64,
    pub leech_count: i64,
    pub recently_revised_struggling: i64,
    pub trend_delta_30d: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionBucket {
    pub label: String,
    pub range_key: String,
    pub all_count: i64,
    pub confident_count: i64,
    pub tone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionTrendPoint {
    pub captured_on: String,
    pub avg_retention: f32,
    pub avg_lapses: f32,
    pub tracked_notes: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagStatsInfo {
    pub tag: String,
    pub prefix: String,
    pub leaf: String,
    pub note_count: i64,
    pub avg_retention: f64,
    pub avg_lapses: f64,
    pub avg_reps: f64,
    pub leech_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotetypeStatsInfo {
    pub name: String,
    pub note_count: i64,
    pub avg_retention: f64,
    pub avg_lapses: f64,
    pub avg_reps: f64,
}

#[derive(Serialize, Deserialize)]
pub struct PresignedURLRequest {
    pub filename: String,
    pub context_type: String,
    pub context_id: String, // Note id
}

#[derive(Serialize, Deserialize)]
pub struct PresignedURLResponse {
    pub success: bool,
    pub presigned_url: String,
}

// Bulk note action (approve/deny selected notes)
#[derive(Deserialize)]
pub struct BulkNoteActionRequest {
    pub note_ids: Vec<i64>,
    pub action: String, // "approve" or "deny"
    pub silent: Option<bool>,
    pub reason: Option<String>,
}

#[derive(Default, Deserialize)]
pub struct CommitDecisionRequest {
    pub silent: Option<bool>,
    pub reason: Option<String>,
}

#[derive(Serialize)]
pub struct BulkNoteActionFailure {
    pub id: i64,
    pub reason: String,
}

#[derive(Serialize)]
pub struct BulkNoteActionResponse {
    pub succeeded: Vec<i64>,
    pub failed: Vec<BulkNoteActionFailure>,
}

#[derive(Serialize)]
pub struct NotificationItem {
    pub id: i32,
    pub commit_id: i32,
    pub deck_id: i64,
    pub deck_name: String,
    pub status: String,
    pub reason: Option<String>,
    pub created_at: String,
    pub is_read: bool,
}

#[derive(Serialize)]
pub struct NotificationDeckGroup {
    pub deck_id: i64,
    pub deck_name: String,
    pub approved_count: i64,
    pub denied_count: i64,
    pub notifications: Vec<NotificationItem>,
}

#[derive(Serialize)]
pub struct NotificationUnreadResponse {
    pub unread_count: i64,
    pub groups: Vec<NotificationDeckGroup>,
}

#[derive(Serialize)]
pub struct NotificationHistoryResponse {
    pub total: i64,
    pub offset: i64,
    pub limit: i64,
    pub items: Vec<NotificationItem>,
}

#[derive(Deserialize)]
pub struct NotificationMarkReadRequest {
    pub ids: Vec<i32>,
}

#[derive(Serialize)]
pub struct NotificationMarkReadResponse {
    pub updated: u64,
}

// Subscription policy API
#[derive(Serialize, Deserialize, Clone)]
pub struct SubscriptionPolicyItem {
    pub notetype_id: i64,
    pub subscribed_fields: Option<Vec<i32>>, // None = subscribe all; Some(vec) = only these positions; no row = local-only
}

#[derive(Serialize, Deserialize)]
pub struct SubscriptionPolicyGetResponse {
    pub policies: Vec<SubscriptionPolicyItem>,
}

#[derive(Serialize, Deserialize)]
pub struct SubscriptionPolicyPostRequest {
    pub subscriber_deck_hash: String,
    pub base_deck_hash: String,
    pub policies: Vec<SubscriptionPolicyItem>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_decks_data_deserializes_with_optional_custom_css() {
        let with_custom_css = r#"{
            "description": "<p>Updated</p>",
            "custom_css": ".container { max-width: 950px; }",
            "hash": "abc123",
            "is_private": false,
            "prevent_subdecks": true,
            "restrict_notetypes": false,
            "changelog": ""
        }"#;
        let parsed: EditDecksData = serde_json::from_str(with_custom_css).unwrap();
        assert_eq!(parsed.description, "<p>Updated</p>");
        assert_eq!(
            parsed.custom_css.as_deref(),
            Some(".container { max-width: 950px; }")
        );
        assert!(parsed.prevent_subdecks);

        let without_custom_css = r#"{
            "description": "<p>Legacy</p>",
            "hash": "abc123",
            "is_private": true,
            "prevent_subdecks": false,
            "restrict_notetypes": true,
            "changelog": "Updated settings"
        }"#;
        let parsed_legacy: EditDecksData = serde_json::from_str(without_custom_css).unwrap();
        assert_eq!(parsed_legacy.description, "<p>Legacy</p>");
        assert_eq!(parsed_legacy.custom_css, None);
        assert!(parsed_legacy.is_private);
        assert!(parsed_legacy.restrict_notetypes);
    }
}
