//! Local cross-agent bridge task queue (`assistant.json` -> `"bridgeTasks"`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ensure_array_mut, new_id, now_epoch_f64, AssistantStore};

pub const MAX_BRIDGE_TASKS: usize = 50;
const MAX_TITLE_CHARS: usize = 120;
const MAX_BODY_CHARS: usize = 16_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BridgeTask {
    pub id: String,
    pub from: String,
    pub to: String,
    pub title: String,
    pub body: String,
    pub cwd: String,
    pub conv_id: String,
    pub status: String,
    pub reply: String,
    pub created_at: f64,
    pub updated_at: f64,
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn is_bridge_task_done(status: &str, title: &str) -> bool {
    status == "replied" || title.to_ascii_uppercase().contains("DONE")
}

impl AssistantStore {
    fn update_task_in_store(
        &self,
        id: &str,
        mut f: impl FnMut(&mut BridgeTask),
    ) -> Result<BridgeTask, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("bridge task id is required".to_string());
        }
        self.mutate_and_save(|guard| {
            let Some(arr) = ensure_array_mut(&mut guard.data, "bridgeTasks") else {
                return (Err("bridge store unavailable".to_string()), false);
            };
            for item in arr.iter_mut() {
                let Ok(mut task) = serde_json::from_value::<BridgeTask>(item.clone()) else {
                    continue;
                };
                if task.id == id {
                    f(&mut task);
                    match serde_json::to_value(&task) {
                        Ok(v) => {
                            *item = v;
                            return (Ok(task), true);
                        }
                        Err(e) => return (Err(e.to_string()), false),
                    }
                }
            }
            (Err(format!("bridge task not found: {id}")), false)
        })
    }

    pub fn create_bridge_task(
        &self,
        from: &str,
        to: &str,
        title: &str,
        body: &str,
        cwd: &str,
        conv_id: &str,
    ) -> Result<BridgeTask, String> {
        let from = from.trim();
        let to = to.trim();
        let title = title.trim();
        let body = body.trim();
        if from.is_empty() || to.is_empty() {
            return Err("bridge task 'from' and 'to' are required".to_string());
        }
        if title.is_empty() || body.is_empty() {
            return Err("bridge task 'title' and 'body' are required".to_string());
        }

        let now = now_epoch_f64();
        let task = BridgeTask {
            id: new_id("br"),
            from: from.to_string(),
            to: to.to_string(),
            title: truncate_chars(title, MAX_TITLE_CHARS),
            body: truncate_chars(body, MAX_BODY_CHARS),
            cwd: cwd.trim().to_string(),
            conv_id: conv_id.trim().to_string(),
            status: "pending".to_string(),
            reply: String::new(),
            created_at: now,
            updated_at: now,
        };

        let val = serde_json::to_value(&task).map_err(|e| e.to_string())?;
        self.mutate_and_save(|guard| {
            let Some(arr) = ensure_array_mut(&mut guard.data, "bridgeTasks") else {
                return ((), false);
            };
            arr.push(val);
            if arr.len() > MAX_BRIDGE_TASKS {
                let excess = arr.len() - MAX_BRIDGE_TASKS;
                arr.drain(..excess);
            }
            ((), true)
        });
        Ok(task)
    }

    pub fn list_bridge_tasks(
        &self,
        to: Option<&str>,
        status: Option<&str>,
        limit: usize,
    ) -> Vec<BridgeTask> {
        let to_filter = to.map(str::trim).filter(|s| !s.is_empty());
        let status_filter = status.map(str::trim).filter(|s| !s.is_empty());

        let guard = self.lock_inner();
        let mut tasks: Vec<BridgeTask> = guard
            .data
            .get("bridgeTasks")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| serde_json::from_value::<BridgeTask>(v.clone()).ok())
                    .filter(|t| to_filter.is_none_or(|f| t.to == f))
                    .filter(|t| status_filter.is_none_or(|s| t.status == s))
                    .collect()
            })
            .unwrap_or_default();

        tasks.sort_by(|a, b| {
            b.updated_at
                .total_cmp(&a.updated_at)
                .then_with(|| b.created_at.total_cmp(&a.created_at))
        });
        tasks.truncate(limit.clamp(1, MAX_BRIDGE_TASKS));
        tasks
    }

    pub fn reply_bridge_task(&self, id: &str, reply: &str) -> Result<BridgeTask, String> {
        let reply = reply.trim();
        if reply.is_empty() {
            return Err("bridge task reply is required".to_string());
        }
        let reply_truncated = truncate_chars(reply, MAX_BODY_CHARS);
        self.update_task_in_store(id, |task| {
            task.status = "replied".to_string();
            task.reply = reply_truncated.clone();
            task.updated_at = now_epoch_f64();
        })
    }

    pub fn close_bridge_task(&self, id: &str) -> Result<BridgeTask, String> {
        self.update_task_in_store(id, |task| {
            task.status = "closed".to_string();
            task.updated_at = now_epoch_f64();
        })
    }
    pub fn close_done_bridge_tasks(&self) -> usize {
        let now = now_epoch_f64();
        self.mutate_and_save(|guard| {
            let Some(arr) = ensure_array_mut(&mut guard.data, "bridgeTasks") else {
                return (0, false);
            };
            let mut closed = 0usize;
            for item in arr.iter_mut() {
                let Ok(mut task) = serde_json::from_value::<BridgeTask>(item.clone()) else {
                    continue;
                };
                if task.status != "closed" && is_bridge_task_done(&task.status, &task.title) {
                    task.status = "closed".to_string();
                    task.updated_at = now;
                    if let Ok(val) = serde_json::to_value(&task) {
                        *item = val;
                        closed += 1;
                    }
                }
            }
            (closed, closed > 0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pet_bridge_{tag}_{}", new_id("t")));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn test_bridge_task_crud() {
        let rt = temp_dir("crud");
        let store = AssistantStore::load(&rt);

        assert!(store.create_bridge_task("antigravity", "gemini_web", "", "body", "", "").is_err());
        assert!(store.create_bridge_task("antigravity", "gemini_web", "title", "  ", "", "").is_err());
        assert!(store.create_bridge_task("", "gemini_web", "title", "body", "", "").is_err());

        let created = store
            .create_bridge_task("antigravity", "gemini_web", "Check PR", "Review diff", r"D:\DesktopPet", "conv-1")
            .unwrap();
        assert!(created.id.starts_with("br_"));
        assert_eq!(created.status, "pending");
        assert_eq!(created.reply, "");

        let listed = store.list_bridge_tasks(None, None, 10);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);

        assert!(store.reply_bridge_task(&created.id, "  ").is_err());
        assert!(store.reply_bridge_task("", "ok").is_err());

        let replied = store.reply_bridge_task(&created.id, "Looks good").unwrap();
        assert_eq!(replied.status, "replied");
        assert_eq!(replied.reply, "Looks good");
        assert!(replied.updated_at >= created.updated_at);

        let closed = store.close_bridge_task(&created.id).unwrap();
        assert_eq!(closed.status, "closed");

        let _ = fs::remove_dir_all(&rt);
    }

    #[test]
    fn test_bridge_task_filtering() {
        let rt = temp_dir("filter");
        let store = AssistantStore::load(&rt);

        let t1 = store
            .create_bridge_task("antigravity", "gemini_web", "Task 1", "Body 1", "", "")
            .unwrap();
        let t2 = store
            .create_bridge_task("gemini_web", "antigravity", "Task 2", "Body 2", "", "")
            .unwrap();
        store.reply_bridge_task(&t1.id, "Done 1").unwrap();

        let to_web = store.list_bridge_tasks(Some("gemini_web"), None, 50);
        assert_eq!(to_web.len(), 1);
        assert_eq!(to_web[0].id, t1.id);

        let pending_ag = store.list_bridge_tasks(Some("antigravity"), Some("pending"), 50);
        assert_eq!(pending_ag.len(), 1);
        assert_eq!(pending_ag[0].id, t2.id);

        let replied = store.list_bridge_tasks(None, Some("replied"), 50);
        assert_eq!(replied.len(), 1);
        assert_eq!(replied[0].id, t1.id);

        let _ = fs::remove_dir_all(&rt);
    }

    #[test]
    fn test_bridge_task_fifo_cap() {
        let rt = temp_dir("fifo");
        let store = AssistantStore::load(&rt);

        let mut ids = Vec::new();
        for i in 0..(MAX_BRIDGE_TASKS + 5) {
            let t = store
                .create_bridge_task("antigravity", "gemini_web", &format!("Title {i}"), "Body", "", "")
                .unwrap();
            ids.push(t.id);
        }

        let listed = store.list_bridge_tasks(None, None, 100);
        assert_eq!(listed.len(), MAX_BRIDGE_TASKS);
        assert!(!listed.iter().any(|t| t.id == ids[0]));
        assert!(!listed.iter().any(|t| t.id == ids[4]));
        assert!(listed.iter().any(|t| t.id == ids[5]));
        assert!(listed.iter().any(|t| t.id == ids[MAX_BRIDGE_TASKS + 4]));

        let _ = fs::remove_dir_all(&rt);
    }

    #[test]
    fn test_close_done_bridge_tasks() {
        let rt = temp_dir("close_done");
        let store = AssistantStore::load(&rt);

        let t_pending = store
            .create_bridge_task("antigravity", "gemini_web", "Pending task", "Body", "", "")
            .unwrap();
        let t_replied = store
            .create_bridge_task("antigravity", "gemini_web", "Replied task", "Body", "", "")
            .unwrap();
        store.reply_bridge_task(&t_replied.id, "Ok").unwrap();
        let t_title_done = store
            .create_bridge_task("antigravity", "gemini_web", "[DONE] Title task", "Body", "", "")
            .unwrap();

        let closed = store.close_done_bridge_tasks();
        assert_eq!(closed, 2);

        let listed = store.list_bridge_tasks(None, None, 50);
        let p = listed.iter().find(|t| t.id == t_pending.id).unwrap();
        let r = listed.iter().find(|t| t.id == t_replied.id).unwrap();
        let d = listed.iter().find(|t| t.id == t_title_done.id).unwrap();
        assert_eq!(p.status, "pending");
        assert_eq!(r.status, "closed");
        assert_eq!(d.status, "closed");

        let _ = fs::remove_dir_all(&rt);
    }
}
