//! Where the islands of one screen go.
use crate::state::State;
use crate::ui::Ctx;
use crate::views::bar;
use smooth_compose::painter::Shared;
use smooth_core::config::{Edge, Island};
use smooth_core::layout::{fit_apps, grow, row, Item, Placed};
use smooth_core::{rect, Rect};
use std::cmp::Ordering;

pub const GAP: f32 = 8.0;
pub const MARGIN: f32 = 8.0;
/// The strip kept free for the bar.
pub const STRIP: f32 = bar::PILL_H + MARGIN * 2.0 - 4.0;
/// Screen-edge reservation for the vertical bar, including its configurable inset.
pub fn vertical_strip(st: &State) -> f32 {
    bar::RAIL_W + st.cfg.bar.rail_margin + 4.0
}

/// Places in units of the interface, on a screen of `w`×`h` such units. Fills in `ctx.apps`.
/// `grown`: an island that has turned into a panel of that size; the others make room for it.
pub fn islands(st: &State, sh: &Shared, ctx: &mut Ctx, grown: Option<(Island, (f32, f32))>) -> Vec<(Island, Rect)> {
    if st.cfg.bar.edge.vertical() {
        return vertical_islands(st, ctx);
    }
    let order = &st.cfg.bar.order;
    let mid = order.iter().position(|i| *i == Island::Pill).unwrap_or(0);
    let mut items: Vec<_> = order.iter().filter(|i| st.cfg.bar.island_visible(**i)).map(|i| Item { kind: *i, w: if *i == Island::Apps { 0.0 } else { bar::size(st, sh, *ctx, *i).0 } }).collect();
    // Keep the user's position in the order even when all favourite apps are closed.
    items.retain(|i| i.kind != Island::Tray || i.w > 0.0);
    // The apps take what the others leave.
    let n = st.tasks_on(ctx.monitor).len();
    let has_apps = items.iter().any(|i| i.kind == Island::Apps);
    loop {
        let others: f32 = items.iter().filter(|i| i.kind != Island::Apps).map(|i| i.w + GAP).sum();
        let (least, room) = (10.0 + bar::SLOT, ctx.w - MARGIN * 2.0 - others);
        ctx.apps = if has_apps { fit_apps(n, bar::SLOT, least, room) } else { 0 };
        if if has_apps { ctx.apps >= n.min(4) && room >= least } else { others <= ctx.w - MARGIN * 2.0 } {
            break;
        }
        // Too tight: apps matter more than the widgets, and those furthest from the pill go first.
        let far = |i: &Item<Island>| order.iter().position(|o| *o == i.kind).unwrap_or(mid).abs_diff(mid);
        let Some(out) = items.iter().filter(|i| !i.kind.fixed()).max_by_key(|i| far(i)).map(|i| i.kind) else { break };
        items.retain(|i| i.kind != out);
    }
    for i in items.iter_mut().filter(|i| i.kind == Island::Apps) {
        i.w = bar::size(st, sh, *ctx, Island::Apps).0;
    }
    // At the end of the row, the button for the desktop goes to the corner, where Windows has its own. The rest stays in the middle.
    let corner = items.pop_if(|i| i.kind == Island::ShowDesktop).map(|i| Placed { kind: i.kind, x: (ctx.w - MARGIN - i.w).floor(), w: i.w });
    let mut placed = row(&items, ctx.w, GAP);
    let corner = corner.filter(|c| {
        let room = placed.last().is_none_or(|p| p.x + p.w + GAP <= c.x);
        if !room {
            items.push(Item { kind: c.kind, w: c.w });
            placed = row(&items, ctx.w, GAP);
        }
        room
    });
    if let Some((i, s)) = grown {
        // A panel stays over its island, and one from the side opens away from the pill.
        let at = order.iter().position(|o| *o == i).unwrap_or(mid);
        let hold = match at.cmp(&mid) {
            Ordering::Less => 1.0,
            Ordering::Equal => 0.5,
            Ordering::Greater => 0.0,
        };
        placed = grow(&placed, i, s.0, hold, ctx.w, GAP, MARGIN);
    }
    // Like everything next to a panel, it leaves when there is no room for both.
    placed.extend(corner.filter(|c| placed.last().is_none_or(|p| p.x + p.w + GAP <= c.x)));
    let bottom = st.cfg.bar.edge == Edge::Bottom;
    let line = if bottom { ctx.h - MARGIN - bar::PILL_H / 2.0 } else { MARGIN + bar::PILL_H / 2.0 };
    let place = |p: Placed<Island>| {
        let rest = if p.kind == Island::Pill { bar::PILL_H } else { bar::H };
        let h = match grown {
            Some((i, s)) if i == p.kind => s.1,
            _ if p.kind == Island::Pill => bar::pill_height(st),
            _ => bar::H,
        };
        // Panels grow away from the edge.
        (p.kind, rect(p.x, if bottom { line + rest / 2.0 - h } else { line - rest / 2.0 }, p.w, h))
    };
    placed.into_iter().map(place).collect()
}

