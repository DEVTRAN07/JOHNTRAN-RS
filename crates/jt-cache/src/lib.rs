//! Cache tin nhắn cho bot — worker `jt-message-cache` (stdin/stdout JSON)
//! + client library [`MessageCacheClient`] để router/listen gọi.
//!
//! Worker (binary `jt-message-cache`, xem `main.rs`) giữ tối đa 50k tin
//! trong RAM, flush snapshot JSON ra đĩa khi được yêu cầu; client chỉ là
//! lớp bọc protocol, không đổi format lưu trữ hay protocol của worker.

pub mod client;

pub use client::{
    CacheClientError, CacheStats, CachedMessage, FlushInfo, MessageCacheClient,
    MAX_CONSECUTIVE_RESTARTS, REQUEST_TIMEOUT,
};
