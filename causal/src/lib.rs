//! Causal delivery: hands an app the events of one ntwk, each once all its parents in that ntwk have
//! been delivered, so the app needn't cope with events that arrive before their parents.
//!
//! A node takes an event without its parents (docs/proposals/NTWKS.md), so whether they're here is
//! the reader's to know. [`Causal`] knows it for one ntwk. It's given events as they come, in any
//! order and more than once, and answers what can be delivered. It reads no bodies and does no I/O:
//! an [`Event`] here is an id, a ntwk and parents, which is also what a node's watch says of one, and
//! the app keeps the rest by id.
//!
//! **The order** is by depth, then id. The genesis has depth 0, and any other event one more than the
//! deepest parent it waits for. So a parent comes before its children, and two nodes with the same
//! events have the same order.
//!
//! **It's a function of the events given.** What's delivered, in what order, the heads, and what waits
//! on what depend on which events it has been given, and never on when or in what order. An event that
//! comes late can still belong before ones delivered already: [`Causal::take`] answers the new ones,
//! and [`Causal::delivered`] the whole order, from any place in it. An app whose state depends on the
//! order, not only on each event's ancestors, computes it again from the first new place on:
//!
//! ```
//! # use ntwk_causal::{Causal, Event};
//! # let mut causal = Causal::new("g");
//! # let events = vec![Event { id: "g".into(), ntwk: "g".into(), parents: vec![], waits_for: None }];
//! let new = causal.take(events);
//! if let Some(first) = new.first() {
//!     // the new events, and any delivered before that come after the first of them
//!     for place in causal.delivered(Some(first)) { /* ... */ }
//! }
//! ```
//!
//! **Parents in other ntwks** are never waited for, once it's known that's where they are. A parent's
//! line doesn't say, so of a parent that isn't here there are three ways to know:
//!
//! - the app's rule: [`Event::waits_for`] names the parents to wait for, when the app can tell from
//!   the event (its body says which one is a citation, say);
//! - the parent itself, given to [`Causal::take`] with the ntwk it's in;
//! - neither. Then it's waited for, as one that's late, and [`Causal::missing`] says so. Delivering
//!   the event without it couldn't be taken back if the parent came after all.
//!
//! An event with no parent to wait for (all of them are elsewhere) waits for the genesis, which its
//! ntwk line names: every event of a ntwk follows it.

#![no_std]

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// What causal delivery needs to know of an event. Ids are compared, never read
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    /// the ntwk it's in: for a genesis, its own id
    pub ntwk: String,
    pub parents: Vec<String>,
    /// The app's rule: which of its parents to wait for. None: every one not known to be in another
    /// ntwk. It has to follow from the event alone, or nodes won't agree on the order; and leaving
    /// out a parent in this ntwk lets the event be delivered before it
    pub waits_for: Option<Vec<String>>,
}

/// Where a delivered event is in the order: by depth, then id
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub depth: u32,
    pub id: String,
}

struct Held {
    parents: Vec<String>,
    /// the parents to wait for, but for the ones that turn out to be elsewhere
    waits: Vec<String>,
    /// once delivered
    depth: Option<u32>,
}

/// The events of one ntwk, as they're delivered
pub struct Causal {
    ntwk: String,
    /// every event given that's in this ntwk
    events: BTreeMap<String, Held>,
    /// every event given that's in another
    elsewhere: BTreeSet<String>,
    order: BTreeSet<Place>,
    /// an id not delivered, and the events that wait for it
    waiting: BTreeMap<String, BTreeSet<String>>,
    heads: BTreeSet<String>,
    /// parents of delivered events that weren't delivered before them: never heads, if they come
    passed: BTreeSet<String>,
}

impl Causal {
    /// For the ntwk with this id: its genesis's
    pub fn new(ntwk: &str) -> Self {
        Causal {
            ntwk: ntwk.to_string(),
            events: BTreeMap::new(),
            elsewhere: BTreeSet::new(),
            order: BTreeSet::new(),
            waiting: BTreeMap::new(),
            heads: BTreeSet::new(),
            passed: BTreeSet::new(),
        }
    }

