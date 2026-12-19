//! A queue for exactly one sender and one receiver, with no locks.
//!
//! Kiln gives every ordered pair of cores its own queue, so each queue has
//! one core that only adds and one core that only removes. With that
//! restriction a fixed ring of slots and two counters are enough: the
//! sender owns `tail`, the receiver owns `head`, and neither ever waits
//! for the other.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};

use super::OwnLine;

/// The sender's side: how many items it has ever added, and the last value
/// of the receiver's count it looked at. Remembering that value means the
/// sender only reads the receiver's cache line when the queue looks full.
struct SenderSide {
    tail: AtomicUsize,
    head_seen: UnsafeCell<usize>,
}

/// The receiver's side, likewise.
struct ReceiverSide {
    head: AtomicUsize,
    tail_seen: UnsafeCell<usize>,
}

pub struct Spsc<T: Copy, const N: usize> {
    sender: OwnLine<SenderSide>,
    receiver: OwnLine<ReceiverSide>,
    slots: [UnsafeCell<MaybeUninit<T>>; N],
}

// SAFETY: the queue hands each item from one thread to another, so `T`
// must be `Send`. The slots and the two "seen" values are only touched
// according to the single-sender, single-receiver rules that `push` and
// `pop` require.
unsafe impl<T: Copy + Send, const N: usize> Sync for Spsc<T, N> {}
// SAFETY: as above.
unsafe impl<T: Copy + Send, const N: usize> Send for Spsc<T, N> {}

impl<T: Copy, const N: usize> Spsc<T, N> {
    const CAPACITY_IS_A_POWER_OF_TWO: () = assert!(N.is_power_of_two());

    pub const fn new() -> Self {
        let () = Self::CAPACITY_IS_A_POWER_OF_TWO;
        Self {
            sender: OwnLine(SenderSide {
                tail: AtomicUsize::new(0),
                head_seen: UnsafeCell::new(0),
            }),
            receiver: OwnLine(ReceiverSide {
                head: AtomicUsize::new(0),
                tail_seen: UnsafeCell::new(0),
            }),
            slots: [const { UnsafeCell::new(MaybeUninit::uninit()) }; N],
        }
    }

    /// Adds an item, or gives it back if the queue is full.
    ///
    /// # Safety
    /// Only one thread at a time may call `push` on a given queue.
    pub unsafe fn push(&self, item: T) -> Result<(), T> {
        let tail = self.sender.tail.load(Ordering::Relaxed);
        // SAFETY: `head_seen` belongs to the sender, and the caller is the
        // only sender.
        let head_seen = unsafe { &mut *self.sender.head_seen.get() };
        if tail.wrapping_sub(*head_seen) == N {
            // It looks full. The receiver may have taken items since the
            // last look; check its real count.
            *head_seen = self.receiver.head.load(Ordering::Acquire);
            if tail.wrapping_sub(*head_seen) == N {
                return Err(item);
            }
        }
        // SAFETY: the slot at `tail` is not visible to the receiver until
        // `tail` is advanced below, and the caller is the only sender.
        unsafe { (*self.slots[tail % N].get()).write(item) };
        // Sequentially consistent, not merely "release": a sender that
        // next checks whether the receiver is asleep must be certain the
        // receiver can already see this item. See `mail::post`.
        self.sender.tail.store(tail.wrapping_add(1), Ordering::SeqCst);
        Ok(())
    }

    /// Removes the oldest item, if there is one.
    ///
    /// # Safety
    /// Only one thread at a time may call `pop` on a given queue.
    pub unsafe fn pop(&self) -> Option<T> {
        let head = self.receiver.head.load(Ordering::Relaxed);
        // SAFETY: `tail_seen` belongs to the receiver, and the caller is
        // the only receiver.
        let tail_seen = unsafe { &mut *self.receiver.tail_seen.get() };
        if head == *tail_seen {
            *tail_seen = self.sender.tail.load(Ordering::Acquire);
            if head == *tail_seen {
                return None;
            }
        }
        // SAFETY: `head != tail` means the sender finished writing this
        // slot, and the caller is the only receiver.
        let item = unsafe { (*self.slots[head % N].get()).assume_init_read() };
        self.receiver.head.store(head.wrapping_add(1), Ordering::Release);
        Some(item)
    }

