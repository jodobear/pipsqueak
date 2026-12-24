//! Local windows over retained verified rows. Network grants stay separate.
use applecider::store::Timeline;

pub(crate) const SIZE: usize = 50;

#[derive(Default)]
pub(crate) struct Pages {
    retained: Option<Timeline>,
    span: usize,
    anchor: Option<String>,
    pub(crate) start: usize,
    pub(crate) used: bool,
}
impl Pages {
    pub(crate) fn anchor_note(&self) -> Option<applecider::event::VerifiedEvent> {
        let page = self.retained.as_ref()?;
        let id = self.anchor.as_deref()?;
        page.events
            .iter()
            .find(|event| event.as_event().id == id)
            .cloned()
    }
    pub(crate) fn restore(
        &mut self,
        selected: &applecider::event::VerifiedEvent,
        anchor: Option<&applecider::event::VerifiedEvent>,
    ) -> Option<(Timeline, Option<String>, &'static str)> {
        let page = self.retained.as_ref()?;
        let exact = page
            .events
            .iter()
            .find(|event| event.as_event().id == selected.as_event().id);
        let chosen = exact.or_else(|| nearest(page, selected));
        let notice = if exact.is_some() {
            ""
        } else if let Some(chosen) = chosen {
            if selected
                .as_event()
                .created_at
                .cmp(&chosen.as_event().created_at)
                .then_with(|| chosen.as_event().id.cmp(&selected.as_event().id))
                .is_gt()
            {
                "selection evicted · nearest older"
            } else {
                "selection evicted · nearest newer"
            }
        } else {
            "selection evicted · no retained notes"
        };
        let exact_anchor = anchor.and_then(|anchor| {
            page.events
                .iter()
                .find(|event| event.as_event().id == anchor.as_event().id)
        });
        let retained_anchor =
            exact_anchor.or_else(|| anchor.and_then(|anchor| nearest(page, anchor)));
        let notice = if notice.is_empty() && anchor.is_some() && exact_anchor.is_none() {
            "anchor evicted · nearest retained"
        } else {
            notice
        };
        self.start = retained_anchor
            .and_then(|anchor| {
                page.events
                    .iter()
                    .position(|event| event.as_event().id == anchor.as_event().id)
            })
            .unwrap_or(0);
        let selected_id = chosen.map(|event| event.as_event().id.clone());
        if let Some(index) = selected_id.as_ref().and_then(|id| {
            page.events
                .iter()
                .position(|event| &event.as_event().id == id)
        }) && !(self.start..self.start.saturating_add(self.span)).contains(&index)
        {
            self.start = index.saturating_sub(self.span - 1);
        }
        self.anchor = page
            .events
            .get(self.start)
            .map(|event| event.as_event().id.clone());
        Some((self.window()?, selected_id, notice))
    }
    pub(crate) fn replace_scope(
        &mut self,
        page: &Timeline,
        selected: Option<&applecider::event::VerifiedEvent>,
    ) -> (Timeline, Option<String>, &'static str) {
        let pinned = self.anchor.is_some();
        let anchor = self.anchor_note();
        let old_id = selected.map(|note| note.as_event().id.as_str());
        let (window, _) = self.update(page, old_id);
        let mut result = selected
            .and_then(|note| self.restore(note, anchor.as_ref()))
            .unwrap_or_else(|| {
                let selected = window.events.first().map(|note| note.as_event().id.clone());
                (window, selected, "")
            });
        let in_free_window = result
            .1
            .as_ref()
            .and_then(|id| {
                page.events
                    .iter()
                    .position(|note| &note.as_event().id == id)
            })
            .is_none_or(|index| index < self.span);
        if !pinned && in_free_window {
            self.anchor = None;
            self.start = 0;
            result.0 = self.window().expect("scope snapshot installed");
        }
        result
    }
    pub(crate) fn pin(&mut self) {
        if self.anchor.is_none() {
            self.anchor = self
                .retained
                .as_ref()
                .and_then(|p| p.events.get(self.start))
                .map(|e| e.as_event().id.clone());
        }
    }
    pub(crate) fn for_authors(&self, keys: &[String]) -> Option<Timeline> {
        let mut page = self.retained.clone()?;
        page.events
            .retain(|event| event.as_event().kind == 1 && keys.contains(&event.as_event().pubkey));
        Some(page)
    }
    pub(crate) fn for_author(&self, key: &str) -> Option<Timeline> {
        let mut page = self.retained.clone()?;
        page.events
            .retain(|event| event.as_event().pubkey == key && event.as_event().kind == 1);
        Some(page)
    }
    pub(crate) fn total(&self) -> usize {
        self.retained.as_ref().map_or(0, |p| p.events.len())
    }
    pub(crate) fn update(&mut self, page: &Timeline, selected: Option<&str>) -> (Timeline, usize) {
        if self.retained.is_none() {
            self.span = SIZE;
        }
        let added = self.retained.as_ref().map_or(0, |old| {
            let old = old
                .events
                .iter()
                .map(|e| &e.as_event().id)
                .collect::<std::collections::HashSet<_>>();
            page.events
                .iter()
                .filter(|e| !old.contains(&e.as_event().id))
                .count()
        });
        let anchored = self.anchor.is_some();
        self.start = self
            .anchor
            .as_ref()
            .and_then(|id| page.events.iter().position(|e| &e.as_event().id == id))
            .unwrap_or(if anchored {
                self.start.min(page.events.len().saturating_sub(1))
            } else {
                0
            });
        if let Some(index) =
            selected.and_then(|id| page.events.iter().position(|e| e.as_event().id == id))
            && !(self.start..self.start.saturating_add(self.span)).contains(&index)
        {
            self.start = index.saturating_sub(self.span - 1);
        }
        if anchored || self.start > 0 {
            self.anchor = page.events.get(self.start).map(|e| e.as_event().id.clone());
        }
        self.retained = Some(page.clone());
        (self.window().expect("retained snapshot installed"), added)
    }
    pub(crate) fn step(&mut self, older: bool) -> Option<Timeline> {
        self.used = true;
        let len = self.total();
        let (start, span) = if older {
            let end = self.start.saturating_add(self.span).min(len);
            if end >= len {
                return None;
            }
            (end, SIZE)
        } else {
            let start = self.start.saturating_sub(SIZE);
            (start, self.start - start)
        };
        if start == self.start {
            return None;
        }
        self.start = start;
        self.span = span;
        self.anchor = self
            .retained
            .as_ref()?
            .events
            .get(start)
            .map(|e| e.as_event().id.clone());
        self.window()
    }
    pub(crate) fn newest(&mut self) -> Option<Timeline> {
        self.span = SIZE;
        self.start = 0;
        self.anchor = None;
        self.window()
    }
    fn window(&mut self) -> Option<Timeline> {
        let retained = self.retained.as_mut()?;
        let end = self
            .start
            .saturating_add(self.span)
            .min(retained.events.len());
        // Timeline has no public constructor. Clone metadata while the rows are moved out.
        let events = std::mem::take(&mut retained.events);
        let mut page = retained.clone();
        retained.events = events;
        page.events
            .extend_from_slice(retained.events.get(self.start..end)?);
        Some(page)
    }
}