    /// Take events in. Answers the ones that can now be delivered, in order: these, and any that
    /// waited for them. Each is answered once, however often it's given. Events of other ntwks are
    /// only noted as being elsewhere, so that none here waits for them
    pub fn take(&mut self, events: impl IntoIterator<Item = Event>) -> Vec<Place> {
        let mut new = Vec::new();
        for e in events {
            if self.events.contains_key(&e.id) || self.elsewhere.contains(&e.id) {
                continue;
            }
            let id = e.id.clone();
            let mut todo = if e.ntwk == self.ntwk {
                let waits = match e.waits_for {
                    Some(rule) => e.parents.iter().filter(|p| rule.contains(p)).cloned().collect(),
                    None => e.parents.clone(),
                };
                self.events.insert(e.id, Held { parents: e.parents, waits, depth: None });
                vec![id]
            } else {
                self.elsewhere.insert(e.id);
                self.no_longer_waited_for(&id)
            };
            while let Some(id) = todo.pop() {
                if let Some(place) = self.deliver(&id) {
                    todo.extend(self.no_longer_waited_for(&id));
                    new.push(place);
                }
            }
        }
        new.sort();
        new
    }

    /// The delivered events, in order: all, or from this place on, itself included
    pub fn delivered(&self, from: Option<&Place>) -> impl DoubleEndedIterator<Item = &Place> {
        match from {
            Some(p) => self.order.range(p..),
            None => self.order.range::<Place, _>(..),
        }
    }

    /// An event's depth, once it's delivered
    pub fn depth(&self, id: &str) -> Option<u32> {
        self.events.get(id)?.depth
    }

    /// The delivered events that no delivered event has as a parent, by id: a new event's parents
    pub fn heads(&self) -> impl Iterator<Item = &str> {
        self.heads.iter().map(|h| h.as_str())
    }

    /// Each event held back, and which of its parents it waits for: ones that aren't here, and ones
    /// that are but wait themselves
    pub fn waiting(&self) -> BTreeMap<&str, Vec<&str>> {
        let mut by_event: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (parent, events) in &self.waiting {
            for e in events {
                by_event.entry(e).or_default().push(parent);
            }
        }
        by_event
    }

    /// The ids waited for that haven't been given: late, or in a ntwk nobody has said
    pub fn missing(&self) -> impl Iterator<Item = &str> {
        self.waiting.keys().filter(|id| !self.events.contains_key(*id)).map(|id| id.as_str())
    }

    // ── inside ──────────────────────────────────────────────────────────────

    /// The events that waited for this id, which it no longer holds back
    fn no_longer_waited_for(&mut self, id: &str) -> Vec<String> {
        self.waiting.remove(id).unwrap_or_default().into_iter().collect()
    }

    /// Deliver an event that's here, if it hasn't been and nothing it waits for is undelivered: else
    /// note what it waits for
    fn deliver(&mut self, id: &str) -> Option<Place> {
        let e = &self.events[id];
        if e.depth.is_some() {
            return None;
        }
        let mut waits: Vec<&String> = e.waits.iter().filter(|p| !self.elsewhere.contains(*p)).collect();
        if waits.is_empty() && id != self.ntwk {
            waits.push(&self.ntwk);
        }
        let undelivered: Vec<String> = waits.iter().filter(|p| self.depth(p).is_none()).map(|p| p.to_string()).collect();
        if !undelivered.is_empty() {
            for p in undelivered {
                self.waiting.entry(p).or_default().insert(id.to_string());
            }
            return None;
        }

        let depth = waits.iter().filter_map(|p| self.depth(p)).max().map_or(0, |d| d + 1);
        for p in waits.into_iter().chain(&e.parents) {
            self.heads.remove(p);
            if self.depth(p).is_none() {
                self.passed.insert(p.clone());
            }
        }
        if !self.passed.contains(id) {
            self.heads.insert(id.to_string());
        }
        self.events.get_mut(id)?.depth = Some(depth);
        let place = Place { depth, id: id.to_string() };
        self.order.insert(place.clone());
        Some(place)
    }
}
