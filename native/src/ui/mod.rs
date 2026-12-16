// the toolkit on top of the engine, who's under the pointer, what's animating, what scrolled, and flexbox layout

// the shell uses part of the toolkit so far, and the pages being ported will use the rest
#![allow(dead_code)]

mod anim;
mod drag;
mod icons;
mod input;
mod layout;

#[allow(unused_imports)]
pub use anim::{damped_step, Curve, Spring};
pub use drag::Reorder;
pub use icons::Icons;
pub use input::Input;
#[allow(unused_imports)]
pub use layout::{col, div, icon, image, paint, row, text, text_paint, text_raw, El, IntoText, Painter};

use crate::gfx::{Rect, Scene, TextSystem};
use std::any::Any;
use std::collections::HashMap;
use std::ops::Range;

pub type Id = u64;

#[inline]
fn hash_str(name: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let bytes = name.as_bytes();
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        h = (h ^ u64::from_ne_bytes(chunk.try_into().unwrap())).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    for &b in chunks.remainder() {
        h = (h ^ b as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    h ^ (bytes.len() as u64).rotate_left(32)
}

#[inline]
pub fn id(name: &str) -> Id {
    let h = hash_str(name);
    h ^ (h >> 32)
}

#[inline]
pub fn id_at(name: &str, index: usize) -> Id {
    let h = (hash_str(name) ^ index as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    h ^ (h >> 32)
}

#[inline]
pub fn id_pair(name: &str, a: usize, b: usize) -> Id {
    let h = (hash_str(name) ^ a as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    let h = (h ^ b as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    h ^ (h >> 32)
}

// a second id from the same box, so one element can run several animations (a hover fade and a press bounce) without them sharing a key
pub fn sub(base: Id, part: u64) -> Id {
    base.wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(part)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    X,
    Y,
}

// a box from the last frame that can take the pointer, in paint order so the last one is on top, and scroll views say which way they move
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hit {
    pub id: Id,
    // the part that can be pointed at, after clipping, and where the whole box is
    pub rect: Rect,
    pub full: Rect,
    pub scroll: Option<Axis>,
    pub passive: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Scroll {
    pub offset: f32,
    pub target: f32,
    pub max: f32,
    // the scrollbar from the last frame, where its track runs and how tall its thumb is, for dragging
    pub bar_top: f32,
    pub bar_len: f32,
    pub thumb: f32,
    // how lit the scrollbar is, brighter under the pointer, while dragged and just after scrolling
    pub glow: f32,
}

// the scrollbar of a scroll view takes the pointer under an id of its own
pub(crate) fn scrollbar_id(scroll: Id) -> Id {
    sub(scroll, 0x5c_0b_a7)
}

// where a thumb grabbed at grab (its distance from the thumb's top) sits for a pointer at y, as a scroll offset
pub(crate) fn offset_for_thumb(s: &Scroll, y: f32, grab: f32) -> f32 {
    let room = (s.bar_len - s.thumb).max(1.0);
    (((y - grab) - s.bar_top) / room).clamp(0.0, 1.0) * s.max
}

// how far two fingers travel sideways to go back, and the pause that ends one swipe
const SWIPE_BACK: f32 = 110.0;
const SWIPE_PAUSE: f32 = 0.25;

// how far a swipe travels before it picks sideways or up and down for good
const AXIS_SLOP: f32 = 4.0;

pub struct Ui {
    pub input: Input,
    pub icons: Icons,
    hits: Vec<Hit>,
    next_hits: Vec<Hit>,
    hot: Option<Id>,
    active: Option<Id>,
    clicked: Option<Id>,
    focused: Option<Id>,
    // every text field drawn this frame, so a press can arm the ime for the one under the pointer before the tap ends
    text_ids: Vec<Id>,
    // each field's cursor position in characters, remembered while it stays focused
    cursors: HashMap<Id, usize>,
    selected_text: Option<Id>,
    // what a right click landed on this frame
    context: Option<Id>,
    // a sideways two finger swipe nothing else took, how far it's gone, when it last moved, and whether it already went back
    swipe: f32,
    swipe_at: f32,
    swipe_spent: bool,
    went_back: bool,
    // the way the current trackpad swipe or finger picked, when it last moved, and what it travelled before picking
    swipe_axis: Option<Axis>,
    swipe_axis_at: f32,
    swipe_undecided: (f32, f32),
    anims: anim::Anims,
    scrolls: HashMap<Id, Scroll>,
    // a scrollbar being dragged, its scroll view and where on the thumb it was grabbed
    dragging_bar: Option<(Id, f32)>,
    // when each scroll view last moved under the wheel, so things that scroll on their own can stay out of the way
    wheeled: HashMap<Id, f32>,
    engine: layout::Engine,
    // small bits of state an element keeps between frames, like a button's spring
    memory: HashMap<Id, (u64, Box<dyn Any>)>,
    frame_id: u64,
    time: f32,
    dt: f32,
    moving: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    pub fn new() -> Self {
        Self {
            input: Input::default(),
            icons: Icons::new(),
            hits: Vec::new(),
            next_hits: Vec::new(),
            hot: None,
            active: None,
            clicked: None,
            focused: None,
            text_ids: Vec::new(),
            cursors: HashMap::new(),
            selected_text: None,
            context: None,
            swipe: 0.0,
            swipe_at: 0.0,
            swipe_spent: false,
            went_back: false,
            swipe_axis: None,
            swipe_axis_at: 0.0,
            swipe_undecided: (0.0, 0.0),
            anims: anim::Anims::default(),
            scrolls: HashMap::new(),
            dragging_bar: None,
            wheeled: HashMap::new(),
            engine: layout::Engine::default(),
            memory: HashMap::new(),
            frame_id: 0,
            time: 0.0,
            dt: 1.0 / 60.0,
            moving: false,
        }
    }

    // reads the pointer against last frame's boxes, so whatever was drawn on top decides hover and clicks
    pub fn begin(&mut self, time: f32, dt: f32) {
        self.frame_id = self.frame_id.wrapping_add(1);
        self.time = time;
        self.dt = dt;
        self.moving = false;
        let pointer = self.input.pointer;
        let under = |scroll: Option<Axis>| -> Option<Id> {
            let (x, y) = pointer?;
            self.hits
                .iter()
                .rev()
                .find(|h| h.scroll == scroll && (scroll.is_some() || !h.passive) && h.rect.contains(x, y))
                .map(|h| h.id)
        };
        self.hot = under(None);
        let rows = under(Some(Axis::X));
        let pages = under(Some(Axis::Y));

        self.text_ids.clear();
        self.clicked = None;
        self.context = if self.input.secondary { self.hot } else { None };
        self.went_back = self.input.back;
        self.lock_swipe_axis(time, rows.is_some());
        self.track_swipe(time, rows);
        if self.input.pressed {
            self.active = self.hot;
            if self.focused.is_some() && self.hot != self.focused {
                self.focused = None;
                self.selected_text = None;
            }
        }
        if self.input.released {
            if self.active.is_some() && self.active == self.hot {
                self.clicked = self.active;
            }
            self.active = None;
        }

        // trackpad swipes apply directly so scrolling tracks the fingers one to one with no rubber band lag
        for (target, delta) in [(rows, self.input.scroll_x_direct), (pages, self.input.scroll_direct)] {
            if delta == 0.0 {
                continue;
            }
            if let Some(id) = target {
                if let Some(s) = self.scrolls.get_mut(&id) {
                    let next = (s.offset + delta).clamp(0.0, s.max);
                    s.offset = next;
                    s.target = next;
                    self.wheeled.insert(id, time);
                }
            }
        }
        // notched mouse wheels move the target and glide smoothly toward it
        for (target, delta) in [(rows, self.input.wheel_x), (pages, self.input.wheel)] {
            if delta == 0.0 {
                continue;
            }
            if let Some(id) = target {
                if let Some(s) = self.scrolls.get_mut(&id) {
                    s.target = (s.target + delta).clamp(0.0, s.max);
                    self.wheeled.insert(id, time);
                }
            }
        }
        // a scrollbar's thumb follows the pointer while held, and a press on its track jumps the thumb under it
        if self.input.pressed {
            if let (Some(hot), Some((_, y))) = (self.hot, pointer) {
                if let Some((&scroll, s)) = self.scrolls.iter().find(|(id, _)| scrollbar_id(**id) == hot) {
                    let thumb_top = s.bar_top + (s.bar_len - s.thumb).max(0.0) * if s.max > 0.0 { s.offset / s.max } else { 0.0 };
                    let grab = if y >= thumb_top && y <= thumb_top + s.thumb { y - thumb_top } else { s.thumb * 0.5 };
                    self.dragging_bar = Some((scroll, grab));
                }
            }
        }
        if !self.input.down {
            self.dragging_bar = None;
        }
        if let (Some((scroll, grab)), Some((_, y))) = (self.dragging_bar, pointer) {
            if let Some(s) = self.scrolls.get_mut(&scroll) {
                let at = offset_for_thumb(s, y, grab);
                s.offset = at;
                s.target = at;
                self.wheeled.insert(scroll, time);
                self.moving = true;
            }
        }
        // lit under the pointer or while dragged, and for a moment after the view scrolls, then it fades back
        for (id, s) in self.scrolls.iter_mut() {
            let bar = scrollbar_id(*id);
            let recent = self.wheeled.get(id).is_some_and(|at| time - at < 0.9);
            let want = if self.hot == Some(bar) || self.dragging_bar.is_some_and(|(d, _)| d == *id) { 1.0 } else if recent { 0.6 } else { 0.0 };
            let next = s.glow + (want - s.glow) * (1.0 - (-dt * 10.0).exp());
            if (next - s.glow).abs() > 0.002 {
                self.moving = true;
            }
            s.glow = next;
        }

        // each scroll view eases toward where a wheel or auto-follow asked
        let follow = 1.0 - (-dt * 18.0).exp();
        for s in self.scrolls.values_mut() {
            if (s.target - s.offset).abs() < 0.05 {
                s.offset = s.target;
            } else {
                s.offset += (s.target - s.offset) * follow;
                self.moving = true;
            }
        }
    }

    // seconds since the app started, for things that move on their own like a breathing cover
    pub fn time(&self) -> f32 {
        self.time
    }

    // seconds since the last frame
    pub fn dt(&self) -> f32 {
        self.dt
    }

    // counts frames, so something can tell it wasn't drawn on the one before
    pub fn frame(&self) -> u64 {
        self.frame_id
    }

    // something drawn by hand is still moving, so another frame is wanted
    pub fn keep_moving(&mut self) {
        self.moving = true;
    }

    // a value this element keeps from frame to frame, made fresh the first time it's asked for
    pub fn memory<T: Default + 'static>(&mut self, id: Id) -> &mut T {
        let frame = self.frame_id;
        let slot = self.memory.entry(id).or_insert_with(|| (frame, Box::new(T::default())));
        slot.0 = frame;
        if !slot.1.is::<T>() {
            slot.1 = Box::new(T::default());
        }
        slot.1.downcast_mut::<T>().expect("just made the right kind")
    }

    pub fn hovered(&self, id: Id) -> bool {
        self.hot == Some(id)
    }

    pub fn pressed(&self, id: Id) -> bool {
        self.active == Some(id) && self.hot == Some(id)
    }

    // true while this box was pressed and the pointer is still held down, even after dragging outside it
    pub fn dragging(&self, id: Id) -> bool {
        self.active == Some(id) && self.input.down
    }

    pub fn clicked(&self, id: Id) -> bool {
        self.clicked == Some(id)
    }

    // the screen box of whatever element was clicked this frame, so detail pages can grow right out of the tapped card
    pub fn clicked_rect(&self) -> Option<Rect> {
        self.clicked.and_then(|id| self.rect(id))
    }

    pub fn focus(&mut self, id: Id) {
        self.focused = Some(id);
        self.selected_text = None;
    }

    pub fn blur(&mut self) {
        self.focused = None;
        self.selected_text = None;
    }

    pub fn is_focused(&self, id: Id) -> bool {
        self.focused == Some(id)
    }

    pub fn focused_id(&self) -> Option<Id> {
        self.focused
    }

    pub fn hot_id(&self) -> Option<Id> {
        self.hot
    }

    pub fn is_text_id(&self, id: Id) -> bool {
        self.text_ids.contains(&id)
    }

    pub fn cursor_pos(&self, id: Id) -> usize {
        self.cursors.get(&id).copied().unwrap_or(usize::MAX)
    }

    pub fn text_field_ids(&self) -> &[Id] {
        &self.text_ids
    }

    pub fn has_focus(&self) -> bool {
        self.focused.is_some()
    }

    pub(crate) fn text_is_selected(&self, id: Id) -> bool {
        self.selected_text == Some(id)
    }

    // focus, selection edits and enter for a one line text field, giving back whether it changed and whether it was submitted
    pub fn edit_text(&mut self, id: Id, value: &mut String, max_len: usize, digits_only: bool) -> (bool, bool) {
        if !self.text_ids.contains(&id) {
            self.text_ids.push(id);
        }
        if self.active == Some(id) && self.input.pressed {
            self.focused = Some(id);
            self.selected_text = None;
        }
        if self.focused != Some(id) {
            return (false, false);
        }
        if self.input.escape {
            self.blur();
            return (false, false);
        }

        let mut selected = if self.selected_text == Some(id) {
            select_all_range(value)
        } else {
            None
        };
        if self.input.select_all {
            selected = select_all_range(value);
            self.selected_text = selected.as_ref().map(|_| id);
        }

        let mut changed = false;

        #[cfg(not(target_os = "android"))]
        if self.input.copy || self.input.cut {
            if let Some(range) = selected.clone() {
                let copied = crate::system::copy_text(value[range.clone()].to_string());
                if self.input.cut && copied {
                    let edited = apply_text_edit(value, Some(range), "", usize::MAX, false);
                    changed |= edited != *value;
                    *value = edited;
                    selected = None;
                    self.selected_text = None;
                }
            }
        }

        // cursor movement (arrow keys and the compositor key bar): char-wise, home and end jump, any move drops a selection
        let mut cursor = self.cursors.get(&id).copied().unwrap_or_else(|| value.chars().count()).min(value.chars().count());
        if self.input.cursor_home {
            cursor = 0;
        }
        if self.input.cursor_end {
            cursor = value.chars().count();
        }
        if self.input.cursor_delta != 0 {
            cursor = (cursor as i32 + self.input.cursor_delta).clamp(0, value.chars().count() as i32) as usize;
        }
        if self.input.cursor_delta != 0 || self.input.cursor_home || self.input.cursor_end {
            selected = None;
            self.selected_text = None;
        }
        let byte_at = |v: &String, n: usize| v.char_indices().nth(n).map(|(b, _)| b).unwrap_or_else(|| v.len());
        if self.input.backspace {
            if let Some(range) = selected.clone() {
                let start_chars = value[..range.start.min(value.len())].chars().count();
                let edited = backspaced_text(value, selected.clone());
                if edited != *value {
                    *value = edited;
                    changed = true;
                    cursor = start_chars;
                }
                selected = None;
                self.selected_text = None;
            } else if cursor > 0 {
                let from = byte_at(value, cursor - 1);
                let to = byte_at(value, cursor);
                let edited = apply_text_edit(value, Some(from..to), "", usize::MAX, false);
                if edited != *value {
                    *value = edited;
                    changed = true;
                    cursor -= 1;
                }
            }
        }
        if self.input.delete_forward {
            if let Some(range) = selected.clone() {
                let start_chars = value[..range.start.min(value.len())].chars().count();
                let edited = apply_text_edit(value, Some(range), "", usize::MAX, false);
                if edited != *value {
                    *value = edited;
                    changed = true;
                    cursor = start_chars;
                }
                selected = None;
                self.selected_text = None;
            } else if cursor < value.chars().count() {
                let from = byte_at(value, cursor);
                let to = byte_at(value, cursor + 1);
                let edited = apply_text_edit(value, Some(from..to), "", usize::MAX, false);
                if edited != *value {
                    *value = edited;
                    changed = true;
                }
            }
        }
        if !self.input.typed.is_empty() {
            let typed = std::mem::take(&mut self.input.typed);
            let range = selected.clone().unwrap_or_else(|| {
                let b = byte_at(value, cursor);
                b..b
            });
            let before = value[..range.start.min(value.len())].chars().count();
            let edited = apply_text_edit(value, Some(range), &typed, max_len, digits_only);
            changed |= edited != *value;
            *value = edited;
            cursor = (before + typed.chars().count()).min(value.chars().count());
            if selected.is_some() {
                selected = None;
                self.selected_text = None;
            }
        }
        if self.input.paste {
            if let Some(text) = crate::system::paste_text() {
                let range = selected.clone().unwrap_or_else(|| {
                    let b = byte_at(value, cursor);
                    b..b
                });
                let before = value[..range.start.min(value.len())].chars().count();
                let edited = apply_text_edit(value, Some(range), &text, max_len, digits_only);
                changed |= edited != *value;
                *value = edited;
                cursor = (before + text.chars().count()).min(value.chars().count());
                if selected.is_some() {
                    self.selected_text = None;
                }
            }
        }
        self.cursors.insert(id, cursor.min(value.chars().count()));
        let submitted = self.input.enter;
        (changed, submitted)
    }

    // a right click, two-finger click or ctrl-click on this
    pub fn context_clicked(&self, id: Id) -> bool {
        self.context == Some(id)
    }

    // the mouse's back button, or two fingers swiped right across something that couldn't scroll that way
    pub fn went_back(&self) -> bool {
        self.went_back
    }

    // a new touch decides its scroll direction fresh, like on the phone, however soon after the last one it lands
    pub fn begin_swipe(&mut self) {
        self.swipe_axis = None;
        self.swipe_undecided = (0.0, 0.0);
    }

    // a swipe is never perfectly straight, so it keeps to the way it started, otherwise the page drifts while a shelf slides; like on the phone, the direction is decided once per touch and held until the finger lifts, and over a sideways shelf a mostly-sideways swipe is the shelf's even if it drifts up or down a little
    fn lock_swipe_axis(&mut self, time: f32, over_shelf: bool) {
        let (dx, dy) = (self.input.scroll_x_direct, self.input.scroll_direct);
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        // a finger still down keeps its axis through pauses in the drag; only trackpad bursts (no finger, no button) re-decide after a pause
        if !self.input.touching && !self.input.down && time - self.swipe_axis_at > SWIPE_PAUSE {
            self.swipe_axis = None;
            self.swipe_undecided = (0.0, 0.0);
        }
        self.swipe_axis_at = time;
        let axis = match self.swipe_axis {
            Some(axis) => axis,
            None => {
                let (x, y) = (self.swipe_undecided.0 + dx, self.swipe_undecided.1 + dy);
                if x.abs().max(y.abs()) < AXIS_SLOP {
                    self.swipe_undecided = (x, y);
                    (self.input.scroll_x_direct, self.input.scroll_direct) = (0.0, 0.0);
                    return;
                }
                // the few points held back while deciding still count, so nothing feels lost
                (self.input.scroll_x_direct, self.input.scroll_direct) = (x, y);
                self.swipe_undecided = (0.0, 0.0);
                let sideways = if over_shelf { x.abs() >= y.abs() * 0.6 } else { x.abs() > y.abs() };
                *self.swipe_axis.insert(if sideways { Axis::X } else { Axis::Y })
            }
        };
        match axis {
            Axis::X => self.input.scroll_direct = 0.0,
            Axis::Y => self.input.scroll_x_direct = 0.0,
        }
    }

    // the trackpad's sideways swipes that no shelf could use add up into a back gesture, once per swipe
    fn track_swipe(&mut self, time: f32, rows: Option<Id>) {
        let (dx, dy) = if self.input.swipe_x != 0.0 || self.input.swipe_y != 0.0 {
            (self.input.swipe_x, self.input.swipe_y)
        } else {
            (self.input.scroll_x_direct, self.input.scroll_direct)
        };
        if time - self.swipe_at > SWIPE_PAUSE {
            self.swipe = 0.0;
            self.swipe_spent = false;
        }
        if dx == 0.0 || dx.abs() < dy.abs() * 1.5 {
            return;
        }
        self.swipe_at = time;
        let taken = rows.and_then(|id| self.scrolls.get(&id)).is_some_and(|s| (dx < 0.0 && s.offset > 0.5) || (dx > 0.0 && s.offset < s.max - 0.5));
        if taken {
            self.swipe = 0.0;
            return;
        }
        self.swipe += dx;
        // fingers moving right scroll content toward its start, which comes in as a negative delta
        if !self.swipe_spent && self.swipe < -SWIPE_BACK {
            self.swipe_spent = true;
            self.went_back = true;
        }
    }

    // whether the live pointer is over an interactive box, empty chrome drags the window instead
    pub fn over_anything(&self) -> bool {
        self.input.pointer.is_some_and(|(x, y)| self.over_interactive_at(x, y))
    }

    // checks coordinates directly against interactive boxes so quick clicks in the top strip never read stale hover
    pub fn over_interactive_at(&self, x: f32, y: f32) -> bool {
        self.hits.iter().rev().any(|h| h.scroll.is_none() && !h.passive && h.rect.contains(x, y))
    }

    // checks whether coordinates sit over any of the given chrome controls
    pub fn over_any_of(&self, x: f32, y: f32, ids: &[Id]) -> bool {
        self.hits.iter().rev().any(|h| h.scroll.is_none() && ids.contains(&h.id) && h.rect.contains(x, y))
    }

    // where a box with this id was drawn last frame, whole and unclipped
    pub fn rect(&self, id: Id) -> Option<Rect> {
        self.hits.iter().rev().find(|h| h.id == id).map(|h| h.full)
    }

    // the part of that box actually on screen last frame, after clipping and scrolling
    pub fn visible_rect(&self, id: Id) -> Option<Rect> {
        self.hits.iter().rev().find(|h| h.id == id).map(|h| h.rect)
    }

    // the text field under a point in last frame's boxes, so a press can arm the ime before the next frame redraws
    pub fn text_field_at(&self, x: f32, y: f32) -> Option<Rect> {
        self.hits.iter().rev().find(|h| self.text_ids.contains(&h.id) && h.rect.contains(x, y)).map(|h| h.rect)
    }

    pub fn text_field_id_at(&self, x: f32, y: f32) -> Option<Id> {
        self.hits.iter().rev().find(|h| self.text_ids.contains(&h.id) && h.rect.contains(x, y)).map(|h| h.id)
    }

    // whether the pointer sits anywhere inside this box's visible rect, even over its children
    pub fn pointer_in(&self, id: Id) -> bool {
        let Some((x, y)) = self.input.pointer else { return false };
        self.hits.iter().rev().find(|h| h.id == id).is_some_and(|h| h.rect.contains(x, y))
    }

    // how far a scroll view has scrolled so far
    pub fn scroll_offset(&self, id: Id) -> f32 {
        self.scrolls.get(&id).map_or(0.0, |s| s.offset)
    }

    // moves a scroll view's target by delta and lets it glide there, like the wheel does
    pub fn nudge_scroll(&mut self, id: Id, delta: f32) {
        if let Some(s) = self.scrolls.get_mut(&id) {
            s.target = (s.target + delta).clamp(0.0, s.max);
        }
    }

    // whether someone moved this scroll view themselves in the last few seconds
    pub fn scrolled_recently(&self, id: Id, seconds: f32) -> bool {
        self.wheeled.get(&id).is_some_and(|t| self.time - t < seconds)
    }

    // jumps a scroll view straight to y (clamped once its content is known), for snapshots and restoring a page
    pub fn scroll_to(&mut self, id: Id, y: f32) {
        let s = self.scrolls.entry(id).or_default();
        s.target = y.clamp(0.0, s.max);
        s.offset = s.target;
    }

    pub fn anim(&mut self, id: Id, target: f32, duration: f32, curve: Curve) -> f32 {
        let (value, moving) = self.anims.get(id, target, duration, curve, self.time);
        self.moving |= moving;
        value
    }

    // 0 to 1 and back as on flips, on the ios curve
    pub fn flag(&mut self, id: Id, on: bool, duration: f32) -> f32 {
        self.anim(id, if on { 1.0 } else { 0.0 }, duration, Curve::Ios)
    }

    // scroll views drawn until this is cleared get room to scroll their end above whatever floats below y
    pub fn set_floating_foot(&mut self, y: Option<f32>) {
        self.engine.foot = y;
    }

    pub fn render(&mut self, scene: &mut Scene, text: &mut TextSystem, root: El<'_>, rect: Rect) {
        let mut painter = Painter { scene, text, icons: &self.icons };
        self.engine.run(root, rect, &mut painter, &mut self.next_hits, &mut self.scrolls);
    }

    // true while something is still moving and needs another frame
    pub fn end(&mut self) -> bool {
        std::mem::swap(&mut self.hits, &mut self.next_hits);
        self.next_hits.clear();
        self.input.end_frame();
        self.anims.end_frame();
        if self.frame_id.is_multiple_of(120) || self.memory.len() > 256 {
            let now = self.frame_id;
            self.memory.retain(|_, (seen, _)| now.wrapping_sub(*seen) <= 120);
        }
        if self.wheeled.len() > 64 {
            let now = self.time;
            self.wheeled.retain(|_, at| now - *at < 60.0);
        }
        if self.scrolls.len() > 64 {
            self.scrolls.retain(|_, s| s.offset > 0.0 || s.target > 0.0);
        }
        self.moving
    }

    // drops transient ui state and layout slabs while hidden without losing scroll positions
    pub fn trim_background(&mut self) {
        self.hits.clear();
        self.hits.shrink_to_fit();
        self.next_hits.clear();
        self.next_hits.shrink_to_fit();
        self.memory.clear();
        self.memory.shrink_to_fit();
        self.wheeled.clear();
        self.wheeled.shrink_to_fit();
        self.anims.trim_background();
        self.engine.trim_background();
        self.icons.trim_background();
    }
}

fn select_all_range(value: &str) -> Option<Range<usize>> {
    (!value.is_empty()).then_some(0..value.len())
}

fn apply_text_edit(
    value: &str,
    selected: Option<Range<usize>>,
    inserted: &str,
    max_len: usize,
    digits_only: bool,
) -> String {
    let range = selected.unwrap_or(value.len()..value.len());
    let prefix = &value[..range.start];
    let suffix = &value[range.end..];
    let available = max_len.saturating_sub(prefix.chars().count() + suffix.chars().count());
    let insertion: String = inserted
        .chars()
        .filter(|ch| !ch.is_control() && (!digits_only || ch.is_ascii_digit()))
        .take(available)
        .collect();
    format!("{prefix}{insertion}{suffix}")
}

fn backspaced_text(value: &str, selected: Option<Range<usize>>) -> String {
    let selected = selected.or_else(|| {
        value
            .char_indices()
            .next_back()
            .map(|(start, ch)| start..start + ch.len_utf8())
    });
    apply_text_edit(value, selected, "", usize::MAX, false)
}

#[cfg(test)]
mod tests {
    #[test]
    fn dragging_the_thumb_maps_its_travel_onto_the_scroll() {
        // a 400 tall track with a 100 tall thumb leaves 300 to travel, over 1000 of scroll
        let s = Scroll { max: 1000.0, bar_top: 50.0, bar_len: 400.0, thumb: 100.0, ..Scroll::default() };
        assert_eq!(super::offset_for_thumb(&s, 50.0, 0.0), 0.0);
        assert_eq!(super::offset_for_thumb(&s, 200.0, 0.0), 500.0);
        assert_eq!(super::offset_for_thumb(&s, 350.0, 0.0), 1000.0);
        // grabbed 40 down the thumb, the thumb's top is 40 above the pointer
        assert_eq!(super::offset_for_thumb(&s, 240.0, 40.0), 500.0);
        // past either end it stops there
        assert_eq!(super::offset_for_thumb(&s, -100.0, 0.0), 0.0);
        assert_eq!(super::offset_for_thumb(&s, 9_000.0, 0.0), 1000.0);
        assert_ne!(super::scrollbar_id(7), 7);
    }

    use super::*;

    #[test]
    fn typing_replaces_selected_text() {
        assert_eq!(apply_text_edit("hello", Some(1..4), "i", 80, false), "hio");
    }

    #[test]
    fn empty_insertion_deletes_selected_text() {
        assert_eq!(apply_text_edit("hello", Some(1..4), "", 80, false), "ho");
    }

    #[test]
    fn paste_replaces_selected_text() {
        assert_eq!(
            apply_text_edit("search", Some(0..6), "music", 80, false),
            "music"
        );
    }

    #[test]
    fn selecting_all_empty_text_has_no_range() {
        assert_eq!(select_all_range(""), None);
    }

    #[test]
    fn selection_ranges_are_utf8_safe() {
        let value = "café 🎵";
        let selection = select_all_range(value);
        assert_eq!(selection, Some(0..value.len()));
        assert_eq!(apply_text_edit(value, selection, "曲", 80, false), "曲");
    }

    #[test]
    fn smoothed_trackpad_swipes_still_trigger_back_and_mouse_wheels_do_not() {
        let mut ui = Ui::new();
        // mouse wheel alone sets smoothed wheel without swipe deltas
        ui.input.scrolled(-120.0, 0.0, false);
        ui.begin(0.1, 0.016);
        assert!(!ui.went_back());
        ui.end();

        // smoothed linux trackpad events keep unscaled swipe deltas for back navigation
        ui.input.swiped(-120.0, 0.0);
        ui.input.scrolled(-300.0, 0.0, false);
        ui.begin(0.2, 0.016);
        assert!(ui.went_back());
        ui.end();
    }
}
