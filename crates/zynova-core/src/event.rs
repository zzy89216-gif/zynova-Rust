// SPDX-License-Identifier: LicenseRef-GPL-3.0-Section7
//! 全局事件总线：后台服务与 UI 之间通过广播事件通信。
//!
//! UI 与后台任务隔离的关键设施：后台线程发布事件，任意数量的监听者
//! （UI、通知服务、日志）各自订阅，互不阻塞。

use tokio::sync::broadcast;

/// 通知级别（用于系统通知 / UI 提示条）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// 跨领域事件。领域内部事件（如下载进度）由领域模块自己的强类型通道承载，
/// 这里只承载需要跨模块广播的通知与生命周期事件。
#[derive(Debug, Clone)]
pub enum Event {
    /// 用户可见通知（下载完成、安装成功、错误提醒等）。
    Notify {
        level: NotifyLevel,
        title: String,
        body: String,
    },
    /// 应用请求退出（后台服务收到后应尽快停止）。
    Shutdown,
}

/// 广播事件总线。发送端克隆廉价；无订阅者时发送静默成功。
#[derive(Debug)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
}

impl EventBus {
    /// 创建事件总线，通道容量 1024。
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { tx }
    }

    /// 订阅事件流。迟到的订阅者收不到订阅前的事件。
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.tx.subscribe()
    }

    /// 发布事件。没有订阅者也不是错误。
    pub fn publish(&self, event: Event) {
        let _ = self.tx.send(event);
    }

    /// 便捷方法：发布用户可见通知。
    pub fn notify(&self, level: NotifyLevel, title: impl Into<String>, body: impl Into<String>) {
        self.publish(Event::Notify {
            level,
            title: title.into(),
            body: body.into(),
        });
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn publish_and_receive() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        bus.notify(NotifyLevel::Success, "下载完成", "instance.zip");
        let event = rx.recv().await.unwrap();
        match event {
            Event::Notify { level, title, .. } => {
                assert_eq!(level, NotifyLevel::Success);
                assert_eq!(title, "下载完成");
            }
            other => panic!("意外的event: {other:?}"),
        }
    }

    #[tokio::test]
    async fn multiple_receivers_each_get_copy() {
        let bus = EventBus::new();
        let mut rx1 = bus.subscribe();
        let mut rx2 = bus.subscribe();
        bus.publish(Event::Shutdown);
        assert!(matches!(rx1.recv().await, Ok(Event::Shutdown)));
        assert!(matches!(rx2.recv().await, Ok(Event::Shutdown)));
    }

    #[tokio::test]
    async fn publish_without_subscribers_is_ok() {
        let bus = EventBus::new();
        bus.publish(Event::Shutdown); // 不应 panic
    }
}