/// The same configured islands and order as the horizontal bar. When height is tight,
/// show fewer app icons first, then let optional widgets yield as on a narrow screen.
fn vertical_islands(st: &State, ctx: &mut Ctx) -> Vec<(Island, Rect)> {
    let order = &st.cfg.bar.order;
    let mid = order.iter().position(|i| *i == Island::Pill).unwrap_or(0);
    let mut items: Vec<Island> = order.iter().copied().filter(|i| st.cfg.bar.island_visible(*i) && (*i != Island::Tray || bar::rail_tray_count(st) > 0)).collect();
    let n = st.tasks_on(ctx.monitor).len();
    let has_apps = items.contains(&Island::Apps);
    loop {
        let others: f32 = items.iter().filter(|i| **i != Island::Apps).map(|i| bar::rail_height(st, *i, 0, n)).sum();
        let gaps = GAP * items.len().saturating_sub(1) as f32;
        let room = ctx.h - 2.0 * MARGIN - gaps - others;
        let slots = ((room - bar::RAIL_PAD) / bar::RAIL_SLOT).floor().max(0.0) as usize;
        ctx.apps = if has_apps { n.min(slots.saturating_sub(2)) } else { 0 };
        // Leave a Start button and an overflow button if there are more apps than room.
        if (if has_apps { room >= bar::rail_height(st, Island::Apps, ctx.apps, n) && ctx.apps >= n.min(2) } else { room >= 0.0 }) || items.iter().all(|i| i.fixed()) {
            break;
        }
        let far = |i: &Island| order.iter().position(|o| o == i).unwrap_or(mid).abs_diff(mid);
        let Some(out) = items.iter().filter(|i| !i.fixed()).max_by_key(|i| far(i)).copied() else { break };
        items.retain(|i| *i != out);
    }
    let total = items.iter().map(|i| bar::rail_height(st, *i, ctx.apps, n)).sum::<f32>() + GAP * items.len().saturating_sub(1) as f32;
    let margin = st.cfg.bar.rail_margin;
    let x = if st.cfg.bar.edge == Edge::Left { margin } else { ctx.w - margin - bar::RAIL_W };
    let mut y = ((ctx.h - total) / 2.0).max(MARGIN).round();
    items
        .into_iter()
        .map(|i| {
            let h = bar::rail_height(st, i, ctx.apps, n);
            let r = rect(x, y, bar::RAIL_W, h);
            y += h + GAP;
            (i, r)
        })
        .collect()
}

/// Keep the whole row clear, even when a notification makes the pill taller.
pub fn popover(st: &State, ctx: Ctx, from: Rect, size: (f32, f32)) -> Rect {
    if st.cfg.bar.edge.vertical() {
        return beside(st, ctx, from, size, 10.0);
    }
    let gap = if st.cfg.bar.magnify { 16.0 } else { 10.0 };
    let inset = MARGIN + bar::pill_height(st) + gap;
    let w = size.0.min((ctx.w - 2.0 * MARGIN).max(1.0));
    let h = size.1.min((ctx.h - inset - MARGIN).max(1.0));
    let x = (from.cx() - w / 2.0).clamp(MARGIN, (ctx.w - w - MARGIN).max(MARGIN));
    let y = if st.cfg.bar.edge == Edge::Bottom { ctx.h - inset - h } else { inset };
    rect(x, y, w, h)
}

/// A panel of size `s` that floats next to `from`, away from the edge.
pub fn above(st: &State, ctx: Ctx, from: Rect, s: (f32, f32), gap: f32) -> Rect {
    if st.cfg.bar.edge.vertical() {
        return beside(st, ctx, from, s, gap);
    }
    let x = (from.cx() - s.0 / 2.0).clamp(MARGIN, (ctx.w - s.0 - MARGIN).max(MARGIN));
    let bottom = ctx.h - MARGIN - bar::PILL_H;
    let y = if st.cfg.bar.edge == Edge::Bottom { from.y.min(bottom + 3.0) - gap - s.1 } else { from.bottom().max(MARGIN + bar::PILL_H - 3.0) + gap };
    rect(x, y.clamp(MARGIN, (ctx.h - s.1 - MARGIN).max(MARGIN)), s.0, s.1)
}
fn beside(st: &State, ctx: Ctx, from: Rect, size: (f32, f32), gap: f32) -> Rect {
    let strip = vertical_strip(st);
    let w = size.0.min((ctx.w - strip - MARGIN).max(1.0));
    let h = size.1.min((ctx.h - MARGIN * 2.0).max(1.0));
    let x = if st.cfg.bar.edge == Edge::Left { from.right().max(strip) + gap } else { from.x.min(ctx.w - strip) - gap - w };
    rect(x.clamp(MARGIN, (ctx.w - w - MARGIN).max(MARGIN)), (from.cy() - h / 2.0).clamp(MARGIN, (ctx.h - h - MARGIN).max(MARGIN)), w, h)
}

