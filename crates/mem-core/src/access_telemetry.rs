//! 访问事实的异步写回（`FC-04` / `F15b`）。
//!
//! 检索热路径只做一件事：把"命中了哪些 id"投进有界队列。真正写库由后台任务批量完成。
//! 之前是同步 `await` 存储写——一次检索要等一次 UPDATE，检索延迟被数据库抖动直接放大。
//!
//! 队列满时**显式告警并丢弃**，不阻塞检索、也不假装写入成功：
//! 访问统计是"间隔重复"的输入，丢几条只会让衰减略快，不会让数据错误；
//! 反过来阻塞检索或静默失败才是真问题。

use chrono::{DateTime, Utc};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use uuid::Uuid;

/// 单批最多合并多少条访问记录
const BATCH_SIZE: usize = 256;
/// 队列容量（每秒数千次检索也不会把内存撑爆）
const QUEUE_CAPACITY: usize = 4096;

/// 一次访问事实
#[derive(Debug, Clone)]
pub struct AccessEvent {
    pub namespace: String,
    pub ids: Vec<Uuid>,
    pub at: DateTime<Utc>,
}

/// 访问事实队列（只投递，不做 IO）
#[derive(Clone)]
pub struct AccessTelemetry {
    tx: mpsc::Sender<AccessEvent>,
    dropped: Arc<AtomicU64>,
}

impl AccessTelemetry {
    /// 创建一个队列，返回投递端与接收端（接收端交给后台任务）
    pub fn channel() -> (Self, mpsc::Receiver<AccessEvent>) {
        let (tx, rx) = mpsc::channel(QUEUE_CAPACITY);
        (
            Self {
                tx,
                dropped: Arc::new(AtomicU64::new(0)),
            },
            rx,
        )
    }

    /// 投递一次访问事实；队列满时丢弃并计数
    pub fn record(&self, event: AccessEvent) {
        if self.tx.try_send(event).is_err() {
            let n = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
            if n % 100 == 1 {
                tracing::warn!(
                    dropped_total = n,
                    "访问事实队列已满，本次写回被丢弃（检索不受影响，衰减会略快）"
                );
            }
        }
    }

    /// 至今被丢弃的事件数（运维观测用）
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// 后台批量写回：一直消费直到发送端全部关闭。
///
/// `write` 由调用方提供（通常是 `MemoryStore::record_access`）。
/// 单批失败只记日志，不中断循环——否则一次数据库抖动会永久停掉写回。
pub async fn run_writer<F, Fut>(mut rx: mpsc::Receiver<AccessEvent>, write: F)
where
    F: Fn(String, Vec<Uuid>, DateTime<Utc>) -> Fut + Send + Sync,
    Fut: std::future::Future<Output = common::Result<()>> + Send,
{
    let write = Arc::new(write);
    let mut buffer: Vec<AccessEvent> = Vec::with_capacity(BATCH_SIZE);
    while let Some(first) = rx.recv().await {
        buffer.push(first);
        while buffer.len() < BATCH_SIZE {
            match rx.try_recv() {
                Ok(e) => buffer.push(e),
                Err(_) => break,
            }
        }
        // 同一 namespace 合并成一次写，避免逐条 UPDATE
        let mut merged: std::collections::HashMap<(String, DateTime<Utc>), Vec<Uuid>> =
            std::collections::HashMap::new();
        for ev in buffer.drain(..) {
            merged
                .entry((ev.namespace, ev.at))
                .or_default()
                .extend(ev.ids);
        }
        for ((namespace, at), ids) in merged {
            if let Err(e) = write(namespace.clone(), ids, at).await {
                tracing::warn!(error = %e, namespace = %namespace, "访问事实批量写回失败");
            }
        }
    }
}

/// 便于测试：手工收集事件
#[derive(Default)]
pub struct CapturingSink {
    pub events: Mutex<Vec<AccessEvent>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_queue_drops_when_full_without_blocking() {
        let (tx, _rx) = mpsc::channel(1);
        let telemetry = AccessTelemetry {
            tx,
            dropped: Arc::new(AtomicU64::new(0)),
        };
        let ev = |ns: &str| AccessEvent {
            namespace: ns.to_string(),
            ids: vec![Uuid::new_v4()],
            at: Utc::now(),
        };
        telemetry.record(ev("a"));
        // 队列已满（容量 1，接收端不消费）：后续投递必须立即返回而不是阻塞
        for _ in 0..3 {
            telemetry.record(ev("b"));
        }
        assert_eq!(telemetry.dropped(), 3);
    }

    #[tokio::test]
    async fn test_writer_batches_and_merges() {
        use std::sync::atomic::AtomicUsize;
        let (telemetry, rx) = AccessTelemetry::channel();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls2 = calls.clone();
        let handle = tokio::spawn(async move {
            run_writer(rx, move |_ns, _ids, _at| {
                let calls = calls2.clone();
                async move {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                }
            })
            .await;
        });
        let id = Uuid::new_v4();
        let at = Utc::now();
        for _ in 0..5 {
            telemetry.record(AccessEvent {
                namespace: "acct/ns".into(),
                ids: vec![id],
                at,
            });
        }
        drop(telemetry);
        handle.await.unwrap();
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1,
            "同一 namespace+时刻应合并成一次写"
        );
    }
}
