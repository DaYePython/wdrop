use crate::AgentSettings;
use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};
use uuid::Uuid;
use wdrop_domain::{AgentClientRecord, AgentDecision, Zone};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalScope {
    pub reads_shelf: bool,
    pub reads_library: bool,
    pub reads_clipboard: bool,
    pub clipboard_hours: i64,
    pub may_write: bool,
    pub excluded_apps: BTreeSet<String>,
    pub excluded_collections: BTreeSet<Uuid>,
}

impl ApprovalScope {
    pub fn from_settings(settings: &AgentSettings) -> Self {
        Self {
            reads_shelf: settings.zones.contains(&Zone::Shelf),
            reads_library: settings.zones.contains(&Zone::Library),
            reads_clipboard: settings.zones.contains(&Zone::Clipboard),
            clipboard_hours: settings.normalized_clipboard_hours(),
            may_write: settings.may_write,
            excluded_apps: settings.excluded_apps.clone(),
            excluded_collections: settings.excluded_collections.clone(),
        }
    }

    pub fn is_expanded(&self, compared_to: &Self) -> bool {
        if (self.reads_shelf && !compared_to.reads_shelf)
            || (self.reads_library && !compared_to.reads_library)
            || (self.reads_clipboard && !compared_to.reads_clipboard)
            || (self.may_write && !compared_to.may_write)
        {
            return true;
        }
        if self.reads_clipboard && compared_to.reads_clipboard {
            let old = compared_to.normalized_hours();
            let new = self.normalized_hours();
            if old != new && (new == 0 || (old != 0 && new > old)) {
                return true;
            }
        }
        !compared_to.excluded_apps.is_subset(&self.excluded_apps)
            || !compared_to
                .excluded_collections
                .is_subset(&self.excluded_collections)
    }

    pub fn intersected(&self, other: &Self) -> Self {
        let hours = if self.reads_clipboard && other.reads_clipboard {
            match (self.normalized_hours(), other.normalized_hours()) {
                (0, value) | (value, 0) => value,
                (left, right) => left.min(right),
            }
        } else if self.reads_clipboard {
            self.normalized_hours()
        } else {
            other.normalized_hours()
        };
        Self {
            reads_shelf: self.reads_shelf && other.reads_shelf,
            reads_library: self.reads_library && other.reads_library,
            reads_clipboard: self.reads_clipboard && other.reads_clipboard,
            clipboard_hours: hours,
            may_write: self.may_write && other.may_write,
            excluded_apps: self
                .excluded_apps
                .union(&other.excluded_apps)
                .cloned()
                .collect(),
            excluded_collections: self
                .excluded_collections
                .union(&other.excluded_collections)
                .cloned()
                .collect(),
        }
    }

    fn normalized_hours(&self) -> i64 {
        if [0, 1, 24, 168].contains(&self.clipboard_hours) {
            self.clipboard_hours
        } else {
            24
        }
    }
}

#[derive(Clone, Debug)]
pub struct ApprovalCard {
    pub id: Uuid,
    pub record: AgentClientRecord,
    pub scope: ApprovalScope,
    pub deadline: f64,
    pub session_only: bool,
    pub expanded_notice: bool,
}

#[derive(Clone, Debug)]
pub enum ApprovalEvent {
    Show(ApprovalCard),
    Update(ApprovalCard),
    Hide { id: Uuid },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalOutcome {
    Allowed,
    Denied,
    Resolved,
    TimedOut,
}

struct Waiter {
    request_id: Uuid,
    sender: mpsc::Sender<ApprovalOutcome>,
    deadline: Instant,
}

struct Active {
    card: ApprovalCard,
    confirmed_scope: ApprovalScope,
    needs_reconfirmation: bool,
    waiters: Vec<Waiter>,
}

struct Queued {
    request_id: Uuid,
    record: AgentClientRecord,
    scope: ApprovalScope,
    session_only: bool,
    sender: mpsc::Sender<ApprovalOutcome>,
    deadline: Instant,
}

pub struct ApprovalCoordinator {
    timeout: Duration,
    suppression: Duration,
    sender: async_channel::Sender<ApprovalEvent>,
    receiver: async_channel::Receiver<ApprovalEvent>,
    active: Mutex<Option<Active>>,
    queued: Mutex<VecDeque<Queued>>,
    last_shown: Mutex<HashMap<String, Instant>>,
}

impl Default for ApprovalCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl ApprovalCoordinator {
    pub fn new() -> Self {
        Self::with_durations(Duration::from_secs(30), Duration::from_secs(60))
    }

