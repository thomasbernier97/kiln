//! Messages between cores.
//!
//! Every core has an inbox holding one queue for each core that may send
//! to it. Because each queue has exactly one sender and one receiver, no
//! locks are needed: posting a message is a handful of instructions.
//!
//! A message is a function to call on the receiving core, with two
//! numbers. The receiving core calls it the next time it looks at its
//! inbox, which it does at every scheduling point (whenever a task yields
//! or finishes) and before it sleeps. Looking costs one memory read when
//! nothing is waiting. If the receiving core is asleep, the sender wakes
//! it with an interrupt.

use alloc::boxed::Box;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::arch;
use crate::percore::{self, Core};
use crate::sync::OwnLine;
use crate::sync::spsc::Spsc;

/// How many messages one core can have waiting from one other core.
pub const QUEUE_CAPACITY: usize = 256;

/// Something for another core to do: `handler(sending core, a, b)`.
#[derive(Clone, Copy)]
pub struct Message {
    pub handler: fn(usize, u64, u64),
    pub a: u64,
    pub b: u64,
}

/// How many messages are taken from one queue at a time.
const BATCH: usize = 32;

/// One core's incoming queues, indexed by sending core.
pub struct Inbox {
    from: Box<[Spsc<Message, QUEUE_CAPACITY>]>,
    /// Set by a sender after adding a message, if it is not already set;
    /// cleared by the receiving core just before it empties its queues.
    /// It lets the receiver check for messages with one read of a cache
    /// line that only changes when there really is something new.
    pending: OwnLine<AtomicBool>,
    /// True while this core is in the middle of handling its messages.
    delivering: AtomicBool,
}

impl Inbox {
    /// An inbox for a machine with `cores` cores.
    pub fn new(cores: usize) -> Self {
        Self {
            from: (0..cores).map(|_| Spsc::new()).collect(),
            pending: OwnLine(AtomicBool::new(false)),
            delivering: AtomicBool::new(false),
        }
    }

    /// True if a sender has flagged new messages. One read; safe to call
    /// at every scheduling point.
    #[inline]
    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::Relaxed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PostError {
    /// There is no such core, or it has no inbox yet.
    NoSuchCore,
    /// The receiving core has too many messages waiting from this one.
    Full,
}

/// Interrupts sent to wake sleeping cores, for statistics.
static WAKE_UPS: AtomicU64 = AtomicU64::new(0);

pub fn wake_ups_sent() -> u64 {
    WAKE_UPS.load(Ordering::Relaxed)
}

/// Sends a message to core number `to` (which may be this core).
pub fn post(to: usize, message: Message) -> Result<(), PostError> {
    let from = percore::current().index;
    let target = percore::get(to).ok_or(PostError::NoSuchCore)?;
    let inbox = target.inbox().ok_or(PostError::NoSuchCore)?;
    let queue = inbox.from.get(from).ok_or(PostError::NoSuchCore)?;
    // SAFETY: this queue's only sender is core `from`, which is this core,
    // and a core does one thing at a time (interrupt handlers never post).
    unsafe { queue.push(message) }.map_err(|_| PostError::Full)?;
    // Flag the inbox, unless it is flagged already. The receiver clears
    // the flag and then reads the queues; this side adds to a queue and
    // then reads the flag. Both sides' first steps are sequentially
    // consistent, so either the receiver's read of the queues sees this
    // message or this read of the flag sees it cleared and sets it again.
    if !inbox.pending.load(Ordering::SeqCst) {
        inbox.pending.store(true, Ordering::Release);
    }
    // The same reasoning covers sleep: the receiver announces sleep, then
    // checks its queues; this side has added the message, and now checks
    // for the announcement. A message is never left with a sleeping
    // receiver.
    if target.for_others.sleeping.load(Ordering::SeqCst) {
        WAKE_UPS.fetch_add(1, Ordering::Relaxed);
        arch::wake_core(target.for_others.apic_id.load(Ordering::Relaxed));
    }
    Ok(())
}

/// Sends a message that should be handled promptly even if the receiving
/// core is busy running a program.
///
/// A program only reaches a scheduling point when it calls into the core
/// or when its time slice ends, which can be a millisecond away. An urgent
/// message ends the time slice early. It does so without an interrupt:
/// compiled programs already check a counter at every loop and function
/// entry (that is how time slices work), and this advances the counter.
///
/// The counter is shared by all programs on all cores, so one urgent
/// message makes every running program do one early check. Each finds
/// nothing to do and carries on, except that it may give up the rest of
/// its time slice to another ready task on its core.
pub fn post_urgent(to: usize, message: Message) -> Result<(), PostError> {
    post(to, message)?;
    crate::wasm::on_tick();
    Ok(())
}

/// Handles every message waiting for this core. Called from task context.
/// When nothing is waiting this costs one read of the inbox's flag.
#[inline]
pub fn deliver() {
    let Some(inbox) = percore::current().inbox() else { return };
    if inbox.pending() {
        deliver_pending(inbox);
    }
}

fn deliver_pending(inbox: &Inbox) {
    // A handler may yield, which calls `deliver` again; the inner call must
    // not start handling messages out of order. Only this core reads or
    // writes the flag, so a plain read then write is enough.
    if inbox.delivering.load(Ordering::Relaxed) {
        return;
    }
    inbox.delivering.store(true, Ordering::Relaxed);
    // Clear first, then read the queues (see `post`).
    inbox.pending.swap(false, Ordering::SeqCst);
    let mut batch = [MaybeUninit::<Message>::uninit(); BATCH];
    for (from, queue) in inbox.from.iter().enumerate() {
        loop {
            // SAFETY: this core is the only receiver of its inbox's queues,
            // and the `delivering` flag stops a nested call from popping.
            let count = unsafe { queue.pop_batch(&mut batch) };
            for message in &batch[..count] {
                // SAFETY: `pop_batch` initialised the first `count` items.
                let message = unsafe { message.assume_init() };
                (message.handler)(from, message.a, message.b);
            }
            if count < BATCH {
                break;
            }
        }
    }
    inbox.delivering.store(false, Ordering::Relaxed);
}

/// True if a message is waiting for this core. Looks at the queues
/// themselves, not just the flag, so it is safe to rely on before sleeping.
pub fn waiting() -> bool {
    percore::current()
        .inbox()
        .is_some_and(|inbox| inbox.pending() || inbox.from.iter().any(|queue| !queue.is_empty()))
}

/// Gives `core` an inbox for a machine with `cores` cores.
pub fn create_inbox(core: &Core, cores: usize) {
    core.set_inbox(Box::leak(Box::new(Inbox::new(cores))));
}

#[cfg(target_os = "none")]
mod tests {
    use core::sync::atomic::AtomicUsize;

