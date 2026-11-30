use super::{anti_flag, Router};
use anti::extra_words::merged_badwords;
use anti::handle::MessageObserver;
use anti::{AntiEventType, AntiFlags};
use serde_json::Value;
use std::collections::HashMap;
use store::{StoreError, ThreadData};

pub(super) struct GroupObserver {
    groups: HashMap<String, AntiFlags>,
    messages: MessageObserver,
}

impl GroupObserver {
    pub(super) fn new() -> Self {
        Self {
            groups: HashMap::new(),
            // Danh sách gộp: mặc định + badwords.txt + overlay `/add word`
            // (khởi động cũng đọc overlay, không chỉ lúc thêm).
            messages: MessageObserver::new(merged_badwords()),
        }
    }

    fn update(&mut self, thread_id: &str, data: &ThreadData) {
        let mut flags = AntiFlags::default();
        if commands::admin::is_group_bot_enabled(data.bot_enabled) {
            for key in AntiFlags::relevant_keys(AntiEventType::Message) {
                flags.set(key, anti_flag(data, key));
            }
        }
        if flags.any_relevant(AntiEventType::Message) {
            self.groups.insert(thread_id.to_owned(), flags);
        } else {
            self.groups.remove(thread_id);
        }
    }
}

impl Router {
    pub async fn load_observation_settings(&self) -> Result<(), StoreError> {
        let threads = store::threads::get_all_thread_data(&self.thread_store.store).await?;
        let mut observer = self.anti_observer.lock().await;
        observer.groups.clear();
        for (id, data) in threads {
            observer.update(&id, &data);
        }
        Ok(())
    }

    pub(super) async fn save_observation_settings(
        &self,
        thread_id: &str,
        data: &ThreadData,
    ) -> Result<(), StoreError> {
        self.thread_store.set_data(thread_id, data).await?;
        self.anti_observer.lock().await.update(thread_id, data);
        Ok(())
    }

    /// Tải lại danh sách từ cấm vào observer đang chạy (mặc định +
    /// badwords.txt + overlay `/add word`) — gọi sau khi `/add word`
    /// lưu file xong, không cần restart bot.
    pub async fn reload_anti_badwords(&self) {
        let words = merged_badwords();
        self.anti_observer.lock().await.messages.set_badwords(words);
    }

    pub async fn observe_group_message(
        &self,
        thread_id: &str,
        event: &Value,
        bot_id: &str,
        now_ms: u64,
    ) -> Option<String> {        let allow_self = self
            .config_override
            .read()
            .await
            .as_ref()
            .unwrap_or(&self.config)
            .allow_self_anti;
        let mut observer = self.anti_observer.lock().await;
        let GroupObserver { groups, messages } = &mut *observer;
        messages.observe(event, groups.get(thread_id)?, bot_id, allow_self, now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test]
    async fn link_observations_follow_persisted_group_settings_without_writes() {
        let db = std::env::temp_dir().join(format!("audit-{}.json", std::process::id()));
        let store = Arc::new(store::Store::new_json(db.to_str().unwrap()));
        let router = Router::new(config::Config::default(), store.clone());
        let mut enabled = ThreadData {
            bot_enabled: Some(true),
            anti_link: Some(true),
            ..Default::default()
        };
        router.thread_store.set_data("on", &enabled).await.unwrap();
        let off = ThreadData {
            bot_enabled: Some(true),
            ..Default::default()
        };
        router.thread_store.set_data("off", &off).await.unwrap();
        router.load_observation_settings().await.unwrap();
        let snapshot = store.all().await.unwrap();
        let batch = zalo::ZaloEvent::GroupMessage(json!({"groupMsgs": [
            {"idTo":"on", "uidFrom":"7", "cliMsgId":1, "content":"https://example.org"},
            {"uidFrom":"7", "content":"no group"},
            {"idTo":"on", "uidFrom":"7", "content":{"deleteMsg":{}}},
            {"idTo":"off", "uidFrom":"0", "cliMsgId":1, "content":"https://example.org"}
        ]}));
        let mut matches = vec![];
        let mut recalls = 0;
        for event in zalo::expand_group_messages(batch, "bot") {
            // Row deleteMsg giờ thành event recall (không phải tin nhắn
            // mới): bỏ qua ở đường observe, nhưng phải trích được id gốc.
            if let Some(recall) = zalo::parse_recall_event(&event) {
                assert_eq!(recall.thread_id, "on");
                assert_eq!(recall.uid_from, "7");
                recalls += 1;
                continue;
            }
            let (group, sender, _, is_group, cli) = zalo::parse_message_event(&event).unwrap();
            assert!(is_group);
            assert_eq!(cli.as_deref(), Some("1"));
            let zalo::ZaloEvent::GroupMessage(raw) = event else {
                panic!("expected group")
            };
            let rule = router.observe_group_message(&group, &raw, "bot", 0).await;
            matches.push((group, sender, rule));
        }
        assert_eq!(recalls, 1);
        assert_eq!(
            matches,
            [
                ("on".into(), "7".into(), Some("anti_link".into())),
                ("off".into(), "bot".into(), None),
            ]
        );
        let message = |group: &str| {
            json!({"threadId": group, "data": {
                "uidFrom": "sender", "msgType": "chat.text", "content": "https://example.org/private"
            }})
        };
        for (group, expected) in [("on", Some("anti_link")), ("off", None), ("new", None)] {
            assert_eq!(
                router
                    .observe_group_message(group, &message(group), "bot", 1)
                    .await
                    .as_deref(),
                expected
            );
        }
        assert_eq!(store.all().await.unwrap(), snapshot);
        enabled.anti_link = Some(false);
        router
            .save_observation_settings("on", &enabled)
            .await
            .unwrap();
        assert!(router
            .observe_group_message("on", &message("on"), "bot", 2)
            .await
            .is_none());
        enabled.anti_link = Some(true);
        router
            .save_observation_settings("on", &enabled)
            .await
            .unwrap();
        assert_eq!(
            router
                .observe_group_message("on", &message("on"), "bot", 3)
                .await
                .as_deref(),
            Some("anti_link")
        );
        enabled.bot_enabled = Some(false);
        router
            .save_observation_settings("on", &enabled)
            .await
            .unwrap();
        assert!(router
            .observe_group_message("on", &message("on"), "bot", 4)
            .await
            .is_none());
        // Batch persist (mục 9): set_data() chỉ đổi RAM — flush mới
        // tạo/ghi file trên đĩa (trước đây set() ghi file ngay nên
        // remove_file() ở cuối test luôn thấy file).
        store.flush().await.unwrap();
        std::fs::remove_file(db).unwrap();
    }
}