// Snapshots use timestamp descending, then ID ascending. Prefer the first
// retained row after the lost note, otherwise the last row before it.
pub(crate) fn nearest<'a>(
    page: &'a Timeline,
    old: &applecider::event::VerifiedEvent,
) -> Option<&'a applecider::event::VerifiedEvent> {
    let order = |event: &applecider::event::VerifiedEvent| {
        old.as_event()
            .created_at
            .cmp(&event.as_event().created_at)
            .then_with(|| event.as_event().id.cmp(&old.as_event().id))
    };
    page.events
        .iter()
        .find(|event| order(event).is_gt())
        .or_else(|| page.events.iter().rev().find(|event| order(event).is_lt()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use applecider::{
        Filter,
        event::{Event, VerifiedEvent},
        store::EventStore,
        streams::Capacity,
    };
    use nostr::prelude::{EventBuilder, FinalizeEvent, Keys, Kind, Timestamp};
    fn snapshot(count: u64, first: u64) -> Timeline {
        let keys = Keys::generate();
        let mut store = EventStore::new();
        for n in first..first + count {
            let e = EventBuilder::new(Kind::TextNote, format!("retained {n}"))
                .custom_created_at(Timestamp::from_secs(100 + n / 3))
                .finalize(&keys)
                .unwrap();
            store.insert(
                VerifiedEvent::try_from(
                    serde_json::from_value::<Event>(serde_json::to_value(e).unwrap()).unwrap(),
                )
                .unwrap(),
                None,
                u64::MAX,
            );
        }
        store.timeline(&Filter::default(), Capacity::new(65536).unwrap())
    }
    #[test]
    fn retained_pages_cover_all_ties_once_without_network_cursors() {
        let source = snapshot(123, 0);
        let mut expected = source
            .events
            .iter()
            .map(|e| e.as_event())
            .collect::<Vec<_>>();
        expected.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        let expected = expected.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        let mut pages = Pages::default();
        let (first, added) = pages.update(&source, None);
        assert_eq!(added, 0);
        let mut found = first
            .events
            .iter()
            .map(|e| e.as_event().id.clone())
            .collect::<Vec<_>>();
        while let Some(page) = pages.step(true) {
            found.extend(page.events.iter().map(|e| e.as_event().id.clone()));
        }
        assert_eq!(
            found, expected,
            "retained page ties cannot be skipped or duplicated"
        );
        assert_eq!(pages.start, 100);
        assert!(pages.step(true).is_none());
        assert_eq!(
            pages.step(false).unwrap().events[0].as_event().id,
            expected[50]
        );
        assert_eq!(pages.newest().unwrap().events[0].as_event().id, expected[0]);
        assert!(pages.step(false).is_none());
        assert!(pages.used);
    }
    #[test]
    fn retained_pages_keep_selected_id_and_anchor_through_arrivals() {
        let mut source = snapshot(123, 0);
        let mut pages = Pages::default();
        pages.update(&source, None);
        let old = pages.step(true).unwrap();
        let selected = old.events[49].as_event().id.clone();
        let anchor = old.events[0].as_event().id.clone();
        let new = snapshot(70, 1000);
        source.events.splice(0..0, new.events);
        let (window, added) = pages.update(&source, Some(&selected));
        assert_eq!(added, 70);
        assert_eq!(
            window.events[0].as_event().id,
            anchor,
            "older anchor remains stable"
        );
        assert!(
            window.events.iter().any(|e| e.as_event().id == selected),
            "selected retained ID survives arrival"
        );
        assert_eq!(pages.start, 120);
        let newest = pages.newest().unwrap();
        let selected = newest.events[49].as_event().id.clone();
        source.events.splice(0..0, snapshot(60, 2000).events);
        let (window, added) = pages.update(&source, Some(&selected));
        assert_eq!(added, 60);
        assert!(
            window.events.iter().any(|e| e.as_event().id == selected),
            "newest selection becomes anchored instead of disappearing"
        );
    }
    #[test]
    fn retained_page_eviction_and_empty_snapshot_keep_bounds() {
        let mut source = snapshot(123, 0);
        let mut pages = Pages::default();
        pages.update(&source, None);
        pages.step(true);
        pages.step(true);
        source.events.truncate(2);
        let (window, _) = pages.update(&source, None);
        assert!(window.events.len() <= SIZE && pages.start < pages.total());
        assert!(pages.used);
        source.events.clear();
        let (window, _) = pages.update(&source, None);
        assert!(window.events.is_empty());
        assert_eq!(pages.start, 0);
        assert!(pages.step(true).is_none());
        assert!(pages.step(false).is_none());
    }
    #[test]
    fn retained_newer_pages_do_not_repeat_ids_after_arrival() {
        let mut source = snapshot(123, 0);
        let mut pages = Pages::default();
        pages.update(&source, None);
        let old = pages.step(true).unwrap();
        let selected = old.events[0].as_event().id.clone();
        source.events.splice(0..0, snapshot(1, 2000).events);
        let (window, _) = pages.update(&source, Some(&selected));
        let mut found = window
            .events
            .iter()
            .map(|e| e.as_event().id.clone())
            .collect::<Vec<_>>();
        while let Some(newer) = pages.step(false) {
            assert!(newer.events.len() <= SIZE);
            found.extend(newer.events.iter().map(|e| e.as_event().id.clone()));
        }
        let unique = found.iter().collect::<std::collections::HashSet<_>>();
        assert_eq!(
            found.len(),
            unique.len(),
            "adjacent newer pages repeat retained IDs"
        );
        let expected = source.events[..101]
            .iter()
            .map(|e| &e.as_event().id)
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(unique, expected, "newer pages skip a retained boundary ID");
        let newer = pages.newest().unwrap();
        assert_eq!(newer.events.len(), SIZE);
    }
}
