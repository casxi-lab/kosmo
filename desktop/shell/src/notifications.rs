//! Bounded, non-focus-stealing notification queue view model for `kosmo-shell`.
//!
//! Notifications are sanitized (stripping all Unicode control characters plus
//! Unicode line and paragraph separators `U+2028`/`U+2029`, and additionally
//! stripping whitespace and `'|'` from `source`), truncated on UTF-8 character
//! boundaries to fixed byte limits, stored in a bounded FIFO queue
//! (`MAX_NOTIFICATION_QUEUE = 8`), and surfaced only inside the shell's
//! existing status bar without altering focus or opening overlays.

use std::collections::VecDeque;

use kosmo_sdk::kosmo_types::MonoTime;

/// Maximum number of notifications retained simultaneously in [`NotificationQueue`].
pub const MAX_NOTIFICATION_QUEUE: usize = 8;

/// Maximum UTF-8 byte length of a notification's sanitized `source` field.
pub const MAX_NOTICE_SOURCE_BYTES: usize = 32;

/// Maximum UTF-8 byte length of a notification's sanitized `title` field.
pub const MAX_NOTICE_TITLE_BYTES: usize = 64;

/// Maximum UTF-8 byte length of a notification's sanitized `body` field.
pub const MAX_NOTICE_BODY_BYTES: usize = 160;

/// Priority classification for a shell notification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NoticePriority {
    /// Informational notification.
    #[default]
    Info,
    /// Warning notification.
    Warning,
    /// Urgent notification.
    Urgent,
}

impl NoticePriority {
    /// Canonical lowercase label used in deterministic records.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Urgent => "urgent",
        }
    }
}

/// Unsanitized input payload submitted to [`NotificationQueue::push`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationInput {
    /// Originating component or application name.
    pub source: String,
    /// Short single-line summary title.
    pub title: String,
    /// Supplemental single-line message body.
    pub body: String,
    /// Notification priority level.
    pub priority: NoticePriority,
}

impl NotificationInput {
    /// Creates a new notification input payload.
    pub fn new(
        source: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
        priority: NoticePriority,
    ) -> Self {
        Self {
            source: source.into(),
            title: title.into(),
            body: body.into(),
            priority,
        }
    }
}

/// Sanitized, bounded notification entry stored inside [`NotificationQueue`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationItem {
    /// Monotonically increasing identifier assigned starting from `1`.
    pub id: u64,
    /// Sanitized source identifier (at most [`MAX_NOTICE_SOURCE_BYTES`] UTF-8 bytes,
    /// with control characters, whitespace, and `'|'` removed).
    pub source: String,
    /// Sanitized title (at most [`MAX_NOTICE_TITLE_BYTES`] UTF-8 bytes).
    pub title: String,
    /// Sanitized body (at most [`MAX_NOTICE_BODY_BYTES`] UTF-8 bytes).
    pub body: String,
    /// Priority classification.
    pub priority: NoticePriority,
    /// Caller-supplied monotonic timestamp.
    pub timestamp: MonoTime,
}

/// Result returned by [`NotificationQueue::push`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NoticePushOutcome {
    /// Identifier assigned to the newly enqueued notification.
    pub id: u64,
    /// Identifier of the oldest notification dropped on overflow, if the queue was full.
    pub dropped_oldest: Option<u64>,
}

const fn is_disallowed_notice_char(ch: char) -> bool {
    ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')
}

