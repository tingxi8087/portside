//! An SSH channel-open round trip provides observable liveness, unlike merely
//! writing keepalive packets successfully into a local TCP send buffer.
use ssh2::{Channel, ErrorCode, Session};
use std::time::{Duration, Instant};

pub(super) struct Liveness {
    interval: Duration,
    timeout: Duration,
    next: Instant,
    waiting: Option<Instant>,
    probe: Option<Channel>,
}
impl Liveness {
    pub(super) fn new(now: Instant, interval: Duration, timeout: Duration) -> Self {
        Self {
            interval,
            timeout,
            next: now + interval,
            waiting: None,
            probe: None,
        }
    }
    fn complete(&mut self, now: Instant) {
        self.probe = None;
        self.waiting = None;
        self.next = now + self.interval;
    }
    fn pending(&self, now: Instant) -> Result<(), String> {
        if self
            .waiting
            .is_some_and(|since| now.duration_since(since) >= self.timeout)
        {
            Err("SSH 连接长时间无响应，已断开，请重新连接".into())
        } else {
            Ok(())
        }
    }
    pub(super) fn tick(&mut self, session: &Session, now: Instant) -> Result<(), String> {
        if now < self.next && self.waiting.is_none() {
            return Ok(());
        }
        self.waiting.get_or_insert(now);
        // First drain any reply buffered during sleep / scheduling pauses. Only
        // declare a timeout if the actual nonblocking round trip still cannot finish.
        if self.probe.is_none() {
            match session.channel_session() {
                Ok(channel) => self.probe = Some(channel),
                Err(error) if error.code() == ErrorCode::Session(-37) => return self.pending(now), // EAGAIN
                // Explicit server rejection (e.g. MaxSessions=1) is a valid reply.
                Err(error) if error.code() == ErrorCode::Session(-21) => {
                    self.complete(now);
                    return Ok(());
                }
                Err(error) => return Err(format!("SSH 保活检查失败，请重新连接：{error}")),
            }
        }
        let channel = self.probe.as_mut().unwrap();
        // No PTY, shell, exec or terminal input is created for this probe.
        match channel.close().and_then(|_| channel.wait_close()) {
            Ok(()) => self.complete(now),
            Err(error) if error.code() == ErrorCode::Session(-37) => return self.pending(now),
            Err(error) => return Err(format!("SSH 保活检查失败，请重新连接：{error}")),
        }
        Ok(())
    }
}
