// Copyright 2024 mazao
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! 事件采集、有界队列、批量持久化、查询与导出

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast};

use crate::domain::{
    EventFilter, EventPage, EventQuery, EventStats, RedactionConfig, RequestEvent, now_ms,
};
use crate::error::{MockproxyrsError, Result};
use crate::event::redact::{
    EventServiceConfig, estimate_event_bytes, mcp_safe_view, process_draft,
};
use crate::event::types::{EventDraft, EventSink};
use crate::repository::MockRepository;

const BATCH_MAX: usize = 50;
const BATCH_WAIT_MS: u64 = 100;

struct QueueState {
    events: VecDeque<RequestEvent>,
    bytes: usize,
}

/// 事件服务（唯一脱敏/截断点 + 有界同步队列 + 批量持久化）
pub struct EventService {
    repo: Arc<dyn MockRepository>,
    config: Arc<ArcSwap<EventServiceConfig>>,
    service_redactions: Arc<std::sync::RwLock<HashMap<String, RedactionConfig>>>,
    queue: Arc<Mutex<QueueState>>,
    notify: Arc<Notify>,
    broadcast: broadcast::Sender<RequestEvent>,
    dropped: AtomicU64,
    persisted: AtomicU64,
    store_errors: AtomicU64,
}

impl EventService {
    pub fn new(repo: Arc<dyn MockRepository>, config: EventServiceConfig) -> Arc<Self> {
        let (broadcast, _) = broadcast::channel(512);
        Arc::new(Self {
            repo,
            config: Arc::new(ArcSwap::from_pointee(config)),
            service_redactions: Arc::new(std::sync::RwLock::new(HashMap::new())),
            queue: Arc::new(Mutex::new(QueueState {
                events: VecDeque::new(),
                bytes: 0,
            })),
            notify: Arc::new(Notify::new()),
            broadcast,
            dropped: AtomicU64::new(0),
            persisted: AtomicU64::new(0),
            store_errors: AtomicU64::new(0),
        })
    }

    pub fn config(&self) -> Arc<EventServiceConfig> {
        self.config.load_full()
    }

    pub fn update_config(&self, config: EventServiceConfig) {
        self.config.store(Arc::new(config));
    }

    pub fn set_service_redaction(&self, service_id: &str, redaction: Option<RedactionConfig>) {
        let mut map = self.service_redactions.write().unwrap();
        match redaction {
            Some(r) => {
                map.insert(service_id.to_string(), r);
            }
            None => {
                map.remove(service_id);
            }
        }
    }