    use super::*;
    use crate::task;

    /// Runs this core's idle step until `done` is true, or panics after a
    /// second.
    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let deadline = crate::clock::now_ns() + 1_000_000_000;
        while !done() {
            assert!(crate::clock::now_ns() < deadline, "timed out waiting for {what}");
            task::idle_once();
        }
    }

    crate::core_test! {
        fn a_message_reaches_every_other_core_and_is_answered() {
            static ANSWERS: AtomicU64 = AtomicU64::new(0);
            fn answer(_from: usize, value: u64, _b: u64) {
                ANSWERS.fetch_add(value, Ordering::SeqCst);
            }
            fn ask(from: usize, value: u64, _b: u64) {
                // Runs on the other core: reply with its number added.
                let me = percore::current().index as u64;
                post(from, Message { handler: answer, a: value + me, b: 0 }).unwrap();
            }
            ANSWERS.store(0, Ordering::SeqCst);
            let cores = percore::online_count();
            for to in 1..cores {
                post(to, Message { handler: ask, a: 1000, b: 0 }).unwrap();
            }
            let expected: u64 = (1..cores as u64).map(|core| 1000 + core).sum();
            wait_until("answers", || ANSWERS.load(Ordering::SeqCst) == expected);
        }
    }

    crate::core_test! {
        fn a_sleeping_core_is_woken_by_a_message() {
            if percore::online_count() < 2 {
                return;
            }
            static HANDLED: AtomicBool = AtomicBool::new(false);
            fn handle(_from: usize, _a: u64, _b: u64) {
                HANDLED.store(true, Ordering::SeqCst);
            }
            // Give core 1 time to run out of work and go to sleep.
            let core = percore::get(1).unwrap();
            wait_until("core 1 to sleep", || core.for_others.sleeping.load(Ordering::SeqCst));
            let wake_ups = wake_ups_sent();
            HANDLED.store(false, Ordering::SeqCst);
            let sent_at = crate::clock::now_ns();
            post(1, Message { handler: handle, a: 0, b: 0 }).unwrap();
            assert_eq!(wake_ups_sent(), wake_ups + 1, "a wake-up interrupt should have been sent");
            while !HANDLED.load(Ordering::SeqCst) {
                core::hint::spin_loop();
                assert!(crate::clock::now_ns() - sent_at < 1_000_000_000, "core 1 never woke");
            }
            let microseconds = (crate::clock::now_ns() - sent_at) / 1000;
            crate::print!("(woke and handled in {microseconds} us) ");
        }
    }

    crate::core_test! {
        fn many_messages_arrive_in_order_with_none_lost() {
            const MESSAGES: u64 = 200_000;
            static NEXT: AtomicU64 = AtomicU64::new(0);
            static WRONG: AtomicUsize = AtomicUsize::new(0);
            fn check(_from: usize, sequence: u64, _b: u64) {
                if NEXT.fetch_add(1, Ordering::SeqCst) != sequence {
                    WRONG.fetch_add(1, Ordering::SeqCst);
                }
            }
            NEXT.store(0, Ordering::SeqCst);
            WRONG.store(0, Ordering::SeqCst);
            // To another core if there is one, otherwise to this one.
            let to = if percore::online_count() > 1 { 1 } else { 0 };
            for sequence in 0..MESSAGES {
                let message = Message { handler: check, a: sequence, b: 0 };
                // A full queue is not an error: wait for the receiver.
                while post(to, message) == Err(PostError::Full) {
                    if to == 0 {
                        deliver();
                    }
                    core::hint::spin_loop();
                }
            }
            wait_until("all messages", || NEXT.load(Ordering::SeqCst) == MESSAGES);
            assert_eq!(WRONG.load(Ordering::SeqCst), 0);
        }
    }

    crate::core_test! {
        fn posting_to_a_core_that_does_not_exist_is_an_error() {
            fn nothing(_from: usize, _a: u64, _b: u64) {}
            let message = Message { handler: nothing, a: 0, b: 0 };
            assert_eq!(post(percore::online_count(), message), Err(PostError::NoSuchCore));
            assert_eq!(post(percore::MAX_CORES + 5, message), Err(PostError::NoSuchCore));
        }
    }
}
