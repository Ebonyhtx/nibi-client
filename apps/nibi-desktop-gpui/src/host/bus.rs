//! 轻量广播事件总线（W0-01）：一个事件发布给所有当前订阅者。
//!
//! 订阅用 `smol::channel` 的无界通道；订阅者被丢弃后，下一次 `publish` 会清理掉失效的发送端。
//! 总线不保存历史事件：新订阅者只收到订阅之后的事件（需要状态时由 Host façade 现取）。

use std::sync::{Arc, Mutex, PoisonError};

use smol::channel::{Receiver, Sender, unbounded};

pub struct EventBus<T: Clone + Send + 'static> {
    subscribers: Arc<Mutex<Vec<Sender<T>>>>,
}

impl<T: Clone + Send + 'static> Clone for EventBus<T> {
    fn clone(&self) -> Self {
        Self {
            subscribers: self.subscribers.clone(),
        }
    }
}

impl<T: Clone + Send + 'static> Default for EventBus<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone + Send + 'static> EventBus<T> {
    pub fn new() -> Self {
        Self {
            subscribers: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn subscribe(&self) -> Receiver<T> {
        let (sender, receiver) = unbounded();
        self.subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(sender);
        receiver
    }

    pub fn publish(&self, event: T) {
        let mut subscribers = self
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        subscribers.retain(|sender| sender.try_send(event.clone()).is_ok());
    }

    #[allow(dead_code, reason = "事件总线访问器：测试与后续诊断面板共用")]
    pub fn subscriber_count(&self) -> usize {
        self.subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_to_every_live_subscriber() {
        let bus = EventBus::new();
        let first = bus.subscribe();
        let second = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 2);

        bus.publish(7);
        bus.publish(8);

        assert_eq!(first.try_recv().expect("first event"), 7);
        assert_eq!(first.try_recv().expect("second event"), 8);
        assert_eq!(second.try_recv().expect("first event"), 7);
        assert_eq!(second.try_recv().expect("second event"), 8);
        assert!(first.try_recv().is_err());
    }

    #[test]
    fn drops_subscribers_that_have_closed() {
        let bus = EventBus::new();
        let receiver = bus.subscribe();
        drop(receiver);
        assert_eq!(bus.subscriber_count(), 1);
        bus.publish(1);
        assert_eq!(bus.subscriber_count(), 0);

        // 没有订阅者时发布不报错，之后仍可重新订阅。
        bus.publish(2);
        let next = bus.subscribe();
        bus.publish(3);
        assert_eq!(next.try_recv().expect("event"), 3);
    }
}