    pub fn remove_service_redaction(&self, service_id: &str) {
        self.service_redactions.write().unwrap().remove(service_id);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RequestEvent> {
        self.broadcast.subscribe()
    }

    pub fn stats(&self) -> EventStats {
        let q = self.queue.lock().unwrap();
        EventStats {
            queued: q.events.len(),
            queued_bytes: q.bytes,
            dropped: self.dropped.load(Ordering::Relaxed),
            persisted: self.persisted.load(Ordering::Relaxed),
            store_errors: self.store_errors.load(Ordering::Relaxed),
        }
    }

    fn enqueue(&self, event: RequestEvent) {
        let config = self.config.load();
        let max_count = config.queue_max_count.max(1);
        let max_bytes = config.queue_max_bytes.max(1);
        let event_bytes = estimate_event_bytes(&event);
        if event_bytes > max_bytes {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        {
            let mut q = self.queue.lock().unwrap();
            while q.events.len() >= max_count || q.bytes + event_bytes > max_bytes {
                if let Some(old) = q.events.pop_front() {
                    q.bytes = q.bytes.saturating_sub(estimate_event_bytes(&old));
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                } else {
                    break;
                }
            }
            q.events.push_back(event);
            q.bytes += event_bytes;
        }
        self.notify.notify_one();
    }

    fn take_batch(&self) -> Vec<RequestEvent> {
        let mut q = self.queue.lock().unwrap();
        let take = q.events.len().min(BATCH_MAX);
        let mut out = Vec::with_capacity(take);
        for _ in 0..take {
            if let Some(e) = q.events.pop_front() {
                q.bytes = q.bytes.saturating_sub(estimate_event_bytes(&e));
                out.push(e);
            }
        }
        out
    }

    async fn persist_batch(&self, batch: Vec<RequestEvent>) {
        if batch.is_empty() {
            return;
        }
        match self.repo.insert_events(&batch).await {
            Ok(()) => {
                self.persisted
                    .fetch_add(batch.len() as u64, Ordering::Relaxed);
                for event in batch {
                    let _ = self.broadcast.send(event);
                }
            }
            Err(e) => {
                self.store_errors.fetch_add(1, Ordering::Relaxed);
                log::warn!("event batch persist failed: {}", e);
            }
        }
    }

    /// 启动后台 worker（batch 50 / 100ms）
    pub fn spawn_worker(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let this = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = this.notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(BATCH_WAIT_MS)) => {}
                }
                loop {
                    let batch = this.take_batch();
                    if batch.is_empty() {
                        break;
                    }
                    this.persist_batch(batch).await;
                    if this.queue.lock().unwrap().events.is_empty() {
                        break;
                    }
                }
            }
        })
    }

    /// 退出前尽量 flush（有界等待）
    pub async fn flush(&self) {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        loop {
            let batch = self.take_batch();
            if batch.is_empty() {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                self.dropped
                    .fetch_add(batch.len() as u64, Ordering::Relaxed);
                break;
            }
            self.persist_batch(batch).await;
        }
    }

    pub fn mcp_safe_view(&self, event: &RequestEvent) -> RequestEvent {
        let config = self.config.load();
        let redaction = self
            .service_redactions
            .read()
            .unwrap()
            .get(&event.service_id)
            .cloned();
        mcp_safe_view(event, &config, redaction.as_ref())
    }

    pub async fn query_events(&self, query: EventQuery) -> Result<EventPage> {
        if let Some(limit) = query.limit
            && (limit == 0 || limit > 200)
        {
            return Err(MockproxyrsError::Config(
                "EVENT_QUERY_INVALID: limit must be 1..=200".into(),
            ));
        }
        if let Some(cursor) = &query.cursor {
            let ok = cursor
                .split_once(':')
                .map(|(ts, id)| ts.parse::<i64>().is_ok() && !id.is_empty())
                .unwrap_or(false);
            if !ok {
                return Err(MockproxyrsError::Config(
                    "EVENT_QUERY_INVALID: invalid cursor".into(),
                ));
            }
        }
        self.repo.query_events(&query).await
    }

    pub async fn count_events(&self, filter: EventFilter) -> Result<u64> {
        self.repo.count_events(&filter).await
    }

    pub async fn get_event(&self, id: &str) -> Result<RequestEvent> {
        self.repo
            .get_event(id)
            .await?
            .ok_or_else(|| MockproxyrsError::NotFound(format!("event not found: {}", id)))
    }

    pub async fn clear_events(&self, filter: EventFilter) -> Result<u64> {
        self.repo.clear_events(&filter).await
    }

    pub async fn export_events(
        &self,
        filter: EventFilter,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> Result<EventExport> {
        let limit = limit.unwrap_or(1000).clamp(1, 10000);
        let mut items = Vec::new();
        let mut current_cursor = cursor;
        let mut has_more = false;
        while items.len() < limit as usize {
            let remaining = limit as usize - items.len();
            let page = self
                .repo
                .query_events(&EventQuery {
                    filter: filter.clone(),
                    cursor: current_cursor.clone(),
                    limit: Some(remaining.min(200) as u32),
                })
                .await?;
            let fetched = page.items.len();
            for item in &page.items {
                items.push(self.mcp_safe_view(item));
            }
            if page.has_more && fetched > 0 {
                has_more = true;
                current_cursor = page.next_cursor.clone();
            } else {
                has_more = fetched > 0 && remaining <= 200 && fetched == remaining;
                current_cursor = if has_more {
                    page.next_cursor.clone()
                } else {
                    None
                };
                break;
            }
            if fetched == 0 {
                has_more = false;
                break;
            }
        }
        // 判断是否还有更多：若触达 limit 且最后页有更多
        if items.len() >= limit as usize && has_more {
            current_cursor = items
                .last()
                .map(|e| format!("{}:{}", e.created_at_ms, e.id))
                .or(current_cursor);
        } else if items.len() < limit as usize {
            current_cursor = None;
        }
        Ok(EventExport {
            schema_version: 1,
            exported_at: now_ms(),
            count: items.len(),
            next_cursor: current_cursor,
            items,
        })
    }

    /// 订阅传播是否活跃（用于测试/诊断）
    pub fn subscriber_count(&self) -> usize {
        self.broadcast.receiver_count()
    }
}