/// A menu at a point: beside the pointer, or next to the bar, never off the screen.
pub fn at(st: &State, ctx: Ctx, x: f32, y: f32, s: (f32, f32)) -> Rect {
    if st.cfg.bar.edge.vertical() && (if st.cfg.bar.edge == Edge::Left { x < vertical_strip(st) } else { x > ctx.w - vertical_strip(st) }) {
        return beside(st, ctx, rect(x, y, 0.0, 0.0), s, 4.0);
    }
    let bottom = st.cfg.bar.edge == Edge::Bottom;
    if if bottom { y > ctx.h - STRIP } else { y < STRIP } {
        return above(st, ctx, rect(x, if bottom { ctx.h - STRIP } else { STRIP }, 0.0, 0.0), s, 4.0);
    }
    let top = if y + s.1 > ctx.h - MARGIN { y - s.1 } else { y };
    rect(x.clamp(MARGIN, (ctx.w - s.0 - MARGIN).max(MARGIN)), top.clamp(MARGIN, (ctx.h - s.1 - MARGIN).max(MARGIN)), s.0, s.1)
}
pub fn middle(ctx: Ctx, s: (f32, f32)) -> Rect {
    rect(((ctx.w - s.0) / 2.0).round(), ((ctx.h - s.1) / 2.0 - 12.0).max(MARGIN).round(), s.0, s.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_compose::Gfx;
    fn screen(w: f32, h: f32) -> (Ctx, State) {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        (Ctx { apps: 0, monitor: 0, w, h }, State::new(Default::default(), look))
    }
    fn shared() -> Shared {
        Gfx::fonts().unwrap()
    }
    #[test]
    fn tray_only_takes_space_for_visible_pins() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1920.0, 1080.0);
        let original = islands(&st, &sh, &mut ctx, None);
        st.cfg.bar.toggle_tray_pin("app:chat:1");
        assert_eq!(islands(&st, &sh, &mut ctx, None), original);
        let mut icon = smooth_platform::tray::Icon::default();
        icon.pin_key = "app:chat:1".into();
        icon.image = Some(smooth_platform::image::Pixels { w: 1, h: 1, bgra: vec![255; 4] }.into());
        st.tray.push(icon);
        let shown = islands(&st, &sh, &mut ctx, None);
        assert!(shown.iter().any(|(i, r)| *i == Island::Tray && r.w > 0.0));
        st.tray[0].hidden = true;
        assert_eq!(islands(&st, &sh, &mut ctx, None), original);
        st.tray[0].hidden = false;
        assert_eq!(islands(&st, &sh, &mut ctx, None), shown);
        for i in 2..=30 {
            let mut other = st.tray[0].clone();
            other.pin_key = format!("app:chat:{i}");
            st.cfg.bar.toggle_tray_pin(&other.pin_key);
            st.tray.push(other);
        }
        let width = bar::size(&st, &sh, ctx, Island::Tray).0;
        assert!(width > 42.0 && width <= ctx.w * 0.2);
    }

    #[test]
    fn neighbours_make_room_for_an_open_panel() {
        let sh = shared();
        for (w, h) in [(1920.0, 1080.0), (2560.0, 1440.0), (1366.0, 768.0), (1080.0, 1920.0)] {
            for grown in [None, Some((Island::Pill, (456.0, 700.0))), Some((Island::Status, (384.0, 500.0)))] {
                let (mut ctx, st) = screen(w, h);
                let v = islands(&st, &sh, &mut ctx, grown);
                assert!(v.iter().any(|i| i.0 == Island::Pill));
                if let Some((i, s)) = grown {
                    let r = v.iter().find(|x| x.0 == i).unwrap().1;
                    assert_eq!((r.w, r.h), s);
                }
                for (i, r) in &v {
                    assert!(r.x >= 0.0 && r.right() <= w && r.y >= 0.0 && r.bottom() <= h, "{i:?} {r:?} on {w}x{h}");
                }
            }
        }
    }
    #[test]
    fn popovers_clear_the_bar_on_both_edges() {
        let sh = shared();
        for (w, h) in [(1920.0, 1080.0), (1366.0, 768.0), (800.0, 600.0), (540.0, 960.0)] {
            let (mut ctx, mut st) = screen(w, h);
            for edge in [Edge::Bottom, Edge::Top] {
                st.cfg.bar.edge = edge;
                let row = islands(&st, &sh, &mut ctx, None);
                for (_, from) in &row {
                    for size in [(640.0, 740.0), (800.0, 478.0), (384.0, 500.0)] {
                        let r = popover(&st, ctx, *from, size);
                        assert!(r.x >= MARGIN && r.right() <= w - MARGIN && r.y >= MARGIN && r.bottom() <= h - MARGIN, "{r:?} on {w}x{h}");
                        for (_, island) in &row {
                            match edge {
                                Edge::Bottom => assert!(r.bottom() + 10.0 <= island.y),
                                Edge::Top => assert!(r.y >= island.bottom() + 10.0),
                                Edge::Left | Edge::Right => unreachable!(),
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn rails_fit_and_panels_open_inward() {
        let sh = shared();
        for (w, h) in [(1920.0, 1080.0), (1366.0, 768.0), (800.0, 600.0)] {
            let (mut ctx, mut st) = screen(w, h);
            for edge in [Edge::Left, Edge::Right] {
                st.cfg.bar.edge = edge;
                let rail = islands(&st, &sh, &mut ctx, None);
                assert!(rail.iter().any(|(i, _)| *i == Island::Apps));
                assert!(rail.iter().all(|(_, r)| r.w == bar::PILL_H));
                for (i, r) in &rail {
                    if !matches!(i, Island::Apps | Island::Status | Island::Tray) {
                        assert_eq!(r.w, r.h, "single-control island {i:?} should be circular");
                    }
                }
                let status = rail.iter().find(|(i, _)| *i == Island::Status).unwrap().1;
                assert_eq!(status.h, bar::RAIL_PAD + 3.0 * bar::RAIL_SLOT, "network, sound and clock have separate rows");
                assert!((rail[0].1.y - (h - rail.last().unwrap().1.bottom())).abs() <= 1.0, "rail should be centred");
                if h >= 1080.0 {
                    for i in &st.cfg.bar.order {
                        assert!(rail.iter().any(|(shown, _)| shown == i), "missing {i:?}");
                    }
                }
                for pair in rail.windows(2) {
                    assert_eq!(pair[0].1.bottom() + GAP, pair[1].1.y, "controls must stay together");
                }
                for (_, r) in rail {
                    assert!(r.x >= 0.0 && r.right() <= w && r.y >= 0.0 && r.bottom() <= h, "{edge:?} {r:?}");
                    let panel = popover(&st, ctx, r, (400.0, 500.0));
                    assert!(panel.x >= MARGIN && panel.right() <= w - MARGIN && panel.y >= MARGIN && panel.bottom() <= h - MARGIN);
                    if edge == Edge::Left {
                        assert!(panel.x > r.right());
                    } else {
                        assert!(panel.right() < r.x);
                    }
                }
            }
        }
    }
    #[test]
    fn rail_margin_moves_both_edges_and_the_reserved_strip() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1920.0, 1080.0);
        for margin in [0.0, 2.0, 8.0, 24.0] {
            st.cfg.bar.rail_margin = margin;
            assert_eq!(vertical_strip(&st), bar::RAIL_W + margin + 4.0);
            for edge in [Edge::Left, Edge::Right] {
                st.cfg.bar.edge = edge;
                let rail = islands(&st, &sh, &mut ctx, None);
                for (_, r) in rail {
                    let distance = if edge == Edge::Left { r.x } else { ctx.w - r.right() };
                    assert_eq!(distance, margin);
                    let panel = beside(&st, ctx, r, (400.0, 500.0), 10.0);
                    if edge == Edge::Left {
                        assert!(panel.x > r.right());
                    } else {
                        assert!(panel.right() < r.x);
                    }
                }
            }
        }
    }
    #[test]
    fn both_orientations_obey_island_visibility_and_order() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1920.0, 1080.0);
        st.cfg.bar.hide_island(Island::Apps);
        st.cfg.bar.hide_island(Island::Status);
        st.cfg.bar.hide_island(Island::Disk);
        st.cfg.bar.move_island_to(Island::Memory, Island::Disk);
        for edge in [Edge::Bottom, Edge::Top, Edge::Left, Edge::Right] {
            st.cfg.bar.edge = edge;
            let shown: Vec<_> = islands(&st, &sh, &mut ctx, None).into_iter().map(|(i, _)| i).collect();
            assert_eq!(shown, [Island::Memory, Island::Cpu, Island::Pill, Island::Ai], "{edge:?}");
            assert_eq!(ctx.apps, 0);
        }
    }
    #[test]
    fn all_standalone_rail_widgets_are_circles() {
        let st = screen(1920.0, 1080.0).1;
        for i in Island::ALL {
            if !matches!(i, Island::Apps | Island::Status | Island::Tray) {
                assert_eq!(bar::rail_height(&st, *i, 0, 0), bar::RAIL_W, "{i:?}");
            }
        }
        assert_eq!(bar::rail_height(&st, Island::Apps, 0, 0), bar::RAIL_W, "Start alone is circular");
    }
    #[test]
    fn start_and_search_share_an_anchor() {
        let (ctx, mut st) = screen(1920.0, 1080.0);
        st.cfg.bar.magnify = false;
        let button = rect(902.0, 1033.0, 36.0, 32.0);
        for size in [(640.0, 615.0), (800.0, 478.0)] {
            let r = popover(&st, ctx, button, size);
            assert_eq!((r.w, r.h), size);
            assert_eq!(r.cx(), button.cx());
            assert_eq!(r.bottom(), ctx.h - MARGIN - bar::PILL_H - 10.0);
        }
    }
    #[test]
    fn the_button_for_the_desktop_goes_to_the_corner() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1536.4, 864.0);
        let before = islands(&st, &sh, &mut ctx, None);
        st.cfg.bar.order.push(Island::ShowDesktop);
        let mut after = islands(&st, &sh, &mut ctx, None);
        let (i, r) = after.pop().unwrap();
        assert_eq!((i, r.w, r.h), (Island::ShowDesktop, bar::H, bar::H));
        assert!((ctx.w - MARGIN - 1.0..=ctx.w - MARGIN).contains(&r.right()));
        assert_eq!(after, before, "the others do not make room for it");
        // It gives way to a panel that needs its place.
        for (w, stays) in [(300.0, true), (1500.0, false)] {
            let v = islands(&st, &sh, &mut ctx, Some((Island::Pill, (w, 500.0))));
            assert_eq!(v.iter().any(|(i, _)| *i == Island::ShowDesktop), stays);
        }
        // Anywhere else, and without room to stand apart, it is one of the row.
        st.cfg.bar.order.rotate_right(1);
        let v = islands(&st, &sh, &mut ctx, None);
        assert_eq!((v[0].0, v[0].1.right() + GAP), (Island::ShowDesktop, v[1].1.x));
        st.cfg.bar.order.rotate_left(1);
        let w = before.last().unwrap().1.right() - before[0].1.x + 2.0 * MARGIN + GAP + bar::H;
        let v = islands(&st, &sh, &mut screen(w, 864.0).0, None);
        assert_eq!(v[v.len() - 2].1.right() + GAP, v[v.len() - 1].1.x);
    }
    #[test]
    fn a_full_bar_gives_up_widgets_before_apps() {
        let sh = shared();
        let mut st = screen(0.0, 0.0).1;
        // One that may stand apart from the row has a test of its own.
        st.cfg.bar.order = Island::ALL.iter().copied().filter(|i| *i != Island::ShowDesktop).collect();
        for w in [1920.0, 1366.0, 1080.0, 800.0] {
            let mut ctx = screen(w, 900.0).0;
            let v = islands(&st, &sh, &mut ctx, None);
            for must in [Island::Pill, Island::Status, Island::Apps] {
                assert!(v.iter().any(|i| i.0 == must), "{must:?} on {w}");
            }
            let (first, last) = (v[0].1, v[v.len() - 1].1);
            assert!(first.x >= MARGIN && (first.x - (w - last.right())).abs() <= 1.0, "{first:?} {last:?} on {w}");
        }
    }
    #[test]
    fn panels_and_menus_stay_on_the_screen() {
        let (ctx, st) = screen(1366.0, 768.0);
        for x in [0.0, 700.0, 1366.0] {
            let r = above(&st, ctx, rect(x, 720.0, 40.0, 40.0), (400.0, 600.0), 10.0);
            assert!(r.x >= MARGIN && r.right() <= ctx.w - MARGIN && r.y >= MARGIN && r.bottom() < 720.0);
            let r = at(&st, ctx, x, 767.0, (200.0, 300.0));
            assert!(r.x >= MARGIN && r.right() <= ctx.w - MARGIN && r.bottom() <= ctx.h);
        }
    }
}
