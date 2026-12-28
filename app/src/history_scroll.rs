//! Stable scroll-bar tracking and scrubbing for virtualized variable-height histories.
use crate::presenter::RowKey;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
struct SeekState {
    from_y: f32,
    origin_s: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ScrubAction {
    SetOffset(f32),
    SeekRow(i32),
}

#[derive(Default)]
pub(crate) struct VirtualScroll {
    keys: Vec<RowKey>,
    estimated: Vec<f32>,
    measured: HashMap<RowKey, f32>,
    prefix: Vec<f32>,
    total_height: f32,
    prefix_dirty: bool,
    top: Option<(usize, f32)>,
    seeking: Option<SeekState>,
    applied_delta: f32,
    last_written_y: Option<f32>,
    text_size: i32,
    viewport_width: f32,
}

impl VirtualScroll {
    pub(crate) fn reset(&mut self) {
        self.keys.clear();
        self.estimated.clear();
        self.measured.clear();
        self.prefix.clear();
        self.total_height = 0.0;
        self.prefix_dirty = false;
        self.top = None;
        self.seeking = None;
        self.applied_delta = 0.0;
        self.last_written_y = None;
        self.text_size = 0;
        self.viewport_width = 0.0;
    }

    #[cfg(test)]
    pub(crate) fn total_height(&self) -> f32 {
        self.total_height
    }

    pub(crate) fn sync_rows(
        &mut self,
        rows: &[(RowKey, f32)],
        text_size: i32,
        viewport_width: f32,
    ) -> f32 {
        if self.text_size != text_size
            || (self.viewport_width > 0.0
                && viewport_width > 0.0
                && (self.viewport_width - viewport_width).abs() > 8.0)
        {
            self.measured.clear();
        }
        self.text_size = text_size;
        if viewport_width > 0.0 {
            self.viewport_width = viewport_width;
        }
        let old_top = self
            .top
            .and_then(|(idx, off)| self.keys.get(idx).cloned().map(|k| (idx, k, off)));
        self.keys.clear();
        self.estimated.clear();
        self.keys.reserve(rows.len());
        self.estimated.reserve(rows.len());
        for (key, est) in rows {
            self.keys.push(key.clone());
            self.estimated.push(*est);
        }
        if let Some((old_idx, key, off)) = old_top
            && let Some(new_idx) = self.keys.iter().position(|k| k == &key)
        {
            self.top = Some((new_idx, off));
            if new_idx != old_idx {
                self.applied_delta = 0.0;
                self.last_written_y = None;
            }
        } else {
            self.top = None;
            self.applied_delta = 0.0;
            self.last_written_y = None;
        }
        if rows.is_empty() {
            self.seeking = None;
        }
        self.rebuild_prefix();
        self.prefix_dirty = false;
        self.total_height
    }

    pub(crate) fn record_height(
        &mut self,
        index: usize,
        height: f32,
        dragging: bool,
    ) -> Option<f32> {
        if index >= self.keys.len() || height <= 0.0 {
            return None;
        }
        let key = &self.keys[index];
        let had_measured = self.measured.contains_key(key);
        let current = self
            .measured
            .get(key)
            .copied()
            .unwrap_or(self.estimated[index]);
        if (current - height).abs() < 0.5 {
            if !had_measured {
                self.measured.insert(key.clone(), height);
            }
            return None;
        }
        self.measured.insert(key.clone(), height);
        if dragging {
            // Freeze the scrollbar scale during a thumb drag so newly materialized
            // rows never shift the thumb under the user's pointer.
            self.prefix_dirty = true;
            return None;
        }
        self.rebuild_prefix();
        Some(self.total_height)
    }

    pub(crate) fn flush_dirty(&mut self) -> Option<f32> {
        if !self.prefix_dirty {
            return None;
        }
        self.prefix_dirty = false;
        self.rebuild_prefix();
        Some(self.total_height)
    }

    pub(crate) fn top_enter(
        &mut self,
        index: usize,
        offset: f32,
        height: f32,
        dragging: bool,
    ) -> Option<f32> {
        if index >= self.keys.len() {
            return None;
        }
        self.top = Some((index, offset.max(0.0)));
        self.seeking = None;
        self.applied_delta = 0.0;
        self.last_written_y = None;
        self.record_height(index, height, dragging)
    }

    pub(crate) fn row_offset(&mut self, index: usize, viewport_y: f32) -> bool {
        if index == 0 || index >= self.keys.len() || viewport_y <= 0.0 {
            return false;
        }
        let Some(&prev_h) = self.measured.get(&self.keys[index - 1]) else {
            return false;
        };
        // Only row `top + 1` has `0 < viewport_y <= height[top]`.
        if viewport_y > prev_h + 0.05 {
            return false;
        }
        self.top = Some((index - 1, (prev_h - viewport_y).max(0.0)));
        self.seeking = None;
        self.applied_delta = 0.0;
        self.last_written_y = None;
        true
    }