impl EventSink for EventService {
    fn capture(&self, draft: EventDraft) {
        let config = self.config.load();
        let event = process_draft(draft, &config);
        self.enqueue(event);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventExport {
    pub schema_version: u32,
    pub exported_at: i64,
    pub count: usize,
    pub next_cursor: Option<String>,
    pub items: Vec<RequestEvent>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{HeaderEntry, RuleMode};
    use crate::repository::SqliteRepository;

    #[tokio::test]
    async fn test_capture_persists_and_broadcasts_redacted_event() {
        let repo = Arc::new(SqliteRepository::in_memory().unwrap());
        let service = EventService::new(repo.clone(), EventServiceConfig::default());
        let worker = service.spawn_worker();
        let mut rx = service.subscribe();
        let mut event = RequestEvent::new("s1".into(), "Demo".into(), "POST".into(), "/api".into());
        event.id = "e1".into();
        event.request_headers = vec![HeaderEntry::new("Authorization", "Bearer secret")];
        event.response_status = Some(200);
        event.response_source = Some("static".into());
        event.mode = Some(RuleMode::Mock);
        service.capture(EventDraft {
            event,
            request_body_raw: hyper::body::Bytes::from_static(br#"{"password":"x"}"#),
            response_body_raw: hyper::body::Bytes::from_static(br#"{"ok":true}"#),
            request_content_type: Some("application/json".into()),
            response_content_type: Some("application/json".into()),
            service_redaction: None,
        });
        let received = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received.request_headers[0].value, "***");
        assert!(received.request_body.unwrap().contains("***"));
        worker.abort();
        let page = repo.query_events(&EventQuery::default()).await.unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(service.stats().persisted, 1);
    }

    #[tokio::test]
    async fn test_queue_bounded_drops_oldest() {
        let repo = Arc::new(SqliteRepository::in_memory().unwrap());
        let cfg = EventServiceConfig {
            queue_max_count: 2,
            ..Default::default()
        };
        let service = EventService::new(repo, cfg);
        for i in 0..5 {
            let mut e =
                RequestEvent::new("s1".into(), "Demo".into(), "GET".into(), format!("/{} ", i));
            e.id = format!("e{}", i);
            service.capture(EventDraft {
                event: e,
                request_body_raw: hyper::body::Bytes::new(),
                response_body_raw: hyper::body::Bytes::new(),
                request_content_type: None,
                response_content_type: None,
                service_redaction: None,
            });
        }
        let stats = service.stats();
        assert_eq!(stats.queued, 2);
        assert_eq!(stats.dropped, 3);
    }

    #[tokio::test]
    async fn test_mcp_safe_view_hides_raw_body() {
        let repo = Arc::new(SqliteRepository::in_memory().unwrap());
        let service = EventService::new(repo, EventServiceConfig::default());
        let mut e = RequestEvent::new("s1".into(), "Demo".into(), "GET".into(), "/x".into());
        e.redacted = false;
        e.response_body = Some("raw-secret".into());
        e.response_headers = vec![HeaderEntry::new("set-cookie", "sid=1")];
        let safe = service.mcp_safe_view(&e);
        assert!(safe.redacted);
        assert!(safe.response_body.is_none());
        assert!(safe.response_body_omitted);
        assert_eq!(safe.response_headers[0].value, "***");
    }
}