    pub fn with_durations(timeout: Duration, suppression: Duration) -> Self {
        let (sender, receiver) = async_channel::unbounded();
        Self {
            timeout,
            suppression,
            sender,
            receiver,
            active: Mutex::new(None),
            queued: Mutex::new(VecDeque::new()),
            last_shown: Mutex::new(HashMap::new()),
        }
    }

    pub fn events(&self) -> async_channel::Receiver<ApprovalEvent> {
        self.receiver.clone()
    }

    pub fn request(
        &self,
        record: AgentClientRecord,
        scope: ApprovalScope,
        session_only: bool,
    ) -> ApprovalOutcome {
        self.request_until(record, scope, session_only, || false)
    }

    pub(crate) fn request_until(
        &self,
        record: AgentClientRecord,
        scope: ApprovalScope,
        session_only: bool,
        cancelled: impl Fn() -> bool,
    ) -> ApprovalOutcome {
        let request_id = Uuid::new_v4();
        let now = Instant::now();
        let deadline = now + self.timeout;
        let (sender, receiver) = mpsc::channel();
        {
            let mut active = self.active.lock().unwrap();
            let mut queued = self.queued.lock().unwrap();
            let mut last_shown = self.last_shown.lock().unwrap();
            last_shown.retain(|_, shown| *shown + self.suppression > now);
            if let Some(current) = active.as_mut()
                && current.card.record.client_key == record.client_key
            {
                current.waiters.push(Waiter {
                    request_id,
                    sender,
                    deadline,
                });
                current.card.deadline = current
                    .waiters
                    .iter()
                    .map(|waiter| instant_seconds(waiter.deadline))
                    .fold(current.card.deadline, f64::max);
                let _ = self
                    .sender
                    .try_send(ApprovalEvent::Update(current.card.clone()));
            } else if last_shown.contains_key(&record.client_key) {
                return ApprovalOutcome::TimedOut;
            } else if active.is_some() {
                queued.push_back(Queued {
                    request_id,
                    record,
                    scope,
                    session_only,
                    sender,
                    deadline,
                });
            } else {
                let id = Uuid::new_v4();
                let card = ApprovalCard {
                    id,
                    record: record.clone(),
                    scope: scope.clone(),
                    deadline: instant_seconds(deadline),
                    session_only,
                    expanded_notice: false,
                };
                last_shown.insert(record.client_key, now);
                let _ = self.sender.try_send(ApprovalEvent::Show(card.clone()));
                *active = Some(Active {
                    card,
                    confirmed_scope: scope,
                    needs_reconfirmation: false,
                    waiters: vec![Waiter {
                        request_id,
                        sender,
                        deadline,
                    }],
                });
            }
        }
        while !cancelled() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match receiver.recv_timeout(remaining.min(Duration::from_millis(50))) {
                Ok(outcome) => return outcome,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        self.cancel_request(request_id);
        ApprovalOutcome::TimedOut
    }

    pub fn submit(&self, card_id: Uuid, decision: AgentDecision) {
        self.submit_with_scope(card_id, decision, None);
    }

    pub fn submit_with_scope(
        &self,
        card_id: Uuid,
        decision: AgentDecision,
        latest_scope: Option<ApprovalScope>,
    ) {
        let mut active = self.active.lock().unwrap();
        let Some(current) = active.as_mut() else {
            return;
        };
        if current.card.id != card_id {
            return;
        }
        let latest = latest_scope.unwrap_or_else(|| current.card.scope.clone());
        if decision == AgentDecision::Allowed {
            if current.needs_reconfirmation || latest.is_expanded(&current.confirmed_scope) {
                current.confirmed_scope = latest.clone();
                current.card.scope = latest;
                current.needs_reconfirmation = false;
                current.card.expanded_notice = true;
                let _ = self
                    .sender
                    .try_send(ApprovalEvent::Update(current.card.clone()));
                return;
            }
            if latest != current.card.scope {
                current.card.scope = latest.clone();
                current.confirmed_scope = latest;
            }
        }
        let outcome = match decision {
            AgentDecision::Allowed => ApprovalOutcome::Allowed,
            AgentDecision::Denied => ApprovalOutcome::Denied,
        };
        let now = Instant::now();
        for waiter in current.waiters.drain(..) {
            if waiter.deadline > now {
                let _ = waiter.sender.send(outcome);
            }
        }
        let id = current.card.id;
        *active = None;
        let _ = self.sender.try_send(ApprovalEvent::Hide { id });
        drop(active);
        self.present_next();
    }

    pub fn refresh_scope(&self, latest: ApprovalScope) {
        let mut active = self.active.lock().unwrap();
        for item in self.queued.lock().unwrap().iter_mut() {
            item.scope = latest.clone();
        }
        let Some(current) = active.as_mut() else {
            return;
        };
        let narrowed_baseline = current.confirmed_scope.intersected(&latest);
        let expanded = latest.is_expanded(&narrowed_baseline);
        let changed = latest != current.card.scope
            || narrowed_baseline != current.confirmed_scope
            || expanded != current.needs_reconfirmation;
        if !changed {
            return;
        }
        current.card.scope = latest;
        current.confirmed_scope = narrowed_baseline;
        current.needs_reconfirmation = expanded;
        current.card.expanded_notice = expanded;
        let _ = self
            .sender
            .try_send(ApprovalEvent::Update(current.card.clone()));
    }

    pub fn resolve(&self, key: &str) {
        let mut present = false;
        {
            let mut active = self.active.lock().unwrap();
            if let Some(current) = active.as_mut()
                && current.card.record.client_key == key
            {
                for waiter in current.waiters.drain(..) {
                    let _ = waiter.sender.send(ApprovalOutcome::Resolved);
                }
                let id = current.card.id;
                *active = None;
                let _ = self.sender.try_send(ApprovalEvent::Hide { id });
                present = true;
            }
        }
        {
            let mut queued = self.queued.lock().unwrap();
            queued.retain(|queued| {
                if queued.record.client_key == key {
                    let _ = queued.sender.send(ApprovalOutcome::Resolved);
                    false
                } else {
                    true
                }
            });
        }
        if present {
            self.present_next();
        }
    }

    pub fn dismiss_all(&self) {
        let hidden_id = {
            let mut active = self.active.lock().unwrap();
            active.take().map(|mut current| {
                for waiter in current.waiters.drain(..) {
                    let _ = waiter.sender.send(ApprovalOutcome::TimedOut);
                }
                current.card.id
            })
        };
        for item in self.queued.lock().unwrap().drain(..) {
            let _ = item.sender.send(ApprovalOutcome::TimedOut);
        }
        if let Some(id) = hidden_id {
            let _ = self.sender.try_send(ApprovalEvent::Hide { id });
        }
    }

    fn cancel_request(&self, request_id: Uuid) {
        let mut need_next = false;
        let mut was_in_active = false;
        {
            let mut active = self.active.lock().unwrap();
            if let Some(current) = active.as_mut() {
                let now = Instant::now();
                let before = current.waiters.len();
                current.waiters.retain(|waiter| {
                    if waiter.request_id == request_id {
                        was_in_active = true;
                        false
                    } else {
                        waiter.deadline > now
                    }
                });
                if current.waiters.is_empty() {
                    let id = current.card.id;
                    *active = None;
                    let _ = self.sender.try_send(ApprovalEvent::Hide { id });
                    need_next = true;
                } else if current.waiters.len() != before {
                    if let Some(max_deadline) = current
                        .waiters
                        .iter()
                        .map(|w| instant_seconds(w.deadline))
                        .reduce(f64::max)
                    {
                        current.card.deadline = max_deadline;
                        let _ = self
                            .sender
                            .try_send(ApprovalEvent::Update(current.card.clone()));
                    }
                }
            }
        }
        if !was_in_active {
            let mut queued = self.queued.lock().unwrap();
            queued.retain(|queued| {
                if queued.request_id == request_id {
                    let _ = queued.sender.send(ApprovalOutcome::TimedOut);
                    false
                } else {
                    true
                }
            });
        }
        if need_next {
            self.present_next();
        }
    }

    fn present_next(&self) {
        let mut active = self.active.lock().unwrap();
        if active.is_some() {
            return;
        }
        let mut queued = self.queued.lock().unwrap();
        loop {
            let next = queued.pop_front();
            let Some(next) = next else {
                return;
            };
            let now = Instant::now();
            if next.deadline <= now {
                let _ = next.sender.send(ApprovalOutcome::TimedOut);
                continue;
            }
            if self
                .last_shown
                .lock()
                .unwrap()
                .get(&next.record.client_key)
                .is_some_and(|shown| *shown + self.suppression > now)
            {
                let _ = next.sender.send(ApprovalOutcome::TimedOut);
                continue;
            }
            let mut waiters = vec![Waiter {
                request_id: next.request_id,
                sender: next.sender,
                deadline: next.deadline,
            }];
            let mut deadline = next.deadline;
            queued.retain(|item| {
                if item.record.client_key != next.record.client_key {
                    return true;
                }
                if item.deadline > now {
                    deadline = deadline.max(item.deadline);
                    waiters.push(Waiter {
                        request_id: item.request_id,
                        sender: item.sender.clone(),
                        deadline: item.deadline,
                    });
                }
                false
            });
            let card = ApprovalCard {
                id: Uuid::new_v4(),
                record: next.record.clone(),
                scope: next.scope.clone(),
                deadline: instant_seconds(deadline),
                session_only: next.session_only,
                expanded_notice: false,
            };
            self.last_shown
                .lock()
                .unwrap()
                .insert(next.record.client_key.clone(), now);
            *active = Some(Active {
                card: card.clone(),
                confirmed_scope: next.scope,
                needs_reconfirmation: false,
                waiters,
            });
            let _ = self.sender.try_send(ApprovalEvent::Show(card));
            return;
        }
    }
}

fn instant_seconds(target: Instant) -> f64 {
    let now_instant = Instant::now();
    let now_unix = chrono::Utc::now().timestamp_millis() as f64 / 1000.0;
    if target >= now_instant {
        now_unix + (target - now_instant).as_secs_f64()
    } else {
        now_unix - (now_instant - target).as_secs_f64()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_scope(may_write: bool, reads_clipboard: bool) -> ApprovalScope {
        ApprovalScope {
            reads_shelf: true,
            reads_library: true,
            reads_clipboard,
            clipboard_hours: 24,
            may_write,
            excluded_apps: BTreeSet::new(),
            excluded_collections: BTreeSet::new(),
        }
    }

    fn sample_record(key: &str) -> AgentClientRecord {
        AgentClientRecord {
            client_key: key.to_owned(),
            display_name: key.to_owned(),
            signing_identifier: None,
            executable_path: Some("/usr/local/bin/agent".into()),
            decision: None,
            access: None,
            first_seen_at: 100.0,
            last_call_at: 100.0,
        }
    }

    #[test]
    fn suppressed_client_does_not_wait_behind_another_card() {
        let coordinator = std::sync::Arc::new(ApprovalCoordinator::new());
        let events = coordinator.events();
        coordinator
            .last_shown
            .lock()
            .unwrap()
            .insert("previous".into(), Instant::now());
        let worker = coordinator.clone();
        let handle = std::thread::spawn(move || {
            worker.request(sample_record("current"), sample_scope(false, false), false)
        });
        let ApprovalEvent::Show(card) = events.recv_blocking().unwrap() else {
            panic!("应显示当前客户端的审批卡片");
        };
        let checked = std::cell::Cell::new(false);
        let outcome = coordinator.request_until(
            sample_record("previous"),
            sample_scope(false, false),
            false,
            || {
                checked.set(true);
                true
            },
        );
        coordinator.submit(card.id, AgentDecision::Denied);
        assert_eq!(handle.join().unwrap(), ApprovalOutcome::Denied);
        assert_eq!(outcome, ApprovalOutcome::TimedOut);
        assert!(!checked.get());
    }

    #[test]
    fn stale_click_does_not_decide_the_next_card() {
        let coordinator = ApprovalCoordinator::new();
        let events = coordinator.events();
        std::thread::scope(|threads| {
            let first = threads.spawn(|| {
                coordinator.request(sample_record("first"), sample_scope(false, false), false)
            });
            let ApprovalEvent::Show(previous) = events.recv_blocking().unwrap() else {
                panic!("未显示首张卡片")
            };
            coordinator.submit(previous.id, AgentDecision::Denied);
            assert_eq!(first.join().unwrap(), ApprovalOutcome::Denied);
            assert!(matches!(
                events.recv_blocking(),
                Ok(ApprovalEvent::Hide { .. })
            ));
            let second = threads.spawn(|| {
                coordinator.request(sample_record("second"), sample_scope(false, false), false)
            });
            let ApprovalEvent::Show(current) = events.recv_blocking().unwrap() else {
                panic!("未显示第二张卡片")
            };
            coordinator.submit(previous.id, AgentDecision::Allowed);
            assert!(events.try_recv().is_err());
            coordinator.submit(current.id, AgentDecision::Denied);
            assert_eq!(second.join().unwrap(), ApprovalOutcome::Denied);
        });
    }

    #[test]
    fn scope_expansion_requires_one_reconfirmation_then_allows_on_second_click() {
        let coord = std::sync::Arc::new(ApprovalCoordinator::with_durations(
            Duration::from_secs(5),
            Duration::from_secs(60),
        ));
        let events = coord.events();
        let worker_coord = coord.clone();
        let handle = std::thread::spawn(move || {
            worker_coord.request(
                sample_record("path:/bin/agent"),
                sample_scope(false, false),
                false,
            )
        });

        let ApprovalEvent::Show(card) = events.recv_blocking().unwrap() else {
            panic!("expected Show event");
        };
        assert!(!card.expanded_notice);

        // Widen permissions while card is visible.
        coord.refresh_scope(sample_scope(true, false));
        let ApprovalEvent::Update(updated) = events.recv_blocking().unwrap() else {
            panic!("expected Update event");
        };
        assert!(updated.expanded_notice);
        assert!(updated.scope.may_write);

        // First click acknowledges expanded scope without approving yet.
        coord.submit(card.id, AgentDecision::Allowed);
        let ApprovalEvent::Update(reconfirmed) = events.recv_blocking().unwrap() else {
            panic!("expected reconfirmation Update event");
        };
        assert!(reconfirmed.expanded_notice);
        coord.refresh_scope(sample_scope(true, false));
        assert!(events.try_recv().is_err());

        // Second click approves and hides the card (verifying no infinite loop).
        coord.submit(card.id, AgentDecision::Allowed);
        let ApprovalEvent::Hide { id } = events.recv_blocking().unwrap() else {
            panic!("expected Hide event");
        };
        assert_eq!(id, card.id);
        assert_eq!(handle.join().unwrap(), ApprovalOutcome::Allowed);
    }

    #[test]
    fn timeout_suppresses_repeat_prompts_and_queued_timeouts_clean_up() {
        let coord = std::sync::Arc::new(ApprovalCoordinator::with_durations(
            Duration::from_millis(80),
            Duration::from_millis(400),
        ));
        // First request times out after 80ms.
        assert_eq!(
            coord.request(sample_record("client-a"), sample_scope(false, false), false),
            ApprovalOutcome::TimedOut
        );
        // Immediate repeat for client-a is suppressed without waiting full 80ms.
        let start = Instant::now();
        assert_eq!(
            coord.request(sample_record("client-a"), sample_scope(false, false), false),
            ApprovalOutcome::TimedOut
        );
        assert!(start.elapsed() < Duration::from_millis(40));

        // Queued request for client-c while client-b holds active card cleans up on timeout.
        let coord_slow = std::sync::Arc::new(ApprovalCoordinator::with_durations(
            Duration::from_millis(120),
            Duration::from_millis(300),
        ));
        let c1 = coord_slow.clone();
        let t1 = std::thread::spawn(move || {
            c1.request(sample_record("client-b"), sample_scope(false, false), false)
        });
        std::thread::sleep(Duration::from_millis(15));
        let c2 = coord_slow.clone();
        let t2 = std::thread::spawn(move || {
            c2.request(sample_record("client-c"), sample_scope(false, false), false)
        });
        assert_eq!(t1.join().unwrap(), ApprovalOutcome::TimedOut);
        assert_eq!(t2.join().unwrap(), ApprovalOutcome::TimedOut);
    }
}