fn sanitize_with_filter(raw: &str, max_bytes: usize, skip: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    for ch in raw.chars() {
        if skip(ch) {
            continue;
        }
        let ch_len = ch.len_utf8();
        if out.len().saturating_add(ch_len) > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

/// Strips all Unicode control characters (`char::is_control`) and Unicode line
/// and paragraph separators (`U+2028`, `U+2029`) from `raw`, and truncates the
/// result on a UTF-8 character boundary to at most `max_bytes`.
pub fn sanitize_notice_field(raw: &str, max_bytes: usize) -> String {
    sanitize_with_filter(raw, max_bytes, is_disallowed_notice_char)
}

fn sanitize_notice_source(raw: &str, max_bytes: usize) -> String {
    sanitize_with_filter(raw, max_bytes, |ch| {
        is_disallowed_notice_char(ch) || ch.is_whitespace() || ch == '|'
    })
}

/// Bounded FIFO notification queue maintaining exact accounting invariants.
///
/// Always preserves `self.len() <= MAX_NOTIFICATION_QUEUE`, and for fewer than
/// `u64::MAX` pushes (before internal saturating `u64` counters saturate)
/// preserves:
/// - `self.total_enqueued() == self.len() as u64 + self.dismissed_count() + self.dropped_count()`
/// - strictly increasing `id` values across all retained items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationQueue {
    items: VecDeque<NotificationItem>,
    next_id: u64,
    total_enqueued: u64,
    dropped_count: u64,
    dismissed_count: u64,
}

impl Default for NotificationQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl NotificationQueue {
    /// Creates an empty notification queue with `next_id` starting at `1`.
    pub const fn new() -> Self {
        Self {
            items: VecDeque::new(),
            next_id: 1,
            total_enqueued: 0,
            dropped_count: 0,
            dismissed_count: 0,
        }
    }

    /// Retained notifications in oldest-to-newest FIFO order.
    pub fn items(&self) -> &VecDeque<NotificationItem> {
        &self.items
    }

    /// Number of currently retained notifications (`<= MAX_NOTIFICATION_QUEUE`).
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` when no notifications are currently retained.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Total number of notifications ever pushed into this queue.
    pub const fn total_enqueued(&self) -> u64 {
        self.total_enqueued
    }

    /// Total number of oldest notifications dropped due to queue-capacity overflow.
    pub const fn dropped_count(&self) -> u64 {
        self.dropped_count
    }

    /// Total number of notifications explicitly dismissed by identifier.
    pub const fn dismissed_count(&self) -> u64 {
        self.dismissed_count
    }

    /// Most recently pushed retained notification, if any.
    pub fn latest(&self) -> Option<&NotificationItem> {
        self.items.back()
    }

    /// Looks up a retained notification by `id`.
    pub fn get(&self, id: u64) -> Option<&NotificationItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// Sanitizes and enqueues `input` with `timestamp`.
    ///
    /// When the queue is already at [`MAX_NOTIFICATION_QUEUE`], evicts the
    /// oldest front entry first, increments `dropped_count`, and records its
    /// identifier in [`NoticePushOutcome::dropped_oldest`].
    pub fn push(&mut self, input: NotificationInput, timestamp: MonoTime) -> NoticePushOutcome {
        let dropped_oldest = if self.items.len() >= MAX_NOTIFICATION_QUEUE {
            self.items.pop_front().map(|oldest| {
                self.dropped_count = self.dropped_count.saturating_add(1);
                oldest.id
            })
        } else {
            None
        };

        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.total_enqueued = self.total_enqueued.saturating_add(1);

        let item = NotificationItem {
            id,
            source: sanitize_notice_source(&input.source, MAX_NOTICE_SOURCE_BYTES),
            title: sanitize_notice_field(&input.title, MAX_NOTICE_TITLE_BYTES),
            body: sanitize_notice_field(&input.body, MAX_NOTICE_BODY_BYTES),
            priority: input.priority,
            timestamp,
        };
        self.items.push_back(item);

        NoticePushOutcome { id, dropped_oldest }
    }

    /// Dismisses the retained notification matching `id`.
    ///
    /// Returns `true` and increments `dismissed_count` when found; returns
    /// `false` without mutating state when `id` is not present.
    pub fn dismiss(&mut self, id: u64) -> bool {
        let Some(pos) = self.items.iter().position(|item| item.id == id) else {
            return false;
        };
        let _ = self.items.remove(pos);
        self.dismissed_count = self.dismissed_count.saturating_add(1);
        true
    }

    /// Compact single-line status-bar notification summary when non-empty.
    pub fn status_segment(&self) -> Option<String> {
        let latest = self.items.back()?;
        let mut out = format!("notice({}) #{}", self.items.len(), latest.id);
        if !latest.title.is_empty() {
            out.push(' ');
            out.push_str(&latest.title);
        }
        Some(out)
    }

    /// Canonical single-line record lines emitted when `total_enqueued() > 0`.
    ///
    /// Every field is single-line sanitized (no control characters or
    /// `U+2028`/`U+2029`), and `source` additionally contains no whitespace or
    /// `'|'` so the `"source=... | title=... | body=..."` delimiter layout
    /// cannot be spoofed by `source`.
    pub fn record_lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(1 + self.items.len());
        lines.push(format!(
            "notifications count={} dropped={} dismissed={} total={}",
            self.items.len(),
            self.dropped_count,
            self.dismissed_count,
            self.total_enqueued,
        ));
        for item in &self.items {
            lines.push(format!(
                "notice id={} priority={} ts={} source={} | title={} | body={}",
                item.id,
                item.priority.as_str(),
                item.timestamp.as_nanos(),
                item.source,
                item.title,
                item.body,
            ));
        }
        lines
    }
}
