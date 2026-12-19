//! A first-in, first-out queue of boxed items that links the items
//! themselves together, instead of keeping them in a separate buffer.
//!
//! The scheduler's run queue is one of these. Adding and removing are a
//! handful of instructions each and never allocate, which matters because
//! both happen on every task switch.

use alloc::boxed::Box;
use core::ptr;

/// An item that can be in a [`Queue`]: it holds the pointer to the item
/// behind it.
///
/// # Safety
/// `link` must always return the same field, and nothing but the queue may
/// change that field while the item is in a queue.
pub unsafe trait Linked {
    fn link(&mut self) -> &mut *mut Self;
}

pub struct Queue<T: Linked> {
    first: *mut T,
    last: *mut T,
    len: usize,
}

// SAFETY: the queue owns its items (they are boxes it has taken apart), so
// it can move between threads whenever the items can.
unsafe impl<T: Linked + Send> Send for Queue<T> {}

impl<T: Linked> Queue<T> {
    pub const fn new() -> Self {
        Self { first: ptr::null_mut(), last: ptr::null_mut(), len: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.first.is_null()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    /// Adds an item at the back.
    pub fn push_back(&mut self, item: Box<T>) {
        let item = Box::into_raw(item);
        // SAFETY: `item` came from a box, so it is valid and ours alone.
        // `last`, when not null, is an item this queue owns.
        unsafe {
            *(*item).link() = ptr::null_mut();
            if self.last.is_null() {
                self.first = item;
            } else {
                *(*self.last).link() = item;
            }
        }
        self.last = item;
        self.len += 1;
    }

    /// Removes the item at the front.
    pub fn pop_front(&mut self) -> Option<Box<T>> {
        if self.first.is_null() {
            return None;
        }
        // SAFETY: `first` is an item this queue owns, made by
        // `Box::into_raw` in `push_back`; it leaves the queue here, so
        // turning it back into a box is sound.
        unsafe {
            let mut item = Box::from_raw(self.first);
            self.first = *item.link();
            if self.first.is_null() {
                self.last = ptr::null_mut();
            }
            *item.link() = ptr::null_mut();
            self.len -= 1;
            Some(item)
        }
    }
}

impl<T: Linked> Default for Queue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Linked> Drop for Queue<T> {
    fn drop(&mut self) {
        while self.pop_front().is_some() {}
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::collections::VecDeque;
    use std::rc::Rc;

    struct Item {
        value: u32,
        next: *mut Item,
        _alive: Option<Rc<()>>,
    }

    // SAFETY: `link` always returns the `next` field, which only the queue
    // touches.
    unsafe impl Linked for Item {
        fn link(&mut self) -> &mut *mut Self {
            &mut self.next
        }
    }

    fn item(value: u32) -> Box<Item> {
        Box::new(Item { value, next: ptr::null_mut(), _alive: None })
    }

    #[test]
    fn starts_empty() {
        let mut queue: Queue<Item> = Queue::new();
        assert!(queue.is_empty());
        assert_eq!(queue.len(), 0);
        assert!(queue.pop_front().is_none());
    }

    #[test]
    fn first_in_first_out() {
        let mut queue = Queue::new();
        for value in 0..5 {
            queue.push_back(item(value));
        }
        assert_eq!(queue.len(), 5);
        for value in 0..5 {
            assert_eq!(queue.pop_front().unwrap().value, value);
        }
        assert!(queue.is_empty());
        // Usable again after being emptied.
        queue.push_back(item(9));
        assert_eq!(queue.pop_front().unwrap().value, 9);
        assert!(queue.pop_front().is_none());
    }

    #[test]
    fn round_robin_cycles_through_every_item_in_turn() {
        // What the scheduler does: take the front, run it, put it at the
        // back. Every item gets a turn before any gets a second.
        let mut queue = Queue::new();
        for value in 0..3 {
            queue.push_back(item(value));
        }
        let mut order = std::vec::Vec::new();
        for _ in 0..9 {
            let front = queue.pop_front().unwrap();
            order.push(front.value);
            queue.push_back(front);
        }
        assert_eq!(order, [0, 1, 2, 0, 1, 2, 0, 1, 2]);
    }

    #[test]
    fn matches_a_reference_queue_under_a_random_workload() {
        let mut queue = Queue::new();
        let mut reference = VecDeque::new();
        let mut seed = 0x853c_49e6_748f_ea9b_u64;
        for step in 0..20_000u32 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            if !seed.is_multiple_of(3) {
                queue.push_back(item(step));
                reference.push_back(step);
            } else {
                assert_eq!(queue.pop_front().map(|i| i.value), reference.pop_front());
            }
            assert_eq!(queue.len(), reference.len());
            assert_eq!(queue.is_empty(), reference.is_empty());
        }
    }

    #[test]
    fn dropping_the_queue_frees_what_is_left_in_it() {
        let alive = Rc::new(());
        let mut queue = Queue::new();
        for value in 0..4 {
            queue.push_back(Box::new(Item {
                value,
                next: ptr::null_mut(),
                _alive: Some(alive.clone()),
            }));
        }
        assert_eq!(Rc::strong_count(&alive), 5);
        drop(queue);
        assert_eq!(Rc::strong_count(&alive), 1);
    }
}