    /// Removes up to `out.len()` of the oldest items at once, writes them to
    /// the start of `out` and returns how many there were.
    ///
    /// Taking a batch reads the sender's count once and updates the
    /// receiver's count once, however many items there are. That matters
    /// when sender and receiver are on different CPU cores: each such read
    /// or update can force a cache line to move between the cores.
    ///
    /// # Safety
    /// Only one thread at a time may call `pop` or `pop_batch` on a given
    /// queue.
    pub unsafe fn pop_batch(&self, out: &mut [MaybeUninit<T>]) -> usize {
        let head = self.receiver.head.load(Ordering::Relaxed);
        let tail = self.sender.tail.load(Ordering::Acquire);
        // SAFETY: `tail_seen` belongs to the receiver (the caller).
        unsafe { *self.receiver.tail_seen.get() = tail };
        let count = tail.wrapping_sub(head).min(out.len());
        for (offset, slot) in out[..count].iter_mut().enumerate() {
            // SAFETY: slots from `head` up to `tail` were fully written by
            // the sender, and the caller is the only receiver.
            *slot = unsafe { *self.slots[head.wrapping_add(offset) % N].get() };
        }
        if count > 0 {
            self.receiver.head.store(head.wrapping_add(count), Ordering::Release);
        }
        count
    }

    /// True if nothing is waiting. Any thread may ask.
    pub fn is_empty(&self) -> bool {
        self.receiver.head.load(Ordering::SeqCst) == self.sender.tail.load(Ordering::SeqCst)
    }
}