    pub(crate) fn finish_seek_if_moved(&mut self, content_y: f32) {
        if self
            .seeking
            .is_some_and(|s| (s.from_y - content_y).abs() > 0.5)
        {
            self.seeking = None;
        }
    }

    pub(crate) fn current_s(&self, content_y: f32, content_height: f32) -> f32 {
        if let Some((row, offset)) = self.top
            && row < self.keys.len()
        {
            return (self.prefix[row] + offset).clamp(0.0, self.total_height);
        }
        if self.keys.is_empty() || content_height <= 0.0 {
            return 0.0;
        }
        let frac = (-content_y / content_height).clamp(0.0, 1.0);
        let pos = frac * self.keys.len() as f32;
        let idx = (pos.floor() as usize).min(self.keys.len() - 1);
        let sub = pos - idx as f32;
        let row_h = self.prefix[idx + 1] - self.prefix[idx];
        (self.prefix[idx] + sub * row_h).clamp(0.0, self.total_height)
    }

    pub(crate) fn ratio(
        &self,
        visible_height: f32,
        content_y: f32,
        content_height: f32,
        following: bool,
    ) -> f32 {
        let max_scroll = (self.total_height - visible_height).max(0.0);
        if max_scroll <= 0.0 {
            return 0.0;
        }
        if self.seeking.is_some() {
            return (self.current_s(content_y, content_height) / max_scroll).clamp(0.0, 1.0);
        }
        if let Some((row, offset)) = self.top
            && row < self.keys.len()
        {
            if content_y >= -0.5 {
                return 0.0;
            }
            let s = (self.prefix[row] + offset).clamp(0.0, self.total_height);
            return (s / max_scroll).clamp(0.0, 1.0);
        }
        if following {
            return 1.0;
        }
        if content_y >= -0.5 {
            return 0.0;
        }
        (self.current_s(content_y, content_height) / max_scroll).clamp(0.0, 1.0)
    }

    pub(crate) fn scrub(
        &mut self,
        ratio: f32,
        visible_height: f32,
        current_y: f32,
        content_height: f32,
    ) -> Option<ScrubAction> {
        let n = self.keys.len();
        if n == 0 {
            return None;
        }
        let r = ratio.clamp(0.0, 1.0);
        if r <= 0.001 {
            self.top = Some((0, 0.0));
            self.seeking = None;
            self.applied_delta = 0.0;
            self.last_written_y = Some(0.0);
            return Some(ScrubAction::SetOffset(0.0));
        }
        if r >= 0.999 {
            let max_scroll = (self.total_height - visible_height).max(0.0);
            let curr_s = self.current_s(current_y, content_height);
            if (max_scroll - curr_s).abs() > visible_height * 0.5 {
                let origin_s = self.seeking.map_or(curr_s, |s| s.origin_s);
                let from_y = self.seeking.map_or(current_y, |s| s.from_y);
                let top_row = self.row_at(max_scroll);
                let top_off = (max_scroll - self.prefix[top_row]).max(0.0);
                self.top = Some((top_row, top_off));
                self.seeking = Some(SeekState { from_y, origin_s });
            }
            self.applied_delta = 0.0;
            self.last_written_y = None;
            return Some(ScrubAction::SeekRow((n - 1) as i32));
        }
        let max_scroll = (self.total_height - visible_height).max(0.0);
        let target_s = r * max_scroll;
        let curr_s = self.current_s(current_y, content_height);
        let delta_s = target_s - curr_s;
        if self
            .last_written_y
            .is_none_or(|y| (y - current_y).abs() > 0.01)
        {
            self.applied_delta = 0.0;
        }
        // Keep direct pixel updates under ListView's 1.5x viewport random-seek threshold
        // so Slint walks existing/adjacent delegates instead of re-indexing by average height.
        if self.seeking.is_none() && delta_s.abs() <= (visible_height * 0.9).max(1.0) {
            let step = delta_s - self.applied_delta;
            let new_y = (current_y - step).min(0.0);
            self.applied_delta = delta_s;
            self.last_written_y = Some(new_y);
            return Some(ScrubAction::SetOffset(new_y));
        }
        let origin_s = self.seeking.map_or(curr_s, |s| s.origin_s);
        let from_y = self.seeking.map_or(current_y, |s| s.from_y);
        let top_row = self.row_at(target_s);
        let top_off = (target_s - self.prefix[top_row]).max(0.0);
        self.top = Some((top_row, top_off));
        self.seeking = Some(SeekState { from_y, origin_s });
        self.applied_delta = 0.0;
        self.last_written_y = None;
        if target_s < origin_s {
            Some(ScrubAction::SeekRow(top_row as i32))
        } else {
            Some(ScrubAction::SeekRow(
                self.row_at((target_s + visible_height).min(self.total_height)) as i32,
            ))
        }
    }