impl<T: Copy, const N: usize> Default for Spsc<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn items_come_out_in_the_order_they_went_in() {
        let queue: Spsc<u32, 8> = Spsc::new();
        assert!(queue.is_empty());
        unsafe {
            assert_eq!(queue.pop(), None);
            for i in 0..5 {
                queue.push(i).unwrap();
            }
            assert!(!queue.is_empty());
            for i in 0..5 {
                assert_eq!(queue.pop(), Some(i));
            }
            assert_eq!(queue.pop(), None);
        }
    }

    #[test]
    fn a_full_queue_gives_the_item_back() {
        let queue: Spsc<u32, 4> = Spsc::new();
        unsafe {
            for i in 0..4 {
                queue.push(i).unwrap();
            }
            assert_eq!(queue.push(99), Err(99));
            assert_eq!(queue.pop(), Some(0));
            queue.push(4).unwrap();
            assert_eq!(queue.push(100), Err(100));
        }
    }

    #[test]
    fn works_many_times_round_the_ring() {
        let queue: Spsc<u64, 4> = Spsc::new();
        unsafe {
            for i in 0..10_000u64 {
                queue.push(i).unwrap();
                queue.push(i + 1_000_000).unwrap();
                assert_eq!(queue.pop(), Some(i));
                assert_eq!(queue.pop(), Some(i + 1_000_000));
            }
        }
        assert!(queue.is_empty());
    }

    #[test]
    fn the_two_sides_are_on_separate_cache_lines() {
        use core::mem::{align_of, offset_of, size_of};
        type Queue = Spsc<u64, 16>;
        let sender = offset_of!(Queue, sender);
        let receiver = offset_of!(Queue, receiver);
        let slots = offset_of!(Queue, slots);
        // Each side, with its cached copy of the other's count, has a
        // whole 64-byte line, and the items start on a line of their own.
        assert_eq!(align_of::<Queue>(), 64);
        assert!(sender.abs_diff(receiver) >= 64);
        assert!(slots.abs_diff(sender) >= 64 && slots.abs_diff(receiver) >= 64);
        assert_eq!(sender % 64, 0);
        assert_eq!(receiver % 64, 0);
        assert_eq!(slots % 64, 0);
        assert_eq!(size_of::<OwnLine<SenderSide>>(), 64);
        assert_eq!(size_of::<OwnLine<ReceiverSide>>(), 64);
    }

    #[test]
    fn batches_take_what_is_there_up_to_the_space_given() {
        let queue: Spsc<u32, 8> = Spsc::new();
        let mut out = [MaybeUninit::uninit(); 4];
        unsafe {
            assert_eq!(queue.pop_batch(&mut out), 0);
            for i in 0..6 {
                queue.push(i).unwrap();
            }
            assert_eq!(queue.pop_batch(&mut out), 4);
            assert_eq!(out.map(|item| item.assume_init()), [0, 1, 2, 3]);
            // Mixed with single pops, and across the end of the ring.
            assert_eq!(queue.pop(), Some(4));
            for i in 6..12 {
                queue.push(i).unwrap();
            }
            assert_eq!(queue.pop_batch(&mut out), 4);
            assert_eq!(out.map(|item| item.assume_init()), [5, 6, 7, 8]);
            assert_eq!(queue.pop_batch(&mut out), 3);
            assert_eq!(
                out[..3].iter().map(|i| i.assume_init()).collect::<std::vec::Vec<_>>(),
                [9, 10, 11]
            );
            assert_eq!(queue.pop_batch(&mut out), 0);
        }
        assert!(queue.is_empty());
    }

    /// As the two-thread test, but the receiver takes batches.
    #[test]
    fn two_threads_with_batches_lose_nothing_and_keep_order() {
        const ITEMS: u64 = 2_000_000;
        let queue: Arc<Spsc<u64, 64>> = Arc::new(Spsc::new());
        let sender = {
            let queue = queue.clone();
            thread::spawn(move || {
                for i in 0..ITEMS {
                    // SAFETY: this is the only sending thread.
                    while unsafe { queue.push(i) }.is_err() {
                        std::hint::spin_loop();
                    }
                }
            })
        };
        let mut expected = 0;
        let mut out = [MaybeUninit::uninit(); 16];
        while expected < ITEMS {
            // SAFETY: this is the only receiving thread.
            let count = unsafe { queue.pop_batch(&mut out) };
            for item in &out[..count] {
                assert_eq!(unsafe { item.assume_init() }, expected);
                expected += 1;
            }
            if count == 0 {
                std::hint::spin_loop();
            }
        }
        sender.join().unwrap();
        assert!(queue.is_empty());
    }

    #[test]
    fn counters_may_wrap_around() {
        let queue: Spsc<u8, 4> = Spsc::new();
        queue.receiver.head.store(usize::MAX - 1, Ordering::Relaxed);
        queue.sender.tail.store(usize::MAX - 1, Ordering::Relaxed);
        unsafe {
            *queue.sender.head_seen.get() = usize::MAX - 1;
            *queue.receiver.tail_seen.get() = usize::MAX - 1;
        }
        unsafe {
            for i in 0..4 {
                queue.push(i).unwrap();
            }
            assert_eq!(queue.push(9), Err(9));
            for i in 0..4 {
                assert_eq!(queue.pop(), Some(i));
            }
        }
        assert!(queue.is_empty());
    }

    /// One thread sends two million numbers, another receives them. Every
    /// number must arrive exactly once and in order.
    #[test]
    fn two_threads_lose_nothing_and_keep_order() {
        const ITEMS: u64 = 2_000_000;
        let queue: Arc<Spsc<u64, 64>> = Arc::new(Spsc::new());
        let sender = {
            let queue = queue.clone();
            thread::spawn(move || {
                for i in 0..ITEMS {
                    // SAFETY: this is the only sending thread.
                    while unsafe { queue.push(i) }.is_err() {
                        std::hint::spin_loop();
                    }
                }
            })
        };
        let mut expected = 0;
        while expected < ITEMS {
            // SAFETY: this is the only receiving thread.
            match unsafe { queue.pop() } {
                Some(item) => {
                    assert_eq!(item, expected);
                    expected += 1;
                }
                None => std::hint::spin_loop(),
            }
        }
        sender.join().unwrap();
        assert!(queue.is_empty());
    }
}