    pub(crate) fn row_at(&self, s: f32) -> usize {
        if self.keys.is_empty() {
            return 0;
        }
        self.prefix[1..]
            .partition_point(|&end| end <= s)
            .min(self.keys.len() - 1)
    }

    fn rebuild_prefix(&mut self) {
        self.prefix.clear();
        self.prefix.reserve(self.keys.len() + 1);
        self.prefix.push(0.0);
        let mut acc = 0.0f32;
        for (key, est) in self.keys.iter().zip(&self.estimated) {
            acc += self.measured.get(key).copied().unwrap_or(*est);
            self.prefix.push(acc);
        }
        self.total_height = acc;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sen::store::Key;

    fn mixed_rows() -> Vec<(RowKey, f32)> {
        (0..88_i64)
            .map(|i| {
                let h = match i % 15 {
                    0..=7 => 45.0,
                    8..=12 => 210.0,
                    13 => 270.0,
                    _ => 140.0,
                };
                (RowKey::Message(Key(i + 1)), h)
            })
            .collect()
    }

    #[test]
    fn scrubbing_across_mixed_media_is_monotonic_and_reaches_endpoints() {
        let mut vs = VirtualScroll::default();
        let rows = mixed_rows();
        let total = vs.sync_rows(&rows, 15, 600.0);
        let vh = 500.0;
        let max_scroll = total - vh;

        let mut prev_s = -1.0;
        for step in 0..=40 {
            let r = step as f32 / 40.0;
            let s = if r <= 0.001 {
                0.0
            } else if r >= 0.999 {
                max_scroll
            } else {
                r * max_scroll
            };
            let idx = vs.row_at(s);
            let offset = (s - vs.prefix[idx]).max(0.0);
            let _ = vs.top_enter(idx, offset, rows[idx].1, true);
            let got = vs.current_s(-s, total);
            assert!(
                got + 0.01 >= prev_s,
                "position moved backwards at step {step}: {got} < {prev_s}"
            );
            prev_s = got;
        }
        assert_eq!(
            vs.scrub(0.0, vh, -500.0, total),
            Some(ScrubAction::SetOffset(0.0))
        );
        assert_eq!(
            vs.scrub(1.0, vh, -500.0, total),
            Some(ScrubAction::SeekRow(87))
        );
    }

    #[test]
    fn measured_heights_freeze_during_drag_and_flush_on_release() {
        let mut vs = VirtualScroll::default();
        let rows = mixed_rows();
        let initial_total = vs.sync_rows(&rows, 15, 600.0);
        assert!(vs.record_height(10, 260.0, true).is_none());
        assert_eq!(vs.total_height(), initial_total);
        let flushed = vs.flush_dirty().expect("dirty heights should flush");
        assert!((flushed - (initial_total + 50.0)).abs() < 0.01);
        assert!(vs.flush_dirty().is_none());
    }

    #[test]
    fn rapid_double_scrub_before_layout_does_not_double_apply_delta() {
        let mut vs = VirtualScroll::default();
        let rows = mixed_rows();
        let total = vs.sync_rows(&rows, 15, 600.0);
        let vh = 600.0;
        let max_scroll = total - vh;
        vs.top_enter(40, 10.0, rows[40].1, true);
        let start_s = vs.current_s(0.0, total);
        let r1 = ((start_s + 50.0) / max_scroll).clamp(0.0, 1.0);
        let r2 = ((start_s + 90.0) / max_scroll).clamp(0.0, 1.0);

        let a1 = vs.scrub(r1, vh, -1000.0, total).unwrap();
        let y1 = match a1 {
            ScrubAction::SetOffset(y) => y,
            _ => panic!("expected small SetOffset"),
        };
        assert!((y1 - (-1050.0)).abs() < 0.5);

        // Second move before ListView relayouts (top_enter has not fired yet, current_y is y1).
        let a2 = vs.scrub(r2, vh, y1, total).unwrap();
        let y2 = match a2 {
            ScrubAction::SetOffset(y) => y,
            _ => panic!("expected small SetOffset"),
        };
        assert!((y2 - (-1090.0)).abs() < 0.5);
    }

    #[test]
    fn large_jumps_use_seek_row_in_expected_direction() {
        let mut vs = VirtualScroll::default();
        let rows = mixed_rows();
        let total = vs.sync_rows(&rows, 15, 600.0);
        let vh = 500.0;

        vs.top_enter(75, 0.0, rows[75].1, true);
        match vs.scrub(0.1, vh, -5000.0, total) {
            Some(ScrubAction::SeekRow(row)) => {
                assert!(row < 30, "expected row near top, got {row}")
            }
            other => panic!("expected SeekRow, got {other:?}"),
        }

        vs.top_enter(2, 0.0, rows[2].1, true);
        match vs.scrub(0.85, vh, -100.0, total) {
            Some(ScrubAction::SeekRow(row)) => {
                assert!(row > 60, "expected row near bottom, got {row}")
            }
            other => panic!("expected SeekRow, got {other:?}"),
        }
    }

    #[test]
    fn ratio_does_not_flicker_to_bottom_when_content_y_exceeds_stale_extent() {
        let mut vs = VirtualScroll::default();
        let rows = mixed_rows();
        let total = vs.sync_rows(&rows, 15, 600.0);
        let vh = 500.0;
        vs.top_enter(30, 12.0, rows[30].1, false);
        let expected = ((vs.prefix[30] + 12.0) / (total - vh)).clamp(0.0, 1.0);
        // Simulate ListView scrolling into taller media rows so history_y becomes much more negative
        // than ListView's stale previous extent before virtual-history-height catches up.
        let stale_small_extent = 1000.0;
        let jumped_y = -2500.0;
        let got = vs.ratio(vh, jumped_y, stale_small_extent + vh, false);
        assert!(
            (got - expected).abs() < 0.001 && got < 0.9,
            "ratio flickered toward bottom: got {got}, expected {expected}"
        );
    }

    #[test]
    fn row_offset_infers_exact_zero_top_row_and_ignores_lower_rows() {
        let mut vs = VirtualScroll::default();
        let rows = mixed_rows();
        let total = vs.sync_rows(&rows, 15, 600.0);
        let _ = vs.record_height(9, rows[9].1, false);
        let _ = vs.record_height(10, rows[10].1, false);
        let _ = vs.record_height(11, rows[11].1, false);
        vs.top_enter(9, 10.0, rows[9].1, false);

        // Lower row below the top row has viewport_y > height[idx - 1], so it must be ignored.
        assert!(!vs.row_offset(11, rows[9].1 + rows[10].1 - 10.0));
        assert!((vs.current_s(-500.0, total) - (vs.prefix[9] + 10.0)).abs() < 0.01);

        // Row 10 sits directly below row 9; viewport_y <= height[9] infers row 9 as top.
        assert!(vs.row_offset(10, rows[9].1));
        assert!((vs.current_s(-500.0, total) - vs.prefix[9]).abs() < 0.01);
    }

    #[test]
    fn seek_row_keeps_target_ratio_while_in_flight() {
        let mut vs = VirtualScroll::default();
        let rows = mixed_rows();
        let total = vs.sync_rows(&rows, 15, 600.0);
        let vh = 500.0;
        vs.top_enter(80, 0.0, rows[80].1, false);

        let action = vs.scrub(0.3, vh, -8000.0, total);
        assert!(matches!(action, Some(ScrubAction::SeekRow(_))));

        // Before ListView moves away from current_y = -8000.0, ratio must stay near 0.3, not flicker to 1.0.
        vs.finish_seek_if_moved(-8000.0);
        let in_flight_ratio = vs.ratio(vh, -8000.0, total, false);
        assert!(
            (in_flight_ratio - 0.3).abs() < 0.05,
            "in-flight seek ratio flickered away from 0.3: {in_flight_ratio}"
        );

        // Once ListView moves, finish_seek_if_moved clears seeking, and top_enter updates to actual row.
        vs.finish_seek_if_moved(-2500.0);
        let target_row = vs.row_at(0.3 * (total - vh));
        vs.top_enter(target_row, 0.0, rows[target_row].1, false);
        let settled = vs.ratio(vh, -2500.0, total, false);
        assert!(
            (settled - 0.3).abs() < 0.05,
            "settled ratio mismatch: {settled}"
        );
    }

    #[test]
    fn sync_rows_remaps_top_when_older_rows_are_prepended() {
        let mut vs = VirtualScroll::default();
        let rows = mixed_rows();
        let older: Vec<_> = rows[10..].to_vec();
        let _ = vs.sync_rows(&older, 15, 600.0);
        vs.top_enter(5, 14.0, older[5].1, false);
        let anchored_key = older[5].0.clone();

        let total = vs.sync_rows(&rows, 15, 600.0);
        let expected_idx = rows.iter().position(|(k, _)| k == &anchored_key).unwrap();
        assert_eq!(expected_idx, 15);
        assert!((vs.current_s(-100.0, total) - (vs.prefix[15] + 14.0)).abs() < 0.01);
    }
}
